//! System-wide spatial audio: installs our native APO on the AirPods stereo
//! render endpoint so `audiodg.exe` renders every stream Windows sends there.
//!
//! The registry rules come from virtual-surround-sound (GPL-3.0) and
//! soundstage-for-airpods (GPL-3.0): audiodg aggregates APOs, FxProperties denies
//! administrators KEY_WRITE so it must be opened with QueryValues|SetValue only.
//! Setup installs signed binaries only and leaves Windows audio protection enabled.

use std::fs;
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::ptr;
use std::thread;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{ERROR_SERVICE_DOES_NOT_EXIST, ERROR_SERVICE_NOT_ACTIVE};
use windows_sys::Win32::System::Registry::{KEY_QUERY_VALUE, KEY_SET_VALUE, KEY_WOW64_64KEY};
use windows_sys::Win32::System::Services::{
    CloseServiceHandle, ControlService, OpenSCManagerW, OpenServiceW, QueryServiceStatus, SC_HANDLE,
    SC_MANAGER_CONNECT, SERVICE_CONTROL_STOP, SERVICE_QUERY_STATUS, SERVICE_RUNNING, SERVICE_START,
    SERVICE_STATUS, SERVICE_STOP, SERVICE_STOP_PENDING, SERVICE_STOPPED, StartServiceW,
};

use crate::registry::{Key, Value, wide};

/// The APO's COM class; keep in sync with `native/spatial_apo.cpp`.
const CLSID: &str = "{D4C0A95B-7E33-4F4A-9C1E-3B2F6A8D5E71}";
const FRIENDLY_NAME: &str = "WAir Spatial APO";
const COPYRIGHT: &str = "GPL-3.0, super-airpods";
/// APO_FLAG_INPLACE | APO_FLAG_DEFAULT from audioenginebaseapo.h (0x1 | 0xE).
const APO_FLAGS: u32 = 0x1 | 0x2 | 0x4 | 0x8;
/// IID_IAudioProcessingObject.
const APO_INTERFACE: &str = "{FD7F2B29-24D0-4B5C-B177-592C39F9CA10}";
/// AUDIO_SIGNALPROCESSINGMODE_DEFAULT; without it FX never attach to streams.
const DEFAULT_MODE: &str = "{C18E2F7E-933D-4965-B7D1-1EEF228D2AF3}";
/// PKEY_FX_Association = KSNODETYPE_ANY; the engine skips unassociated entries.
const NULL_GUID: &str = "{00000000-0000-0000-0000-000000000000}";

/// The stable directory audiodg loads from (never the build tree).
const INSTALL_DIR: &str = r"C:\Program Files\super-airpods";
const DLLS: [&str; 3] = ["wair_spatial_apo.dll", "wair_openal.dll", "soft_oal.dll"];

const STATE_KEY: &str = r"SOFTWARE\WPods\SpatialAudio";
const BACKUP_ROOT: &str = r"SOFTWARE\WPods\SpatialAudio\OriginalEffects";
const RENDER_ROOT: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\MMDevices\Audio\Render";
const CLASSES: &str = r"SOFTWARE\Classes";
const AUDIO_POLICY_KEY: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Audio";

// MMDevices property names (fmtid,pid), as stored under each endpoint's Properties key.
const PROP_DEVICE_NAME: &str = "{b3f8fa53-0004-438e-9003-51a46e139bfc},6";
const PROP_DEVICE_INTERFACE: &str = "{a45c254e-df1c-4efd-8020-67d146a850e0},24";
const PROP_DRIVER_DESC: &str = "{83da6326-97a6-4088-9453-a1923f573b29},3";
// The Render subkey name is the endpoint GUID Windows appends to
// "{0.0.0.00000000}." and the APO uses to name its shared pose page.
const DEVICE_STATE_NOTPRESENT: u32 = 4;

