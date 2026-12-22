//! The system as a test plays it: the services of a client started with
//! `--mcp` (feature `mcp`).
//!
//! A client a test drives runs beside a person at work on the same
//! machine. So it must not write that person's clipboard, open a file
//! dialog on their screen, start their file manager, show a notification
//! or come to the front. [`Driven`] takes the place of those services:
//! what the client asks of them is remembered, and the test reads it
//! (`app_state`, under `system`) and plays the system's part
//! (`system_answer_dialog`).
//!
//! | The client | With `--mcp` |
//! |---|---|
//! | copies a text | [`Driven`] keeps it: `system.clipboard`, and counts the copies: `system.copies` |
//! | asks for a file | the answer the test queued for that dialog, or "cancelled"; listed in `system.dialogs` |
//! | opens a folder | nothing is started; listed in `system.opened_folders` |
//! | shows a notification | nothing is shown; listed in `system.notifications` |
//! | brings its window to the front | the window is shown where it is and is not activated; counted in `system.window.activations_asked` |
//! | hides the pointer of the mouse | the pointer of the machine is left alone; what was asked last is told in `system.window.pointer_hidden` |
//! | makes or asks a passkey or a hardware key | answered in memory by [`DrivenAuthenticator`]: the passkey dialog of the system is never opened. The test plays the user and the key (`system_authenticator`) and reads what was asked: `system.authenticator` |
//! | watches the keyboard for the global shortcuts | no key of the machine is read: the keys are its user's |
//! | plays an interface sound | nothing is played |
//! | changes the autostart entry or the handler of `parties://` links | refused: the registry of the user is left alone |
//! | asks whether somebody looks at its window | what the test said (`system_attend`), since the window never has the focus; told in `system.window.attended` |
//! | opens a microphone or speakers (`--audio none`) | virtual ones ([`Driven::with_devices`]): the test speaks into the microphone and measures what the speakers were handed (`system_sound`) |
//! | captures what the machine plays, for a share's sound or for music (`--video none`) | a tone of 440 Hz on the left and 1,000 Hz on the right; the test makes the capture fail or end (`system_sound`) |
//!
//! `system.devices` says what the client runs on: `audio` is `virtual`
//! and `video` is `synthetic` for a client that was started with
//! `--audio none --video none`, and anything else is a client that may
//! open a device of the machine, which a test refuses to drive.
//!
//! `system.window` also says where the window is on the screen and
//! whether it is in front, which a test checks to know that it stayed
//! where the person at the machine does not work. A client that was told
//! where to be (`--position`, not on the main monitor) is also kept off
//! the main monitor by the platform, whatever is done to its windows:
//! `system.window.fence` says how many `windows` the fence is around and
//! counts what it took (`refused`: changes of a window's place that did
//! not happen; `breaches`: windows that were seen on the main monitor and
//! sent back). A test treats a refusal or a breach as a mistake of its
//! own.
//!
//! `system.window.place` and `size` are what the toolkit reports: the
//! place it asked for, which is not where the window is when the system
//! or the fence refused the move, and the size in logical pixels. Where
//! the windows really are is under `system.window.fence.showing`, read
//! from the system.
//!
//! Pasting needs nothing here: the toolkit's own MCP input pastes a text
//! the test gives, and refuses the key chord that would read the real
//! clipboard.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use parties_audio::device::virtual_device::VirtualBackend;
use parties_core::VideoHost;
use parties_ui::live::authenticator::{
    Answer, AskCredential, Attachment, Authenticator, AuthenticatorError, FakeAuthenticator,
    FakeCall, Made, NewCredential,
};
use parties_ui::mcp::{HostTool, McpOptions};
use parties_video::stream_audio::{StreamAudioError, SyntheticStreamAudio, SyntheticTone};
use serde_json::{Value, json};

use crate::os::{NoCues, Unsupported};
use crate::platform::{AudioChoice, VideoChoice};
use crate::services::{
    Autostart, Clipboard, CueSink, FileDialogs, FileManager, LinkHandler, Notification, Notifier,
    ServiceError, Services, WindowControl,
};
use crate::shell::Setup;

/// The most answers to dialogs that wait to be asked for.
pub const MAX_ANSWERS: usize = 64;
/// The most of each kind of thing that is remembered; the oldest go first.
pub const MAX_RECORDS: usize = 256;

/// The file dialogs of the client, as `system_answer_dialog` names them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dialog {
    /// A key file to restore from.
    OpenKeyFile,
    /// Where the recovery phrase is saved.
    SaveRecoveryPhrase,
    /// A picture for the profile or a party.
    OpenPicture,
    /// Files to attach to a message.
    OpenAttachments,
    /// Where a download is saved.
    SaveDownload,
}

impl Dialog {
    /// Every dialog.
    pub const ALL: [Self; 5] = [
        Self::OpenKeyFile,
        Self::SaveRecoveryPhrase,
        Self::OpenPicture,
        Self::OpenAttachments,
        Self::SaveDownload,
    ];

    /// Its name in the tools.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::OpenKeyFile => "open_key_file",
            Self::SaveRecoveryPhrase => "save_recovery_phrase",
            Self::OpenPicture => "open_picture",
            Self::OpenAttachments => "open_attachments",
            Self::SaveDownload => "save_download",
        }
    }

    fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|dialog| dialog.name() == name)
    }
}

/// A dialog the client asked for.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Asked {
    dialog: Dialog,
    /// The file name it suggested, for a dialog that saves.
    suggested: Option<String>,
    /// What it was answered with; nothing is a dialog the user closed.
    answer: Vec<PathBuf>,
}

#[derive(Debug, Default)]
struct Record {
    /// Where the window is and how large, in physical pixels, once the
    /// toolkit said so.
    place: Option<(i32, i32)>,
    size: Option<(u32, u32)>,
    clipboard: Option<String>,
    /// How often a text was copied: the same text copied again is a copy
    /// too.
    copies: u64,
    answers: VecDeque<(Dialog, Vec<PathBuf>)>,
    asked: VecDeque<Asked>,
    folders: VecDeque<PathBuf>,
    notifications: VecDeque<Notification>,
}

/// A credential of the [`DrivenAuthenticator`]: `seed` is all its secret
/// depends on, so a test that puts the same credential on the
/// authenticator of another client gets the same identity there.
#[derive(Clone, Debug, PartialEq, Eq)]
struct DrivenCredential {
    id: Vec<u8>,
    seed: u8,
    /// On a hardware key, apart from the device.
    roaming: bool,
}

#[derive(Debug)]
struct KeysScript {
    credentials: Vec<DrivenCredential>,
    /// The seed of the credential that is made next.
    next_seed: u8,
    /// How many credentials were made so far.
    made: u8,
}

/// The passkeys and the hardware keys of a driven client: a
/// [`FakeAuthenticator`], which keeps credentials in memory and opens
/// nothing, with what a test needs to play the user and the key
/// (`system_authenticator`) and to read what the client asked
/// (`system.authenticator` of `app_state`).
///
/// A credential the fake makes has an id and a secret that depend only on
/// how many it made, so two clients of one run would make the same
/// identity. Here a new credential gets its secret from a seed instead:
/// the next of a row that starts at a number of the process, or at what
/// the test said (`next_seed`).
pub struct DrivenAuthenticator {
    fake: FakeAuthenticator,
    script: Mutex<KeysScript>,
}

impl core::fmt::Debug for DrivenAuthenticator {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter
            .debug_struct("DrivenAuthenticator")
            .field("script", &self.script)
            .finish_non_exhaustive()
    }
}

