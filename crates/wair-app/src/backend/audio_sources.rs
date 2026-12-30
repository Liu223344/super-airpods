//! Multi-device Bluetooth audio input (A2DP Sink) via Windows' `AudioPlaybackConnection`.
//! Paired phones and tablets (iPhone, Android, iPad, etc.) stream into Windows' audio mixer and
//! play out through the current default output (AirPods) together with PC audio.

use std::sync::Arc;
use std::thread;

use wair_win::audio_sink::{self, SinkStatus};

use super::{Core, get, lock};

pub use wair_win::audio_sink::SinkStatus as AudioSourceStatus;

/// Estimated Bluetooth radio airtime weights (100 = comfortable single-adapter ceiling).
/// Calibrated so one A2DP Sink source plus AirPods output already exceeds 100% on a single PC adapter.
pub const LOAD_CAPACITY: u32 = 100;
pub const LOAD_PERIPHERALS: u32 = 10;
pub const LOAD_AIRPODS_OUT: u32 = 40;
pub const LOAD_MIC_UP: u32 = 25;
pub const LOAD_A2DP_SOURCE: u32 = 55;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoadBand {
    Ok,
    High,
    Overloaded,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoadKind {
    Output,
    Mic,
    Source,
    Peripherals,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoadSegment {
    pub kind: LoadKind,
    pub label: String,
    pub units: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BluetoothLoad {
    pub total: u32,
    pub band: LoadBand,
    pub segments: Vec<LoadSegment>,
}

impl BluetoothLoad {
    /// Estimates concurrent 2.4 GHz Bluetooth load across AirPods output, optional mic uplink,
    /// active/connecting A2DP Sink sources, and a small baseline for BLE peripherals.
    pub fn estimate(
        airpods_connected: bool,
        mic_active: bool,
        sources: &[AudioSourceItem],
    ) -> Self {
        let mut segments = Vec::new();
        if airpods_connected {
            segments.push(LoadSegment { kind: LoadKind::Output, label: String::new(), units: LOAD_AIRPODS_OUT });
        }
        if mic_active {
            segments.push(LoadSegment { kind: LoadKind::Mic, label: String::new(), units: LOAD_MIC_UP });
        }
        for s in sources {
            if matches!(s.status, SinkStatus::Connected | SinkStatus::Connecting) {
                segments.push(LoadSegment { kind: LoadKind::Source, label: s.name.clone(), units: LOAD_A2DP_SOURCE });
            }
        }
        segments.push(LoadSegment { kind: LoadKind::Peripherals, label: String::new(), units: LOAD_PERIPHERALS });
        let total: u32 = segments.iter().map(|s| s.units).sum();
        let band = if total > LOAD_CAPACITY {
            LoadBand::Overloaded
        } else if total >= 80 {
            LoadBand::High
        } else {
            LoadBand::Ok
        };
        Self { total, band, segments }
    }

    /// Projected load if one more A2DP Sink source connects.
    pub fn after_adding_source(&self) -> u32 { self.total + LOAD_A2DP_SOURCE }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioSourceItem {
    pub id: String,
    pub name: String,
    pub status: SinkStatus,
}

#[derive(Clone, Debug, Default)]
pub struct AudioSourcesView {
    pub loading: bool,
    pub error: bool,
    pub devices: Vec<AudioSourceItem>,
}

impl Core {
    pub(super) fn init_audio_sources(&self) {
        audio_sink::set_on_change(|| {
            if let Some(core) = get() {
                core.refresh_audio_sources();
            }
        });
    }

    pub fn refresh_audio_sources(self: &Arc<Self>) {
        {
            let mut state = lock(&self.audio_sources);
            if state.loading {
                return;
            }
            state.loading = true;
            state.error = false;
        }
        self.mark();
        let core = self.clone();
        let _ = thread::Builder::new().name("audio-sources".into()).spawn(move || {
            match audio_sink::list_sources() {
                Ok(list) => {
                    let mut state = lock(&core.audio_sources);
                    state.loading = false;
                    state.error = false;
                    state.devices = list
                        .into_iter()
                        .map(|d| AudioSourceItem { id: d.id, name: d.name, status: d.status })
                        .collect();
                }
                Err(e) => {
                    log::warn!("audio sources: list failed: {e}");
                    let mut state = lock(&core.audio_sources);
                    state.loading = false;
                    state.error = true;
                }
            }
            core.mark();
        });
    }

    pub fn connect_audio_source(self: &Arc<Self>, id: String) {
        {
            let mut state = lock(&self.audio_sources);
            if let Some(item) = state.devices.iter_mut().find(|d| d.id == id) {
                if item.status == SinkStatus::Connecting {
                    return;
                }
                item.status = SinkStatus::Connecting;
            }
        }
        self.mark();
        let core = self.clone();
        let _ = thread::Builder::new().name("audio-source-open".into()).spawn(move || {
            let status = match audio_sink::connect(&id) {
                Ok(s) => s,
                Err(e) => {
                    log::warn!("audio sources: connect failed for {id}: {e}");
                    SinkStatus::Failed
                }
            };
            {
                let mut state = lock(&core.audio_sources);
                if let Some(item) = state.devices.iter_mut().find(|d| d.id == id) {
                    item.status = status;
                }
            }
            core.mark();
        });
    }

    pub fn disconnect_audio_source(self: &Arc<Self>, id: String) {
        {
            let mut state = lock(&self.audio_sources);
            if let Some(item) = state.devices.iter_mut().find(|d| d.id == id) {
                item.status = SinkStatus::Disconnected;
            }
        }
        self.mark();
        let core = self.clone();
        let _ = thread::Builder::new().name("audio-source-close".into()).spawn(move || {
            audio_sink::disconnect(&id);
            core.mark();
        });
    }

    pub fn connect_all_audio_sources(self: &Arc<Self>) {
        let ids: Vec<String> = lock(&self.audio_sources)
            .devices
            .iter()
            .filter(|d| !matches!(d.status, SinkStatus::Connected | SinkStatus::Connecting))
            .map(|d| d.id.clone())
            .collect();
        for id in ids {
            self.connect_audio_source(id);
        }
    }

    pub fn disconnect_all_audio_sources(self: &Arc<Self>) {
        {
            let mut state = lock(&self.audio_sources);
            for d in &mut state.devices {
                d.status = SinkStatus::Disconnected;
            }
        }
        self.mark();
        let core = self.clone();
        let _ = thread::Builder::new().name("audio-source-close-all".into()).spawn(move || {
            audio_sink::disconnect_all();
            core.mark();
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn src(name: &str, status: SinkStatus) -> AudioSourceItem {
        AudioSourceItem { id: name.to_string(), name: name.to_string(), status }
    }

    #[test]
    fn bluetooth_load_budget_flags_concurrent_a2dp_overload() {
        let none = BluetoothLoad::estimate(true, false, &[]);
        assert_eq!(none.total, 50);
        assert_eq!(none.band, LoadBand::Ok);

        let with_mic = BluetoothLoad::estimate(true, true, &[]);
        assert_eq!(with_mic.total, 75);
        assert_eq!(with_mic.band, LoadBand::Ok);

        let one = BluetoothLoad::estimate(true, false, &[src("iPhone", SinkStatus::Connected)]);
        assert_eq!(one.total, 105);
        assert_eq!(one.band, LoadBand::Overloaded);

        let two = BluetoothLoad::estimate(
            true,
            false,
            &[src("iPhone", SinkStatus::Connected), src("SU", SinkStatus::Connected)],
        );
        assert_eq!(two.total, 160);
        assert_eq!(two.band, LoadBand::Overloaded);
        assert_eq!(one.after_adding_source(), 160);
    }
}