// MMDevices stores both single and composite effects under FxProperties.
const FX_ASSOCIATION: &str = "{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},0";
const FX_SFX_CLSID: &str = "{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},5";
const FX_MFX_CLSID: &str = "{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},6";
const FX_EFX_CLSID: &str = "{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},7";
const FX_COMPOSITE_SFX: &str = "{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},13";
const FX_COMPOSITE_MFX: &str = "{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},14";
const FX_COMPOSITE_EFX: &str = "{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},15";
const FX_SFX_MODES: &str = "{d3993a3f-99c2-4402-b5ec-a92a0367664b},5";
const FX_MFX_MODES: &str = "{d3993a3f-99c2-4402-b5ec-a92a0367664b},6";
const FX_DISABLE_SYSFX: &str = "{1da5d803-d492-4edd-8c23-e0c0ffee7f0e},5";
/// The preview also rewrote stream effects and the user's enhancements setting.
const LEGACY_SLOTS: [&str; 9] = [
    FX_ASSOCIATION, FX_SFX_CLSID, FX_MFX_CLSID, FX_EFX_CLSID,
    FX_COMPOSITE_SFX, FX_COMPOSITE_MFX, FX_SFX_MODES, FX_MFX_MODES,
    FX_DISABLE_SYSFX,
];
const BACKED_UP_SLOTS: [&str; 4] = [FX_ASSOCIATION, FX_MFX_CLSID, FX_COMPOSITE_MFX, FX_MFX_MODES];
/// SoundStage's backup convention: a slot that was absent before install.
const ABSENT: &str = "!VALUE";

const AUDIO_SVC: &str = "Audiosrv";
const ENDPOINT_SVC: &str = "AudioEndpointBuilder";
const SERVICE_TIMEOUT: Duration = Duration::from_secs(30);
const SERVICE_POLL: Duration = Duration::from_millis(250);

/// What `install`/`uninstall` have done so far.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    /// Neither the COM class nor any endpoint carries our APO.
    NotInstalled,
    /// The class is registered but no endpoint currently points at it.
    Ready,
    /// Our APO is attached to these render endpoints (MMDevices subkey names).
    Active(Vec<String>),
}

// Endpoints

/// One AirPods stereo (A2DP) render endpoint under the MMDevices Render key.
#[derive(Debug)]
struct Endpoint {
    /// The Render subkey name, a bare GUID used by MMDevices and the APO.
    id: String,
}

/// Pure name/bus/driver check, kept separate so it can be tested without a
/// live registry. The A2DP source driver is the stereo render path; the
/// Hands-Free enumerator is the mono call path and must never be attached.
fn is_airpods_a2dp(name: &str, bus: &str, driver: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    if !lower.contains("airpods") || lower.contains("hands-free") || lower.contains("headset") {
        return false;
    }
    let driver = driver.to_ascii_lowercase();
    bus.eq_ignore_ascii_case("bthenum")
        && driver.contains("btha2dpsrc")
        && !driver.contains("bthhfenum")
}

/// Whether the endpoint is an AirPods A2DP stereo render endpoint: the device
/// name contains AirPods but not the Hands-Free/Headset call profile, the bus is
/// Bluetooth, and the driver is the A2DP source. Windows may cache the engine
/// format as a DWORD channel mask rather than a WAVEFORMATEX blob, so the driver
/// identity is the reliable stereo indicator here.
fn airpods_stereo(endpoint: &Key) -> bool {
    if endpoint.dword("DeviceState").is_some_and(|state| state & DEVICE_STATE_NOTPRESENT != 0) {
        return false;
    }
    let Ok(Some(props)) = endpoint.open_sub("Properties") else { return false };
    let Some(name) = props.string(PROP_DEVICE_NAME) else { return false };
    let bus = props.string(PROP_DEVICE_INTERFACE).unwrap_or_default();
    let driver = props.string(PROP_DRIVER_DESC).unwrap_or_default();
    is_airpods_a2dp(&name, &bus, &driver)
}

/// All AirPods stereo render endpoints, present or unplugged: the APO attaches
/// whenever the endpoint becomes active, so unplugged ones are configured too.
fn endpoints() -> io::Result<Vec<Endpoint>> {
    let Some(root) = Key::open(RENDER_ROOT)? else { return Ok(Vec::new()) };
    let mut found = Vec::new();
    for id in root.subkey_names()? {
        let Some(endpoint) = root.open_sub(&id)? else { continue };
        if !airpods_stereo(&endpoint) { continue }
        found.push(Endpoint { id });
    }
    Ok(found)
}

