//! What the callers of the audio service, the session tasks and the audio
//! thread share.
//!
//! Three things, each with one rule:
//!
//! - **What is wanted** ([`Wanted`]): plain data behind one lock that is
//!   held for a few assignments and never across anything that waits. The
//!   audio thread copies it out and brings the devices to it.
//! - **The state** callers read: a `watch` channel, written by the setters
//!   (settings) and by the audio thread (devices).
//! - **The two packet queues** between the audio worker and the network
//!   ([`Io`]). They are the lock-free queues of `parties-audio`; the
//!   worker's ends have no lock at all. The network's ends sit behind a
//!   lock each, because the session that has the microphone changes and a
//!   queue end has one user at a time. Only tokio tasks and the audio
//!   thread take those locks, for the time of moving a few packets.
//!
//! And a fourth that needs no rule: **which moment of each watched stream
//! is heard** ([`StreamSound`]), a table of atomics the audio worker
//! writes and the receive pipelines of the video read, so that a picture
//! is shown when the sound captured with it plays.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use parties_audio::device::{DeviceChoice, DeviceId, DeviceList, Direction};
use parties_audio::diagnostics::AudioDiagnostics;
use parties_audio::playback::MixKind;
use parties_audio::ring::{AudioPacket, QueueConsumer, QueueProducer};
use parties_audio::stream_clock::StreamClocks;
use parties_audio::worker::IncomingPacket;
use parties_proto::ids::TrackId;
use parties_store::settings::VoiceSettings;
use parties_video::SoundReading;
use tokio::sync::{Notify, watch};

use super::host::AudioHostFactory;
use super::{
    AudioError, AudioFault, AudioLevels, AudioSettings, AudioState, DeviceState, InputMode,
    PlayedSource, Playout, UserAudio,
};
use crate::engine::SessionId;
use crate::limits::{MAX_STREAM_AUDIO_ENTRIES, MAX_USER_AUDIO_ENTRIES};

/// Takes a lock that only guards plain data. A panic while it was held
/// left that data whole, so the lock is taken regardless.
pub(super) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Which device a direction should run on.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) enum Wish {
    /// Whatever the system uses by default.
    #[default]
    Default,
    /// This device.
    Device(DeviceId),
    /// The device of this name: what the client database kept.
    Named(String),
}

impl Wish {
    /// The device to open for this wish among the devices there are, and
    /// the name of the wished device when it is not among them.
    pub(super) fn resolve(&self, list: &DeviceList) -> (DeviceChoice, Option<String>) {
        match self {
            Self::Default => (DeviceChoice::Default, None),
            Self::Device(id) if list.contains(id) => (DeviceChoice::Specific(id.clone()), None),
            Self::Device(id) => (DeviceChoice::Default, Some(id.0.clone())),
            Self::Named(name) => match list.devices.iter().find(|device| device.name == *name) {
                Some(device) => (DeviceChoice::Specific(device.id.clone()), None),
                None => (DeviceChoice::Default, Some(name.clone())),
            },
        }
    }

    /// The name the client database keeps for this wish.
    fn saved_name(&self, known: &DeviceState) -> Option<String> {
        match self {
            Self::Default => None,
            Self::Device(id) => Some(
                known
                    .devices
                    .iter()
                    .find(|device| device.id == *id)
                    .map_or_else(|| id.0.clone(), |device| device.name.clone()),
            ),
            Self::Named(name) => Some(name.clone()),
        }
    }

    /// The wish as the state shows it, before the devices are known.
    pub(super) fn shown(&self) -> (DeviceChoice, Option<String>) {
        match self {
            Self::Default => (DeviceChoice::Default, None),
            Self::Device(id) => (DeviceChoice::Specific(id.clone()), None),
            Self::Named(name) => (DeviceChoice::Default, Some(name.clone())),
        }
    }
}

/// The voice of the session that has the microphone, as the audio thread
/// needs it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Route {
    /// The session.
    pub session: SessionId,
    /// The track the server gave the microphone.
    pub track: Option<u32>,
    /// The session may send: everything of the gating table but the input
    /// gate, which the service knows itself.
    pub send: bool,
    /// The session plays what it receives.
    pub play: bool,
    /// The voice tracks of the room with the member each belongs to. At
    /// most [`MAX_ROUTED_TRACKS`](crate::limits::MAX_ROUTED_TRACKS).
    pub tracks: Arc<BTreeMap<u32, u64>>,
    /// The tracks of the sound of the streams the session watches, with
    /// the member who shares each. At most
    /// [`MAX_WATCHED_STREAMS`](crate::limits::MAX_WATCHED_STREAMS).
    pub streams: Arc<BTreeMap<u32, u64>>,
    /// The tracks of the music the members of the room share, with the
    /// member each belongs to. Among the routed tracks: at most
    /// [`MAX_ROUTED_TRACKS`](crate::limits::MAX_ROUTED_TRACKS).
    pub music: Arc<BTreeMap<u32, u64>>,
}

