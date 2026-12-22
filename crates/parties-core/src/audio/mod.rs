//! The audio service of the engine: [`Engine::audio`](crate::Engine::audio)
//! (`docs/rust-rewrite/08-client-design.md` sections 2 and 4).
//!
//! There is one per engine, not one per session: a client has one
//! microphone and one pair of speakers, and the session that has the
//! microphone ([`EngineState::microphone`](crate::EngineState::microphone))
//! is the one they serve.
//!
//! | Module | What it holds |
//! |---|---|
//! | this one | [`AudioControl`]: what a caller sets and reads. [`AudioState`], [`AudioSettings`], [`AudioLevels`] |
//! | [`host`] | [`AudioHost`]: where the devices come from. The seam to the platform, and the synthetic devices of tests and headless clients |
//! | `service` | What the sessions and the callers share with the thread that owns the devices |
//! | `thread` | That thread: devices, the audio worker of `parties-audio`, and bringing both to what is wanted |
//!
//! # Shape
//!
//! ```text
//! AudioControl ──┐ wanted state (plain data, one lock) ──> audio thread ──> devices (parties-audio)
//! session task ──┘                                              │                 │ rings
//!      │   ▲                                                    └─ commands ─> audio worker (parties-audio)
//!      │   └──────────── encoded packets, lock-free queue ◀─────────────────────────┘
//!      └──────────────── received packets, lock-free queue ─────────────────────────▶
//! ```
//!
//! - **State out, commands in**, as everywhere in this crate. A caller sets
//!   plain data; [`AudioControl::state`] and [`AudioControl::changed`]
//!   report it, with what the devices did. Nothing a caller does waits for
//!   a device.
//! - **Wanted and applied.** A setter writes what is wanted and wakes the
//!   audio thread, which brings the devices and the worker to it. There is
//!   no queue of commands that could fill: a hundred changes of a slider
//!   are one value.
//! - **The audio worker is the one of `parties-audio`**, with its queues
//!   and its rules for the real-time side
//!   (`docs/rust-rewrite/02-target-architecture.md` section 6). This
//!   crate puts one thing on that side, and it neither allocates nor
//!   logs: the wake-up of the session that sends
//!   (`tokio::sync::Notify::notify_one`), called once after a step that
//!   encoded packets, as the worker's interface provides for: it takes a
//!   lock inside the runtime that nobody holds for longer than it takes
//!   to move a list entry.
//! - **What is done to the microphone is the worker's**: the input
//!   volume, echo cancellation, noise suppression, automatic gain and the
//!   gate are stages of its capture chain (`parties_audio::capture`), in
//!   that order. This crate tells it which are on. Echo cancellation and
//!   automatic gain are off unless the user turned them on, and a stage
//!   that is off costs nothing.
//! - **Idle costs nothing.** The devices are open and the worker runs
//!   while the user is in a voice room, the input meter is on
//!   ([`AudioControl::set_monitoring`]), the microphone is tested
//!   ([`AudioControl::set_microphone_test`]) or the test sound plays
//!   ([`AudioControl::play_test_sound`]), and at no other time, as in
//!   1.x.
//! - **The two tests of the settings page are the worker's as well.** The
//!   microphone test plays the packets the capture chain makes back to
//!   the user, through a jitter buffer and a decoder as a room would hear
//!   them, at the output volume, on the output device that is chosen. The
//!   packets go where they went: in a voice room the room still hears
//!   the user, and nothing about the call changes. The test sound is two
//!   notes the worker computes, at the output volume. Both are heard
//!   while deafened. Neither needs a session.
//! - **What was opened is in the log**, at INFO: the device of each
//!   direction with its sample rate whenever one is opened, the lists of
//!   devices whenever they change, a fallback with its reason, each test.
//!
//! # What is kept between runs
//!
//! The client database has a row for the page "Voice and audio"
//! (`parties_store::settings::VoiceSettings`). The service starts from it
//! and writes back what a caller changes: the two devices (by name), the
//! input mode, the sensitivity, noise suppression, echo cancellation,
//! automatic gain and the output volume.
//! The input volume, the volumes of members and the local mutes have no
//! row yet: keeping those is the caller's business. The row is the
//! service's to write: what another caller writes into it is read at the
//! next start, and may be written over before that.

