//! The thread that owns the audio devices and the audio worker.
//!
//! A device handle of some systems must stay on the thread that opened it,
//! and the command queue of the audio worker has one writing end. So one
//! thread owns both: `parties-audio-devices`. It is not a real-time
//! thread: it lists and opens devices, and it tells the worker what
//! changed. The audio itself never passes through it.
//!
//! It works by comparison. Every round it copies what is wanted
//! ([`Wanted`](super::service::Wanted)) and brings three things to it:
//!
//! | Thing | Wanted | Brought there by |
//! |---|---|---|
//! | Whether anything runs | A session has a voice, or the input meter is on | Starting or parking the worker; opening or closing the streams |
//! | The devices | The user's choice, the system's default, or what is left when a device goes away | `DeviceManager` of `parties-audio`, polled every second |
//! | The worker's settings | Mute, deafen, gate, suppression, volumes, the microphone's track | Its command queue; a command the queue has no room for is told again in the next round |
//!
//! While nothing runs the thread sleeps until it is woken, the worker's
//! thread does not exist and no device is open.

use core::sync::atomic::Ordering;
use core::time::Duration;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::sync::atomic::AtomicU32;
use std::sync::mpsc::Receiver;
use std::time::Instant;

use parties_audio::constants::FRAME_SIZE;
use parties_audio::device::manager::{DeviceManager, DeviceNotice, Switch};
use parties_audio::device::{
    AudioBackend, DEVICE_POLL_INTERVAL_MS, DeviceChoice, DeviceError, DeviceEvent, DeviceInfo,
    DeviceList, Direction,
};
use parties_audio::echo::{EchoCanceller, NoEchoCanceller};
use parties_audio::playback::MixKind;
use parties_audio::ring::{QueueConsumer, QueueProducer};
use parties_audio::worker::{
    AudioWorker, Command, WorkerConfig, WorkerCore, WorkerEvent, WorkerShared,
};
use parties_proto::ids::TrackId;

use super::host::{AudioHost, AudioHostFactory, HostBackend};
use super::service::{Inner, Route, Wish, lock};
use super::{AudioFault, AudioLevels, AudioSettings, DeviceProblem, DeviceState, InputMode};
use crate::engine::SessionId;
use crate::limits::{AUDIO_TICK, LEVEL_INTERVAL, MAX_LISTED_DEVICES, SYNTHETIC_AUDIO_TICK};

/// What runs first on every block of the microphone, on the audio worker:
/// the input volume. `parties-audio` has no gain on its capture chain, and
/// the place it does offer in front of everything else is the hook for
/// echo cancellation, so the gain sits in that hook, around the canceller
/// (which is none in this pass, decision D-16).
///
/// It runs on the real-time side: one atomic load and a multiplication,
/// no lock, no allocation.
struct InputStage {
    /// The gain as the bits of an `f32`.
    gain: Arc<AtomicU32>,
    echo: NoEchoCanceller,
}

impl EchoCanceller for InputStage {
    fn process_capture(&mut self, block: &mut [f32; FRAME_SIZE]) -> bool {
        let gain = f32::from_bits(self.gain.load(Ordering::Relaxed));
        // Unity is the common case and costs nothing.
        if gain.to_bits() != 1.0_f32.to_bits() && gain.is_finite() {
            for sample in block.iter_mut() {
                *sample = (*sample * gain).clamp(-1.0, 1.0);
            }
        }
        self.echo.process_capture(block)
    }

    fn push_far_end(&mut self, stereo: &[f32]) {
        self.echo.push_far_end(stereo);
    }

    fn reset(&mut self) {
        self.echo.reset();
    }
}

/// The audio worker: not made yet, made and without a thread, or running.
#[derive(Default)]
enum WorkerSlot {
    #[default]
    Absent,
    /// Its thread does not exist: nothing runs.
    Parked(Box<WorkerCore>),
    Running(AudioWorker),
}