/// What is wanted of the audio. See the module documentation.
#[derive(Clone, Debug, Default)]
pub(super) struct Wanted {
    pub settings: AudioSettings,
    pub input: Wish,
    pub output: Wish,
    pub talking: bool,
    pub monitoring: bool,
    /// The microphone test: the user hears their own microphone.
    pub testing: bool,
    /// How many test sounds were asked for since the engine was made. The
    /// audio thread plays one when it has played fewer.
    pub test_sounds: u64,
    pub route: Option<Route>,
    /// At most [`MAX_USER_AUDIO_ENTRIES`].
    pub users: BTreeMap<(SessionId, u64), UserAudio>,
    /// How the user hears the sound of the stream each member shares. At
    /// most [`MAX_STREAM_AUDIO_ENTRIES`].
    pub streams: BTreeMap<(SessionId, u64), UserAudio>,
    /// How the user hears the music each member shares. At most
    /// [`MAX_STREAM_AUDIO_ENTRIES`].
    pub music: BTreeMap<(SessionId, u64), UserAudio>,
    /// The lists of devices are to be read again.
    pub refresh: bool,
}

impl Wanted {
    /// Whether the input gate lets the microphone through as far as the
    /// user decides it: always with voice activity (the worker's gate does
    /// the rest), and while the key is held with push-to-talk.
    pub(super) const fn talk_gate(&self) -> bool {
        matches!(self.settings.input_mode, InputMode::VoiceActivity) || self.talking
    }

    /// Whether what the microphone captures may leave as datagrams.
    pub(super) fn may_send(&self) -> bool {
        self.route.as_ref().is_some_and(|route| route.send) && self.talk_gate()
    }
}

/// The network's ends of the worker's packet queues, and what goes with
/// them.
pub(crate) struct Io {
    /// Received packets, to the worker. `None` until the worker exists.
    incoming: Mutex<Option<QueueProducer<IncomingPacket>>>,
    /// Encoded packets, from the worker.
    outgoing: Mutex<Option<QueueConsumer<AudioPacket>>>,
    /// Told by the worker after a step that queued packets.
    pub(super) ready: Arc<Notify>,
    /// [`Wanted::may_send`], for the session that drains the queue.
    may_send: AtomicBool,
    /// Counts the changes of the members' volumes and mutes.
    users_generation: AtomicU64,
    /// Encoded packets taken off the queue while nobody could send them.
    unsent: AtomicU64,
}

impl Io {
    fn new() -> Self {
        Self {
            incoming: Mutex::new(None),
            outgoing: Mutex::new(None),
            ready: Arc::new(Notify::new()),
            may_send: AtomicBool::new(false),
            users_generation: AtomicU64::new(0),
            unsent: AtomicU64::new(0),
        }
    }

    /// [`Wanted::may_send`] as last computed.
    pub(super) fn may_send(&self) -> bool {
        self.may_send.load(Ordering::Relaxed)
    }

    /// A number that changes whenever a member's volume or mute does.
    pub(super) fn users_generation(&self) -> u64 {
        self.users_generation.load(Ordering::Relaxed)
    }

    /// Replaces the queue ends: a worker was made.
    pub(super) fn install(
        &self,
        incoming: Option<QueueProducer<IncomingPacket>>,
        outgoing: Option<QueueConsumer<AudioPacket>>,
    ) {
        *lock(&self.incoming) = incoming;
        *lock(&self.outgoing) = outgoing;
    }

    /// Takes every encoded packet off the queue and drops it: there is
    /// nobody to send it, and it must not leave later as stale audio.
    pub(super) fn discard_outgoing(&self) {
        if let Some(outgoing) = lock(&self.outgoing).as_mut() {
            let mut dropped = 0;
            while outgoing.pop().is_some() {
                dropped += 1;
            }
            if dropped > 0 {
                self.unsent.fetch_add(dropped, Ordering::Relaxed);
            }
        }
    }
}