impl Default for DrivenAuthenticator {
    fn default() -> Self {
        // 1 to 250: two clients of one run rarely start at the same seed,
        // and a test that needs to be sure says the seed.
        let start = u8::try_from(std::process::id() % 250).unwrap_or(0) + 1;
        Self::starting_at(start)
    }
}

/// The failures a test can script, as `system_authenticator` names them.
const KEY_FAILURES: [(&str, AuthenticatorError); 11] = [
    ("unavailable", AuthenticatorError::Unavailable),
    ("no_prf", AuthenticatorError::NoPrf),
    ("unsupported", AuthenticatorError::Unsupported),
    ("cancelled", AuthenticatorError::Cancelled),
    ("no_authenticator", AuthenticatorError::NoAuthenticator),
    ("no_credential", AuthenticatorError::NoCredential),
    ("exists", AuthenticatorError::Exists),
    ("full", AuthenticatorError::Full),
    ("timeout", AuthenticatorError::Timeout),
    ("pin_invalid", AuthenticatorError::PinInvalid),
    ("pin_blocked", AuthenticatorError::PinBlocked),
];

/// The failure a test names: one of [`KEY_FAILURES`], `too_old` (with
/// `version`) or `failed` (with `code`).
fn key_failure(args: &Value) -> Option<AuthenticatorError> {
    let number = |name: &str| {
        args.get(name)
            .and_then(Value::as_u64)
            .and_then(|number| u32::try_from(number).ok())
            .unwrap_or_default()
    };
    match args.get("error").and_then(Value::as_str)? {
        "too_old" => Some(AuthenticatorError::TooOld {
            version: number("version"),
        }),
        "failed" => Some(AuthenticatorError::Failed {
            code: number("code"),
        }),
        name => KEY_FAILURES
            .iter()
            .find(|(known, _)| *known == name)
            .map(|(_, error)| *error),
    }
}

fn hex(bytes: &[u8]) -> String {
    use core::fmt::Write as _;
    bytes.iter().fold(String::new(), |mut text, byte| {
        let _ = write!(text, "{byte:02x}");
        text
    })
}

/// The bytes of an id given in hexadecimal: 1 to 64 of them.
fn unhex(text: &str) -> Option<Vec<u8>> {
    if text.is_empty() || text.len() > 128 || !text.len().is_multiple_of(2) || !text.is_ascii() {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&text[at..at + 2], 16).ok())
        .collect()
}

const fn attachment_name(attachment: Attachment) -> &'static str {
    match attachment {
        Attachment::Any => "any",
        Attachment::CrossPlatform => "cross_platform",
    }
}

impl DrivenAuthenticator {
    /// An authenticator without a credential, whose first new credential
    /// has the secret of `seed`.
    #[must_use]
    pub fn starting_at(seed: u8) -> Self {
        Self {
            fake: FakeAuthenticator::new(),
            script: Mutex::new(KeysScript {
                credentials: Vec::new(),
                next_seed: seed,
                made: 0,
            }),
        }
    }

    fn script(&self) -> MutexGuard<'_, KeysScript> {
        self.script.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Puts a credential on the authenticator, as one made earlier or on
    /// another device. One with the same id is replaced.
    fn put(&self, id: &[u8], seed: u8, roaming: bool) {
        let mut script = self.script();
        self.fake.delete(id);
        script.credentials.retain(|credential| credential.id != id);
        let _same = self.fake.clone().with_credential(id, seed, roaming);
        script.credentials.push(DrivenCredential {
            id: id.to_vec(),
            seed,
            roaming,
        });
    }

    /// Takes a credential off the authenticator; whether it was there.
    fn remove(&self, id: &[u8]) -> bool {
        let mut script = self.script();
        self.fake.delete(id);
        let before = script.credentials.len();
        script.credentials.retain(|credential| credential.id != id);
        script.credentials.len() < before
    }

    /// What the authenticator holds and was asked, for `app_state`.
    /// `driven` is what a test reads to know that no request of this
    /// client reaches the passkeys of the system.
    #[must_use]
    pub fn state(&self) -> Value {
        let script = self.script();
        let calls = self.fake.calls();
        let skipped = calls.len().saturating_sub(MAX_RECORDS);
        json!({
            "driven": true,
            "credentials": script.credentials.iter().map(|credential| json!({
                "id": hex(&credential.id),
                "seed": credential.seed,
                "roaming": credential.roaming,
            })).collect::<Vec<_>>(),
            "next_seed": script.next_seed,
            "waiting": self.fake.is_waiting(),
            "calls_total": calls.len(),
            "calls": calls.iter().skip(skipped).map(|call| match call {
                FakeCall::Make(request) => json!({
                    "call": "make",
                    "attachment": attachment_name(request.attachment),
                    "user_name": request.user_name,
                    "exclude": request.exclude.iter().map(|id| hex(id)).collect::<Vec<_>>(),
                }),
                FakeCall::Ask(request) => json!({
                    "call": "ask",
                    "attachment": attachment_name(request.attachment),
                    "credential": request.credential.as_deref().map(hex),
                }),
                FakeCall::Cancel => json!({ "call": "cancel" }),
            }).collect::<Vec<_>>(),
        })
    }

    /// One step of a test's script (`system_authenticator`).
    fn run(&self, args: &Value) -> Result<Value, String> {
        let id = || {
            args.get("id")
                .and_then(Value::as_str)
                .and_then(unhex)
                .ok_or("id is 1 to 64 bytes in hexadecimal")
        };
        let on = || {
            args.get("on")
                .and_then(Value::as_bool)
                .ok_or("on is true or false")
        };
        let seed = || {
            args.get("seed")
                .and_then(Value::as_u64)
                .and_then(|seed| u8::try_from(seed).ok())
                .ok_or("seed is 0 to 255")
        };
        let failure = || {
            key_failure(args).ok_or_else(|| {
                let names: Vec<&str> = KEY_FAILURES.iter().map(|(name, _)| *name).collect();
                format!("error is one of {}, too_old, failed", names.join(", "))
            })
        };
        match args.get("action").and_then(Value::as_str) {
            Some("fail_next") => self.fake.fail_next(failure()?),
            Some("fail_next_ask") => self.fake.fail_next_ask(failure()?),
            Some("no_prf") => self.fake.set_no_prf(on()?),
            Some("waits") => self.fake.set_waits(on()?),
            Some("choose") => self.fake.choose(&id()?),
            Some("next_seed") => self.script().next_seed = seed()?,
            Some("add_credential") => {
                let roaming = args
                    .get("roaming")
                    .and_then(Value::as_bool)
                    .ok_or("roaming is true (a hardware key) or false (a passkey)")?;
                let id = id()?;
                // The fake refuses nothing here, so the bound is kept here.
                let script = self.script();
                let known = script.credentials.iter().any(|known| known.id == id);
                if !known && script.credentials.len() >= MAX_KEY_CREDENTIALS {
                    return Err(format!(
                        "the authenticator holds {MAX_KEY_CREDENTIALS} credentials already"
                    ));
                }
                drop(script);
                self.put(&id, seed()?, roaming);
            }
            Some("delete_credential") => {
                if !self.remove(&id()?) {
                    return Err("the authenticator has no credential of this id".to_owned());
                }
            }
            _ => {
                return Err(
                    "action is one of fail_next, fail_next_ask, no_prf, waits, choose, \
                            next_seed, add_credential, delete_credential"
                        .to_owned(),
                );
            }
        }
        Ok(self.state())
    }
}

/// The most credentials a test puts on the driven authenticator.
pub const MAX_KEY_CREDENTIALS: usize = 16;