/// FxProperties with exactly the rights its ACL grants administrators.
fn open_fx(id: &str) -> io::Result<Key> {
    let path = format!(r"{RENDER_ROOT}\{id}\FxProperties");
    match Key::open_with(&path, KEY_QUERY_VALUE | KEY_SET_VALUE | KEY_WOW64_64KEY)? {
        Some(key) => Ok(key),
        None => Err(io::Error::new(io::ErrorKind::NotFound, format!("FxProperties missing on {id}"))),
    }
}

/// FxProperties for reading only, so `status` works without administrator rights.
fn open_fx_read(id: &str) -> io::Result<Option<Key>> {
    Key::open_with(&format!(r"{RENDER_ROOT}\{id}\FxProperties"), KEY_QUERY_VALUE | KEY_WOW64_64KEY)
}

fn slot_value(fx: &Key, slot: &str) -> io::Result<Option<Value>> {
    fx.value(slot)
}

/// Whether any FX slot already carries our CLSID (single or composite list).
fn carries_our_apo(fx: &Key) -> io::Result<bool> {
    for slot in [FX_SFX_CLSID, FX_MFX_CLSID, FX_EFX_CLSID] {
        if let Some(Value::String(v)) = slot_value(fx, slot)? {
            if v.eq_ignore_ascii_case(CLSID) { return Ok(true) }
        }
    }
    for slot in [FX_COMPOSITE_SFX, FX_COMPOSITE_MFX, FX_COMPOSITE_EFX] {
        if let Some(Value::MultiString(list)) = slot_value(fx, slot)? {
            if list.iter().any(|v| v.eq_ignore_ascii_case(CLSID)) { return Ok(true) }
        }
    }
    Ok(false)
}

// Backup

/// Saves every FX slot we might touch, once per endpoint. A second install must
/// never overwrite the backup with our own CLSID.
fn backup(fx: &Key, id: &str) -> io::Result<()> {
    let root = Key::create(BACKUP_ROOT)?;
    if root.open_sub(id)?.is_some_and(|key| matches!(key.dword("Version"), Some(1 | 2))) {
        return Ok(());
    }
    let saved = root.create_sub(id)?;
    for slot in BACKED_UP_SLOTS {
        match slot_value(fx, slot)? {
            Some(Value::String(v)) => saved.set_string(slot, &v)?,
            Some(Value::MultiString(list)) => saved.set_multi_string(slot, &list)?,
            Some(Value::DWord(v)) => saved.set_dword(slot, v)?,
            // Binary and unknown types are kept verbatim so restore is lossless.
            Some(Value::Binary(bytes)) => saved.set_binary(slot, &bytes)?,
            Some(Value::QWord(v)) => saved.set_qword(slot, v)?,
            None => saved.set_string(slot, ABSENT)?,
        }
    }
    saved.set_dword("Version", 2)
}

/// Puts every backed-up slot back, then drops the backup. Endpoints without a
/// backup are left alone: we never guess what was there before.
fn restore(id: &str) -> io::Result<()> {
    let Some(root) = Key::open_writable(BACKUP_ROOT)? else { return Ok(()) };
    let Some(saved) = root.open_sub(id)? else { return Ok(()) };
    let slots = match saved.dword("Version") {
        Some(1) => LEGACY_SLOTS.as_slice(),
        Some(2) => BACKED_UP_SLOTS.as_slice(),
        _ => return Ok(()),
    };
    if open_fx_read(id)?.is_none() {
        // Windows removed this endpoint since installation. There is no chain to restore.
        return root.delete_subtree(id);
    }
    let fx = open_fx(id)?;
    for &slot in slots {
        match saved.value(slot)? {
            Some(Value::String(v)) if v == ABSENT => fx.delete_value(slot)?,
            Some(Value::String(v)) => fx.set_string(slot, &v)?,
            Some(Value::MultiString(list)) => fx.set_multi_string(slot, &list)?,
            Some(Value::DWord(v)) => fx.set_dword(slot, v)?,
            Some(Value::Binary(bytes)) => fx.set_binary(slot, &bytes)?,
            Some(Value::QWord(v)) => fx.set_qword(slot, v)?,
            None => {}
        }
    }
    root.delete_subtree(id)?;
    Ok(())
}

// Registration