/// Which moment of each watched stream is heard right now: what the audio
/// worker says of the stream mix, for whoever shows the pictures
/// (`parties_audio::stream_clock`, `parties_video::receive::sound_sync`).
///
/// The worker writes its table after every block it renders. Track ids
/// are a party's own, so the table says nothing without the session
/// whose streams are in the mix: the audio thread names it when it tells
/// the worker to forget the sources of the session before.
pub(crate) struct StreamSound {
    clocks: Arc<StreamClocks>,
    /// The session whose streams the worker plays: its id plus one, 0 for
    /// none.
    routed: AtomicU64,
    /// What a time of the audio worker's clock (`parties_audio::clock`)
    /// has to be moved by to be the same moment on the clock of the video
    /// pipelines (`parties_video::clock`), in microseconds.
    to_video_us: i64,
}

impl StreamSound {
    fn new() -> Self {
        // Both clocks count from their first reading: read each once, and
        // then say what one instant reads on both.
        let _ = (
            parties_audio::clock::now_us(),
            parties_video::clock::now_us(),
        );
        let instant = std::time::Instant::now();
        Self {
            clocks: Arc::default(),
            routed: AtomicU64::new(0),
            to_video_us: parties_video::clock::instant_us(instant)
                .saturating_sub(parties_audio::clock::instant_us(instant)),
        }
    }

    /// The table the audio worker writes.
    pub(super) fn clocks(&self) -> Arc<StreamClocks> {
        Arc::clone(&self.clocks)
    }

    /// The streams in the worker's mix are those of `session` from now
    /// on, or nobody's.
    pub(super) fn set_routed(&self, session: Option<SessionId>) {
        self.routed.store(
            session.map_or(0, |session| u64::from(session.0) + 1),
            Ordering::Release,
        );
    }

    /// What the sound of a stream of `session` plays, by the track of the
    /// sound: the moment of the sender's capture clock, and when it is
    /// handed to the output device on the clock of the video pipelines.
    /// `None` while that sound is not heard: another session has the
    /// voice, nothing is played, the user is deafened, the stream is
    /// muted or silent, or its sender does not stamp it.
    pub(crate) fn reading(&self, session: SessionId, track: u32) -> Option<SoundReading> {
        if self.routed.load(Ordering::Acquire) != u64::from(session.0) + 1 {
            return None;
        }
        let reading = self.clocks.reading(TrackId(track))?;
        Some(SoundReading {
            capture_samples: reading.timestamp,
            at_us: reading.at_us.saturating_add(self.to_video_us),
        })
    }
}

/// The thread that owns the devices: not started, running, or never to
/// run.
enum ThreadSlot {
    /// Started when the audio is first used.
    Idle(AudioHostFactory),
    /// Running: a token on this channel wakes it.
    Running(SyncSender<()>),
    /// The engine is gone, or the thread could not be started.
    Stopped,
}

/// The audio service of an engine.
pub(crate) struct AudioService {
    inner: Arc<Inner>,
}

/// What the service, its callers and its thread share.
pub(super) struct Inner {
    pub(super) wanted: Mutex<Wanted>,
    pub(super) state: watch::Sender<Arc<AudioState>>,
    pub(super) levels: watch::Sender<AudioLevels>,
    pub(super) io: Io,
    pub(super) sound: Arc<StreamSound>,
    /// Where the audio worker copies what its jitter buffers did while a
    /// diagnostics view is on show: one table for every worker the
    /// service makes.
    pub(super) diagnostics: Arc<AudioDiagnostics>,
    pub(super) stop: AtomicBool,
    thread: Mutex<ThreadSlot>,
    /// A write of the settings to the client database is on its way.
    persisting: AtomicBool,
}

impl Inner {
    /// Publishes a change of the state. Readers are told only when it is
    /// one.
    pub(super) fn update_state(&self, change: impl FnOnce(&mut AudioState)) {
        self.state.send_if_modified(|state| {
            let mut next = AudioState::clone(state);
            change(&mut next);
            if next == **state {
                return false;
            }
            *state = Arc::new(next);
            true
        });
    }
}

impl AudioService {
    /// The service of an engine, with the settings the client database
    /// holds and the devices the platform makes. Nothing runs yet.
    pub(crate) fn new(saved: &VoiceSettings, host: AudioHostFactory) -> Self {
        let settings = AudioSettings::from_store(saved);
        let wish = |name: &Option<String>| {
            name.as_ref()
                .map_or(Wish::Default, |name| Wish::Named(name.clone()))
        };
        let wanted = Wanted {
            settings,
            input: wish(&saved.input_device),
            output: wish(&saved.output_device),
            ..Wanted::default()
        };
        let direction = |wish: &Wish| {
            let (choice, wanted_name) = wish.shown();
            DeviceState {
                choice,
                wanted_name,
                ..DeviceState::default()
            }
        };
        let state = AudioState {
            settings,
            input: direction(&wanted.input),
            output: direction(&wanted.output),
            running: false,
            talking: false,
            monitoring: false,
            microphone_test: false,
            output_test: false,
            users: Arc::default(),
            streams: Arc::default(),
            music: Arc::default(),
            fault: None,
        };
        let io = Io::new();
        Self {
            inner: Arc::new(Inner {
                wanted: Mutex::new(wanted),
                state: watch::Sender::new(Arc::new(state)),
                levels: watch::Sender::new(AudioLevels::default()),
                io,
                sound: Arc::new(StreamSound::new()),
                diagnostics: Arc::default(),
                stop: AtomicBool::new(false),
                thread: Mutex::new(ThreadSlot::Idle(host)),
                persisting: AtomicBool::new(false),
            }),
        }
    }

