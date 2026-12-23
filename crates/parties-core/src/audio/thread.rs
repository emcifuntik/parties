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
//! | Whether anything runs | A session has a voice, the input meter is on, the microphone is tested, or the test sound plays | Starting or parking the worker; opening or closing the streams |
//! | The devices | The user's choice, the system's default, or what is left when a device goes away | `DeviceManager` of `parties-audio`, polled every second |
//! | The worker's settings | Mute, deafen, gate, suppression, echo cancellation, automatic gain, volumes, the microphone's track | Its command queue; a command the queue has no room for is told again in the next round |
//! | The sources of the mixes | The voices of the room, and the sound of the streams the session watches, each at the volume the user set | The same queue: a source whose track is no longer routed is removed, one a round |
//! | The tests of the settings page | The microphone test on or off; a test sound that was asked for and not played yet | The same queue. The sound is told once the output device runs, and the devices stay open until it has ended |
//!
//! While nothing runs the thread sleeps until it is woken, the worker's
//! thread does not exist and no device is open.

use core::sync::atomic::Ordering;
use core::time::Duration;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::sync::mpsc::Receiver;
use std::time::Instant;

use parties_audio::codec::ChannelLayout;
use parties_audio::constants::volume_position_to_gain;
use parties_audio::device::manager::{DeviceManager, DeviceNotice, Switch};
use parties_audio::device::{
    AudioBackend, DEVICE_POLL_INTERVAL_MS, DeviceChoice, DeviceError, DeviceEvent, DeviceInfo,
    DeviceList, Direction,
};
use parties_audio::diagnostics::{DeviceDropouts, DropoutLog};
use parties_audio::playback::MixKind;
use parties_audio::ring::{QueueConsumer, QueueProducer};
use parties_audio::worker::{
    AudioWorker, Command, WorkerConfig, WorkerCore, WorkerEvent, WorkerShared,
};
use parties_proto::ids::TrackId;

use super::host::{AudioHost, AudioHostFactory, HostBackend};
use super::service::{Inner, Route, Wish, lock};
use super::{AudioFault, AudioLevels, AudioSettings, DeviceProblem, InputMode};
use crate::engine::SessionId;
use crate::limits::{
    AUDIO_TICK, DROPOUT_LOG_INTERVAL, LEVEL_INTERVAL, MAX_LISTED_DEVICES, SYNTHETIC_AUDIO_TICK,
    TEST_SOUND, TEST_SOUND_TAIL,
};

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
    echo: Option<bool>,
    automatic_gain: Option<bool>,
    /// The input volume, as the position of its slider.
    input_volume: Option<f32>,
    gate: Option<(bool, f32)>,
    volume: Option<f32>,
    /// The microphone test.
    loopback: Option<bool>,
}

/// The sources of one mix of the worker: the voices of the room, or the
/// sound of the streams the user watches.
#[derive(Default)]
struct Sources {
    /// The tracks the mixer has a source for: at most what the mixer
    /// holds (`MAX_MIXER_STREAMS`).
    present: BTreeSet<u32>,
    /// The volume each of them was given.
    told: BTreeMap<u32, f32>,
    /// The volumes of the route's tracks, from what the user set; a track
    /// that is not here plays unchanged.
    wanted: BTreeMap<u32, f32>,
}

