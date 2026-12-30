//! Multi-device Bluetooth audio input (A2DP Sink) via Windows' `AudioPlaybackConnection`.
//! Paired phones and tablets (iPhone, Android, iPad, etc.) stream into Windows' audio mixer and
//! play out through the current default output (AirPods) together with PC audio.

use std::sync::Arc;
use std::thread;

use wair_win::audio_sink::{self, SinkStatus};

use super::{Core, get, lock};

pub use wair_win::audio_sink::SinkStatus as AudioSourceStatus;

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