/// Writes the COM class and the AudioEngine APO registration under HKLM\SOFTWARE\Classes
/// (the 64-bit view of HKCR), mirroring the DLL's own DllRegisterServer.
fn register_class(dll_path: &Path) -> io::Result<()> {
    let classes = Key::create(CLASSES)?;
    let clsid = classes.create_sub(&format!(r"CLSID\{CLSID}"))?;
    clsid.set_string("", FRIENDLY_NAME)?;
    let server = clsid.create_sub("InprocServer32")?;
    server.set_string("", &dll_path.to_string_lossy())?;
    server.set_string("ThreadingModel", "Both")?;

    let apo = classes.create_sub(&format!(r"AudioEngine\AudioProcessingObjects\{CLSID}"))?;
    apo.set_string("FriendlyName", FRIENDLY_NAME)?;
    apo.set_string("Copyright", COPYRIGHT)?;
    apo.set_dword("MajorVersion", 1)?;
    apo.set_dword("MinorVersion", 0)?;
    apo.set_dword("Flags", APO_FLAGS)?;
    for slot in ["MinInputConnections", "MaxInputConnections", "MinOutputConnections", "MaxOutputConnections"] {
        apo.set_dword(slot, 1)?;
    }
    apo.set_dword("MaxInstances", 0xFFFF_FFFF)?;
    apo.set_dword("NumAPOInterfaces", 1)?;
    apo.set_string("APOInterface0", APO_INTERFACE)?;
    Ok(())
}

fn unregister_class() -> io::Result<()> {
    let Some(classes) = Key::open_writable(CLASSES)? else { return Ok(()) };
    classes.delete_subtree(&format!(r"CLSID\{CLSID}"))?;
    classes.delete_subtree(&format!(r"AudioEngine\AudioProcessingObjects\{CLSID}"))?;
    Ok(())
}

fn class_registered() -> bool {
    Key::open(&format!(r"{CLASSES}\CLSID\{CLSID}\InprocServer32"))
        .ok()
        .flatten()
        .is_some()
}

// Endpoint attachment

/// Preserve the existing stream and mode chains. Run a single instance after the
/// mode mix, so mono browser streams reach the APO as stereo and share one HRTF.
fn attach(fx: &Key) -> io::Result<()> {
    let mut list = match fx.value(FX_COMPOSITE_MFX)? {
        Some(Value::MultiString(values)) => values,
        None => Vec::new(),
        _ => return Err(io::Error::new(io::ErrorKind::InvalidData, FX_COMPOSITE_MFX)),
    };
    if let Some(value) = fx.value(FX_MFX_CLSID)? {
        let Value::String(id) = value else {
            return Err(io::Error::new(io::ErrorKind::InvalidData, FX_MFX_CLSID));
        };
        if !id.is_empty() && !list.iter().any(|v| v.eq_ignore_ascii_case(&id)) {
            list.insert(0, id);
        }
    }
    list.retain(|id| !id.eq_ignore_ascii_case(CLSID));
    list.push(CLSID.to_string());
    fx.set_multi_string(FX_COMPOSITE_MFX, &list)?;
    fx.delete_value(FX_MFX_CLSID)?;
    if fx.value(FX_ASSOCIATION)?.is_none() {
        fx.set_string(FX_ASSOCIATION, NULL_GUID)?;
    }
    ensure_default_mode(fx, FX_MFX_MODES)
}

/// Adds the default processing mode without dropping modes the user already has.
fn ensure_default_mode(fx: &Key, slot: &str) -> io::Result<()> {
    let mut modes = match fx.value(slot)? {
        Some(Value::MultiString(list)) => list,
        None => Vec::new(),
        _ => return Err(io::Error::new(io::ErrorKind::InvalidData, slot)),
    };
    if !modes.iter().any(|mode| mode.eq_ignore_ascii_case(DEFAULT_MODE)) {
        modes.push(DEFAULT_MODE.to_string());
        fx.set_multi_string(slot, &modes)?;
    }
    Ok(())
}

// Files