    pub(crate) fn state(&self) -> watch::Receiver<Arc<AudioState>> {
        self.inner.state.subscribe()
    }

    pub(crate) fn levels(&self) -> watch::Receiver<AudioLevels> {
        self.inner.levels.subscribe()
    }

    /// A diagnostics view came on show, or left: the audio worker copies
    /// the counters of its jitter buffers only while one is.
    pub(crate) fn set_diagnostics_wanted(&self, wanted: bool) {
        self.inner.diagnostics.set_wanted(wanted);
    }

    /// What the jitter buffers of the playback chain did, as the audio
    /// worker last copied it, with the member each track belongs to.
    pub(crate) fn playout(&self) -> Playout {
        let table = &self.inner.diagnostics;
        let route = lock(&self.inner.wanted).route.clone();
        let sources = table
            .sources()
            .into_iter()
            .map(|stats| {
                let users = route.as_ref().map(|route| match stats.kind {
                    MixKind::Voice => &route.tracks,
                    MixKind::Stream => &route.streams,
                    MixKind::Aux => &route.music,
                });
                PlayedSource {
                    track_id: stats.track.0,
                    user_id: users.and_then(|users| users.get(&stats.track.0).copied()),
                    stream: stats.kind == MixKind::Stream,
                    stats,
                }
            })
            .collect();
        Playout {
            session: route.as_ref().map(|route| route.session),
            sources,
            unlisted: table.unlisted(),
            copies: table.published(),
            dropouts: table.dropouts(),
        }
    }

    /// Which moment of each watched stream is heard: for the receive
    /// pipelines of the video.
    pub(crate) fn stream_sound(&self) -> Arc<StreamSound> {
        Arc::clone(&self.inner.sound)
    }

    /// Wakes the audio thread, and starts it when the audio is used for
    /// the first time.
    pub(crate) fn wake(&self) {
        let mut slot = lock(&self.inner.thread);
        match &*slot {
            ThreadSlot::Running(wake) => {
                // A full channel means a wake-up is waiting already.
                let _ = wake.try_send(());
            }
            ThreadSlot::Stopped => {}
            ThreadSlot::Idle(_) => {
                let ThreadSlot::Idle(host) = core::mem::replace(&mut *slot, ThreadSlot::Stopped)
                else {
                    return;
                };
                let (wake, woken): (SyncSender<()>, Receiver<()>) = sync_channel(1);
                let inner = Arc::clone(&self.inner);
                let spawned = std::thread::Builder::new()
                    .name("parties-audio-devices".into())
                    .spawn(move || super::thread::run(&inner, host, &woken));
                match spawned {
                    Ok(_) => {
                        let _ = wake.try_send(());
                        *slot = ThreadSlot::Running(wake);
                    }
                    Err(error) => {
                        tracing::error!(%error, "the audio thread could not be started");
                        self.inner.update_state(|state| {
                            state.fault = Some(AudioFault::NoThread(error.to_string()));
                        });
                    }
                }
            }
        }
    }

    /// Ends the audio thread: the engine is gone. The devices close and
    /// the worker stops.
    pub(crate) fn shutdown(&self) {
        self.inner.stop.store(true, Ordering::Relaxed);
        let mut slot = lock(&self.inner.thread);
        if let ThreadSlot::Running(wake) = &*slot {
            let _ = wake.try_send(());
        }
        *slot = ThreadSlot::Stopped;
    }

    /// Changes what is wanted, publishes what `publish` makes of it, and
    /// wakes the audio thread. Returns what `change` returns.
    fn change<R>(
        &self,
        change: impl FnOnce(&mut Wanted) -> R,
        publish: impl FnOnce(&Wanted, &mut AudioState),
    ) -> R {
        let result = {
            let mut wanted = lock(&self.inner.wanted);
            let result = change(&mut wanted);
            self.inner
                .io
                .may_send
                .store(wanted.may_send(), Ordering::Relaxed);
            // Published under the lock, so that two changes are published
            // in the order they were made.
            self.inner.update_state(|state| publish(&wanted, state));
            result
        };
        self.wake();
        result
    }