/// What the worker has been told. `None`: not since it was last started.
#[derive(Default)]
struct Told {
    session: Option<SessionId>,
    track: Option<u32>,
    muted: Option<bool>,
    deafened: Option<bool>,
    denoise: Option<bool>,
    gate: Option<(bool, f32)>,
    volume: Option<f32>,
}

/// One direction of the devices.
#[derive(Default)]
struct Dir {
    /// The wish the stream was opened for; `None` when it has to be
    /// opened (again).
    applied: Option<Wish>,
    /// The devices as last listed.
    list: DeviceList,
    /// The wished device with the name it had when it was last listed:
    /// what to call it once it is gone.
    wished: Option<DeviceInfo>,
    problem: Option<DeviceProblem>,
}

/// What a round works from: a copy of what is wanted.
struct View {
    settings: AudioSettings,
    talking: bool,
    monitoring: bool,
    route: Option<Route>,
    refresh: bool,
}

struct Control {
    inner: Arc<Inner>,
    manager: DeviceManager<HostBackend>,
    pace: Option<Box<dyn FnMut(Duration)>>,
    tick: Duration,
    worker: WorkerSlot,
    commands: Option<QueueProducer<Command>>,
    events: Option<QueueConsumer<WorkerEvent>>,
    meter: Option<Arc<WorkerShared>>,
    running: bool,
    told: Told,
    /// The voice tracks the mixer has a source for: at most what the mixer
    /// holds (`MAX_MIXER_STREAMS`).
    sources: BTreeSet<u32>,
    /// The volume each of them was given.
    volumes: BTreeMap<u32, f32>,
    capture: Dir,
    playback: Dir,
    input: Wish,
    output: Wish,
    /// The volumes of the route's tracks, from the members' settings, and
    /// what they were computed from.
    track_volumes: BTreeMap<u32, f32>,
    seen_route: Option<Route>,
    seen_users: Option<u64>,
    paced_at: Instant,
    levels_at: Instant,
    polled_at: Instant,
    /// The worker's step count at the last poll: a worker that stops
    /// stepping is gone.
    steps: u64,
}

/// How a switch of device ended: the end of the new stream, and the error
/// when the device asked for did not open.
fn outcome<E>(switch: Switch<E>) -> (Option<E>, Option<DeviceError>) {
    match switch {
        Switch::Unchanged => (None, None),
        Switch::Switched(end) => (Some(end), None),
        Switch::Restored { error, end } => (Some(end), Some(error)),
        Switch::Rejected(error) | Switch::Failed { error, .. } => (None, Some(error)),
    }
}

/// Opens a direction on `choice`, the device called `name`, and on the
/// default device when that does not open. Returns the end of the stream
/// and what went wrong.
fn open_with<E>(
    choice: &DeviceChoice,
    name: String,
    mut switch: impl FnMut(DeviceChoice) -> Switch<E>,
) -> (Option<E>, Option<DeviceProblem>) {
    let (end, error) = outcome(switch(choice.clone()));
    if end.is_some() {
        return (end, None);
    }
    if *choice == DeviceChoice::Default {
        return (None, error.map(DeviceProblem::Unavailable));
    }
    match outcome(switch(DeviceChoice::Default)) {
        (Some(end), _) => (
            Some(end),
            Some(DeviceProblem::FellBack {
                wanted: name,
                error,
            }),
        ),
        (None, fallback_error) => (
            None,
            fallback_error.or(error).map(DeviceProblem::Unavailable),
        ),
    }
}

const fn direction_of(event: &DeviceEvent) -> Direction {
    match event {
        DeviceEvent::Added { direction, .. }
        | DeviceEvent::Removed { direction, .. }
        | DeviceEvent::DefaultChanged { direction, .. } => *direction,
    }
}