impl Authenticator for DrivenAuthenticator {
    fn make(&self, request: &NewCredential) -> Result<Made, AuthenticatorError> {
        // The script is not locked while the fake works: a request that
        // waits (`waits`) is ended by `cancel` from another thread.
        let made = self.fake.make(request)?;
        let roaming = request.attachment == Attachment::CrossPlatform;
        let (id, seed) = {
            let mut script = self.script();
            let seed = script.next_seed;
            script.next_seed = seed.wrapping_add(1);
            script.made = script.made.wrapping_add(1);
            (vec![0xD0, seed, script.made, u8::from(roaming)], seed)
        };
        // The credential of the fake gives way to one with this seed.
        self.fake.delete(&made.credential_id);
        self.put(&id, seed, roaming);
        Ok(Made { credential_id: id })
    }

    fn ask(&self, request: &AskCredential) -> Result<Answer, AuthenticatorError> {
        self.fake.ask(request)
    }

    fn cancel(&self) {
        self.fake.cancel();
    }
}

/// What a driven client has in place of the devices of the machine.
#[derive(Clone, Debug)]
struct Devices {
    /// What the audio is: `virtual`, or the machine's (`system`,
    /// `speakers`).
    audio: &'static str,
    /// What the video is: `synthetic`, or the machine's (`system`).
    video: &'static str,
    /// The virtual microphone and speakers, when the audio is virtual.
    sound: Option<VirtualBackend>,
    /// The capture of what "the machine plays", when the video is
    /// synthetic.
    capture: Option<SyntheticStreamAudio>,
}

/// The rate the virtual devices run at.
const SOUND_RATE: f64 = 48_000.0;
/// The loudest a test speaks into the virtual microphone, and the
/// longest, in milliseconds.
const MAX_SPOKEN_AMPLITUDE: f64 = 0.9;
const MAX_SPOKEN_MS: u64 = 10_000;
/// The frequencies a test may speak at and ask about, in Hz.
const TONE_RANGE: core::ops::RangeInclusive<f64> = 50.0..=8_000.0;

/// The amplitude of the component of `hz` in one channel of what was
/// played: interleaved stereo at 48 kHz. It is the correlation with a
/// sine and a cosine of that frequency over all of it: a tone that runs
/// through all of it gives its amplitude, one that runs through half of
/// it gives half, and nothing at all gives 0. Samples are not compared: a
/// lossy codec, a jitter buffer and two clocks lie between a microphone
/// and the speakers at the other end, and what survives them is the
/// energy at the frequency that was sent.
#[must_use]
pub fn tone_amplitude(stereo: &[f32], channel: usize, hz: f64) -> f64 {
    let frames = stereo.len() / 2;
    if frames == 0 || channel > 1 {
        return 0.0;
    }
    let (mut sine, mut cosine) = (0.0_f64, 0.0_f64);
    for (index, frame) in stereo.chunks_exact(2).enumerate() {
        let phase = core::f64::consts::TAU * hz * index as f64 / SOUND_RATE;
        let sample = f64::from(frame[channel]);
        sine += sample * phase.sin();
        cosine += sample * phase.cos();
    }
    2.0 * sine.hypot(cosine) / frames as f64
}

impl Devices {
    fn state(&self) -> Value {
        json!({
            "audio": self.audio,
            "video": self.video,
            "capture": self.capture.as_ref().map(|capture| json!({
                "started": capture.started(),
                "running": capture.running(),
                "scope": capture.last_scope().map(|scope| format!("{scope:?}")),
            })),
        })
    }

    /// One step of a test with the sound of the client (`system_sound`).
    fn run(&self, args: &Value) -> Result<Value, String> {
        let hz = |name: &str| {
            args.get(name)
                .and_then(Value::as_f64)
                .filter(|hz| TONE_RANGE.contains(hz))
                .ok_or_else(|| format!("{name} is a frequency of 50 to 8000 Hz"))
        };
        let sound = || {
            self.sound
                .as_ref()
                .ok_or("this client runs on the audio devices of the machine: nothing of them is played with")
        };
        let capture = || {
            self.capture.as_ref().ok_or(
                "this client captures the sound of the machine: nothing of it is played with",
            )
        };
        match args.get("action").and_then(Value::as_str) {
            Some("listen") => {
                // What was played so far is forgotten: the next `heard`
                // is about what comes from here on.
                let dropped = sound()?.take_played().len() / 2;
                Ok(json!({ "forgotten_ms": dropped as f64 * 1000.0 / SOUND_RATE }))
            }
            Some("heard") => {
                let played = sound()?.take_played();
                let peak = played
                    .iter()
                    .fold(0.0_f32, |peak, sample| peak.max(sample.abs()));
                let mut answer = json!({
                    "ms": (played.len() / 2) as f64 * 1000.0 / SOUND_RATE,
                    "peak": peak,
                });
                if args.get("hz").is_some() {
                    let hz = hz("hz")?;
                    answer["left"] = json!(tone_amplitude(&played, 0, hz));
                    answer["right"] = json!(tone_amplitude(&played, 1, hz));
                }
                Ok(answer)
            }
            Some("speak") => {
                let hz = hz("hz")?;
                let ms = args
                    .get("ms")
                    .and_then(Value::as_u64)
                    .filter(|ms| (1..=MAX_SPOKEN_MS).contains(ms))
                    .ok_or("ms is 1 to 10000")?;
                let amplitude = args
                    .get("amplitude")
                    .and_then(Value::as_f64)
                    .unwrap_or(0.3)
                    .clamp(0.0, MAX_SPOKEN_AMPLITUDE);
                let samples: Vec<f32> = (0..ms * 48)
                    .map(|index| {
                        (amplitude
                            * (core::f64::consts::TAU * hz * index as f64 / SOUND_RATE).sin())
                            as f32
                    })
                    .collect();
                let taken = sound()?.feed_capture(&samples);
                Ok(json!({ "spoken_ms": taken as f64 * 1000.0 / SOUND_RATE }))
            }
            Some("capture_fails") => {
                let on = args
                    .get("on")
                    .and_then(Value::as_bool)
                    .ok_or("on is true or false")?;
                capture()?.set_failing(on.then_some(StreamAudioError::Unsupported));
                Ok(self.state())
            }
            Some("capture_ends") => {
                capture()?.end_running();
                Ok(self.state())
            }
            _ => {
                Err("action is one of listen, heard, speak, capture_fails, capture_ends".to_owned())
            }
        }
    }
}

/// Keeps `records` within [`MAX_RECORDS`] after `record` was added.
fn remember<T>(records: &mut VecDeque<T>, record: T) {
    if records.len() >= MAX_RECORDS {
        records.pop_front();
    }
    records.push_back(record);
}

/// What the platform's fence around the main monitor is around and had
/// to do so far, for a driven client.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Fence {
    /// The windows it is around now.
    pub windows: u32,
    /// Where those of them that show are, as the system says it: left,
    /// top, width and height in physical pixels of the screen.
    pub showing: Vec<[i32; 4]>,
    /// Changes of a window's place it refused.
    pub refused: u32,
    /// Windows that were seen on the main monitor and sent back.
    pub breaches: u32,
}

/// Reads the fence of the platform; `None` without a fence.
pub type FenceCounts = Arc<dyn Fn() -> Option<Fence> + Send + Sync>;