    // -----------------------------------------------------------------
    // For `AudioControl`
    // -----------------------------------------------------------------

    /// Sets the settings. Returns whether they changed.
    pub(crate) fn set_settings(&self, settings: AudioSettings) -> bool {
        self.change(
            |wanted| {
                let settings = settings.sanitized(&wanted.settings);
                let changed = settings != wanted.settings;
                wanted.settings = settings;
                changed
            },
            |wanted, state| state.settings = wanted.settings,
        )
    }

    /// Sets the device of a direction. Returns whether the wish changed.
    pub(crate) fn set_device(&self, direction: Direction, wish: Wish) -> bool {
        self.change(
            |wanted| {
                let slot = match direction {
                    Direction::Capture => &mut wanted.input,
                    Direction::Playback => &mut wanted.output,
                };
                let changed = *slot != wish;
                *slot = wish;
                changed
            },
            |wanted, state| {
                let (wish, shown) = match direction {
                    Direction::Capture => (&wanted.input, &mut state.input),
                    Direction::Playback => (&wanted.output, &mut state.output),
                };
                let (choice, wanted_name) = wish.shown();
                shown.choice = choice;
                shown.wanted_name = wanted_name;
            },
        )
    }

    pub(crate) fn refresh_devices(&self) {
        self.change(|wanted| wanted.refresh = true, |_, _| {});
    }

    pub(crate) fn set_talking(&self, talking: bool) {
        self.change(
            |wanted| wanted.talking = talking,
            |wanted, state| state.talking = wanted.talking,
        );
    }

    pub(crate) fn set_monitoring(&self, monitoring: bool) {
        self.change(
            |wanted| wanted.monitoring = monitoring,
            |wanted, state| state.monitoring = wanted.monitoring,
        );
    }

    pub(crate) fn set_microphone_test(&self, testing: bool) {
        let changed = self.change(
            |wanted| {
                let changed = wanted.testing != testing;
                wanted.testing = testing;
                changed
            },
            |wanted, state| state.microphone_test = wanted.testing,
        );
        if changed {
            tracing::info!(on = testing, "the microphone test was turned on or off");
        }
    }

    pub(crate) fn play_test_sound(&self) {
        self.change(
            |wanted| wanted.test_sounds = wanted.test_sounds.wrapping_add(1),
            |_, _| {},
        );
    }

    /// Changes how the user hears one member.
    pub(crate) fn set_user(
        &self,
        session: SessionId,
        user_id: u64,
        change: impl FnOnce(&mut UserAudio),
    ) -> Result<(), AudioError> {
        self.change(
            |wanted| {
                let key = (session, user_id);
                let mut user = wanted.users.get(&key).copied().unwrap_or_default();
                change(&mut user);
                if user == UserAudio::default() {
                    wanted.users.remove(&key);
                } else {
                    if wanted.users.len() >= MAX_USER_AUDIO_ENTRIES
                        && !wanted.users.contains_key(&key)
                    {
                        return Err(AudioError::TooManyUsers);
                    }
                    wanted.users.insert(key, user);
                }
                self.inner
                    .io
                    .users_generation
                    .fetch_add(1, Ordering::Relaxed);
                Ok(())
            },
            |wanted, state| {
                if *state.users != wanted.users {
                    state.users = Arc::new(wanted.users.clone());
                }
            },
        )
    }

    /// Changes how the user hears the sound of the stream one member
    /// shares.
    pub(crate) fn set_stream(
        &self,
        session: SessionId,
        user_id: u64,
        change: impl FnOnce(&mut UserAudio),
    ) -> Result<(), AudioError> {
        self.change(
            |wanted| {
                let key = (session, user_id);
                let mut stream = wanted.streams.get(&key).copied().unwrap_or_default();
                change(&mut stream);
                if stream == UserAudio::default() {
                    wanted.streams.remove(&key);
                } else {
                    if wanted.streams.len() >= MAX_STREAM_AUDIO_ENTRIES
                        && !wanted.streams.contains_key(&key)
                    {
                        return Err(AudioError::TooManyUsers);
                    }
                    wanted.streams.insert(key, stream);
                }
                self.inner
                    .io
                    .users_generation
                    .fetch_add(1, Ordering::Relaxed);
                Ok(())
            },
            |wanted, state| {
                if *state.streams != wanted.streams {
                    state.streams = Arc::new(wanted.streams.clone());
                }
            },
        )
    }