impl Control {
    fn new(inner: Arc<Inner>, host: AudioHost) -> Self {
        let now = Instant::now();
        let tick = if host.pace.is_some() {
            SYNTHETIC_AUDIO_TICK
        } else {
            AUDIO_TICK
        };
        Self {
            inner,
            manager: DeviceManager::new(HostBackend(host.backend)),
            pace: host.pace,
            tick,
            worker: WorkerSlot::Absent,
            commands: None,
            events: None,
            meter: None,
            running: false,
            told: Told::default(),
            sources: BTreeSet::new(),
            volumes: BTreeMap::new(),
            capture: Dir::default(),
            playback: Dir::default(),
            input: Wish::Default,
            output: Wish::Default,
            track_volumes: BTreeMap::new(),
            seen_route: None,
            seen_users: None,
            paced_at: now,
            levels_at: now,
            polled_at: now,
            steps: 0,
        }
    }

    const fn dir(&self, direction: Direction) -> &Dir {
        match direction {
            Direction::Capture => &self.capture,
            Direction::Playback => &self.playback,
        }
    }

    const fn dir_mut(&mut self, direction: Direction) -> &mut Dir {
        match direction {
            Direction::Capture => &mut self.capture,
            Direction::Playback => &mut self.playback,
        }
    }

    const fn wish(&self, direction: Direction) -> &Wish {
        match direction {
            Direction::Capture => &self.input,
            Direction::Playback => &self.output,
        }
    }

    /// Tells the worker something. `false` when its queue has no room, or
    /// there is no worker: the caller tells it again later.
    fn tell(&mut self, command: Command) -> bool {
        self.commands
            .as_mut()
            .is_some_and(|commands| commands.push(command).is_ok())
    }

    // -----------------------------------------------------------------
    // What is wanted
    // -----------------------------------------------------------------

    /// Copies what is wanted. The wishes for the devices and the volumes
    /// of the members are copied only when they changed.
    fn view(&mut self) -> View {
        let users = self.inner.io.users_generation();
        let mut wanted = lock(&self.inner.wanted);
        if wanted.input != self.input {
            self.input = wanted.input.clone();
        }
        if wanted.output != self.output {
            self.output = wanted.output.clone();
        }
        if self.seen_users != Some(users) || self.seen_route != wanted.route {
            self.seen_users = Some(users);
            self.seen_route.clone_from(&wanted.route);
            self.track_volumes.clear();
            if let Some(route) = &wanted.route {
                for (&track, &user) in route.tracks.iter() {
                    if let Some(audio) = wanted.users.get(&(route.session, user)) {
                        self.track_volumes.insert(track, audio.volume);
                    }
                }
            }
        }
        let refresh = core::mem::take(&mut wanted.refresh);
        View {
            settings: wanted.settings,
            talking: wanted.talking,
            monitoring: wanted.monitoring,
            route: self.seen_route.clone(),
            refresh,
        }
    }

    /// One round: brings what runs to what is wanted.
    fn reconcile(&mut self) {
        let view = self.view();
        let wanted_running = view.route.is_some() || view.monitoring;
        if wanted_running && !self.running {
            self.start();
        } else if !wanted_running && self.running {
            self.stop();
        }
        if view.refresh {
            for direction in [Direction::Capture, Direction::Playback] {
                self.list(direction);
                self.publish(direction);
            }
        }
        if !self.running {
            return;
        }
        for direction in [Direction::Capture, Direction::Playback] {
            if self.dir(direction).applied.as_ref() != Some(self.wish(direction)) {
                self.open(direction);
            }
        }
        self.configure(&view);
    }