/// The services a driven client uses in place of the system's.
#[derive(Default)]
pub struct Driven {
    record: Mutex<Record>,
    activations_asked: AtomicU64,
    /// Whether the test says that somebody looks at the window
    /// (`system_attend`).
    attended: AtomicBool,
    /// Whether the client last asked for the pointer to be hidden.
    pointer_hidden: AtomicBool,
    /// The counts of the fence, once the platform put one up.
    fence: OnceLock<FenceCounts>,
    /// The passkeys and the hardware keys of the client.
    authenticator: Arc<DrivenAuthenticator>,
    /// What the client has in place of the devices of the machine, once
    /// it is known what it runs on ([`Driven::with_devices`]).
    devices: Arc<OnceLock<Devices>>,
}

impl core::fmt::Debug for Driven {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter
            .debug_struct("Driven")
            .field("record", &self.record)
            .field("activations_asked", &self.activations_asked)
            .field("attended", &self.attended)
            .field("pointer_hidden", &self.pointer_hidden)
            .field("fenced", &self.fence.get().is_some())
            .finish()
    }
}

impl Driven {
    fn record(&self) -> MutexGuard<'_, Record> {
        self.record.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Queues what the next `dialog` is answered with; no path is a
    /// dialog the user closes. Returns whether there was room.
    pub fn answer(&self, dialog: Dialog, paths: Vec<PathBuf>) -> bool {
        let mut record = self.record();
        if record.answers.len() >= MAX_ANSWERS {
            return false;
        }
        record.answers.push_back((dialog, paths));
        true
    }

    /// The window moved: its top left corner in physical pixels of the
    /// screen.
    pub fn window_moved(&self, x: i32, y: i32) {
        self.record().place = Some((x, y));
    }

    /// The window changed its size, in physical pixels.
    pub fn window_resized(&self, width: u32, height: u32) {
        self.record().size = Some((width, height));
    }

    /// The platform keeps the windows off the main monitor from now on,
    /// and `counts` tells what that took. The first fence stays.
    pub fn set_fence(&self, counts: FenceCounts) {
        // A second fence is not put up: the first one is still there.
        let _ = self.fence.set(counts);
    }

    /// Gives a client that was told to leave the devices of the machine
    /// alone devices a test plays, and notes what the client runs on
    /// (`system.devices` of `app_state`).
    ///
    /// Silent audio (`--audio none`) becomes a virtual microphone a test
    /// speaks into and virtual speakers that keep the last minute of what
    /// they were handed; test patterns (`--video none`) come with a
    /// capture of "what the machine plays" that is a tone, so that the
    /// sound of a share and music can be shared and heard. Nothing of the
    /// machine is opened for either. Audio and video of the machine stay
    /// what they are, and the state says so. The first call counts.
    #[must_use]
    pub fn with_devices(&self, mut setup: Setup) -> Setup {
        let mut devices = Devices {
            audio: "system",
            video: "system",
            sound: None,
            capture: None,
        };
        match &setup.audio {
            AudioChoice::System => {}
            AudioChoice::Speakers => devices.audio = "speakers",
            AudioChoice::Silent => {
                let backend = VirtualBackend::null();
                backend.record_playback(true);
                devices.audio = "virtual";
                devices.sound = Some(backend.clone());
                setup.audio = AudioChoice::Synthetic(backend);
            }
            AudioChoice::Synthetic(backend) => {
                backend.record_playback(true);
                devices.audio = "virtual";
                devices.sound = Some(backend.clone());
            }
        }
        match &setup.video {
            VideoChoice::System => {}
            VideoChoice::Custom(_) => devices.video = "custom",
            VideoChoice::Synthetic => {
                let capture = SyntheticStreamAudio::new(SyntheticTone::DEFAULT);
                devices.video = "synthetic";
                devices.capture = Some(capture.clone());
                setup.video = VideoChoice::Custom(
                    VideoHost::synthetic().with_stream_audio(Arc::new(capture)),
                );
            }
        }
        // A second call changes nothing: the client runs on the first.
        let _ = self.devices.set(devices);
        setup
    }

    /// The client asks for `dialog`: the oldest answer queued for it, or
    /// nothing.
    fn ask(&self, dialog: Dialog, suggested: Option<&str>) -> Vec<PathBuf> {
        let mut record = self.record();
        let answer = record
            .answers
            .iter()
            .position(|(queued, _)| *queued == dialog)
            .and_then(|index| record.answers.remove(index))
            .map(|(_, paths)| paths)
            .unwrap_or_default();
        remember(
            &mut record.asked,
            Asked {
                dialog,
                suggested: suggested.map(str::to_owned),
                answer: answer.clone(),
            },
        );
        answer
    }

    /// What the client did to the system, for `app_state`.
    #[must_use]
    pub fn state(&self, window: &dyn WindowControl) -> Value {
        let record = self.record();
        json!({
            "clipboard": record.clipboard,
            "copies": record.copies,
            "dialogs": record.asked.iter().map(|asked| json!({
                "dialog": asked.dialog.name(),
                "suggested": asked.suggested,
                "answer": asked.answer,
            })).collect::<Vec<_>>(),
            "answers_waiting": record.answers.iter().map(|(dialog, _)| dialog.name()).collect::<Vec<_>>(),
            "opened_folders": record.folders,
            "notifications": record.notifications.iter().map(|notification| json!({
                "title": notification.title,
                "body": notification.body,
            })).collect::<Vec<_>>(),
            "authenticator": self.authenticator.state(),
            "devices": self.devices.get().map(Devices::state),
            "window": {
                "place": record.place.map(|(x, y)| [x, y]),
                "size": record.size.map(|(width, height)| [width, height]),
                "visible": window.is_visible(),
                "in_front": window.is_in_front(),
                "attended": self.attended.load(Ordering::Relaxed),
                "pointer_hidden": self.pointer_hidden.load(Ordering::Relaxed),
                "activations_asked": self.activations_asked.load(Ordering::Relaxed),
                "fence": self.fence.get().and_then(|counts| counts()).map(|fence| json!({
                    "windows": fence.windows,
                    "showing": fence.showing,
                    "refused": fence.refused,
                    "breaches": fence.breaches,
                })),
            },
        })
    }
}

impl Clipboard for Driven {
    fn set_text(&self, text: &str) -> Result<(), ServiceError> {
        let mut record = self.record();
        record.clipboard = Some(text.to_owned());
        record.copies = record.copies.saturating_add(1);
        Ok(())
    }
}

impl FileDialogs for Driven {
    fn open_key_file(&self) -> Option<PathBuf> {
        self.ask(Dialog::OpenKeyFile, None).into_iter().next()
    }

    fn save_recovery_phrase(&self, suggested: &str) -> Option<PathBuf> {
        self.ask(Dialog::SaveRecoveryPhrase, Some(suggested))
            .into_iter()
            .next()
    }

    fn open_picture(&self) -> Option<PathBuf> {
        self.ask(Dialog::OpenPicture, None).into_iter().next()
    }

    fn open_attachments(&self) -> Vec<PathBuf> {
        self.ask(Dialog::OpenAttachments, None)
    }

    fn save_download(&self, suggested: &str) -> Option<PathBuf> {
        self.ask(Dialog::SaveDownload, Some(suggested))
            .into_iter()
            .next()
    }
}

impl FileManager for Driven {
    fn open_folder(&self, path: &Path) -> Result<(), ServiceError> {
        remember(&mut self.record().folders, path.to_path_buf());
        Ok(())
    }
}

impl Notifier for Driven {
    fn notify(&self, notification: &Notification) -> Result<(), ServiceError> {
        remember(&mut self.record().notifications, notification.clone());
        Ok(())
    }
}

/// The main window of a driven client: the system's, which never comes to
/// the front.
struct QuietWindow {
    window: Arc<dyn WindowControl>,
    driven: Arc<Driven>,
}