    /// Changes how the user hears the music one member shares.
    pub(crate) fn set_music(
        &self,
        session: SessionId,
        user_id: u64,
        change: impl FnOnce(&mut UserAudio),
    ) -> Result<(), AudioError> {
        self.change(
            |wanted| {
                let key = (session, user_id);
                let mut music = wanted.music.get(&key).copied().unwrap_or_default();
                change(&mut music);
                if music == UserAudio::default() {
                    wanted.music.remove(&key);
                } else {
                    if wanted.music.len() >= MAX_STREAM_AUDIO_ENTRIES
                        && !wanted.music.contains_key(&key)
                    {
                        return Err(AudioError::TooManyUsers);
                    }
                    wanted.music.insert(key, music);
                }
                self.inner
                    .io
                    .users_generation
                    .fetch_add(1, Ordering::Relaxed);
                Ok(())
            },
            |wanted, state| {
                if *state.music != wanted.music {
                    state.music = Arc::new(wanted.music.clone());
                }
            },
        )
    }

    /// Marks a write of the settings as on its way. `false` when one is
    /// already.
    pub(crate) fn begin_persist(&self) -> bool {
        !self.inner.persisting.swap(true, Ordering::AcqRel)
    }

    /// What the client database keeps: the settings and the names of the
    /// two devices; `None` when all of it was written. Ends the mark of
    /// [`AudioService::begin_persist`]: a change after this call starts a
    /// write of its own.
    pub(crate) fn take_unsaved(&self) -> Option<(AudioSettings, Option<String>, Option<String>)> {
        if !self.inner.persisting.swap(false, Ordering::AcqRel) {
            return None;
        }
        let wanted = lock(&self.inner.wanted);
        let state = self.inner.state.borrow();
        Some((
            wanted.settings,
            wanted.input.saved_name(&state.input),
            wanted.output.saved_name(&state.output),
        ))
    }

    // -----------------------------------------------------------------
    // For the session tasks
    // -----------------------------------------------------------------

    /// The session that has the microphone says where its voice stands.
    pub(crate) fn set_route(&self, route: Route) {
        self.change(
            |wanted| {
                if wanted.route.as_ref() != Some(&route) {
                    wanted.route = Some(route);
                }
            },
            |_, _| {},
        );
    }

    /// A session has no voice to route any more. Nothing changes when the
    /// route is another session's by now.
    pub(crate) fn clear_route(&self, session: SessionId) {
        let routed = lock(&self.inner.wanted)
            .route
            .as_ref()
            .is_some_and(|route| route.session == session);
        if routed {
            self.change(
                |wanted| {
                    if wanted
                        .route
                        .as_ref()
                        .is_some_and(|route| route.session == session)
                    {
                        wanted.route = None;
                    }
                },
                |_, _| {},
            );
        }
    }

    /// A session ended: what was set for its members goes with it.
    pub(crate) fn forget_session(&self, session: SessionId) {
        self.clear_route(session);
        let has_users = {
            let wanted = lock(&self.inner.wanted);
            wanted
                .users
                .keys()
                .chain(wanted.streams.keys())
                .chain(wanted.music.keys())
                .any(|(owner, _)| *owner == session)
        };
        if has_users {
            self.change(
                |wanted| {
                    wanted.users.retain(|(owner, _), _| *owner != session);
                    wanted.streams.retain(|(owner, _), _| *owner != session);
                    wanted.music.retain(|(owner, _), _| *owner != session);
                    self.inner
                        .io
                        .users_generation
                        .fetch_add(1, Ordering::Relaxed);
                },
                |wanted, state| {
                    if *state.users != wanted.users {
                        state.users = Arc::new(wanted.users.clone());
                    }
                    if *state.streams != wanted.streams {
                        state.streams = Arc::new(wanted.streams.clone());
                    }
                    if *state.music != wanted.music {
                        state.music = Arc::new(wanted.music.clone());
                    }
                },
            );
        }
    }

    /// Hands a received packet to the audio worker. `false` when the
    /// queue is full or there is no worker: the packet is dropped.
    pub(crate) fn push_incoming(&self, packet: IncomingPacket) -> bool {
        lock(&self.inner.io.incoming)
            .as_mut()
            .is_some_and(|incoming| incoming.push(packet).is_ok())
    }

    /// Runs `drain` on the queue of encoded packets. `None` when there is
    /// no worker.
    pub(crate) fn with_outgoing<R>(
        &self,
        drain: impl FnOnce(&mut QueueConsumer<AudioPacket>) -> R,
    ) -> Option<R> {
        lock(&self.inner.io.outgoing).as_mut().map(drain)
    }