    /// Tells the worker what differs from what it was told.
    fn configure(&mut self, view: &View) {
        let route = view.route.as_ref();
        let talk_gate =
            matches!(view.settings.input_mode, InputMode::VoiceActivity) || view.talking;
        let may_send = route.is_some_and(|route| route.send) && talk_gate;

        // Another session's room: every source of the mix is of the old
        // one.
        let session = route.map(|route| route.session);
        if self.told.session != session && self.tell(Command::ClearTracks) {
            self.told.session = session;
            self.sources.clear();
            self.volumes.clear();
        }

        if let Some(track) = route.and_then(|route| route.track)
            && self.told.track != Some(track)
            && self.tell(Command::SetTrack(TrackId(track)))
        {
            self.told.track = Some(track);
        }

        // The chain runs when its packets leave, or for the input meter.
        // A muted microphone is not suppressed, measured or encoded.
        let muted = !(may_send || view.monitoring);
        if self.told.muted != Some(muted) && self.tell(Command::SetMuted(muted)) {
            self.told.muted = Some(muted);
        }
        let deafened = !route.is_some_and(|route| route.play);
        if self.told.deafened != Some(deafened) && self.tell(Command::SetDeafened(deafened)) {
            self.told.deafened = Some(deafened);
        }
        let denoise = view.settings.noise_suppression;
        if self.told.denoise != Some(denoise) && self.tell(Command::SetDenoise(denoise)) {
            self.told.denoise = Some(denoise);
        }
        // With push-to-talk the key is the gate.
        let gate = (
            matches!(view.settings.input_mode, InputMode::VoiceActivity),
            view.settings.sensitivity,
        );
        if self.told.gate != Some(gate)
            && self.tell(Command::SetVoiceActivation {
                enabled: gate.0,
                threshold: gate.1,
            })
        {
            self.told.gate = Some(gate);
        }
        let volume = view.settings.output_volume;
        if self.told.volume != Some(volume)
            && self.tell(Command::SetMasterVolume {
                kind: MixKind::Voice,
                position: volume,
            })
            && self.tell(Command::SetMasterVolume {
                kind: MixKind::Aux,
                position: volume,
            })
        {
            self.told.volume = Some(volume);
        }

        self.configure_sources(route);
    }

    /// The sources of the voice mix: one that left the room is removed,
    /// and each gets the volume the user set for its member.
    fn configure_sources(&mut self, route: Option<&Route>) {
        let gone = self
            .sources
            .iter()
            .copied()
            .find(|track| !route.is_some_and(|route| route.tracks.contains_key(track)));
        // One a round is enough: members leave one by one.
        if let Some(track) = gone
            && self.tell(Command::RemoveTrack {
                kind: MixKind::Voice,
                track: TrackId(track),
            })
        {
            self.sources.remove(&track);
            self.volumes.remove(&track);
        }
        let stale = self.sources.iter().copied().find(|track| {
            let wanted = self.track_volumes.get(track).copied().unwrap_or(1.0);
            self.volumes
                .get(track)
                .is_none_or(|told| told.to_bits() != wanted.to_bits())
        });
        if let Some(track) = stale {
            let position = self.track_volumes.get(&track).copied().unwrap_or(1.0);
            if self.tell(Command::SetTrackVolume {
                kind: MixKind::Voice,
                track: TrackId(track),
                position,
            }) {
                self.volumes.insert(track, position);
            }
        }
    }

    // -----------------------------------------------------------------
    // Running and not running
    // -----------------------------------------------------------------

    /// Makes the worker when there is none, and gives it its thread.
    fn start_worker(&mut self) -> Result<(), AudioFault> {
        let core = match core::mem::take(&mut self.worker) {
            WorkerSlot::Running(worker) => {
                self.worker = WorkerSlot::Running(worker);
                return Ok(());
            }
            WorkerSlot::Parked(core) => *core,
            WorkerSlot::Absent => {
                let ready = Arc::clone(&self.inner.io.ready);
                let config = WorkerConfig {
                    echo: Box::new(InputStage {
                        gain: Arc::clone(&self.inner.io.input_gain),
                        echo: NoEchoCanceller,
                    }),
                    // Runs on the worker after a step that queued packets:
                    // it wakes the session that sends them.
                    wake: Some(Box::new(move || ready.notify_one())),
                    // The session stamps the track the server assigned.
                    ..WorkerConfig::new(TrackId(0))
                };
                let (core, handles) = WorkerCore::new(config)
                    .map_err(|error| AudioFault::NoWorker(error.to_string()))?;
                self.inner
                    .io
                    .install(Some(handles.incoming), Some(handles.outgoing));
                self.commands = Some(handles.commands);
                self.events = Some(handles.events);
                self.meter = Some(handles.shared);
                core
            }
        };
        match AudioWorker::spawn(core) {
            Ok(worker) => {
                self.worker = WorkerSlot::Running(worker);
                Ok(())
            }
            Err(error) => {
                self.forget_worker();
                Err(AudioFault::NoWorker(error.to_string()))
            }
        }
    }