impl WindowControl for QuietWindow {
    fn show(&self, activate: bool) {
        if activate {
            self.driven
                .activations_asked
                .fetch_add(1, Ordering::Relaxed);
        }
        self.window.show(false);
    }

    fn hide(&self) {
        self.window.hide();
    }

    fn is_in_front(&self) -> bool {
        // The window never has the focus: whether somebody looks at it is
        // what the test says.
        self.driven.attended.load(Ordering::Relaxed) || self.window.is_in_front()
    }

    fn is_visible(&self) -> bool {
        self.window.is_visible()
    }

    fn on_screen(&self, x: i32, y: i32) -> bool {
        self.window.on_screen(x, y)
    }

    fn set_full_screen(&self, full_screen: bool) {
        self.window.set_full_screen(full_screen);
    }

    fn set_pointer_hidden(&self, hidden: bool) {
        // The pointer of the machine is its user's: what the client asked
        // is kept for the test, and the system is not told.
        self.driven.pointer_hidden.store(hidden, Ordering::Relaxed);
    }

    fn quit(&self) {
        self.window.quit();
    }
}

/// Puts [`Driven`] in the place of the services of `services` that reach
/// the user's desktop, and answers with it and with how the window serves
/// MCP.
#[must_use]
pub fn install(services: &mut Services) -> (Arc<Driven>, McpOptions) {
    let driven = Arc::new(Driven::default());
    let window = Arc::clone(&services.window);
    services.clipboard = Arc::clone(&driven) as Arc<dyn Clipboard>;
    services.dialogs = Arc::clone(&driven) as Arc<dyn FileDialogs>;
    services.files = Arc::clone(&driven) as Arc<dyn FileManager>;
    services.notifier = Arc::clone(&driven) as Arc<dyn Notifier>;
    // The passkey interface of the system opens a dialog on the user's
    // screen and waits for their touch: a driven client never reaches it.
    // Its credentials are made and asked in memory.
    services.authenticator = Some(Arc::clone(&driven.authenticator) as Arc<dyn Authenticator>);
    // The keys that are down on the machine are its user's, and so are
    // its speakers and its registry: whatever the command line said, a
    // driven client reads no key, plays no cue and registers nothing.
    services.keys = None;
    services.cues = Arc::new(NoCues) as Arc<dyn CueSink>;
    services.autostart = Arc::new(Unsupported) as Arc<dyn Autostart>;
    services.links = Arc::new(Unsupported) as Arc<dyn LinkHandler>;
    services.window = Arc::new(QuietWindow {
        window: Arc::clone(&window),
        driven: Arc::clone(&driven),
    });
    let options = McpOptions {
        port: None,
        state: Some(Arc::new({
            let driven = Arc::clone(&driven);
            let window = Arc::clone(&window);
            move || driven.state(window.as_ref())
        })),
        tools: vec![
            answer_tool(Arc::clone(&driven)),
            attend_tool(Arc::clone(&driven)),
            authenticator_tool(Arc::clone(&driven.authenticator)),
            sound_tool(Arc::clone(&driven.devices)),
            screen_tool(window),
        ],
    };
    (driven, options)
}

fn answer_tool(driven: Arc<Driven>) -> HostTool {
    HostTool {
        name: "system_answer_dialog",
        description: "Queue what the next file dialog of a kind is answered with, before \
                      the press that opens it: `paths` are the files the user would choose \
                      (one, or several for open_attachments); none is a dialog the user \
                      closes, which is also what a dialog without an answer gets. \
                      app_state lists the dialogs the client asked for under \
                      system.dialogs.",
        input: json!({
            "type": "object",
            "properties": {
                "dialog": {
                    "type": "string",
                    "enum": Dialog::ALL.map(Dialog::name),
                },
                "paths": { "type": "array", "items": { "type": "string" } }
            },
            "required": ["dialog"]
        }),
        read_only: false,
        run: Arc::new(move |args| {
            let dialog = args
                .get("dialog")
                .and_then(Value::as_str)
                .and_then(Dialog::named)
                .ok_or("dialog is one of the five dialogs")?;
            let paths: Vec<PathBuf> = args
                .get("paths")
                .and_then(Value::as_array)
                .map(|paths| {
                    paths
                        .iter()
                        .filter_map(Value::as_str)
                        .map(PathBuf::from)
                        .collect()
                })
                .unwrap_or_default();
            if driven.answer(dialog, paths) {
                Ok(json!({ "queued": dialog.name() }))
            } else {
                Err(format!("{MAX_ANSWERS} answers wait already"))
            }
        }),
    }
}

fn attend_tool(driven: Arc<Driven>) -> HostTool {
    HostTool {
        name: "system_attend",
        description: "Say whether somebody looks at the window. A driven client never has \
                      the focus, which is how the client tells otherwise; what depends on it \
                      (a chat on show is read, a shortcut can be captured) follows this \
                      within a second. It starts as false. app_state tells it under \
                      system.window.attended, and the real answer of the system under \
                      system.window.in_front.",
        input: json!({
            "type": "object",
            "properties": { "attended": { "type": "boolean" } },
            "required": ["attended"]
        }),
        read_only: false,
        run: Arc::new(move |args| {
            let attended = args
                .get("attended")
                .and_then(Value::as_bool)
                .ok_or("attended is true or false")?;
            driven.attended.store(attended, Ordering::Relaxed);
            Ok(json!({ "attended": attended }))
        }),
    }
}

fn authenticator_tool(authenticator: Arc<DrivenAuthenticator>) -> HostTool {
    HostTool {
        name: "system_authenticator",
        description: "Play the user and the key in front of the passkeys and hardware keys \
                      of a driven client, which are kept in memory: the system is never \
                      asked. `action` is one of: fail_next (`error`: the next request, to \
                      make or to ask, ends with it), fail_next_ask (`error`: the next \
                      request for a secret ends with it, whatever was made before), no_prf \
                      (`on`: credentials answer without a secret), waits (`on`: requests \
                      wait like a dialog nobody answers, until the client cancels), choose \
                      (`id`: the credential the user picks when the client names none), \
                      next_seed (`seed`: the secret of the credential made next), \
                      add_credential (`id`, `seed`, `roaming`: a credential made earlier or \
                      on another device; roaming is a hardware key), delete_credential \
                      (`id`). `error` is one of unavailable, too_old (`version`), no_prf, \
                      unsupported, cancelled, no_authenticator, no_credential, exists, full, \
                      timeout, pin_invalid, pin_blocked, failed (`code`). Ids are \
                      hexadecimal. Answers with what app_state tells under \
                      system.authenticator: the credentials with their seeds, and every \
                      request the client made.",
        input: json!({
            "type": "object",
            "properties": {
                "action": {
                    "type": "string",
                    "enum": [
                        "fail_next", "fail_next_ask", "no_prf", "waits", "choose",
                        "next_seed", "add_credential", "delete_credential"
                    ],
                },
                "error": { "type": "string" },
                "version": { "type": "integer" },
                "code": { "type": "integer" },
                "on": { "type": "boolean" },
                "id": { "type": "string" },
                "seed": { "type": "integer" },
                "roaming": { "type": "boolean" }
            },
            "required": ["action"]
        }),
        read_only: false,
        run: Arc::new(move |args| authenticator.run(args)),
    }
}