pub mod host;
pub(crate) mod service;
mod thread;

use std::collections::BTreeMap;
use std::sync::Arc;

pub use parties_audio::device::{DeviceChoice, DeviceError, DeviceId, DeviceInfo, Direction};
pub use parties_audio::diagnostics::{DeviceDropouts, Dropouts, SourceDiagnostics};
use parties_store::settings::{SENSITIVITY_RANGE, VOLUME_RANGE, VoiceSettings};
use thiserror::Error;
use tokio::sync::watch;

pub use self::host::{AudioHost, AudioHostFactory};
use self::service::Wish;
use crate::engine::{SessionId, Shared};
use crate::limits::SETTINGS_PERSIST_DELAY;

/// How the microphone is opened: by voice activity or by a key. It is the
/// type of the client database's row.
pub use parties_store::settings::InputMode;

/// The highest position of a volume: twice the unchanged one, +6 dB.
pub const MAX_VOLUME: f32 = parties_audio::constants::VOLUME_MAX_POSITION;

/// What the user set on the page "Voice and audio". Plain data: a caller
/// reads it, changes it and sets it.
///
/// Volumes are positions of a slider between 0 and [`MAX_VOLUME`]: 0 is
/// silence, 1 leaves the sound as it is, 2 is +6 dB.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AudioSettings {
    /// Whether the microphone opens when the user speaks, or while the
    /// push-to-talk key is held ([`AudioControl::set_talking`]).
    pub input_mode: InputMode,
    /// The level at which voice activity opens the microphone, as a
    /// position on the input meter between 0 (-60 dB) and 1 (0 dB): the
    /// scale of [`AudioLevels::input`]. Not used with push-to-talk.
    pub sensitivity: f32,
    /// Noise suppression on the microphone.
    pub noise_suppression: bool,
    /// Echo cancellation: what the client plays is taken out of the
    /// microphone, for a user on loudspeakers. Off by default.
    pub echo_cancellation: bool,
    /// Automatic gain control: the user's speech is brought to one level.
    /// Off by default.
    pub automatic_gain: bool,
    /// The volume of the microphone.
    pub input_volume: f32,
    /// The volume of everything that is played.
    pub output_volume: f32,
}

impl Default for AudioSettings {
    /// The defaults of the client database.
    fn default() -> Self {
        Self::from_store(&VoiceSettings::default())
    }
}

impl AudioSettings {
    /// The settings a row of the client database holds. The input volume
    /// has no column: it is unchanged.
    pub(crate) fn from_store(voice: &VoiceSettings) -> Self {
        let floor = *SENSITIVITY_RANGE.start() as f32;
        let sensitivity_db = voice
            .sensitivity_db
            .clamp(*SENSITIVITY_RANGE.start(), *SENSITIVITY_RANGE.end());
        Self {
            input_mode: voice.input_mode,
            sensitivity: (sensitivity_db as f32 - floor) / -floor,
            noise_suppression: voice.noise_suppression,
            echo_cancellation: voice.echo_cancellation,
            automatic_gain: voice.automatic_gain,
            input_volume: 1.0,
            output_volume: f32::from(voice.output_volume.min(*VOLUME_RANGE.end())) / 100.0,
        }
    }

    /// Writes the settings into a row of the client database.
    pub(crate) fn to_store(self, voice: &mut VoiceSettings) {
        let floor = *SENSITIVITY_RANGE.start() as f32;
        voice.input_mode = self.input_mode;
        // Within the range by construction; the cast saturates.
        voice.sensitivity_db = (self.sensitivity * -floor + floor).round() as i32;
        voice.noise_suppression = self.noise_suppression;
        voice.echo_cancellation = self.echo_cancellation;
        voice.automatic_gain = self.automatic_gain;
        voice.output_volume = (self.output_volume * 100.0).round() as u16;
    }