    /// The worker is gone: its queues lead nowhere.
    fn forget_worker(&mut self) {
        self.worker = WorkerSlot::Absent;
        self.inner.io.install(None, None);
        self.commands = None;
        self.events = None;
        self.meter = None;
    }

    fn start(&mut self) {
        if let Err(fault) = self.start_worker() {
            tracing::error!(?fault, "the audio worker could not be started");
            self.inner.update_state(|state| state.fault = Some(fault));
            return;
        }
        // No stream is open yet: this only says that streams opened from
        // now on are started.
        if let Err(error) = self.manager.start() {
            tracing::warn!(%error, "an audio stream did not start");
        }
        // The devices as they are now are what later polls compare with.
        // What changed while nothing ran needs no telling: both
        // directions are opened anew below.
        self.manager.poll(&mut Vec::new());
        self.told = Told::default();
        self.capture.applied = None;
        self.playback.applied = None;
        let now = Instant::now();
        self.paced_at = now;
        self.levels_at = now;
        self.polled_at = now;
        self.steps = self.meter.as_ref().map_or(0, |meter| meter.steps());
        self.running = true;
        self.inner.update_state(|state| {
            state.running = true;
            state.fault = None;
        });
    }

    fn stop(&mut self) {
        // Applied before anything else when the worker next runs.
        let _ = self.tell(Command::ClearTracks);
        let _ = self.tell(Command::SetCapture(None));
        let _ = self.tell(Command::SetPlayback(None));
        self.manager.stop();
        self.manager.close(Direction::Capture);
        self.manager.close(Direction::Playback);
        let mut lost = false;
        self.worker = match core::mem::take(&mut self.worker) {
            WorkerSlot::Running(worker) => match worker.stop() {
                Some(core) => WorkerSlot::Parked(Box::new(core)),
                None => {
                    lost = true;
                    WorkerSlot::Absent
                }
            },
            other => other,
        };
        if lost {
            self.forget_worker();
        }
        self.sources.clear();
        self.volumes.clear();
        self.told = Told::default();
        self.capture.applied = None;
        self.playback.applied = None;
        self.running = false;
        // Nothing is left to send what the worker had queued.
        self.inner.io.discard_outgoing();
        self.inner.levels.send_if_modified(|levels| {
            let changed = *levels != AudioLevels::default();
            *levels = AudioLevels::default();
            changed
        });
        self.inner.update_state(|state| {
            state.running = false;
            state.input.active = None;
            state.output.active = None;
            if lost {
                state.fault = Some(AudioFault::WorkerLost);
            }
        });
    }

    // -----------------------------------------------------------------
    // Devices
    // -----------------------------------------------------------------

    /// Reads the list of devices of a direction.
    fn list(&mut self, direction: Direction) {
        match self.manager.backend().devices(direction) {
            Ok(list) => {
                let wished = match self.wish(direction) {
                    Wish::Device(id) => list.devices.iter().find(|device| device.id == *id),
                    Wish::Default | Wish::Named(_) => None,
                }
                .cloned();
                let dir = self.dir_mut(direction);
                if matches!(dir.problem, Some(DeviceProblem::ListFailed(_))) {
                    dir.problem = None;
                }
                if wished.is_some() {
                    dir.wished = wished;
                }
                dir.list = list;
            }
            Err(error) => {
                self.dir_mut(direction).problem = Some(DeviceProblem::ListFailed(error));
            }
        }
    }

