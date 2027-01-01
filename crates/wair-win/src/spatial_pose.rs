//! The desktop sends a calibrated listener pose to the Equalizer APO effect on
//! the attached pair. No audio samples cross the process boundary.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use wair_core::device::HeadPose;
use windows::core::GUID;
use windows_sys::Win32::Foundation::CloseHandle;
use windows_sys::Win32::Security::Cryptography::{
    CRYPT_STRING_BASE64, CRYPT_STRING_NOCRLF, CryptBinaryToStringA,
};
use windows_sys::Win32::System::Memory::{
    FILE_MAP_READ, FILE_MAP_WRITE, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile, OpenFileMappingW,
    UnmapViewOfFile,
};
use windows_sys::Win32::System::SystemInformation::GetTickCount64;

use crate::{audio, wide};

/// Equalizer APO passes ChunkData to effSetChunk before starting the effect.
/// Use the same GUID in the Device selector and the plugin's mapping name.
/// `library`: the absolute path of wair_spatial_vst.dll as Equalizer APO will load it;
/// wair_openal.dll and soft_oal.dll must sit beside it.
pub fn configuration(address: u64, library: &str) -> Option<String> {
    config_for(audio::stereo_render_guid(address)?, library)
}

/// Where the shipped plugin sits: beside the executable, or the native build output in development.
pub fn plugin_path() -> String {
    let name = "wair_spatial_vst.dll";
    let candidates = [
        std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join(name))),
        Some(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.build/native/bin").join(name)),
    ];
    candidates
        .into_iter()
        .flatten()
        .find(|p| p.is_file())
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|| name.to_string())
}

fn config_for(id: GUID, library: &str) -> Option<String> {
    let mut encoded = [0u8; 25]; // 16 bytes as base64 plus the NUL
    let mut len = encoded.len() as u32;
    // SAFETY: GUID is the 16-byte Windows layout. Both buffers outlive the call.
    let ok = unsafe {
        CryptBinaryToStringA(
            (&raw const id).cast(),
            size_of::<GUID>() as u32,
            CRYPT_STRING_BASE64 | CRYPT_STRING_NOCRLF,
            encoded.as_mut_ptr(),
            &mut len,
        )
    };
    if ok == 0 || len != 24 {
        return None;
    }
    let chunk = std::str::from_utf8(&encoded[..24]).ok()?;
    Some(format!(
        "Device: {{{id:?}}}\r\nStage: post-mix\r\nIf: outputChannelCount == 2\r\nChannel: L R\r\n\
         VSTPlugin: Library \"{library}\" ChunkData \"{chunk}\"\r\nEndIf:\r\nDevice: all\r\n"
    ))
}

// C++ counterpart in native/spatial_vst.cc. The app owns angles and published_ms.
// Both angles fit in one atomic store. Zero timestamp disables the effect.
#[repr(C)]
struct Page {
    signature: AtomicU64,
    angles: AtomicU64,
    published_ms: AtomicU64,
    ready_ms: AtomicU64,
    rendered_ms: AtomicU64,
    frames: AtomicU64,
}
const _: () = assert!(size_of::<Page>() == 48);
const SIGNATURE: u64 = 0x31505357; // WSP1

fn now_ms() -> u64 {
    // SAFETY: the same monotonic Windows clock is used in the audio host.
    unsafe { GetTickCount64() }
}

fn recent(stamp: u64, now: u64) -> bool {
    stamp != 0 && now.wrapping_sub(stamp) < 500
}

struct Mapping(MEMORY_MAPPED_VIEW_ADDRESS);

impl Mapping {
    fn open(name: &str) -> Option<Self> {
        let name = wide(name);
        let access = FILE_MAP_READ | FILE_MAP_WRITE;
        // SAFETY: the host creates the section. Map exactly the ABI size and
        // keep only the view alive. Drop unmaps it on this same feeding thread.
        unsafe {
            let handle = OpenFileMappingW(access, 0, name.as_ptr());
            if handle.is_null() {
                return None;
            }
            let view = MapViewOfFile(handle, access, 0, 0, size_of::<Page>());
            CloseHandle(handle);
            if view.Value.is_null() {
                return None;
            }
            if (*view.Value.cast::<Page>())
                .signature
                .load(Ordering::Acquire)
                != SIGNATURE
            {
                UnmapViewOfFile(view);
                return None;
            }
            Some(Self(view))
        }
    }

