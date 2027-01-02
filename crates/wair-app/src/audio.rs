//! The audio helpers the core feeds, as `Program.cs` creates them before the connection manager
//! starts: the mic pipeline (`MicPipeline.cs`, with the service's virtual mic, `VirtualMic.cs`),
//! the mixer (`Mixer.cs`, which plays the mic directly), ear pause (`EarPause.cs`), conversation
//! ducking (`ConversationDucker.cs`) and the low-latency keep-alive (`LowLatencyKeepAlive.cs`).
//!
//! The core's events arrive on its own threads, a session's from inside its locks, where reading
//! the pair's state could deadlock; so they are posted to one feeding thread, which reads the
//! session and host settings and hands them on. The session's audio events (mic packets, call
//! audio, the HD voice link) come with no session lock held and borrow their data: they go to the
//! pipeline at once ([`Media::session_audio`]). Host settings and mic config changed by the app go
//! straight to the helpers ([`Media::host_settings_changed`], [`Media::mic_config_changed`]).
//!
//! The pipeline reports through [`MicReports`] from under its own lock: those calls only record,
//! post to the feeding thread and mark the snapshot, never call back into the pipeline.

use std::io;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Receiver, Sender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use wair_audio::codec::voice_encoder::{self, OpenLoopback};
use wair_audio::media::ducker::ConversationDucker;
use wair_audio::media::ear_pause::EarPause;
use wair_audio::media::keep_alive::{LowLatencyKeepAlive, PlaySound};
use wair_audio::mixer::{MicFeed, Mixer, MixerEvent, PairSource};
use wair_audio::pipeline::{MicHost, MicPipeline, MicSession, MicSlot, MicStatus, StageLoad};
use wair_audio::virtual_mic::{MicPipe, VirtualMic};
use wair_core::device::{Change, HeadPose, SpatialMode};
use wair_core::session::{Event, Session};
use wair_core::settings::{HostSettings, MicConfig};
use wair_win::bluetooth::ContainerGuid;
use wair_win::default_input::DefaultInput;
use wair_win::pipe::Pipe;
use wair_win::spatial_pose::Endpoint;

use crate::backend::{self, Toast};

/// What the feeding thread hands on.
enum Feed {
    Attached(u64),
    Detached(u64),
    /// An event of the attached session that ear pause, ducking or the mic pipeline reads.
    Changed(u64, Change),
    SpatialPose(u64),
    PairsChanged,
    /// Windows refreshed the endpoints or the attached pair gained/lost its virtual mic.
    InputsChanged,
    /// An ordered Windows input notification from the mixer.
    Mixer(MixerEvent),
    /// Limited mode: the pair Windows has linked, with no session.
    Linked(Option<u64>),
    /// The core's runtime is up: feeds a session that attached before it was.
    Resync,
    /// The mic became a Problem while an app captures: toasts its fault code.
    MicProblem,
    /// A toast the pipeline asked for from under its lock.
    Toast(Toast, u64),
    Stop,
}

struct Attached {
    address: u64,
    input: Option<DefaultInput>,
}

fn auto_switch_input() -> bool {
    backend::get().is_some_and(|core| core.profile().lock().settings.ui.auto_switch_input == Some(true))
}

/// The changes ear pause and ducking act on.
pub const WATCHED: u32 = Change::EAR.0 | Change::SETTINGS.0 | Change::CONVERSATION_LEVEL.0;
/// The changes the mic pipeline acts on: the model reported, the session ready.
const MIC_WATCHED: u32 = Change::IDENTITY.0 | Change::CONNECTION.0;

/// The core's pairs, for the mixer.
struct Pairs;

impl PairSource for Pairs {
    fn pairs(&self) -> Vec<u64> { backend::get().map(|c| c.pair_addresses()).unwrap_or_default() }

    fn container_id(&self, address: u64) -> Option<ContainerGuid> { wair_win::bluetooth::container_guid(address) }
}

/// The service's virtual mic pipe for [`VirtualMic`]: a closed pipe reads as an empty message.
struct MicConnection(Pipe);

impl MicPipe for MicConnection {
    fn read(&self) -> io::Result<Vec<u8>> {
        match self.0.read(None) {
            Ok(Some(message)) => Ok(message),
            // Only with a timeout, which this read has not.
            Ok(None) => Err(io::ErrorKind::TimedOut.into()),
            Err(e) if e.kind() == io::ErrorKind::BrokenPipe => Ok(Vec::new()),
            Err(e) => Err(e),
        }
    }

    fn write(&self, message: &[u8]) -> io::Result<()> { self.0.write(message) }