    /// The settings with every number inside its range. A value that is
    /// not a number is replaced by the one of `previous`.
    pub(crate) fn sanitized(self, previous: &Self) -> Self {
        let within = |value: f32, previous: f32, max: f32| {
            if value.is_nan() {
                previous
            } else {
                value.clamp(0.0, max)
            }
        };
        Self {
            input_mode: self.input_mode,
            sensitivity: within(self.sensitivity, previous.sensitivity, 1.0),
            noise_suppression: self.noise_suppression,
            echo_cancellation: self.echo_cancellation,
            automatic_gain: self.automatic_gain,
            input_volume: within(self.input_volume, previous.input_volume, MAX_VOLUME),
            output_volume: within(self.output_volume, previous.output_volume, MAX_VOLUME),
        }
    }
}

/// How the user hears one member of one server.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct UserAudio {
    /// The volume of the member's voice, between 0 and [`MAX_VOLUME`].
    pub volume: f32,
    /// The user muted the member for themselves. Nobody else is told.
    pub muted: bool,
}

impl Default for UserAudio {
    fn default() -> Self {
        Self {
            volume: 1.0,
            muted: false,
        }
    }
}

/// Why a direction does not run on the device the user chose, or does not
/// run at all.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeviceProblem {
    /// The chosen device is not there, or does not open: the default
    /// device is used. Once the chosen one is back it is used again.
    FellBack {
        /// The name of the chosen device, or its identifier when the
        /// system no longer says its name.
        wanted: String,
        /// Why it did not open; `None` when it is not in the list.
        error: Option<DeviceError>,
    },
    /// No device of this direction opens. Nothing is captured, or nothing
    /// is played.
    Unavailable(DeviceError),
    /// The devices could not be listed.
    ListFailed(DeviceError),
    /// The device runs at a sample rate the audio worker cannot convert.
    UnsupportedRate(u32),
}

/// The devices of one direction: what there is, what the user chose, and
/// what runs.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DeviceState {
    /// The devices, in the order of the system. The list is read when the
    /// engine's audio is first used, when
    /// [`AudioControl::refresh_devices`] is called, and every second while
    /// the devices run.
    pub devices: Vec<DeviceInfo>,
    /// The device the system uses by default.
    pub default: Option<DeviceId>,
    /// What the user chose: a device, or whatever the system's default is,
    /// also when that changes.
    pub choice: DeviceChoice,
    /// The name of the chosen device as the client database kept it, until
    /// a device of that name is found.
    pub wanted_name: Option<String>,
    /// The device that runs right now. `None` while the devices are
    /// closed, which they are outside a voice room.
    pub active: Option<DeviceInfo>,
    /// What is wrong, if anything.
    pub problem: Option<DeviceProblem>,
}

/// Why the audio of the engine does not run at all.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AudioFault {
    /// The thread that owns the devices could not be started.
    NoThread(String),
    /// The audio worker could not be started: the codec, or its thread.
    NoWorker(String),
    /// The audio worker ended unexpectedly. It is started again when it is
    /// next needed.
    WorkerLost,
}