impl Sources {
    /// The mixer was emptied: it has no source, and none has a volume.
    fn forget(&mut self) {
        self.present.clear();
        self.told.clear();
    }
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

impl Dir {
    /// Only the word of the user is missing.
    fn waits_for_the_user(&self) -> bool {
        matches!(&self.problem, Some(DeviceProblem::Unavailable(error)) if error.is_permission())
    }
}

/// What a round works from: a copy of what is wanted.
struct View {
    settings: AudioSettings,
    talking: bool,
    monitoring: bool,
    testing: bool,
    test_sounds: u64,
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
    /// The voices of the room in the voice mix.
    voices: Sources,
    /// The sound of the watched streams in the stream mix.
    streams: Sources,
    /// The music the members of the room share, in the auxiliary mix.
    music: Sources,
    capture: Dir,
    playback: Dir,
    input: Wish,
    output: Wish,
    /// What the wanted volumes of the two were computed from.
    seen_route: Option<Route>,
    seen_users: Option<u64>,
    paced_at: Instant,
    levels_at: Instant,
    polled_at: Instant,
    /// The worker's step count at the last poll: a worker that stops
    /// stepping is gone.
    steps: u64,
    /// How many test sounds were served: played, or given up because no
    /// output opens.
    sounds_served: u64,
    /// Until when the devices stay open for the test sound that plays.
    sound_until: Option<Instant>,
    /// Whether the microphone is needed: a session has a voice, the meter
    /// is on, or the microphone is tested. The test sound alone opens the
    /// output only.
    microphone: bool,
    /// The dropouts of the devices as last read, and what the log has yet
    /// to say of them.
    dropouts_seen: DeviceDropouts,
    playback_dropouts: DropoutLog,
    capture_dropouts: DropoutLog,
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
            voices: Sources::default(),
            streams: Sources::default(),
            music: Sources::default(),
            capture: Dir::default(),
            playback: Dir::default(),
            input: Wish::Default,
            output: Wish::Default,
            seen_route: None,
            seen_users: None,
            paced_at: now,
            levels_at: now,
            polled_at: now,
            steps: 0,
            sounds_served: 0,
            sound_until: None,
            microphone: false,
            dropouts_seen: DeviceDropouts::default(),
            playback_dropouts: DropoutLog::new(DROPOUT_LOG_INTERVAL),
            capture_dropouts: DropoutLog::new(DROPOUT_LOG_INTERVAL),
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
            self.voices.wanted.clear();
            self.streams.wanted.clear();
            self.music.wanted.clear();
            if let Some(route) = &wanted.route {
                for (&track, &user) in route.tracks.iter() {
                    if let Some(audio) = wanted.users.get(&(route.session, user)) {
                        self.voices.wanted.insert(track, audio.volume);
                    }
                }
                // The sound of a stream has the volume the user gave the
                // stream of the member who shares it.
                for (&track, &user) in route.streams.iter() {
                    if let Some(audio) = wanted.streams.get(&(route.session, user)) {
                        self.streams.wanted.insert(track, audio.volume);
                    }
                }
                // And music the volume the user gave the music of the
                // member who shares it.
                for (&track, &user) in route.music.iter() {
                    if let Some(audio) = wanted.music.get(&(route.session, user)) {
                        self.music.wanted.insert(track, audio.volume);
                    }
                }
            }
        }
        let refresh = core::mem::take(&mut wanted.refresh);
        View {
            settings: wanted.settings,
            talking: wanted.talking,
            monitoring: wanted.monitoring,
            testing: wanted.testing,
            test_sounds: wanted.test_sounds,
            route: self.seen_route.clone(),
            refresh,
        }
    }

    /// One round: brings what runs to what is wanted.
    fn reconcile(&mut self) {
        let view = self.view();
        // A test sound that has ended no longer holds the devices open.
        if self
            .sound_until
            .is_some_and(|until| Instant::now() >= until)
        {
            self.sound_until = None;
            self.inner.update_state(|state| state.output_test = false);
        }
        let sound_due = view.test_sounds != self.sounds_served;
        self.microphone = view.route.is_some() || view.monitoring || view.testing;
        let wanted_running = self.microphone || sound_due || self.sound_until.is_some();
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
            // No worker: the sound is given up, so that it is not played
            // out of nowhere when a worker starts for something else.
            self.sounds_served = view.test_sounds;
            return;
        }
        for direction in [Direction::Capture, Direction::Playback] {
            if direction == Direction::Capture && !self.microphone {
                self.rest_microphone();
            } else if self.dir(direction).applied.as_ref() != Some(self.wish(direction)) {
                self.open(direction);
            }
        }
        self.configure(&view);
        if sound_due {
            self.play_test_sound(&view);
        }
    }

    /// Nothing needs the microphone while the devices run: only the test
    /// sound holds them open. A microphone that is open is closed, so that
    /// a sound on the speakers never listens.
    fn rest_microphone(&mut self) {
        if self.manager.device(Direction::Capture).is_none() {
            return;
        }
        self.manager.close(Direction::Capture);
        // A worker that was not told keeps the ring of a closed stream,
        // which gives it nothing; the next open replaces it.
        let _ = self.tell(Command::SetCapture(None));
        self.capture.applied = None;
        self.capture.problem = None;
        tracing::info!("the microphone was closed: only the test sound plays");
        self.publish(Direction::Capture);
    }

    /// Plays the test sound that was asked for, on the output device that
    /// runs. Without one the sound is given up: the state says why nothing
    /// is played ([`DeviceState::problem`](super::DeviceState::problem)).
    fn play_test_sound(&mut self, view: &View) {
        let Some(device) = self.manager.device(Direction::Playback).cloned() else {
            // The output did not open, and the round said so. A direction
            // whose ring the worker has not taken yet is tried again.
            if self.playback.applied.is_some() || self.playback.problem.is_some() {
                self.sounds_served = view.test_sounds;
                tracing::warn!(
                    problem = ?self.playback.problem,
                    "the test sound was not played: no output device runs"
                );
            }
            return;
        };
        if self.playback.applied.is_none() {
            return;
        }
        let volume = view.settings.output_volume;
        if self.tell(Command::PlayTestSound(volume)) {
            self.sounds_served = view.test_sounds;
            self.sound_until = Some(Instant::now() + TEST_SOUND + TEST_SOUND_TAIL);
            self.inner.update_state(|state| state.output_test = true);
            tracing::info!(device = %device.name, volume, "the test sound is played");
        }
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
        if self.told.session != session {
            // The clocks of the streams in the mix are nobody's until the
            // mix is empty: a track of the new session may have the id of
            // one of the old.
            self.inner.sound.set_routed(None);
            if self.tell(Command::ClearTracks) {
                self.told.session = session;
                self.voices.forget();
                self.streams.forget();
                self.music.forget();
                self.music.forget();
            }
        }
        if self.told.session == session {
            self.inner.sound.set_routed(session);
        }

        if let Some(track) = route.and_then(|route| route.track)
            && self.told.track != Some(track)
            && self.tell(Command::SetTrack(TrackId(track)))
        {
            self.told.track = Some(track);
        }

        // The chain runs when its packets leave, for the input meter, or
        // for the microphone test. A muted microphone is not suppressed,
        // measured or encoded.
        let muted = !(may_send || view.monitoring || view.testing);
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
        // Off, the worker has no canceller and copies nothing for one.
        let echo = view.settings.echo_cancellation;
        if self.told.echo != Some(echo) && self.tell(Command::SetEchoCancellation(echo)) {
            self.told.echo = Some(echo);
        }
        let automatic_gain = view.settings.automatic_gain;
        if self.told.automatic_gain != Some(automatic_gain)
            && self.tell(Command::SetAutomaticGain(automatic_gain))
        {
            self.told.automatic_gain = Some(automatic_gain);
        }
        // The microphone's volume: the first stage of the capture chain.
        let input_volume = view.settings.input_volume;
        if self
            .told
            .input_volume
            .is_none_or(|told| told.to_bits() != input_volume.to_bits())
            && self.tell(Command::SetInputGain(volume_position_to_gain(input_volume)))
        {
            self.told.input_volume = Some(input_volume);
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
            && self.tell(Command::SetMasterVolume {
                kind: MixKind::Stream,
                position: volume,
            })
        {
            self.told.volume = Some(volume);
        }

        // The microphone test: the worker plays the packets of the capture
        // chain back as well.
        if self.told.loopback != Some(view.testing) && self.tell(Command::SetLoopback(view.testing))
        {
            self.told.loopback = Some(view.testing);
        }

        self.configure_sources(MixKind::Voice, route.map(|route| &*route.tracks));
        self.configure_sources(MixKind::Stream, route.map(|route| &*route.streams));
        self.configure_sources(MixKind::Aux, route.map(|route| &*route.music));
    }

    /// The sources of the voice mix, of the stream mix or of the
    /// auxiliary mix: one whose track is no longer routed (the member
    /// left the room; the user stopped watching the stream, or it ended;
    /// the music stopped) is removed, and each gets the volume the user
    /// set for it.
    fn configure_sources(&mut self, kind: MixKind, routed: Option<&BTreeMap<u32, u64>>) {
        let mut sources = core::mem::take(match kind {
            MixKind::Stream => &mut self.streams,
            MixKind::Aux => &mut self.music,
            MixKind::Voice => &mut self.voices,
        });
        let gone = sources
            .present
            .iter()
            .copied()
            .find(|track| !routed.is_some_and(|routed| routed.contains_key(track)));
        // One a round is enough: members leave one by one.
        if let Some(track) = gone
            && self.tell(Command::RemoveTrack {
                kind,
                track: TrackId(track),
            })
        {
            sources.present.remove(&track);
            sources.told.remove(&track);
        }
        let stale = sources.present.iter().copied().find(|track| {
            let wanted = sources.wanted.get(track).copied().unwrap_or(1.0);
            sources
                .told
                .get(track)
                .is_none_or(|told| told.to_bits() != wanted.to_bits())
        });
        if let Some(track) = stale {
            let position = sources.wanted.get(&track).copied().unwrap_or(1.0);
            if self.tell(Command::SetTrackVolume {
                kind,
                track: TrackId(track),
                position,
            }) {
                sources.told.insert(track, position);
            }
        }
        *match kind {
            MixKind::Stream => &mut self.streams,
            MixKind::Aux => &mut self.music,
            MixKind::Voice => &mut self.voices,
        } = sources;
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
                    // Runs on the worker after a step that queued packets:
                    // it wakes the session that sends them.
                    wake: Some(Box::new(move || ready.notify_one())),
                    // One table for every worker this service makes: the
                    // video reads which moment of a stream is heard.
                    stream_clocks: self.inner.sound.clocks(),
                    // And one table for what the jitter buffers did, which
                    // a worker fills only while a diagnostics view is on
                    // show.
                    diagnostics: Arc::clone(&self.inner.diagnostics),
                    // Music is shared in stereo, and played so.
                    aux_channels: ChannelLayout::Stereo,
                    // The session stamps the track the server assigned;
                    // the echo canceller is the one of `parties-audio`.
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
        self.log_dropouts(Instant::now(), true);
        // Applied before anything else when the worker next runs.
        let _ = self.tell(Command::ClearTracks);
        let _ = self.tell(Command::SetLoopback(false));
        let _ = self.tell(Command::StopTestSound);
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
        self.voices.forget();
        self.streams.forget();
        self.music.forget();
        self.told = Told::default();
        // Nothing is played: no stream is heard.
        self.inner.sound.set_routed(None);
        self.capture.applied = None;
        self.playback.applied = None;
        self.running = false;
        self.sound_until = None;
        // Nothing is left to send what the worker had queued.
        self.inner.io.discard_outgoing();
        self.inner.levels.send_if_modified(|levels| {
            let changed = *levels != AudioLevels::default();
            *levels = AudioLevels::default();
            changed
        });
        self.inner.update_state(|state| {
            state.running = false;
            state.output_test = false;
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
                if dir.list != list {
                    let names: Vec<&str> = list
                        .devices
                        .iter()
                        .take(MAX_LISTED_DEVICES)
                        .map(|device| device.name.as_str())
                        .collect();
                    let default = list.default.as_ref().and_then(|id| {
                        list.devices
                            .iter()
                            .find(|device| device.id == *id)
                            .map(|device| device.name.as_str())
                    });
                    tracing::info!(?direction, devices = ?names, ?default, "the audio devices");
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
        let (choice, wanted_name) = match wish {
            Wish::Default | Wish::Device(_) => wish.shown(),
            // A name stands for the device that has it, once there is one.
            Wish::Named(_) => wish.resolve(&dir.list),
        };
        let active = self.manager.device(direction).cloned();
        let listed = &dir.list.devices;
        let wanted = lock(&self.inner.wanted);
        self.inner.update_state(|state| {
            let (shown, wished) = match direction {
                Direction::Capture => (&mut state.input, &wanted.input),
                Direction::Playback => (&mut state.output, &wanted.output),
            };
            shown.devices = listed.iter().take(MAX_LISTED_DEVICES).cloned().collect();
            shown.default.clone_from(&dir.list.default);
            // Chosen while this round ran: that choice is on show already.
            if wished == wish {
                shown.choice = choice;
                shown.wanted_name = wanted_name;
            }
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
        let (told, problem, sample_rate) = match direction {
            Direction::Capture => {
                let manager = &mut self.manager;
                let (end, problem) =
                    open_with(&choice, name, |choice| manager.switch_capture(choice));
                let sample_rate = end.as_ref().map(|end| end.sample_rate);
                (self.tell(Command::SetCapture(end)), problem, sample_rate)
            }
            Direction::Playback => {
                let manager = &mut self.manager;
                let (end, problem) =
                    open_with(&choice, name, |choice| manager.switch_playback(choice));
                let sample_rate = end.as_ref().map(|end| end.sample_rate);
                (self.tell(Command::SetPlayback(end)), problem, sample_rate)
            }
        };
        let dir = self.dir_mut(direction);
        let before = dir.problem.take();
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
        dir.applied = told.then_some(wish.clone());
        // A microphone that waits for the word of the user is tried every
        // second, and is one line in the log.
        let dir = self.dir(direction);
        if !(dir.waits_for_the_user() && dir.problem == before) {
            self.log_opened(direction, &wish, sample_rate);
        }
        self.publish(direction);
    }

    /// Says in the log what runs now for a direction, and why it is not
    /// the device that was chosen when it is not: for whoever reads the
    /// log of a user's machine.
    fn log_opened(&self, direction: Direction, wish: &Wish, sample_rate: Option<u32>) {
        let problem = &self.dir(direction).problem;
        let (Some(device), Some(sample_rate)) = (self.manager.device(direction), sample_rate)
        else {
            tracing::warn!(
                ?direction,
                chosen = ?wish,
                ?problem,
                "no audio device was opened"
            );
            return;
        };
        match problem {
            None => tracing::info!(
                ?direction,
                device = %device.name,
                sample_rate,
                chosen = ?wish,
                "an audio device was opened"
            ),
            Some(DeviceProblem::FellBack {
                wanted,
                error: None,
            }) => tracing::warn!(
                ?direction,
                device = %device.name,
                sample_rate,
                %wanted,
                "the chosen audio device is missing: the default device was opened"
            ),
            Some(DeviceProblem::FellBack {
                wanted,
                error: Some(error),
            }) => tracing::warn!(
                ?direction,
                device = %device.name,
                sample_rate,
                %wanted,
                %error,
                "the chosen audio device did not open: the default device was opened"
            ),
            Some(problem) => tracing::info!(
                ?direction,
                device = %device.name,
                sample_rate,
                chosen = ?wish,
                ?problem,
                "an audio device was opened"
            ),
        }
    }

    /// Looks at a direction again after the system said something about
    /// its devices: opens it anew when it should run somewhere else.
    fn revisit(&mut self, direction: Direction) {
        self.list(direction);
        if direction == Direction::Capture && !self.microphone {
            // The microphone rests: its list is all there is to follow.
            self.publish(direction);
            return;
        }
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
            // The user may have let the program hear the microphone since.
            if touched[direction as usize] || self.dir(direction).waits_for_the_user() {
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
                        self.voices.present.insert(track.0);
                    }
                    WorkerEvent::TrackCreated {
                        kind: MixKind::Stream,
                        track,
                    } => {
                        self.streams.present.insert(track.0);
                    }
                    WorkerEvent::TrackCreated {
                        kind: MixKind::Aux,
                        track,
                    } => {
                        self.music.present.insert(track.0);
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
                    WorkerEvent::Speaking { .. } | WorkerEvent::Transmitting(_) => {}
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
            self.log_dropouts(now, false);
        }

        if now.saturating_duration_since(self.polled_at)
            >= Duration::from_millis(DEVICE_POLL_INTERVAL_MS)
        {
            self.polled_at = now;
            self.poll();
            self.check_worker();
        }
    }

    /// Says in the log that the speakers ran dry or the microphone
    /// overran, at most every [`DROPOUT_LOG_INTERVAL`]; `flush` says what
    /// is left at once, before the devices close.
    fn log_dropouts(&mut self, now: Instant, flush: bool) {
        let read = self.inner.diagnostics.dropouts();
        self.playback_dropouts
            .add(read.playback.since(&self.dropouts_seen.playback));
        self.capture_dropouts
            .add(read.capture.since(&self.dropouts_seen.capture));
        self.dropouts_seen = read;
        let speakers = if flush {
            self.playback_dropouts.flush()
        } else {
            self.playback_dropouts.due(now)
        };
        if let Some(lost) = speakers {
            tracing::warn!(
                device = ?self.manager.device(Direction::Playback).map(|device| &device.name),
                dropouts = lost.count,
                lost_ms = lost.lost_ms(),
                "the speakers ran dry: the audio worker did not keep up, heard as crackle"
            );
        }
        let microphone = if flush {
            self.capture_dropouts.flush()
        } else {
            self.capture_dropouts.due(now)
        };
        if let Some(lost) = microphone {
            tracing::warn!(
                device = ?self.manager.device(Direction::Capture).map(|device| &device.name),
                overruns = lost.count,
                lost_ms = lost.lost_ms(),
                "the microphone overran: the audio worker did not keep up, sound was dropped"
            );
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

#[cfg(test)]
mod tests;