    fn cancel(&self) { self.0.cancel() }
}

/// A slot's newest request while it loads: the option's id, "" for Off.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MicLoading {
    pub mode: Option<String>,
    pub enhancement: Option<String>,
}

#[derive(Default)]
struct Seen {
    status: Option<MicStatus>,
    capturing: bool,
}

/// What the mic pipeline reports (`TrayApp.OnMicStatus`, `OnMicStage`, `StageStopped`, the
/// capture change `ApplyCaptureLocked` acts on). Every call comes under the pipeline's lock.
struct MicReports {
    ducker: Arc<ConversationDucker>,
    tx: Sender<Feed>,
    seen: Mutex<Seen>,
    loading: Arc<Mutex<MicLoading>>,
}

impl MicHost for MicReports {
    fn status_changed(&self, status: MicStatus) {
        let mut seen = lock(&self.seen);
        if (seen.status == Some(MicStatus::Unsupported)) != (status == MicStatus::Unsupported) {
            let _ = self.tx.send(Feed::InputsChanged);
        }
        // Entering Problem while an app captures toasts the fault code, which only the pipeline
        // knows: read on the feeding thread, out of its lock.
        if status == MicStatus::Problem && seen.status != Some(MicStatus::Problem) && seen.capturing {
            let _ = self.tx.send(Feed::MicProblem);
        }
        seen.status = Some(status);
        drop(seen);
        log::info!("mic: {status:?}");
        mark();
    }

    fn capture_changed(&self, capturing: bool) {
        lock(&self.seen).capturing = capturing;
        self.ducker.capture_changed(capturing);
        // On efficiency cores the mode model's workers fall behind.
        wair_win::power::set_speed_throttling(!capturing);
        wair_win::power::set_performance_cores_only(capturing);
        mark();
    }

    fn stage_changed(&self, address: u64, slot: MicSlot, id: Option<&str>, load: StageLoad, code: Option<&'static str>) {
        let loading = (load == StageLoad::Loading).then(|| id.unwrap_or_default().to_string());
        {
            let mut l = lock(&self.loading);
            match slot {
                MicSlot::Mode => l.mode = loading,
                MicSlot::Enhancement => l.enhancement = loading,
            }
        }
        // A load dropped by a detach (address 0) says nothing.
        if load == StageLoad::Failed && address != 0 {
            log::warn!("mic: {slot:?} {} failed to load ({})", id.unwrap_or("off"), code.unwrap_or("M0"));
            let _ = self.tx.send(Feed::Toast(Toast::MicModelFailed(code), address));
        }
        mark();
    }

    fn stage_stopped(&self, address: u64) { let _ = self.tx.send(Feed::Toast(Toast::MicModeStopped, address)); }

    fn hands_free_mic_in_use(&self, address: u64) -> bool {
        wair_win::audio::hands_free_mic_in_use(address).unwrap_or_else(|e| {
            log::info!("mic: Hands-Free mic use unknown: {e}");
            false
        })
    }

    fn open_loopback(&self, address: u64) -> OpenLoopback { voice_encoder::windows_loopback(wair_win::bluetooth::container_guid(address)) }
}