/// The audio of an engine at one moment.
#[derive(Clone, Debug, PartialEq)]
pub struct AudioState {
    /// What the user set.
    pub settings: AudioSettings,
    /// The microphones.
    pub input: DeviceState,
    /// The speakers and headphones.
    pub output: DeviceState,
    /// Whether the devices are open: the user is in a voice room, the
    /// input meter is on, the microphone is tested, or the test sound
    /// plays.
    pub running: bool,
    /// Whether the push-to-talk key is held.
    pub talking: bool,
    /// Whether the input meter is on outside a voice room.
    pub monitoring: bool,
    /// Whether the microphone test is on: the user hears their own
    /// microphone ([`AudioControl::set_microphone_test`]). It stays on
    /// until it is turned off.
    pub microphone_test: bool,
    /// Whether the test sound plays right now
    /// ([`AudioControl::play_test_sound`]): from the moment the output
    /// device has it until it has ended.
    pub output_test: bool,
    /// How the user hears single members, by session and user id. Only
    /// what differs from [`UserAudio::default`] is held.
    pub users: Arc<BTreeMap<(SessionId, u64), UserAudio>>,
    /// How the user hears the sound of the stream a member shares, by
    /// session and user id of that member. Only what differs from
    /// [`UserAudio::default`] is held. It is apart from
    /// [`Self::users`]: muting what a member says leaves the film they
    /// show.
    pub streams: Arc<BTreeMap<(SessionId, u64), UserAudio>>,
    /// How the user hears the music a member shares
    /// ([`VideoControl::share_music`](crate::VideoControl::share_music)),
    /// by session and user id of that member. Only what differs from
    /// [`UserAudio::default`] is held. It is apart from
    /// [`Self::users`] and from [`Self::streams`]: music can be turned
    /// down under the voices, and muting a member leaves their music.
    pub music: Arc<BTreeMap<(SessionId, u64), UserAudio>>,
    /// Why nothing runs, if so.
    pub fault: Option<AudioFault>,
}

impl AudioState {
    /// How the user hears a member: what was set, or the default.
    #[must_use]
    pub fn user(&self, session: SessionId, user_id: u64) -> UserAudio {
        self.users
            .get(&(session, user_id))
            .copied()
            .unwrap_or_default()
    }

    /// How the user hears the sound of the stream a member shares: what
    /// was set, or the default.
    #[must_use]
    pub fn stream(&self, session: SessionId, user_id: u64) -> UserAudio {
        self.streams
            .get(&(session, user_id))
            .copied()
            .unwrap_or_default()
    }

    /// How the user hears the music a member shares: what was set, or
    /// the default.
    #[must_use]
    pub fn music(&self, session: SessionId, user_id: u64) -> UserAudio {
        self.music
            .get(&(session, user_id))
            .copied()
            .unwrap_or_default()
    }
}

/// What the input meter of the settings page shows. It is published at
/// most every [`LEVEL_INTERVAL`](crate::limits::LEVEL_INTERVAL), and only
/// while the devices run.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct AudioLevels {
    /// The level of the microphone as it would be sent: after the input
    /// volume, echo cancellation, noise suppression and automatic gain, as
    /// a position between 0 (-60 dB) and 1 (0 dB).
    /// [`AudioSettings::sensitivity`] is a position on the same scale.
    pub input: f32,
    /// Whether the input gate is open: the microphone would be sent now.
    pub gate_open: bool,
}

/// One source of the playback chain as a diagnostics view shows it: a
/// member's voice, or the sound of a stream the user watches.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlayedSource {
    /// The track of the source.
    pub track_id: u32,
    /// The member it belongs to, in the session that has the microphone;
    /// `None` when the room no longer lists the track.
    pub user_id: Option<u64>,
    /// Whether it is the sound of a stream; a voice otherwise.
    pub stream: bool,
    /// What its jitter buffer did since the source was made: frames
    /// played, rebuilt and concealed, packets that came too late, and how
    /// deep the buffer is right now.
    pub stats: SourceDiagnostics,
}

/// What the jitter buffers of the playback chain did, as the audio worker
/// last copied it ([`AudioControl::playout`]).
///
/// The worker copies it four times a second, and only while a diagnostics
/// view is on show
/// ([`DiagnosticsControl::set_on_show`](crate::DiagnosticsControl::set_on_show));
/// otherwise this is what it copied last, or empty.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Playout {
    /// The session whose room is played: the one that has the microphone.
    pub session: Option<SessionId>,
    /// The sources, voices first.
    pub sources: Vec<PlayedSource>,
    /// Sources beyond the 32 that have a row: they play all the same.
    pub unlisted: u32,
    /// How often the worker has copied the counters since the engine was
    /// made: it stands still while no diagnostics view is on show.
    pub copies: u64,
    /// What the devices lost since the engine was made: the speakers ran
    /// dry, or the microphone overran. Counted whether or not a
    /// diagnostics view is on show.
    pub dropouts: DeviceDropouts,
}