fn sound_tool(devices: Arc<OnceLock<Devices>>) -> HostTool {
    HostTool {
        name: "system_sound",
        description: "Play with the sound of a driven client that runs on virtual devices \
                      (app_state: system.devices.audio is `virtual`, system.devices.video is \
                      `synthetic`). `action` is one of: speak (`hz`, `ms`, `amplitude` up to \
                      0.9, default 0.3: a tone into the virtual microphone, as if somebody \
                      spoke), listen (forget what the virtual speakers were handed so far), \
                      heard (what they were handed since the last listen or heard, and \
                      forget it: `ms` of it, its `peak`, and with `hz` the amplitude of that \
                      frequency on the `left` and on the `right`; the speakers keep a \
                      minute), capture_fails (`on`: the capture of what the machine plays \
                      refuses to start, as on a system that has none), capture_ends (a \
                      capture that runs ends by itself, as when the application that was \
                      captured exits). What the machine plays is a tone of 440 Hz on the \
                      left and 1000 Hz on the right for such a client: nothing of the \
                      machine is opened or captured.",
        input: json!({
            "type": "object",
            "properties": {
                "action": {
                    "type": "string",
                    "enum": ["speak", "listen", "heard", "capture_fails", "capture_ends"],
                },
                "hz": { "type": "number" },
                "ms": { "type": "integer" },
                "amplitude": { "type": "number" },
                "on": { "type": "boolean" }
            },
            "required": ["action"]
        }),
        read_only: false,
        run: Arc::new(move |args| {
            devices
                .get()
                .ok_or("the client has not said yet what devices it runs on")?
                .run(args)
        }),
    }
}