    /// Resolves when the worker has queued encoded packets. Only the
    /// session that has the microphone waits here.
    pub(crate) async fn packets_ready(&self) {
        self.inner.io.ready.notified().await;
    }

    /// Whether the microphone may be sent right now, as far as the audio
    /// service knows: the session says so, and the input gate is open.
    pub(crate) fn may_send(&self) -> bool {
        self.inner.io.may_send()
    }

    /// A number that changes whenever a member's volume or mute does.
    pub(crate) fn users_generation(&self) -> u64 {
        self.inner.io.users_generation()
    }

    /// The members of a session the user muted for themselves.
    pub(crate) fn muted_users(&self, session: SessionId) -> Vec<u64> {
        lock(&self.inner.wanted)
            .users
            .range((session, 0)..=(session, u64::MAX))
            .filter(|(_, user)| user.muted)
            .map(|((_, user_id), _)| *user_id)
            .collect()
    }

    /// The members of a session whose stream the user muted for
    /// themselves.
    pub(crate) fn muted_streams(&self, session: SessionId) -> Vec<u64> {
        lock(&self.inner.wanted)
            .streams
            .range((session, 0)..=(session, u64::MAX))
            .filter(|(_, stream)| stream.muted)
            .map(|((_, user_id), _)| *user_id)
            .collect()
    }

    /// The members of a session whose music the user muted for
    /// themselves.
    pub(crate) fn muted_music(&self, session: SessionId) -> Vec<u64> {
        lock(&self.inner.wanted)
            .music
            .range((session, 0)..=(session, u64::MAX))
            .filter(|(_, music)| music.muted)
            .map(|((_, user_id), _)| *user_id)
            .collect()
    }

    /// Encoded packets that were dropped because nobody could send them.
    pub(crate) fn unsent(&self) -> u64 {
        self.inner.io.unsent.load(Ordering::Relaxed)
    }

    /// For tests of the session's side: gives the service its two packet
    /// queues without a worker behind them, and returns the worker's ends.
    /// The audio thread is never started, so nothing replaces them.
    #[cfg(test)]
    pub(crate) fn test_queues(
        &self,
    ) -> (QueueConsumer<IncomingPacket>, QueueProducer<AudioPacket>) {
        self.shutdown();
        let (incoming, received) =
            parties_audio::ring::queue(parties_audio::worker::INCOMING_QUEUE_PACKETS);
        let (encoded, outgoing) =
            parties_audio::ring::queue(parties_audio::worker::OUTGOING_QUEUE_PACKETS);
        self.inner.io.install(Some(incoming), Some(outgoing));
        (received, encoded)
    }
}

#[cfg(test)]
mod tests {
    use parties_audio::device::DeviceInfo;

    use super::*;

    fn list() -> DeviceList {
        DeviceList {
            devices: vec![
                DeviceInfo::new("a", "Desk microphone"),
                DeviceInfo::new("b", "Headset"),
            ],
            default: Some(DeviceId::new("a")),
        }
    }

    #[test]
    fn a_wish_resolves_against_the_devices_there_are() {
        let list = list();
        assert_eq!(Wish::Default.resolve(&list), (DeviceChoice::Default, None));
        let headset = DeviceChoice::Specific(DeviceId::new("b"));
        assert_eq!(
            Wish::Device(DeviceId::new("b")).resolve(&list),
            (headset.clone(), None)
        );
        assert_eq!(
            Wish::Named("Headset".into()).resolve(&list),
            (headset, None)
        );
        // A device that is not there: the default, and its name.
        assert_eq!(
            Wish::Device(DeviceId::new("z")).resolve(&list),
            (DeviceChoice::Default, Some("z".into()))
        );
        assert_eq!(
            Wish::Named("Studio".into()).resolve(&list),
            (DeviceChoice::Default, Some("Studio".into()))
        );
    }

    #[test]
    fn the_input_gate_follows_the_mode_and_the_key() {
        let route = Route {
            session: SessionId(1),
            track: Some(9),
            send: true,
            play: true,
            tracks: Arc::default(),
            streams: Arc::default(),
            music: Arc::default(),
        };
        let mut wanted = Wanted::default();
        assert!(!wanted.may_send(), "no session has a voice");
        wanted.route = Some(route.clone());
        assert!(wanted.may_send(), "voice activity: the worker gates");
        wanted.settings.input_mode = InputMode::PushToTalk;
        assert!(!wanted.may_send(), "the key is up");
        wanted.talking = true;
        assert!(wanted.may_send());
        wanted.route = Some(Route {
            send: false,
            ..route
        });
        assert!(!wanted.may_send(), "the session is muted");
    }

