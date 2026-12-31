//! Read-only diagnostics for Windows' audio stack and built-in spatial sound settings
//! (Windows Sonic, Dolby Atmos, DTS Headphone:X, etc.) to catch double-spatialization conflicts.

use windows::Win32::Media::Audio::{
    DEVICE_STATE_ACTIVE, IMMDeviceEnumerator, MMDeviceEnumerator, eMultimedia, eRender,
};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree};
use windows::Win32::System::Registry::{HKEY_LOCAL_MACHINE, KEY_READ, RegCloseKey, RegOpenKeyExW, RegQueryValueExW};
use windows::core::{PCWSTR, PWSTR};

use crate::audio::{self, RenderFormat};
use crate::{com, wide};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum SpatialConflict {
    #[default]
    Unknown,
    None,
    WindowsSonic,
    ThirdParty(String),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SpatialDiagnostics {
    pub default_endpoint_id: Option<String>,
    pub default_is_airpods: Option<bool>,
    pub stereo_active: Option<bool>,
    pub format_mismatch: Option<Option<u32>>,
    pub virtual_cable_present: bool,
    pub conflict: SpatialConflict,
}

/// Inspects the current default render endpoint, AirPods stereo status, format agreement,
/// installed virtual cable devices, and Windows spatial sound registry flags.
pub fn inspect(address: Option<u64>) -> SpatialDiagnostics {
    let mut diag = SpatialDiagnostics::default();
    if com::ensure_mta().is_err() {
        return diag;
    }

    if let Some(addr) = address {
        diag.stereo_active = audio::stereo_endpoint_active(addr).ok().flatten();
        diag.default_is_airpods = audio::is_default_output(addr).ok();
        diag.format_mismatch = match audio::check_render_format(addr) {
            Ok(RenderFormat::Mismatch { link_rates, .. }) => Some(link_rates.first().copied()),
            _ => None,
        };
    }

    unsafe {
        let Ok(enumerator): windows::core::Result<IMMDeviceEnumerator> =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
        else {
            return diag;
        };

        if let Ok(default_dev) = enumerator.GetDefaultAudioEndpoint(eRender, eMultimedia)
            && let Ok(id) = default_dev.GetId()
        {
            let id_str = pwstr_to_string(id);
            diag.conflict = read_spatial_sound_state(&id_str);
            diag.default_endpoint_id = Some(id_str);
        }

        if let Ok(collection) = enumerator.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)
            && let Ok(count) = collection.GetCount()
        {
            for i in 0..count {
                if let Ok(dev) = collection.Item(i)
                    && let Ok(id) = dev.GetId()
                {
                    let id_str = pwstr_to_string(id);
                    if id_has_virtual_cable(&id_str) {
                        diag.virtual_cable_present = true;
                        break;
                    }
                }
            }
        }
    }
    diag
}

fn id_has_virtual_cable(id: &str) -> bool {
    let low = id.to_ascii_lowercase();
    low.contains("vb-audio") || low.contains("cable")
}

/// Checks the endpoint's `FxProperties` registry key for enabled Windows spatial sound formats.
fn read_spatial_sound_state(endpoint_id: &str) -> SpatialConflict {
    // Endpoint IDs look like `{0.0.0.00000000}.{guid}` — extract `{guid}`.
    let Some(guid) = endpoint_id.rsplit('.').next().filter(|g| g.starts_with('{') && g.ends_with('}')) else {
        return SpatialConflict::Unknown;
    };
    let subkey = format!(
        r"SOFTWARE\Microsoft\Windows\CurrentVersion\MMDevices\Audio\Render\{guid}\FxProperties"
    );
    let subkey_w = wide(&subkey);
    let mut hkey = Default::default();
    let status = unsafe { RegOpenKeyExW(HKEY_LOCAL_MACHINE, PCWSTR(subkey_w.as_ptr()), Some(0), KEY_READ, &mut hkey) };
    if status.is_err() {
        return SpatialConflict::Unknown;
    }

    // Known Windows Spatial Audio FX format GUID property key (PKEY_AudioEndpoint_SpatialAudio_Format).
    let spatial_value_name = wide("{994649c0-9262-4e43-8a6b-26c6244f6609},0");
    let mut buf = [0u8; 512];
    let mut size = buf.len() as u32;
    let mut reg_type = Default::default();
    let q = unsafe {
        RegQueryValueExW(
            hkey,
            PCWSTR(spatial_value_name.as_ptr()),
            None,
            Some(&mut reg_type),
            Some(buf.as_mut_ptr()),
            Some(&mut size),
        )
    };
    unsafe {
        let _ = RegCloseKey(hkey);
    }
    if q.is_err() || size == 0 {
        return SpatialConflict::None;
    }
    let raw = String::from_utf8_lossy(&buf[..size as usize]).to_ascii_lowercase();
    if raw.contains("b53d940c-b846-4831-9f76-d102b9b725a0") || raw.contains("sonic") {
        SpatialConflict::WindowsSonic
    } else if raw.contains("dolby") || raw.contains("atmos") {
        SpatialConflict::ThirdParty("Dolby Atmos".into())
    } else if raw.contains("dts") {
        SpatialConflict::ThirdParty("DTS Headphone:X".into())
    } else {
        SpatialConflict::None
    }
}

unsafe fn pwstr_to_string(p: PWSTR) -> String {
    let s = unsafe { p.to_string().unwrap_or_default() };
    unsafe { CoTaskMemFree(Some(p.as_ptr().cast())) };
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_virtual_cable_endpoints() {
        assert!(id_has_virtual_cable("VB-Audio Virtual Cable"));
        assert!(!id_has_virtual_cable("AirPods Pro 3"));
    }
}