    fn page(&self) -> &Page {
        // SAFETY: open validated the page-aligned view. All fields are atomic.
        unsafe { &*self.0.Value.cast::<Page>() }
    }

    fn ready(&self) -> bool {
        let page = self.page();
        page.signature.load(Ordering::Acquire) == SIGNATURE
            && recent(page.ready_ms.load(Ordering::Acquire), now_ms())
    }

    fn publish(&self, pose: HeadPose) -> bool {
        let page = self.page();
        let angles = u64::from(pose.yaw.to_bits()) | (u64::from(pose.pitch.to_bits()) << 32);
        page.angles.store(angles, Ordering::Relaxed);
        page.published_ms.store(now_ms(), Ordering::Release);
        recent(page.rendered_ms.load(Ordering::Acquire), now_ms())
            && page.frames.load(Ordering::Relaxed) != 0
    }
}

impl Drop for Mapping {
    fn drop(&mut self) {
        self.page().published_ms.store(0, Ordering::Release);
        // SAFETY: this object owns the sole view returned by MapViewOfFile.
        unsafe {
            UnmapViewOfFile(self.0);
        }
    }
}

/// One per attached pair, owned by audio-feed. A device change or the host
/// restarting can invalidate the mapping while head motion events keep arriving.
#[derive(Default)]
pub struct Endpoint {
    address: u64,
    id: Option<GUID>,
    next_probe: Option<Instant>,
    next_open: Option<Instant>,
    mapping: Option<Mapping>,
}

impl Endpoint {
    pub fn ready(&mut self, address: u64) -> bool {
        let now = Instant::now();
        if self.address != address || self.next_probe.is_none_or(|t| now >= t) {
            let id = audio::stereo_render_guid(address);
            if self.address != address || self.id != id {
                self.mapping = None;
                self.next_open = None;
            }
            self.id = id;
            self.address = address;
            self.next_probe = Some(now + Duration::from_secs(2));
        }
        if self.mapping.as_ref().is_some_and(Mapping::ready) {
            return true;
        }
        self.mapping = None;
        let Some(id) = self.id else { return false };
        if self.next_open.is_some_and(|t| now < t) {
            return false;
        }
        self.next_open = Some(now + Duration::from_millis(250));
        self.mapping =
            Mapping::open(&format!(r"Global\WAirSpatialPose.v1.{{{id:?}}}")).filter(Mapping::ready);
        self.mapping.is_some()
    }

    /// True only after the plugin has rendered frames, including in Fixed mode.
    pub fn publish(&self, pose: HeadPose) -> bool {
        self.mapping
            .as_ref()
            .is_some_and(|mapping| mapping.publish(pose))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::Security::Cryptography::{CRYPT_STRING_BASE64, CryptStringToBinaryA};

    #[test]
    fn config_targets_the_endpoint_and_names_the_plugin_once() {
        let id = GUID::from_u128(0x7856_3412_3412_7856_1234_5678_9abc_def0);
        let text = config_for(id, r"C:\Program Files\super-airpods\wair_spatial_vst.dll").unwrap();
        assert!(text.contains(&format!("Device: {{{id:?}}}")));
        assert!(text.contains("Stage: post-mix"));
        assert!(text.contains("If: outputChannelCount == 2"));
        assert!(text.contains(r#"VSTPlugin: Library "C:\Program Files\super-airpods\wair_spatial_vst.dll" ChunkData ""#));
        // The chunk is the base64 of the same GUID the Device line names.
        let chunk = text.split("ChunkData \"").nth(1).unwrap().split('"').next().unwrap();
        let mut decoded = [0u8; 16];
        let mut len = 16u32;
        unsafe {
            CryptStringToBinaryA(
                chunk.as_ptr(),
                chunk.len() as u32,
                CRYPT_STRING_BASE64,
                decoded.as_mut_ptr(),
                &mut len,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        assert_eq!(decoded, unsafe { std::mem::transmute::<GUID, [u8; 16]>(id) });
    }
}