pub struct Media {
    /// Before the mic: it plays the mic directly, so it goes first.
    pub mixer: Mixer,
    pub mic: Arc<MicPipeline>,
    ear_pause: EarPause,
    ducker: Arc<ConversationDucker>,
    keep_alive: LowLatencyKeepAlive<PlaySound>,
    /// Times Windows refused the keep-alive's sound, so a Low latency change can tell it failed.
    pub keep_alive_failures: Arc<AtomicU32>,
    /// The mic stages loading, for the mic pages' spinners.
    mic_loading: Arc<Mutex<MicLoading>>,
    /// The endpoint effect reported rendering since the last pose refresh.
    apo_active: AtomicBool,
    tx: Sender<Feed>,
    worker: Mutex<Option<JoinHandle<()>>>,
    modes: Sender<(Arc<Session>, SpatialMode)>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> { m.lock().unwrap_or_else(|e| e.into_inner()) }

impl Media {
    /// Creates the helpers and the feeding thread. `profile`: the settings the mixer keeps its
    /// picks in and the mic config.
    pub fn start(profile: Arc<wair_core::profile::Profile>) -> Arc<Self> {
        let (tx, rx) = mpsc::channel();
        let ducker = Arc::new(ConversationDucker::start_windows(false));
        let mic_loading = Arc::new(Mutex::new(MicLoading::default()));
        let reports = MicReports { ducker: ducker.clone(), tx: tx.clone(), seen: Mutex::default(), loading: mic_loading.clone() };
        let config = profile.lock().settings.mic.clone();
        let mic = Arc::new(MicPipeline::new(Arc::new(reports), config, |state_changed| {
            let connect: wair_audio::virtual_mic::ConnectPipe =
                Box::new(|| wair_win::pipe::connect_mic().map(|p| Arc::new(MicConnection(p)) as Arc<dyn MicPipe>));
            Arc::new(VirtualMic::new(connect, state_changed))
        }));
        let inputs = tx.clone();
        let mixer = Mixer::new(profile, Arc::new(Pairs), Some(mic.clone() as Arc<dyn MicFeed>), move |event| {
            let _ = inputs.send(Feed::Mixer(event));
        });
        let failures = Arc::new(AtomicU32::new(0));
        let f = failures.clone();
        let keep_alive = LowLatencyKeepAlive::new(PlaySound, move || {
            f.fetch_add(1, Ordering::SeqCst);
            if let Some(core) = backend::get() {
                core.toast_attached(Toast::LowLatencyFailed);
            }
        });
        // Waiting for the first motion frame must never stall playback or pose refreshes.
        let (modes, requests) = mpsc::channel::<(Arc<Session>, SpatialMode)>();
        if let Err(e) = thread::Builder::new().name("spatial-control".into()).spawn(move || {
            while let Ok((mut session, mut mode)) = requests.recv() {
                // Only the latest selection matters after a slow Bluetooth transaction.
                while let Ok(latest) = requests.try_recv() {
                    (session, mode) = latest;
                }
                let Some(core) = backend::get() else { continue };
                if core.session().is_some_and(|s| Arc::ptr_eq(&s, &session)) {
                    core.apply_spatial_mode(&session, mode);
                }
            }
        }) {
            log::error!("spatial control: {e}");
        }
        let media = Arc::new(Self {
            modes,
            mixer,
            mic,
            ear_pause: EarPause::start_windows(wair_win::audio::is_default_output),
            ducker,
            keep_alive,
            keep_alive_failures: failures,
            mic_loading,
            apo_active: AtomicBool::new(false),
            tx,
            worker: Mutex::new(None),
        });
        let m = media.clone();
        match thread::Builder::new().name("audio-feed".into()).spawn(move || m.feed_loop(rx)) {
            Ok(worker) => *lock(&media.worker) = Some(worker),
            Err(e) => log::error!("audio: no feeding thread: {e}"),
        }
        media
    }

    fn post(&self, f: Feed) { let _ = self.tx.send(f); }

    pub fn attached(&self, address: u64) { self.post(Feed::Attached(address)); }

    pub fn detached(&self, address: u64) { self.post(Feed::Detached(address)); }

    pub fn changed(&self, address: u64, change: Change) {
        if change.contains(Change::HEAD_POSE) {
            self.spatial_changed(address);
        }
        if change.0 & (WATCHED | MIC_WATCHED) != 0 {
            self.post(Feed::Changed(address, change));
        }
    }

    pub fn spatial_changed(&self, address: u64) { self.post(Feed::SpatialPose(address)); }

    pub fn request_spatial_mode(&self, session: Arc<Session>, mode: SpatialMode) -> bool {
        self.modes.send((session, mode)).is_ok()
    }

    /// A mic packet, call audio, or the HD voice link's state or data of the attached session:
    /// on the session's read loop, which holds none of its locks.
    pub fn session_audio(&self, address: u64, event: &Event) { self.mic.session_event(address, event); }

    pub fn pairs_changed(&self) { self.post(Feed::PairsChanged); }

    pub fn inputs_changed(&self) { self.post(Feed::InputsChanged); }

    /// Limited mode (an adapter AAP cannot use): the pair connected here without a session. Only
    /// the mixer and the low-latency keep-alive follow it; they need no AAP.
    pub fn linked(&self, address: Option<u64>) { self.post(Feed::Linked(address)); }

    pub fn resync(&self) { self.post(Feed::Resync); }

    /// A pair's host settings changed (`SettingsStore.HostSettingsChanged`): on the caller's
    /// thread, so a refused keep-alive shows in [`Media::keep_alive_failures`] on return.
    pub fn host_settings_changed(&self, address: u64, settings: &HostSettings) {
        self.mic.host_settings_changed(address, settings);
        self.keep_alive.host_settings_changed(address, settings);
        self.ducker.host_settings_changed(address, settings);
    }

    /// The mic config was saved (`SettingsStore.MicConfigChanged`).
    pub fn mic_config_changed(&self, config: &MicConfig) { self.mic.mic_config_changed(config); }