impl Playout {
    /// The source of a track.
    #[must_use]
    pub fn source(&self, track_id: u32) -> Option<&PlayedSource> {
        self.sources
            .iter()
            .find(|source| source.track_id == track_id)
    }
}

/// Why a setting was not taken.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum AudioError {
    /// The engine has no such session.
    #[error("there is no such session")]
    NoSuchSession,
    /// The value is not a number.
    #[error("the value is not a number")]
    NotANumber,
    /// As many members have a volume or a local mute as the engine keeps
    /// ([`MAX_USER_AUDIO_ENTRIES`](crate::limits::MAX_USER_AUDIO_ENTRIES)).
    #[error("too many members have a volume or a mute of their own")]
    TooManyUsers,
}

/// The handle to the audio of an engine: devices, settings, push-to-talk,
/// the volumes of members and the input meter. Cloning it is cheap.
///
/// Nothing here waits: a setter writes what is wanted and returns, and the
/// state says when the devices followed.
#[derive(Clone)]
pub struct AudioControl {
    engine: Arc<Shared>,
    state: watch::Receiver<Arc<AudioState>>,
    levels: watch::Receiver<AudioLevels>,
}

impl core::fmt::Debug for AudioControl {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("AudioControl").finish_non_exhaustive()
    }
}

impl AudioControl {
    pub(crate) fn new(engine: Arc<Shared>) -> Self {
        let state = engine.audio.state();
        let levels = engine.audio.levels();
        // The first use of the engine's audio: the devices are listed.
        engine.audio.wake();
        Self {
            engine,
            state,
            levels,
        }
    }

    /// The audio right now.
    #[must_use]
    pub fn state(&self) -> Arc<AudioState> {
        Arc::clone(&self.state.borrow())
    }

    /// Waits for a state newer than the last one this handle returned
    /// from here.
    pub async fn changed(&mut self) -> Arc<AudioState> {
        // The engine keeps the sender alive; if it did not, the state it
        // has is the last there will be.
        let _ = self.state.changed().await;
        Arc::clone(&self.state.borrow_and_update())
    }

    /// Waits until the state satisfies `wanted` and returns it.
    pub async fn wait_for(
        &mut self,
        mut wanted: impl FnMut(&AudioState) -> bool,
    ) -> Arc<AudioState> {
        loop {
            {
                let state = self.state.borrow_and_update();
                if wanted(&state) {
                    return Arc::clone(&state);
                }
            }
            if self.state.changed().await.is_err() {
                return Arc::clone(&self.state.borrow());
            }
        }
    }

    /// The input meter right now.
    #[must_use]
    pub fn levels(&self) -> AudioLevels {
        *self.levels.borrow()
    }

    /// What the jitter buffers of the playback chain did, per source: for
    /// a diagnostics view, which reads it about once a second while it is
    /// on show ([`Playout`]). Reading copies what the audio worker
    /// published last and never waits for it.
    #[must_use]
    pub fn playout(&self) -> Playout {
        self.engine.audio.playout()
    }

    /// Waits for the input meter to change. It changes at most every
    /// [`LEVEL_INTERVAL`](crate::limits::LEVEL_INTERVAL).
    pub async fn levels_changed(&mut self) -> AudioLevels {
        let _ = self.levels.changed().await;
        *self.levels.borrow_and_update()
    }

    /// Sets the settings. Numbers are brought into their ranges; one that
    /// is not a number keeps what was set. What the client database has a
    /// column for is written to it, a moment later.
    pub fn set_settings(&self, settings: AudioSettings) {
        if self.engine.audio.set_settings(settings) {
            self.persist();
        }
    }