    #[test]
    fn the_service_starts_from_what_the_client_database_keeps() {
        let saved = VoiceSettings {
            input_device: Some("Headset".to_owned()),
            output_device: None,
            input_mode: InputMode::PushToTalk,
            sensitivity_db: -30,
            noise_suppression: false,
            echo_cancellation: true,
            output_volume: 150,
            ..VoiceSettings::default()
        };
        let service = AudioService::new(&saved, Box::new(super::super::AudioHost::silent));
        let state = service.state().borrow().clone();
        assert_eq!(state.settings.input_mode, InputMode::PushToTalk);
        assert!((state.settings.sensitivity - 0.5).abs() < 1e-6);
        assert!(!state.settings.noise_suppression);
        assert!(state.settings.echo_cancellation);
        assert!(!state.settings.automatic_gain);
        assert!((state.settings.output_volume - 1.5).abs() < 1e-6);
        // A device is kept by its name, and is a name until the devices
        // are listed: the state shows the default and what is wanted.
        assert_eq!(state.input.choice, DeviceChoice::Default);
        assert_eq!(state.input.wanted_name.as_deref(), Some("Headset"));
        assert_eq!(state.output.wanted_name, None);
        assert!(!state.running);
        // Nothing may be sent before a session says so, and what is kept
        // is what was read.
        assert!(!service.may_send());
        assert_eq!(service.take_unsaved(), None, "nothing waits to be written");
        assert!(service.begin_persist());
        let (settings, input, output) = service.take_unsaved().expect("a write was begun");
        assert_eq!(settings, state.settings);
        assert_eq!((input.as_deref(), output), (Some("Headset"), None));
    }

    #[test]
    fn echo_cancellation_and_automatic_gain_are_settings_like_the_others() {
        let service = AudioService::new(
            &VoiceSettings::default(),
            Box::new(super::super::AudioHost::silent),
        );
        // The thread is never started here: `change` wakes it, so mark it
        // as stopped first.
        service.shutdown();
        let mut state = service.state();
        let before = state.borrow_and_update().settings;
        assert!(!before.echo_cancellation && !before.automatic_gain);

        // The settings as the engine has them: nothing changes, and
        // nobody is told.
        assert!(!service.set_settings(before));
        assert!(!state.has_changed().expect("the service lives"));

        // Both are turned on.
        assert!(service.set_settings(AudioSettings {
            echo_cancellation: true,
            automatic_gain: true,
            ..before
        }));
        assert!(state.has_changed().expect("the service lives"));
        let after = state.borrow_and_update().settings;
        assert!(after.echo_cancellation && after.automatic_gain);
        // Nothing else moved.
        assert_eq!(
            AudioSettings {
                echo_cancellation: false,
                automatic_gain: false,
                ..after
            },
            before
        );
        // What the engine writes back holds them.
        assert!(service.begin_persist());
        let (saved, _, _) = service.take_unsaved().expect("a write was begun");
        assert!(saved.echo_cancellation && saved.automatic_gain);
        // And one of them off again.
        assert!(service.set_settings(AudioSettings {
            automatic_gain: false,
            ..after
        }));
        let last = state.borrow_and_update().settings;
        assert!(last.echo_cancellation && !last.automatic_gain);
    }

    #[test]
    fn member_settings_are_bounded_and_only_differences_are_kept() {
        let service = AudioService::new(
            &VoiceSettings::default(),
            Box::new(super::super::AudioHost::silent),
        );
        // The thread is never started here: `change` wakes it, so mark it
        // as stopped first.
        service.shutdown();
        let session = SessionId(1);
        for user in 0..MAX_USER_AUDIO_ENTRIES as u64 {
            service
                .set_user(session, user, |audio| audio.muted = true)
                .expect("room for the member");
        }
        assert_eq!(
            service.set_user(session, u64::MAX, |audio| audio.volume = 0.5),
            Err(AudioError::TooManyUsers)
        );
        // Changing one that is held is fine, and the default frees a slot.
        service
            .set_user(session, 3, |audio| audio.volume = 0.5)
            .expect("the member is held");
        service
            .set_user(session, 4, |audio| audio.muted = false)
            .expect("back to the default");
        service
            .set_user(session, u64::MAX, |audio| audio.volume = 0.5)
            .expect("a slot is free");
        assert_eq!(
            service.muted_users(session).len(),
            MAX_USER_AUDIO_ENTRIES - 1
        );
        assert!(service.muted_users(SessionId(2)).is_empty());

        let generation = service.users_generation();
        service.forget_session(session);
        assert!(service.inner.state.borrow().users.is_empty());
        assert_ne!(service.users_generation(), generation);
    }
}