/// Check the entire APO load chain without showing UI or fetching certificates.
/// Windows still decides whether the protected audio engine may load the modules.
fn verify_signature(path: &Path) -> io::Result<()> {
    use windows_sys::Win32::Security::WinTrust::{
        WINTRUST_ACTION_GENERIC_VERIFY_V2, WINTRUST_DATA, WINTRUST_DATA_0, WINTRUST_FILE_INFO,
        WTD_CACHE_ONLY_URL_RETRIEVAL, WTD_CHOICE_FILE, WTD_UI_NONE, WinVerifyTrust,
    };
    let name: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut file = WINTRUST_FILE_INFO {
        cbStruct: size_of::<WINTRUST_FILE_INFO>() as u32,
        pcwszFilePath: name.as_ptr(),
        ..Default::default()
    };
    let mut data = WINTRUST_DATA {
        cbStruct: size_of::<WINTRUST_DATA>() as u32,
        dwUIChoice: WTD_UI_NONE,
        dwUnionChoice: WTD_CHOICE_FILE,
        Anonymous: WINTRUST_DATA_0 { pFile: &mut file },
        dwProvFlags: WTD_CACHE_ONLY_URL_RETRIEVAL,
        ..Default::default()
    };
    let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
    // SAFETY: the file, path and trust data remain valid for this synchronous call.
    let status = unsafe { WinVerifyTrust(ptr::null_mut(), &mut action, ptr::from_mut(&mut data).cast()) };
    if status != 0 {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied,
            format!("{} failed Authenticode verification ({status:#x})", path.display())));
    }
    Ok(())
}

/// Verify the actual deployed files before registering the class. Timestamps and
/// lengths cannot tell two builds apart, particularly on a same-version upgrade.
fn deploy(dll_dir: &Path) -> io::Result<PathBuf> {
    let target = Path::new(INSTALL_DIR);
    fs::create_dir_all(target)?;
    for name in DLLS {
        let destination = target.join(name);
        fs::copy(dll_dir.join(name), &destination)?;
        verify_signature(&destination)?;
    }
    Ok(target.join(DLLS[0]))
}

// Services

struct Scm(SC_HANDLE);
impl Drop for Scm {
    fn drop(&mut self) {
        // SAFETY: opened by OpenSCManagerW, closed once.
        unsafe { CloseServiceHandle(self.0) };
    }
}

struct Service(SC_HANDLE);
impl Drop for Service {
    fn drop(&mut self) {
        // SAFETY: opened by OpenServiceW, closed once.
        unsafe { CloseServiceHandle(self.0) };
    }
}

fn service(name: &str, access: u32) -> io::Result<(Scm, Service)> {
    let name = wide(name);
    // SAFETY: plain SCM calls; both handles are wrapped and closed on drop.
    unsafe {
        let scm = OpenSCManagerW(ptr::null(), ptr::null(), SC_MANAGER_CONNECT);
        if scm.is_null() { return Err(io::Error::last_os_error()) }
        let scm = Scm(scm);
        let svc = OpenServiceW(scm.0, name.as_ptr(), access);
        if svc.is_null() { return Err(io::Error::last_os_error()) }
        Ok((scm, Service(svc)))
    }
}

