//! The desktop sends a calibrated listener pose to the endpoint effect on
//! the attached pair. No audio samples cross the process boundary.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use wair_core::device::HeadPose;
use windows::core::GUID;
use windows_sys::Win32::Foundation::CloseHandle;
use windows_sys::Win32::System::Memory::{
    FILE_MAP_READ, FILE_MAP_WRITE, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile, OpenFileMappingW,
    UnmapViewOfFile,
};
use windows_sys::Win32::System::SystemInformation::GetTickCount64;

use crate::{audio, wide};

// C++ counterpart in native/spatial_apo.cpp. The app owns angles and published_ms.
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