    /// Changes the settings in place: reads them, lets `change` edit them
    /// and sets them.
    pub fn update_settings(&self, change: impl FnOnce(&mut AudioSettings)) {
        let mut settings = self.state().settings;
        change(&mut settings);
        self.set_settings(settings);
    }

    /// Chooses the microphone. A device that is not there, or does not
    /// open, falls back to the default one and says so in
    /// [`DeviceState::problem`].
    pub fn set_input_device(&self, choice: DeviceChoice) {
        self.set_device(Direction::Capture, choice);
    }

    /// Chooses the speakers or headphones; see
    /// [`AudioControl::set_input_device`].
    pub fn set_output_device(&self, choice: DeviceChoice) {
        self.set_device(Direction::Playback, choice);
    }

    fn set_device(&self, direction: Direction, choice: DeviceChoice) {
        let wish = match choice {
            DeviceChoice::Default => Wish::Default,
            DeviceChoice::Specific(id) => Wish::Device(id),
        };
        if self.engine.audio.set_device(direction, wish) {
            self.persist();
        }
    }

    /// Reads the lists of devices again. While the devices run this
    /// happens by itself.
    pub fn refresh_devices(&self) {
        self.engine.audio.refresh_devices();
    }

    /// Push-to-talk: the key went down or up. The key itself, and how long
    /// the microphone stays open after it is released, are the shell's.
    /// With voice activity as the input mode this changes nothing.
    pub fn set_talking(&self, talking: bool) {
        self.engine.audio.set_talking(talking);
    }

    /// Turns the input meter on outside a voice room: the settings page is
    /// open. The microphone is opened for it; nothing is sent.
    pub fn set_monitoring(&self, monitoring: bool) {
        self.engine.audio.set_monitoring(monitoring);
    }

    /// The microphone test of the settings page: while it is on the user
    /// hears their own microphone on the output device that is chosen, at
    /// the output volume, as a room would hear it: after the input volume,
    /// echo cancellation, noise suppression, automatic gain, the gate and
    /// the codec, each as it is set. With push-to-talk the key is not
    /// asked for: the test is about the microphone.
    ///
    /// The devices are opened for it when they are not open. A voice room
    /// is not in its way: the room hears the user as before, and the test
    /// goes on when a room is joined or left. It ends when it is turned
    /// off; a caller turns it off when its page is left.
    pub fn set_microphone_test(&self, testing: bool) {
        self.engine.audio.set_microphone_test(testing);
    }

    /// Plays the test sound of the settings page once: two notes of
    /// together [`TEST_SOUND`](crate::limits::TEST_SOUND), on the output
    /// device that is chosen, at the output volume. The output device is
    /// opened for it when it is not open, and closed after it when nothing
    /// else needs it; the microphone is not opened for it.
    /// [`AudioState::output_test`] says while it plays; an
    /// output that does not open says so in [`DeviceState::problem`], and
    /// nothing is played. A sound asked for while one plays starts it
    /// over.
    pub fn play_test_sound(&self) {
        self.engine.audio.play_test_sound();
    }

    /// Sets the volume of one member of one server, between 0 and
    /// [`MAX_VOLUME`].
    ///
    /// # Errors
    ///
    /// An [`AudioError`]; nothing changed.
    pub fn set_user_volume(
        &self,
        session: SessionId,
        user_id: u64,
        volume: f32,
    ) -> Result<(), AudioError> {
        if volume.is_nan() {
            return Err(AudioError::NotANumber);
        }
        self.set_user(session, user_id, |user| {
            user.volume = volume.clamp(0.0, MAX_VOLUME);
        })
    }

    /// Mutes one member of one server for this user only, or ends that.
    /// What a muted member sends is not decoded.
    ///
    /// # Errors
    ///
    /// An [`AudioError`]; nothing changed.
    pub fn set_user_muted(
        &self,
        session: SessionId,
        user_id: u64,
        muted: bool,
    ) -> Result<(), AudioError> {
        self.set_user(session, user_id, |user| user.muted = muted)
    }