fn service_state(name: &str) -> io::Result<u32> {
    let (_scm, svc) = service(name, SERVICE_QUERY_STATUS)?;
    // SAFETY: zeroed SERVICE_STATUS is valid input; the handle is open.
    let mut status: SERVICE_STATUS = unsafe { std::mem::zeroed() };
    if unsafe { QueryServiceStatus(svc.0, &mut status) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(status.dwCurrentState)
}

fn wait_state(name: &str, state: u32) -> io::Result<()> {
    let deadline = Instant::now() + SERVICE_TIMEOUT;
    loop {
        if service_state(name)? == state { return Ok(()) }
        if Instant::now() >= deadline {
            return Err(io::Error::new(io::ErrorKind::TimedOut, format!("{name} did not reach state {state}")));
        }
        thread::sleep(SERVICE_POLL);
    }
}

/// Stops a service if it is running; a missing service is not an error.
fn stop(name: &str) -> io::Result<()> {
    let state = match service_state(name) {
        Ok(state) => state,
        Err(e) if e.raw_os_error() == Some(ERROR_SERVICE_DOES_NOT_EXIST as i32) => return Ok(()),
        Err(e) => return Err(e),
    };
    match state {
        SERVICE_STOPPED => return Ok(()),
        SERVICE_STOP_PENDING => return wait_state(name, SERVICE_STOPPED),
        _ => {}
    }
    let (_scm, svc) = service(name, SERVICE_STOP)?;
    // SAFETY: zeroed SERVICE_STATUS is valid input; the handle is open.
    let mut status: SERVICE_STATUS = unsafe { std::mem::zeroed() };
    if unsafe { ControlService(svc.0, SERVICE_CONTROL_STOP, &mut status) } == 0 {
        let e = io::Error::last_os_error();
        if e.raw_os_error() == Some(ERROR_SERVICE_NOT_ACTIVE as i32) { return Ok(()) }
        return Err(e);
    }
    wait_state(name, SERVICE_STOPPED)
}

fn start(name: &str) -> io::Result<()> {
    if service_state(name)? == SERVICE_RUNNING { return Ok(()) }
    let (_scm, svc) = service(name, SERVICE_START)?;
    // SAFETY: the handle is open; no arguments.
    if unsafe { StartServiceW(svc.0, 0, ptr::null()) } == 0 {
        return Err(io::Error::last_os_error());
    }
    wait_state(name, SERVICE_RUNNING)
}

fn active_dependents(name: &str) -> io::Result<Vec<String>> {
    use windows_sys::Win32::System::Services::{
        ENUM_SERVICE_STATUSW, EnumDependentServicesW, SERVICE_ACTIVE, SERVICE_ENUMERATE_DEPENDENTS,
    };
    let (_scm, svc) = service(name, SERVICE_ENUMERATE_DEPENDENTS)?;
    // SCM caps this call at 64 KiB, including the names following the records.
    let mut records = vec![ENUM_SERVICE_STATUSW::default(); 65536 / size_of::<ENUM_SERVICE_STATUSW>()];
    let mut needed = 0;
    let mut count = 0;
    // SAFETY: SCM fills the aligned buffer and points each name into it.
    unsafe {
        if EnumDependentServicesW(svc.0, SERVICE_ACTIVE, records.as_mut_ptr(),
            size_of_val(records.as_slice()) as u32, &mut needed, &mut count) == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut names = Vec::new();
        for entry in &records[..count as usize] {
            if entry.ServiceStatus.dwCurrentState != SERVICE_RUNNING {
                return Err(io::Error::other("audio dependency is changing state"));
            }
            let mut len = 0;
            while *entry.lpServiceName.add(len) != 0 { len += 1; }
            names.push(String::from_utf16_lossy(std::slice::from_raw_parts(entry.lpServiceName, len)));
        }
        Ok(names)
    }
}

/// Which audio services were running before a pause, so resume restores exactly
/// that state. A demand-start AudioEndpointBuilder that was already stopped is
/// not force-started; Audiosrv's SCM dependency pulls it in when needed.
struct AudioPause {
    audio: bool,
    builder: bool,
    dependents: Vec<String>,
}

/// Stops Audiosrv, then AudioEndpointBuilder (stopping the builder also stops
/// Audiosrv through the service dependency).
fn pause_audio() -> io::Result<AudioPause> {
    let audio = service_state(AUDIO_SVC)? == SERVICE_RUNNING;
    let builder = service_state(ENDPOINT_SVC)? == SERVICE_RUNNING;
    let mut dependents = Vec::new();
    for parent in [AUDIO_SVC, ENDPOINT_SVC] {
        for name in active_dependents(parent)? {
            if !name.eq_ignore_ascii_case(AUDIO_SVC) && !dependents.contains(&name) {
                dependents.push(name);
            }
        }
    }
    let pause = AudioPause { audio, builder, dependents };
    let result = pause.dependents.iter().try_for_each(|name| stop(name))
        .and_then(|_| stop(AUDIO_SVC)).and_then(|_| stop(ENDPOINT_SVC));
    if result.is_err() {
        let _ = resume_audio(&pause);
    }
    result.map(|_| pause)
}

fn resume_audio(pause: &AudioPause) -> io::Result<()> {
    if pause.builder {
        start(ENDPOINT_SVC)?;
    }
    if pause.audio {
        start(AUDIO_SVC)?;
    }
    for name in pause.dependents.iter().rev() {
        start(name)?;
    }
    Ok(())
}

// Public API

/// An older preview changed a machine-wide policy to load unsigned DLLs.
/// Only undo our own change, preserving any subsequent administrator override.
fn restore_legacy_policy(state: &Key) -> io::Result<()> {
    let Some(previous) = state.value("PreviousDisableProtectedAudioDG")? else { return Ok(()) };
    if let Some(policy) = Key::open_writable(AUDIO_POLICY_KEY)? {
        if policy.dword("DisableProtectedAudioDG") == Some(1) {
            match previous {
                Value::String(v) if v == ABSENT => policy.delete_value("DisableProtectedAudioDG")?,
                Value::DWord(v) if v != 1 => policy.set_dword("DisableProtectedAudioDG", v)?,
                _ => {}
            }
        }
    }
    state.delete_value("PreviousDisableProtectedAudioDG")
}

/// Install or refresh the optional system effect. An unavailable effect never
/// requires weakening audio protection or changing disabled audio enhancements.
pub fn install(dll_dir: &Path) -> io::Result<()> {
    if let Some(state) = Key::open(STATE_KEY)? {
        if state.dword("OwnsApo") != Some(1) {
            return Err(io::Error::other("spatial installation is not owned by this installer"));
        }
        if state.value("PreviousDisableProtectedAudioDG")?.is_some() {
            // Remove the legacy unsigned chain even when this upgrade must fall back.
            drop(state);
            uninstall()?;
        }
    }
    let targets = endpoints()?;
    if targets.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "no AirPods A2DP stereo render endpoint found; connect AirPods in stereo mode first",
        ));
    }
    // Check access and source files before interrupting any running services.
    for target in &targets {
        if open_fx(&target.id)?.dword(FX_DISABLE_SYSFX).unwrap_or(0) != 0 {
            return Err(io::Error::other("audio enhancements are disabled for AirPods"));
        }
    }
    for name in DLLS {
        verify_signature(&dll_dir.join(name))?;
    }
    if Key::open(STATE_KEY)?.is_none() && (class_registered()
        || DLLS.iter().any(|name| Path::new(INSTALL_DIR).join(name).exists())) {
        return Err(io::Error::other("existing spatial files or COM class have no ownership record"));
    }
    // Stop audio before touching files: audiodg may hold an old copy loaded.
    let pause = pause_audio()?;
    let result = (|| -> io::Result<()> {
        let state = Key::create(STATE_KEY)?;
        state.set_dword("OwnsApo", 1)?;
        let dll_path = deploy(dll_dir)?;
        register_class(&dll_path)?;
        let mut attached = Vec::new();
        for endpoint in &targets {
            let fx = open_fx(&endpoint.id)?;
            backup(&fx, &endpoint.id)?;
            attach(&fx)?;
            attached.push(endpoint.id.clone());
        }
        state.set_multi_string("EndpointGuids", &attached)?;
        state.set_dword("EndpointCount", attached.len() as u32)?;
        state.set_dword("Enabled", 1)?;
        Ok(())
    })();
    // On a partial upgrade restore the original effects rather than let the
    // audio engine load a mix of old and new DLLs.
    let rollback = if result.is_err() { remove_while_stopped() } else { Ok(()) };
    resume_audio(&pause)?;
    rollback?;
    result
}