fn screen_tool(window: Arc<dyn WindowControl>) -> HostTool {
    HostTool {
        name: "system_point_on_screen",
        description: "Whether a point of the virtual screen, in physical pixels, is on a \
                      monitor. The main monitor has its top left corner at 0,0.",
        input: json!({
            "type": "object",
            "properties": { "x": { "type": "integer" }, "y": { "type": "integer" } },
            "required": ["x", "y"]
        }),
        read_only: true,
        run: Arc::new(move |args| {
            let coordinate = |name: &str| {
                args.get(name)
                    .and_then(Value::as_i64)
                    .and_then(|value| i32::try_from(value).ok())
                    .ok_or("x and y are whole numbers")
            };
            let (x, y) = (coordinate("x")?, coordinate("y")?);
            Ok(json!({ "on_screen": window.on_screen(x, y) }))
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::fake::Fakes;

    fn tool<'a>(options: &'a McpOptions, name: &str) -> &'a HostTool {
        options
            .tools
            .iter()
            .find(|tool| tool.name == name)
            .expect("the tool")
    }

    #[test]
    fn what_the_client_asks_of_the_system_is_kept_and_not_done() {
        let fakes = Fakes::new();
        let mut services = fakes.services(0);
        fakes.window.set_in_front(false);
        let (_driven, options) = install(&mut services);
        let state = options.state.clone().expect("the state");

        services.clipboard.set_text("parties://example").unwrap();
        services.files.open_folder(Path::new("logs")).unwrap();
        services
            .notifier
            .notify(&Notification {
                title: "Den".to_owned(),
                body: "Mila joined Lobby".to_owned(),
            })
            .unwrap();
        services.window.show(true);

        let state = state();
        assert_eq!(state["clipboard"], "parties://example");
        assert_eq!(state["copies"], 1);
        assert_eq!(state["opened_folders"], json!(["logs"]));
        assert_eq!(state["notifications"][0]["body"], "Mila joined Lobby");
        assert_eq!(state["window"]["activations_asked"], 1);
        assert_eq!(state["window"]["place"], Value::Null);
        // None of it reached the services underneath, and the window was
        // shown without being brought to the front.
        assert_eq!(state["window"]["in_front"], false);
        assert!(fakes.clipboard.texts().is_empty());
        assert!(fakes.files.opened().is_empty());
        assert!(fakes.notifier.shown().is_empty());
        assert_eq!(fakes.window.shown(), 0);
        assert!(!fakes.window.is_in_front());
    }

    #[test]
    fn a_dialog_gets_the_answer_queued_for_it_or_none() {
        let mut services = Fakes::new().services(0);
        let (_driven, options) = install(&mut services);
        let state = options.state.clone().expect("the state");
        let answer = &tool(&options, "system_answer_dialog").run;

        // Without an answer the user closed the dialog.
        assert_eq!(services.dialogs.open_picture(), None);
        answer(&json!({"dialog": "save_download", "paths": ["out/a.txt"]})).unwrap();
        answer(&json!({"dialog": "open_attachments", "paths": ["a.png", "b.png"]})).unwrap();
        answer(&json!({"dialog": "open_attachments"})).unwrap();
        assert!(answer(&json!({"dialog": "format_disk"})).is_err());
        // Each dialog takes its own answers, in their order.
        assert_eq!(
            services.dialogs.open_attachments(),
            [PathBuf::from("a.png"), PathBuf::from("b.png")]
        );
        assert_eq!(services.dialogs.open_attachments(), Vec::<PathBuf>::new());
        assert_eq!(
            services.dialogs.save_download("report.txt"),
            Some(PathBuf::from("out/a.txt"))
        );
        assert_eq!(services.dialogs.save_download("report.txt"), None);

        let state = state();
        let asked = state["dialogs"].as_array().unwrap();
        assert_eq!(asked.len(), 5);
        assert_eq!(asked[0]["dialog"], "open_picture");
        assert_eq!(asked[3]["suggested"], "report.txt");
        assert_eq!(asked[3]["answer"], json!(["out/a.txt"]));
        assert_eq!(state["answers_waiting"], json!([]));
    }

    #[test]
    fn the_place_of_the_window_is_told_once_it_is_known() {
        let mut services = Fakes::new().services(0);
        let (driven, options) = install(&mut services);
        driven.window_moved(-30000, 200);
        driven.window_resized(2160, 1350);
        let state = options.state.clone().expect("the state")();
        assert_eq!(state["window"]["place"], json!([-30000, 200]));
        assert_eq!(state["window"]["size"], json!([2160, 1350]));
    }

    #[test]
    fn a_test_says_whether_somebody_looks_at_the_window() {
        let fakes = Fakes::new();
        let mut services = fakes.services(0);
        let (_driven, options) = install(&mut services);
        let state = options.state.clone().expect("the state");
        let attend = &tool(&options, "system_attend").run;
        // The window is not in front, and nobody said that somebody looks.
        fakes.window.set_in_front(false);
        assert!(!services.window.is_in_front());
        assert_eq!(state()["window"]["attended"], false);
        attend(&json!({"attended": true})).expect("said");
        // The client is told so; the system's own answer is still told
        // apart from it.
        assert!(services.window.is_in_front());
        assert_eq!(state()["window"]["attended"], true);
        assert_eq!(state()["window"]["in_front"], false);
        attend(&json!({"attended": false})).expect("said");
        assert!(!services.window.is_in_front());
        assert!(attend(&json!({"attended": "yes"})).is_err());
    }

    #[test]
    fn what_the_fence_had_to_do_is_told_once_there_is_one() {
        let mut services = Fakes::new().services(0);
        let (driven, options) = install(&mut services);
        let state = options.state.clone().expect("the state");
        assert_eq!(state()["window"]["fence"], Value::Null);
        driven.set_fence(Arc::new(|| {
            Some(Fence {
                windows: 1,
                showing: vec![[-30_000, 200, 2160, 1350]],
                refused: 2,
                breaches: 1,
            })
        }));
        assert_eq!(
            state()["window"]["fence"],
            json!({"windows": 1, "showing": [[-30_000, 200, 2160, 1350]], "refused": 2, "breaches": 1})
        );
        // The first fence stays.
        driven.set_fence(Arc::new(|| None));
        assert_eq!(state()["window"]["fence"]["refused"], 2);
    }

    /// A request for a passkey, as the window makes it.
    fn passkey(name: &str) -> NewCredential {
        NewCredential {
            attachment: Attachment::Any,
            user_name: name.to_owned(),
            user_handle: [7; 16],
            exclude: Vec::new(),
        }
    }

    fn ask(attachment: Attachment, credential: Option<&[u8]>) -> AskCredential {
        AskCredential {
            attachment,
            credential: credential.map(<[u8]>::to_vec),
        }
    }

    #[test]
    fn the_authenticator_of_a_driven_client_is_the_one_in_memory_and_never_the_systems() {
        let fakes = Fakes::new();
        let mut services = fakes.services(0);
        let (driven, options) = install(&mut services);
        let state = options.state.clone().expect("the state");
        // What the shell is given is the driven authenticator itself.
        let given = services.authenticator.clone().expect("an authenticator");
        let own = Arc::clone(&driven.authenticator) as Arc<dyn Authenticator>;
        assert!(std::ptr::addr_eq(Arc::as_ptr(&given), Arc::as_ptr(&own)));
        assert_eq!(state()["authenticator"]["driven"], true);
        // A request the shell makes is answered there, and told.
        let made = given.make(&passkey("Mila")).expect("made");
        let told = state();
        let told = &told["authenticator"];
        assert_eq!(told["credentials"][0]["id"], hex(&made.credential_id));
        assert_eq!(told["calls"][0]["call"], "make");
        assert_eq!(told["calls"][0]["user_name"], "Mila");
        // The authenticator that was in the services before saw nothing.
        assert!(fakes.authenticator.calls().is_empty());
        assert!(fakes.authenticator.credential_ids().is_empty());
    }

    #[test]
    fn a_driven_client_reads_no_key_plays_no_cue_and_registers_nothing() {
        let fakes = Fakes::new();
        let mut services = fakes.services(0);
        let (_driven, _options) = install(&mut services);
        assert!(services.keys.is_none());
        services.cues.play(parties_audio::sounds::Cue::Mute, 1.0);
        assert!(fakes.cues.played().is_empty());
        assert!(services.autostart.set_enabled(true).is_err());
        assert!(services.links.register().is_err());
        assert_eq!(fakes.autostart.writes(), 0);
        assert_eq!(fakes.links.registered(), 0);
    }

    #[test]
    fn two_driven_clients_make_credentials_of_different_identities() {
        let (first, second) = (
            DrivenAuthenticator::starting_at(0x11),
            DrivenAuthenticator::starting_at(0x21),
        );
        let secret = |authenticator: &DrivenAuthenticator| {
            let made = authenticator.make(&passkey("Mila")).expect("made");
            let answer = authenticator
                .ask(&ask(Attachment::Any, Some(&made.credential_id)))
                .expect("answered");
            (made.credential_id, *answer.prf.expose())
        };
        let (first_id, first_secret) = secret(&first);
        let (second_id, second_secret) = secret(&second);
        assert_ne!(first_id, second_id);
        assert_ne!(first_secret, second_secret);
        // The second credential of one client differs from its first.
        let (third_id, third_secret) = secret(&first);
        assert_ne!(third_id, first_id);
        assert_ne!(third_secret, first_secret);
        // The same credential on another client gives the same secret:
        // what a restore on a second device rests on.
        let seed = u8::try_from(first.state()["credentials"][0]["seed"].as_u64().unwrap()).unwrap();
        let other = DrivenAuthenticator::starting_at(0x60);
        other.put(&first_id, seed, false);
        let answer = other.ask(&ask(Attachment::Any, None)).expect("answered");
        assert_eq!(*answer.prf.expose(), first_secret);
    }

    #[test]
    fn a_test_plays_the_user_and_the_key() {
        let mut services = Fakes::new().services(0);
        let (_driven, options) = install(&mut services);
        let keys = services.authenticator.clone().expect("an authenticator");
        let script = &tool(&options, "system_authenticator").run;

        // The next request fails as the test said, and the one after works.
        script(&json!({"action": "fail_next", "error": "no_authenticator"})).unwrap();
        assert_eq!(
            keys.make(&passkey("Mila")).unwrap_err(),
            AuthenticatorError::NoAuthenticator
        );
        script(&json!({"action": "next_seed", "seed": 0x42})).unwrap();
        let made = keys.make(&passkey("Mila")).expect("made");
        // A failure of the request for the secret only.
        script(&json!({"action": "fail_next_ask", "error": "pin_invalid"})).unwrap();
        let wanted = ask(Attachment::Any, Some(&made.credential_id));
        assert_eq!(
            keys.ask(&wanted).unwrap_err(),
            AuthenticatorError::PinInvalid
        );
        assert!(keys.ask(&wanted).is_ok());
        script(&json!({"action": "fail_next", "error": "too_old", "version": 3})).unwrap();
        assert_eq!(
            keys.ask(&wanted).unwrap_err(),
            AuthenticatorError::TooOld { version: 3 }
        );
        script(&json!({"action": "fail_next", "error": "failed", "code": 9})).unwrap();
        assert_eq!(
            keys.ask(&wanted).unwrap_err(),
            AuthenticatorError::Failed { code: 9 }
        );
        // A provider without the PRF.
        script(&json!({"action": "no_prf", "on": true})).unwrap();
        assert_eq!(keys.ask(&wanted).unwrap_err(), AuthenticatorError::NoPrf);
        script(&json!({"action": "no_prf", "on": false})).unwrap();

        // A hardware key that was made elsewhere, and the user's choice.
        let told =
            script(&json!({"action": "add_credential", "id": "a1b2", "seed": 7, "roaming": true}))
                .unwrap();
        assert_eq!(
            told["credentials"][1],
            json!({"id": "a1b2", "seed": 7, "roaming": true})
        );
        assert_eq!(told["credentials"][0]["seed"], 0x42);
        let answer = keys
            .ask(&ask(Attachment::CrossPlatform, None))
            .expect("answered");
        assert_eq!(answer.credential_id, [0xa1, 0xb2]);
        script(&json!({"action": "choose", "id": hex(&made.credential_id)})).unwrap();
        assert_eq!(
            keys.ask(&ask(Attachment::Any, None))
                .expect("answered")
                .credential_id,
            made.credential_id
        );
        // Deleted in its provider.
        script(&json!({"action": "delete_credential", "id": "a1b2"})).unwrap();
        assert_eq!(
            keys.ask(&ask(Attachment::CrossPlatform, Some(&[0xa1, 0xb2])))
                .unwrap_err(),
            AuthenticatorError::NoCredential
        );
        assert!(script(&json!({"action": "delete_credential", "id": "a1b2"})).is_err());

        // What makes no sense is refused.
        assert!(script(&json!({"action": "fail_next", "error": "tired"})).is_err());
        assert!(
            script(&json!({"action": "add_credential", "id": "xyz", "seed": 1, "roaming": false}))
                .is_err()
        );
        assert!(
            script(&json!({"action": "add_credential", "id": "a1", "seed": 300, "roaming": false}))
                .is_err()
        );
        assert!(script(&json!({"action": "open_the_dialog"})).is_err());
    }

    #[test]
    fn a_request_that_waits_ends_when_the_client_cancels_it() {
        let mut services = Fakes::new().services(0);
        let (driven, options) = install(&mut services);
        let state = options.state.clone().expect("the state");
        let keys = services.authenticator.clone().expect("an authenticator");
        tool(&options, "system_authenticator").run.as_ref()(
            &json!({"action": "waits", "on": true}),
        )
        .unwrap();
        let asking = std::thread::spawn({
            let keys = Arc::clone(&keys);
            move || keys.make(&passkey("Mila"))
        });
        // The state is read while the request waits: nothing is locked.
        while state()["authenticator"]["waiting"] != true {
            std::thread::yield_now();
        }
        keys.cancel();
        assert_eq!(
            asking.join().expect("joined").unwrap_err(),
            AuthenticatorError::Cancelled
        );
        assert!(driven.authenticator.script().credentials.is_empty());
        assert_eq!(state()["authenticator"]["waiting"], false);
    }

    #[test]
    fn the_credentials_a_test_adds_are_bounded() {
        let keys = DrivenAuthenticator::starting_at(1);
        for index in 0..MAX_KEY_CREDENTIALS {
            let id = format!("{index:02x}");
            keys.run(&json!({"action": "add_credential", "id": id, "seed": 1, "roaming": false}))
                .expect("added");
        }
        assert!(
            keys.run(&json!({"action": "add_credential", "id": "ff", "seed": 1, "roaming": false}))
                .is_err()
        );
        // One that is there already is replaced, not added.
        assert!(
            keys.run(&json!({"action": "add_credential", "id": "00", "seed": 9, "roaming": true}))
                .is_ok()
        );
        assert_eq!(keys.script().credentials.len(), MAX_KEY_CREDENTIALS);
    }

    /// What a start with `audio` and `video` is made of.
    fn start_on(audio: AudioChoice, video: VideoChoice) -> Setup {
        Setup {
            data: crate::paths::DataDir::custom(PathBuf::from("trial")),
            keystore: crate::platform::KeystoreChoice::File,
            audio,
            video,
            start: crate::policy::Start::default(),
            may_register: false,
            start_with_system: false,
            updates: None,
            engine: parties_core::EngineConfig::default(),
        }
    }

    #[test]
    fn a_client_without_the_machines_devices_gets_devices_a_test_plays() {
        let mut services = Fakes::new().services(0);
        let (driven, options) = install(&mut services);
        let state = options.state.clone().expect("the state");
        let sound = &tool(&options, "system_sound").run;
        // Before the client said what it runs on, nothing is told and
        // nothing is played with.
        assert_eq!(state()["devices"], Value::Null);
        assert!(sound(&json!({"action": "listen"})).is_err());

        let setup = driven.with_devices(start_on(AudioChoice::Silent, VideoChoice::Synthetic));
        let AudioChoice::Synthetic(backend) = &setup.audio else {
            panic!("the audio is {:?}", setup.audio);
        };
        assert!(matches!(setup.video, VideoChoice::Custom(_)));
        let told = state();
        assert_eq!(told["devices"]["audio"], "virtual");
        assert_eq!(told["devices"]["video"], "synthetic");
        assert_eq!(told["devices"]["capture"]["running"], 0);

        // What the test speaks reaches the virtual microphone.
        let spoken = sound(&json!({"action": "speak", "hz": 300, "ms": 200})).expect("spoken");
        assert_eq!(spoken["spoken_ms"], 200.0);
        assert!(sound(&json!({"action": "speak", "hz": 300, "ms": 0})).is_err());
        assert!(sound(&json!({"action": "speak", "hz": 20_000, "ms": 10})).is_err());
        // Nothing was played yet: the speakers were handed nothing.
        let heard = sound(&json!({"action": "heard", "hz": 440})).expect("heard");
        assert_eq!(heard["ms"], 0.0);
        assert_eq!(heard["left"], 0.0);
        // The capture of what the machine plays can be made to refuse.
        let failing = sound(&json!({"action": "capture_fails", "on": true})).expect("set");
        assert_eq!(failing["capture"]["started"], 0);
        sound(&json!({"action": "capture_fails", "on": false})).expect("set");
        sound(&json!({"action": "capture_ends"})).expect("ended");
        assert!(sound(&json!({"action": "sing"})).is_err());
        // The devices are the ones the engine was given.
        assert_eq!(
            backend.opened(parties_audio::device::Direction::Playback),
            0
        );
        // A second call does not change what the client runs on.
        let _again = driven.with_devices(start_on(AudioChoice::System, VideoChoice::System));
        assert_eq!(state()["devices"]["audio"], "virtual");
    }

    #[test]
    fn a_client_on_the_machines_devices_says_so_and_its_sound_is_not_played_with() {
        let mut services = Fakes::new().services(0);
        let (driven, options) = install(&mut services);
        let setup = driven.with_devices(start_on(AudioChoice::System, VideoChoice::System));
        assert!(matches!(setup.audio, AudioChoice::System));
        assert!(matches!(setup.video, VideoChoice::System));
        let told = options.state.clone().expect("the state")();
        assert_eq!(told["devices"]["audio"], "system");
        assert_eq!(told["devices"]["video"], "system");
        assert_eq!(told["devices"]["capture"], Value::Null);
        let sound = &tool(&options, "system_sound").run;
        for action in ["listen", "heard", "capture_ends"] {
            assert!(sound(&json!({"action": action})).is_err(), "{action}");
        }
        assert!(sound(&json!({"action": "speak", "hz": 300, "ms": 100})).is_err());
        assert!(sound(&json!({"action": "capture_fails", "on": true})).is_err());
    }

    #[test]
    fn a_tone_is_found_in_the_channel_it_was_played_on() {
        // Half a second: 440 Hz at 0.25 on the left, 1,000 Hz on the right.
        let stereo: Vec<f32> = (0..24_000)
            .flat_map(|index| {
                let at = |hz: f64| {
                    (0.25 * (core::f64::consts::TAU * hz * f64::from(index) / SOUND_RATE).sin())
                        as f32
                };
                [at(440.0), at(1000.0)]
            })
            .collect();
        assert!((tone_amplitude(&stereo, 0, 440.0) - 0.25).abs() < 0.01);
        assert!((tone_amplitude(&stereo, 1, 1000.0) - 0.25).abs() < 0.01);
        assert!(tone_amplitude(&stereo, 0, 1000.0) < 0.01);
        assert!(tone_amplitude(&stereo, 1, 440.0) < 0.01);
        // Silence, nothing at all, and a channel there is none of.
        assert!(tone_amplitude(&vec![0.0; 9600], 0, 440.0) < 1e-9);
        assert!(tone_amplitude(&[], 0, 440.0) < 1e-9);
        assert!(tone_amplitude(&stereo, 2, 440.0) < 1e-9);
    }

    #[test]
    fn what_is_kept_is_bounded() {
        let driven = Driven::default();
        for index in 0..MAX_RECORDS + 10 {
            driven.open_folder(Path::new(&index.to_string())).unwrap();
        }
        assert_eq!(driven.record().folders.len(), MAX_RECORDS);
        assert_eq!(driven.record().folders[0], PathBuf::from("10"));
        for _ in 0..MAX_ANSWERS {
            assert!(driven.answer(Dialog::OpenPicture, Vec::new()));
        }
        assert!(!driven.answer(Dialog::OpenPicture, Vec::new()));
    }

    #[test]
    fn the_screen_tool_asks_the_window() {
        // The fake window has one monitor of 1920 by 1080 at the origin.
        let mut services = Fakes::new().services(0);
        let (_driven, options) = install(&mut services);
        let on_screen = &tool(&options, "system_point_on_screen").run;
        assert_eq!(
            on_screen(&json!({"x": 10, "y": 10})).unwrap()["on_screen"],
            true
        );
        assert_eq!(
            on_screen(&json!({"x": -10, "y": 10})).unwrap()["on_screen"],
            false
        );
        assert!(on_screen(&json!({"x": "left"})).is_err());
    }
}