    /// Says in the state where a direction stands.
    fn publish(&self, direction: Direction) {
        let dir = self.dir(direction);
        let wish = self.wish(direction);
        let (resolved, missing) = wish.resolve(&dir.list);
        let (choice, wanted_name) = match wish {
            Wish::Default => (DeviceChoice::Default, None),
            Wish::Device(id) => (DeviceChoice::Specific(id.clone()), None),
            // A name stands for the device that has it, once there is one.
            Wish::Named(_) => (resolved, missing),
        };
        let active = self.manager.device(direction).cloned();
        self.inner.update_state(|state| {
            let shown: &mut DeviceState = match direction {
                Direction::Capture => &mut state.input,
                Direction::Playback => &mut state.output,
            };
            shown.devices = dir
                .list
                .devices
                .iter()
                .take(MAX_LISTED_DEVICES)
                .cloned()
                .collect();
            shown.default.clone_from(&dir.list.default);
            shown.choice = choice;
            shown.wanted_name = wanted_name;
            shown.active = active;
            shown.problem.clone_from(&dir.problem);
        });
    }

    /// Opens the stream of a direction on what is wished, or on the
    /// default device when that is not there or does not open, and hands
    /// its ring to the worker.
    fn open(&mut self, direction: Direction) {
        self.list(direction);
        let wish = self.wish(direction).clone();
        let (choice, missing) = wish.resolve(&self.dir(direction).list);
        // Closed first: the manager reopens nothing for the choice it
        // has.
        self.manager.close(direction);
        let name = match &choice {
            DeviceChoice::Default => String::new(),
            DeviceChoice::Specific(id) => self
                .dir(direction)
                .list
                .devices
                .iter()
                .find(|device| device.id == *id)
                .map_or_else(|| id.0.clone(), |device| device.name.clone()),
        };
        let (told, problem) = match direction {
            Direction::Capture => {
                let manager = &mut self.manager;
                let (end, problem) =
                    open_with(&choice, name, |choice| manager.switch_capture(choice));
                (self.tell(Command::SetCapture(end)), problem)
            }
            Direction::Playback => {
                let manager = &mut self.manager;
                let (end, problem) =
                    open_with(&choice, name, |choice| manager.switch_playback(choice));
                (self.tell(Command::SetPlayback(end)), problem)
            }
        };
        let dir = self.dir_mut(direction);
        // A device that is gone is called by the name it last had.
        let missing = missing.map(|wanted| match (&wish, &dir.wished) {
            (Wish::Device(id), Some(known)) if known.id == *id => known.name.clone(),
            _ => wanted,
        });
        dir.problem = problem.or_else(|| {
            missing.map(|wanted| DeviceProblem::FellBack {
                wanted,
                error: None,
            })
        });
        // A ring the worker did not get is opened again in the next round.
        dir.applied = told.then_some(wish);
        self.publish(direction);
    }

    /// Looks at a direction again after the system said something about
    /// its devices: opens it anew when it should run somewhere else.
    fn revisit(&mut self, direction: Direction) {
        self.list(direction);
        let dir = self.dir(direction);
        let (choice, _) = self.wish(direction).resolve(&dir.list);
        let active = self.manager.device(direction);
        let follows_default = choice != DeviceChoice::Default
            || dir.list.default.is_none()
            || active.map(|device| &device.id) == dir.list.default.as_ref();
        let in_place = dir.applied.is_some()
            && active.is_some()
            && choice == *self.manager.choice(direction)
            && follows_default;
        if in_place {
            self.publish(direction);
        } else {
            self.open(direction);
        }
    }

    /// Asks the system what changed: devices that came and went, the
    /// default device, a stream that broke.
    fn poll(&mut self) {
        let mut notices = Vec::new();
        self.manager.poll(&mut notices);
        let mut touched = [false; 2];
        for notice in notices {
            match notice {
                DeviceNotice::Devices(event) => touched[direction_of(&event) as usize] = true,
                DeviceNotice::StreamBroken { direction, .. } => {
                    self.dir_mut(direction).applied = None;
                    touched[direction as usize] = true;
                }
                DeviceNotice::ListFailed { direction, error } => {
                    self.dir_mut(direction).problem = Some(DeviceProblem::ListFailed(error));
                    self.publish(direction);
                }
            }
        }
        for direction in [Direction::Capture, Direction::Playback] {
            if touched[direction as usize] {
                self.revisit(direction);
            }
        }
    }