/// Restores every backed-up endpoint, removes our registration and DLLs, and
/// restarts audio. Endpoints without a backup keep whatever they have.
pub fn uninstall() -> io::Result<()> {
    if Key::open(STATE_KEY)?.and_then(|key| key.dword("OwnsApo")) != Some(1) {
        return Ok(());
    }
    let pause = pause_audio()?;
    let result = remove_while_stopped();
    resume_audio(&pause)?;
    result
}

fn remove_while_stopped() -> io::Result<()> {
    let Some(state) = Key::open_writable(STATE_KEY)? else { return Ok(()) };
    if state.dword("OwnsApo") != Some(1) { return Ok(()) }
    restore_legacy_policy(&state)?;
    let mut ids = state.multi_string("EndpointGuids").unwrap_or_default();
    drop(state);
    // Backups are the source of truth: an endpoint may have been removed from
    // the state list, or Windows may have dropped a now-unplugged endpoint.
    if let Some(backups) = Key::open(BACKUP_ROOT)? {
        for id in backups.subkey_names()? {
            if !ids.contains(&id) {
                ids.push(id);
            }
        }
    }
    for id in &ids {
        restore(id)?;
    }
    // State lost or a manual attach: detach our CLSID from any endpoint that
    // still carries it, without touching values we have no backup for.
    if let Ok(targets) = endpoints() {
        for endpoint in targets {
            if ids.contains(&endpoint.id) { continue }
            let Ok(fx) = open_fx(&endpoint.id) else { continue };
            if !carries_our_apo(&fx)? { continue }
            for slot in [FX_SFX_CLSID, FX_MFX_CLSID, FX_EFX_CLSID] {
                if let Some(Value::String(v)) = slot_value(&fx, slot)? {
                    if v.eq_ignore_ascii_case(CLSID) { fx.delete_value(slot)?; }
                }
            }
            for slot in [FX_COMPOSITE_SFX, FX_COMPOSITE_MFX, FX_COMPOSITE_EFX] {
                if let Some(Value::MultiString(list)) = slot_value(&fx, slot)? {
                    let kept: Vec<String> = list.into_iter().filter(|v| !v.eq_ignore_ascii_case(CLSID)).collect();
                    if kept.is_empty() { fx.delete_value(slot)?; } else { fx.set_multi_string(slot, &kept)?; }
                }
            }
        }
    }
    unregister_class()?;
    // Only remove the DLLs we own; the directory may hold other files.
    for name in DLLS {
        let path = Path::new(INSTALL_DIR).join(name);
        match fs::remove_file(&path) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    if let Some(pods) = Key::open_writable(r"SOFTWARE\WPods")? {
        pods.delete_subtree("SpatialAudio")?;
    }
    let _ = fs::remove_dir(INSTALL_DIR); // succeeds only when empty
    Ok(())
}

/// Read-only view of the installation; never writes or restarts anything.
pub fn status() -> Status {
    let mut active = Vec::new();
    if let Ok(targets) = endpoints() {
        for endpoint in targets {
            if let Ok(Some(fx)) = open_fx_read(&endpoint.id) {
                if carries_our_apo(&fx).unwrap_or(false) {
                    active.push(endpoint.id);
                }
            }
        }
    }
    if !active.is_empty() {
        Status::Active(active)
    } else if class_registered() {
        Status::Ready
    } else {
        Status::NotInstalled
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registered_clsid_matches_native_factory() {
        let native = include_str!("../../../native/spatial_apo.cpp");
        let guid = native.lines().find(|line| line.starts_with("DEFINE_GUID(CLSID_WAirSpatialAPO,")).unwrap();
        let digits = guid.trim().trim_end_matches(");").split(',').skip(1)
            .map(|part| part.trim().trim_start_matches("0x")).collect::<String>();
        assert_eq!(digits.to_ascii_uppercase(), CLSID.replace(['{', '}', '-'], ""));
    }

    #[test]
    fn airpods_a2dp_filter() {
        assert!(is_airpods_a2dp(
            "测试的 AirPods Pro 3",
            "BTHENUM",
            r"microsoft_bluetooth_a2dp_src.inf:Bluetooth\BthA2dpSrc",
        ));
        assert!(!is_airpods_a2dp("AirPods Hands-Free", "BTHENUM", "BthHfEnum"));
        assert!(!is_airpods_a2dp("AirPods Headset", "BTHENUM", "BthA2dpSrc"));
        assert!(!is_airpods_a2dp("Speakers", "HDAUDIO", "BthA2dpSrc"));
    }

    /// Read-only enumeration of paired stereo endpoints and their configuration.
    #[test]
    #[ignore = "reads this machine's registry"]
    fn live_enumerates_the_airpods_stereo_endpoint() {
        let found = endpoints().unwrap();
        assert!(!found.is_empty(), "no AirPods A2DP render endpoint found");
        for endpoint in found {
            assert!(endpoint.id.starts_with('{'));
            println!("AirPods A2DP endpoint {}", endpoint.id);
        }
        println!("status: {:?}", status());
    }

    /// MMDevices render keys use brace-delimited GUIDs.
    #[test]
    #[ignore = "reads this machine's registry"]
    fn live_endpoint_id_is_the_render_guid() {
        let found = endpoints().unwrap();
        for endpoint in found {
            assert_eq!(endpoint.id.len(), 38);
            assert!(endpoint.id.starts_with('{') && endpoint.id.ends_with('}'));
        }
    }
}