    pub fn mic_loading(&self) -> MicLoading { lock(&self.mic_loading).clone() }

    /// Whether the endpoint effect on the pair is rendering (updated by the feeding thread).
    pub fn apo_active(&self) -> bool { self.apo_active.load(Ordering::Acquire) }

    /// Sends the mic's STOP before an intentional detach and waits for it: AirPods cut off
    /// mid-stream may reconnect on their own.
    pub fn stop_mic_stream(&self) {
        if !self.mic.stop_stream().wait() {
            log::info!("mic: STOP before detach not written");
        }
    }

    /// Stops the feeding thread; the helpers stop when the last reference drops.
    pub fn stop(&self) {
        self.post(Feed::Stop);
        if let Some(w) = lock(&self.worker).take() {
            let _ = w.join();
        }
    }

    fn feed_loop(&self, rx: Receiver<Feed>) {
        // The pair the helpers were told is attached.
        let mut fed: Option<Attached> = None;
        // Limited mode's pair, fed to the mixer and the keep-alive only.
        let mut linked: Option<u64> = None;
        // The endpoint effect on the attached pair, once enabled. Owned here so the mapping
        // drops (and the effect lets audio pass) on this thread.
        let mut spatial = Endpoint::default();
        // How long the app waits for head motion before refreshing the effect's pose.
        const POSE_TICK: Duration = Duration::from_millis(500);
        let mut next_tick = Instant::now() + POSE_TICK;
        loop {
            if Instant::now() >= next_tick {
                if let Some(a) = fed.as_ref().map(|pair| pair.address) { self.spatial_tick(a, &mut spatial, None); }
                next_tick = Instant::now() + POSE_TICK;
            }
            let f = match rx.recv_timeout(next_tick.saturating_duration_since(Instant::now())) {
                Ok(f) => f,
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => return,
            };
            let address = fed.as_ref().map(|pair| pair.address);
            match f {
                Feed::Attached(a) => self.feed_attached(a, &mut fed),
                Feed::Resync => {
                    let attached = backend::get().and_then(|c| c.session()).map(|s| s.address());
                    if let Some(a) = attached {
                        self.feed_attached(a, &mut fed);
                    }
                }
                Feed::Detached(a) => {
                    if address == Some(a) {
                        fed = None;
                        self.mixer.set_spatial_pose(None);
                        self.apo_active.store(false, Ordering::Release);
                        spatial = Endpoint::default();
                    }
                    // Waits for the mic thread to reset, so the next attach starts clean.
                    self.mic.detached(a);
                    self.mixer.detached(a);
                    self.ear_pause.detached(a);
                    self.ducker.detached(a);
                    self.keep_alive.detached(a);
                }
                Feed::SpatialPose(pose_address) => {
                    if address != Some(pose_address) {
                        continue;
                    }
                    let Some(core) = backend::get() else { continue };
                    let Some(session) = core.session().filter(|s| s.address() == pose_address) else { continue };
                    let (mode, zero) = core.spatial_settings();
                    let raw = session.state().head_pose;
                    self.spatial_tick(pose_address, &mut spatial, Some(listener_pose(mode, raw, zero)));
                }
                Feed::Changed(a, change) => {
                    if address != Some(a) {
                        continue;
                    }
                    if change.0 & MIC_WATCHED != 0 {
                        self.mic.session_event(a, &Event::Changed(change));
                    }
                    if change.0 & WATCHED == 0 {
                        continue;
                    }
                    let Some(session) = backend::get().and_then(|c| c.session()).filter(|s| s.address() == a) else { continue };
                    let state = session.state().clone();
                    self.ear_pause.changed(change, &state);
                    self.ducker.changed(change, &state);
                }
                Feed::PairsChanged => self.mixer.pairs_changed(),
                Feed::InputsChanged => self.follow_input(&mut fed),
                Feed::Mixer(event) => match event {
                    MixerEvent::DevicesChanged => {
                        mark();
                        self.follow_input(&mut fed);
                    }
                    MixerEvent::SpatialChanged => mark(),
                    MixerEvent::DefaultInputChanged { role, endpoint } => {
                        if let Some(input) = fed.as_mut().and_then(|pair| pair.input.as_mut()) {
                            input.input_changed(role, endpoint.as_deref());
                        }
                    }
                    MixerEvent::EndpointState { endpoint, active } => {
                        if let Some(input) = fed.as_mut().and_then(|pair| pair.input.as_mut()) {
                            input.endpoint_state_changed(&endpoint, active);
                        }
                    }
                },
                Feed::Linked(a) => {
                    if a == linked {
                        continue;
                    }
                    if let Some(old) = linked.take() {
                        self.mixer.detached(old);
                        self.keep_alive.detached(old);
                    }
                    if let (Some(a), Some(core)) = (a, backend::get()) {
                        self.mixer.attached(a);
                        self.keep_alive.attached(a, &core.profile().host_settings(a));
                        linked = Some(a);
                    }
                }
                Feed::MicProblem => {
                    let code = self.mic.fault_code();
                    log::warn!("mic: problem while an app captures ({})", code.unwrap_or("no code"));
                    if let Some(core) = backend::get() {
                        core.toast_attached(Toast::MicFailed(code));
                    }
                }
                Feed::Toast(t, address) => {
                    if let Some(core) = backend::get() {
                        core.toast_for(t, address);
                    }
                }
                Feed::Stop => return,
            }
        }
    }