    // -----------------------------------------------------------------
    // While running
    // -----------------------------------------------------------------

    /// What is due between two rounds while the devices run.
    fn tick(&mut self) {
        let now = Instant::now();
        if let Some(pace) = &mut self.pace {
            pace(now.saturating_duration_since(self.paced_at));
        }
        self.paced_at = now;

        let mut refused = [false; 2];
        if let Some(events) = &mut self.events {
            while let Some(event) = events.pop() {
                match event {
                    WorkerEvent::TrackCreated {
                        kind: MixKind::Voice,
                        track,
                    } => {
                        self.sources.insert(track.0);
                    }
                    WorkerEvent::StreamRefused {
                        direction,
                        sample_rate,
                    } => {
                        let dir = match direction {
                            Direction::Capture => &mut self.capture,
                            Direction::Playback => &mut self.playback,
                        };
                        dir.problem = Some(DeviceProblem::UnsupportedRate(sample_rate));
                        refused[direction as usize] = true;
                    }
                    // Who speaks is told from the datagrams, by the
                    // session; whether the microphone is sent is read
                    // from the meter below.
                    WorkerEvent::TrackCreated { .. }
                    | WorkerEvent::Speaking { .. }
                    | WorkerEvent::Transmitting(_) => {}
                }
            }
        }

        for direction in [Direction::Capture, Direction::Playback] {
            if refused[direction as usize] {
                self.publish(direction);
            }
        }

        // The input meter runs without anyone to send to: what the chain
        // encodes for it is dropped here, and never leaves as stale audio.
        if !self.inner.io.may_send() {
            self.inner.io.discard_outgoing();
        }

        if now.saturating_duration_since(self.levels_at) >= LEVEL_INTERVAL {
            self.levels_at = now;
            self.publish_levels();
        }

        if now.saturating_duration_since(self.polled_at)
            >= Duration::from_millis(DEVICE_POLL_INTERVAL_MS)
        {
            self.polled_at = now;
            self.poll();
            self.check_worker();
        }
    }

    fn publish_levels(&self) {
        let Some(meter) = &self.meter else {
            return;
        };
        let talk_gate = lock(&self.inner.wanted).talk_gate();
        // Without a microphone the worker measures nothing, and what it
        // measured last would stand for ever.
        let next = if self.manager.device(Direction::Capture).is_some() {
            AudioLevels {
                input: meter.input_level().meter(),
                gate_open: meter.transmitting() && talk_gate,
            }
        } else {
            AudioLevels::default()
        };
        self.inner.levels.send_if_modified(|levels| {
            let changed = *levels != next;
            *levels = next;
            changed
        });
    }

    /// A worker that made no step in a second has ended: its thread
    /// panicked. Everything is taken down, and the next round starts a new
    /// one.
    fn check_worker(&mut self) {
        let Some(steps) = self.meter.as_ref().map(|meter| meter.steps()) else {
            return;
        };
        if steps == self.steps {
            tracing::error!("the audio worker stopped; it is started again");
            self.stop();
        }
        self.steps = steps;
    }
}

/// The audio thread. See the module documentation.
pub(super) fn run(inner: &Arc<Inner>, host: AudioHostFactory, woken: &Receiver<()>) {
    let mut control = Control::new(Arc::clone(inner), host());
    // The first round lists the devices: the audio is used for the first
    // time, and whoever asked wants to show them.
    lock(&inner.wanted).refresh = true;
    loop {
        if inner.stop.load(Ordering::Relaxed) {
            break;
        }
        control.reconcile();
        if control.running {
            control.tick();
            std::thread::sleep(control.tick);
            // One round serves every wake-up that came meanwhile.
            while woken.try_recv().is_ok() {}
        } else if woken.recv().is_err() {
            // The service is gone.
            break;
        }
    }
    if control.running {
        control.stop();
    }
}