    fn set_user(
        &self,
        session: SessionId,
        user_id: u64,
        change: impl FnOnce(&mut UserAudio),
    ) -> Result<(), AudioError> {
        if !self.engine.has_session(session) {
            return Err(AudioError::NoSuchSession);
        }
        self.engine.audio.set_user(session, user_id, change)
    }

    /// Sets the volume of the sound of the stream one member of one
    /// server shares, between 0 and [`MAX_VOLUME`]: the sound of a shared
    /// screen or window, which is played while the user watches the
    /// stream ([`VideoControl::watch`](crate::VideoControl::watch)). It
    /// multiplies with the output volume, and is apart from the volume of
    /// the member's voice. It is kept for as long as the session lasts,
    /// whether or not the member shares anything right now.
    ///
    /// # Errors
    ///
    /// An [`AudioError`]; nothing changed.
    pub fn set_stream_volume(
        &self,
        session: SessionId,
        user_id: u64,
        volume: f32,
    ) -> Result<(), AudioError> {
        if volume.is_nan() {
            return Err(AudioError::NotANumber);
        }
        self.set_stream(session, user_id, |stream| {
            stream.volume = volume.clamp(0.0, MAX_VOLUME);
        })
    }

    /// Mutes the sound of the stream one member shares for this user
    /// only, or ends that. The sound of a muted stream is not decoded;
    /// while the pictures of the stream are off as well
    /// ([`VideoControl::set_pictures`](crate::VideoControl::set_pictures))
    /// the server is not asked for it at all.
    ///
    /// # Errors
    ///
    /// An [`AudioError`]; nothing changed.
    pub fn set_stream_muted(
        &self,
        session: SessionId,
        user_id: u64,
        muted: bool,
    ) -> Result<(), AudioError> {
        self.set_stream(session, user_id, |stream| stream.muted = muted)
    }

    fn set_stream(
        &self,
        session: SessionId,
        user_id: u64,
        change: impl FnOnce(&mut UserAudio),
    ) -> Result<(), AudioError> {
        if !self.engine.has_session(session) {
            return Err(AudioError::NoSuchSession);
        }
        self.engine.audio.set_stream(session, user_id, change)
    }

    /// Sets the volume of the music one member of one server shares into
    /// the room, between 0 and [`MAX_VOLUME`]. It multiplies with the
    /// output volume, and is apart from the volume of the member's voice
    /// and of the sound of their screen. It is kept for as long as the
    /// session lasts, whether or not the member shares music right now.
    ///
    /// # Errors
    ///
    /// An [`AudioError`]; nothing changed.
    pub fn set_music_volume(
        &self,
        session: SessionId,
        user_id: u64,
        volume: f32,
    ) -> Result<(), AudioError> {
        if volume.is_nan() {
            return Err(AudioError::NotANumber);
        }
        self.set_music(session, user_id, |music| {
            music.volume = volume.clamp(0.0, MAX_VOLUME);
        })
    }

    /// Mutes the music one member shares for this user only, or ends
    /// that. Muted music is not decoded. The member's voice is not
    /// touched.
    ///
    /// # Errors
    ///
    /// An [`AudioError`]; nothing changed.
    pub fn set_music_muted(
        &self,
        session: SessionId,
        user_id: u64,
        muted: bool,
    ) -> Result<(), AudioError> {
        self.set_music(session, user_id, |music| music.muted = muted)
    }

    fn set_music(
        &self,
        session: SessionId,
        user_id: u64,
        change: impl FnOnce(&mut UserAudio),
    ) -> Result<(), AudioError> {
        if !self.engine.has_session(session) {
            return Err(AudioError::NoSuchSession);
        }
        self.engine.audio.set_music(session, user_id, change)
    }

