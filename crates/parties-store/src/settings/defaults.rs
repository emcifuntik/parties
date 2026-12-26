//! Every default of the settings, in one place.
//!
//! What a user hears and sends without ever opening Settings follows from
//! these. A setting that acts on the user's machine starts at the value that
//! changes least there without being asked: nothing starts with the system.
//! Updates are installed.
//!
//! Settings that are `None` or empty by default are not listed: devices
//! follow the system, the language follows the system, the display name is
//! not chosen. Shortcuts default to [`HotkeyBinding::Default`], whose keys
//! the platform shell supplies.
//!
//! [`HotkeyBinding::Default`]: super::HotkeyBinding::Default

use super::{CameraResolution, CodecChoice, FrameRate, InputMode, Light, ShareScale};

// --- Voice and audio ---

/// Voice activity.
pub const INPUT_MODE: InputMode = InputMode::VoiceActivity;

/// A tenth of the meter, which runs from -60 dB to 0 dB.
pub const SENSITIVITY_DB: i32 = -54;

/// On.
pub const NOISE_SUPPRESSION: bool = true;

/// Off.
pub const ECHO_CANCELLATION: bool = false;

/// Off.
pub const AUTOMATIC_GAIN: bool = false;

/// Every volume starts unchanged: 100 percent.
pub const VOLUME: u16 = 100;

/// The microphone closes as soon as the push-to-talk key is released.
pub const PUSH_TO_TALK_RELEASE_MS: u16 = 0;

// --- Video and sharing ---

/// 720p.
pub const CAMERA_RESOLUTION: CameraResolution = CameraResolution::P720;

/// 30 frames per second.
pub const CAMERA_FRAME_RATE: FrameRate = FrameRate::Fps30;

/// The best codec everyone in the room can decode.
pub const CODEC: CodecChoice = CodecChoice::Automatic;

/// The size of the source.
pub const SHARE_SCALE: ShareScale = ShareScale::Source;

/// 60 frames per second.
pub const SHARE_FRAME_RATE: FrameRate = FrameRate::Fps60;

/// 8 Mbit/s. 2 Mbit/s is too little for a whole screen at 60 frames a
/// second: the encoder leaves pictures out.
pub const SHARE_BITRATE_KBPS: u32 = 8000;

/// A share sends the sound of what is shared.
pub const SHARE_AUDIO: bool = true;

// --- App and notifications ---

/// A mention plays a sound.
pub const SOUND_MENTIONS: bool = true;

/// Someone joining or leaving the user's room plays a sound.
pub const SOUND_ROOM: bool = true;

/// A stream going live plays a sound.
pub const SOUND_STREAMS: bool = true;

/// The system says nothing of a mention. It says nothing at all in a new
/// client: its notifications are for whoever turns one on.
pub const NOTICE_MENTIONS: bool = false;

/// The system does not say who joins the user's room.
pub const NOTICE_ROOM: bool = false;

/// The system does not say that a stream went live.
pub const NOTICE_STREAMS: bool = false;

/// The system does not say that the user's own share lags.
pub const NOTICE_OWN_STREAM: bool = false;

/// The sound of the client.
pub const NOTIFICATION_SOUND: &str = "soft-chime";

/// The sound that is none: the client plays no sound at all.
pub const NO_SOUND: &str = "off";

/// "Do not disturb" is off.
pub const DO_NOT_DISTURB: bool = false;

/// The client does not register itself to start with the system.
pub const START_WITH_SYSTEM: bool = false;

/// The window opens when the client starts.
pub const START_MINIMISED: bool = false;

/// Closing the window keeps the client in the tray.
pub const CLOSE_TO_TRAY: bool = true;

/// The diagnostics overlay is hidden.
pub const DIAGNOSTICS_OVERLAY: bool = false;

/// Crashes are reported (decision D-48).
pub const CRASH_REPORTS: bool = true;

// --- Appearance ---

/// Night, the first light of the design.
pub const LIGHT: Light = Light::Night;

/// Glass blurs what is behind it.
pub const BACKDROP_BLUR: bool = true;

/// The images of a chat are fetched and shown without being asked for.
pub const SHOW_CHAT_IMAGES: bool = true;

/// The interface moves as designed, unless the system asks for less.
pub const REDUCE_MOTION: bool = false;

// --- Storage ---

/// 256 MiB of pictures on disk: some hundred photographs or a thousand
/// screenshots, beside the profile pictures of several thousand members.
/// Little against a disk, and enough that a chat that was read last week
/// shows its images without a fetch.
pub const PICTURE_CACHE_MIB: u32 = 256;