    fn follow_input(&self, fed: &mut Option<Attached>) {
        let Some(pair) = fed else { return };
        if !auto_switch_input() || self.mic.status() == MicStatus::Unsupported {
            pair.input = None;
        } else {
            pair.input.get_or_insert_with(DefaultInput::capture).follow(pair.address);
        }
    }

    /// Hands the listener pose to the endpoint effect on the pair, which then renders every
    /// stereo stream Windows sends there. A ready endpoint takes over from the mixer.
    /// `pose`: None keeps the last mode and pose (the periodic refresh).
    fn spatial_tick(&self, address: u64, spatial: &mut Endpoint, pose: Option<Option<HeadPose>>) {
        let Some(core) = backend::get() else { return };
        let Some(session) = core.session().filter(|s| s.address() == address) else { return };
        let pose = pose.unwrap_or_else(|| {
            let (mode, zero) = core.spatial_settings();
            listener_pose(mode, session.state().head_pose, zero)
        });
        // Dropping the mapping writes Off. Keep the first publication alive until the
        // next audio callback can acknowledge it, even when the frame count is zero.
        let ready = pose.is_some() && spatial.ready(address);
        let rendering = ready && pose.is_some_and(|p| spatial.publish(p));
        if pose.is_none() {
            *spatial = Endpoint::default();
        }
        self.apo_active.store(rendering, Ordering::Release);
        self.mixer.set_spatial_pose(pose.filter(|_| !ready));
    }

    fn feed_attached(&self, address: u64, fed: &mut Option<Attached>) {
        if fed.as_ref().is_some_and(|pair| pair.address == address) { return; }
        let Some(core) = backend::get() else { return };
        // Gone again already: its Detached follows.
        let Some(session) = core.session().filter(|s| s.address() == address) else { return };
        let state = session.state().clone();
        let host = core.profile().host_settings(address);
        // Restore the old pair's defaults before taking the next snapshot. Windows can select
        // a new USB mic as soon as the pipeline asks the service to plug it in.
        drop(fed.take());
        *fed = Some(Attached { address, input: auto_switch_input().then(DefaultInput::capture) });
        self.mic.attached(session as Arc<dyn MicSession>, &core.pair_name(address), &host);
        self.inputs_changed();
        self.mixer.attached(address);
        self.ear_pause.attached(address, &state);
        self.ducker.attached(address, &host);
        self.keep_alive.attached(address, &host);
    }
}

fn listener_pose(mode: SpatialMode, raw: Option<HeadPose>, zero: HeadPose) -> Option<HeadPose> {
    match mode {
        SpatialMode::Off => None,
        SpatialMode::Fixed => Some(HeadPose::default()),
        SpatialMode::HeadTracked => Some(raw.map(|pose| pose.relative_to(zero)).unwrap_or_default()),
    }
}

#[test]
fn spatial_modes_bypass_center_or_follow_the_calibrated_pose() {
    let zero = HeadPose { yaw: 12.0, pitch: 4.0, roll: 0.0 };
    let turned = HeadPose { yaw: 32.0, pitch: -2.0, roll: 0.0 };
    assert_eq!(listener_pose(SpatialMode::Off, Some(turned), zero), None);
    assert_eq!(listener_pose(SpatialMode::Fixed, Some(turned), zero), Some(HeadPose::default()));
    assert_eq!(listener_pose(SpatialMode::HeadTracked, None, zero), Some(HeadPose::default()));
    assert_eq!(listener_pose(SpatialMode::HeadTracked, Some(zero), zero), Some(HeadPose::default()));
    let relative = listener_pose(SpatialMode::HeadTracked, Some(turned), zero).unwrap();
    assert_eq!((relative.yaw, relative.pitch), (20.0, -6.0));
}

fn mark() {
    if let Some(core) = backend::get() {
        core.mark();
    }
}