    /// Writes the settings to the client database, once for all the
    /// changes of [`SETTINGS_PERSIST_DELAY`]: a slider that is dragged is
    /// one write.
    fn persist(&self) {
        if !self.engine.audio.begin_persist() {
            // A write is on its way and will take the newest values.
            return;
        }
        let engine = Arc::clone(&self.engine);
        self.engine.runtime.spawn(async move {
            tokio::time::sleep(SETTINGS_PERSIST_DELAY).await;
            write_unsaved(&engine).await;
        });
    }
}

/// Writes what the client database does not have yet of the audio
/// settings. The engine does it as it closes, too: a change made right
/// before the program ends is kept.
pub(crate) async fn write_unsaved(engine: &Arc<Shared>) {
    let audio = Arc::clone(engine);
    let written = engine
        .with_store(move |store, _| {
            // Read while the store is held: of two writes, the one that
            // comes second carries the newer settings.
            let Some((settings, input, output)) = audio.audio.take_unsaved() else {
                return Ok(());
            };
            let mut voice = store.voice_settings()?;
            settings.to_store(&mut voice);
            voice.input_device = input;
            voice.output_device = output;
            store.set_voice_settings(&voice)
        })
        .await;
    if let Some(Err(error)) = written {
        tracing::warn!(%error, "the audio settings were not written");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_settings_of_the_database_map_to_positions_and_back() {
        let mut voice = VoiceSettings {
            sensitivity_db: -30,
            output_volume: 150,
            noise_suppression: false,
            echo_cancellation: true,
            automatic_gain: true,
            input_mode: InputMode::PushToTalk,
            ..VoiceSettings::default()
        };
        let settings = AudioSettings::from_store(&voice);
        assert_eq!(settings.input_mode, InputMode::PushToTalk);
        assert!((settings.sensitivity - 0.5).abs() < 1e-6);
        assert!(!settings.noise_suppression);
        assert!(settings.echo_cancellation && settings.automatic_gain);
        assert!((settings.output_volume - 1.5).abs() < 1e-6);
        assert!((settings.input_volume - 1.0).abs() < 1e-6);

        let changed = AudioSettings {
            sensitivity: 0.25,
            output_volume: 0.8,
            input_mode: InputMode::VoiceActivity,
            noise_suppression: true,
            echo_cancellation: false,
            ..settings
        };
        changed.to_store(&mut voice);
        assert_eq!(voice.sensitivity_db, -45);
        assert_eq!(voice.output_volume, 80);
        assert_eq!(voice.input_mode, InputMode::VoiceActivity);
        assert!(voice.noise_suppression);
        assert!(!voice.echo_cancellation && voice.automatic_gain);
        // A new installation has both off.
        let fresh = AudioSettings::default();
        assert!(!fresh.echo_cancellation && !fresh.automatic_gain);
        // Every value of the row comes back as it was.
        for db in -60..=0 {
            voice.sensitivity_db = db;
            AudioSettings::from_store(&voice).to_store(&mut voice);
            assert_eq!(voice.sensitivity_db, db);
        }
        for percent in 0..=200 {
            voice.output_volume = percent;
            AudioSettings::from_store(&voice).to_store(&mut voice);
            assert_eq!(voice.output_volume, percent);
        }
    }

    #[test]
    fn numbers_are_brought_into_their_ranges() {
        let previous = AudioSettings {
            sensitivity: 0.3,
            input_volume: 1.2,
            output_volume: 0.7,
            ..AudioSettings::default()
        };
        let wild = AudioSettings {
            sensitivity: 4.0,
            input_volume: f32::NAN,
            output_volume: -1.0,
            ..previous
        };
        let sane = wild.sanitized(&previous);
        assert_eq!(
            (sane.sensitivity, sane.input_volume, sane.output_volume),
            (1.0, 1.2, 0.0)
        );
        let loud = AudioSettings {
            input_volume: f32::INFINITY,
            ..previous
        };
        assert_eq!(loud.sanitized(&previous).input_volume, MAX_VOLUME);
    }
}
