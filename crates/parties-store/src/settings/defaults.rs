//! Every default of the settings, in one place.
//!
//! Where the 1.x client has the same setting, the default is the one of
//! 1.x (`client/include/client/lobby_model.h`), so a user who never opened
//! Settings hears and sends the same after the move; the bitrate of a screen
//! share is the exception. The settings 1.x does
//! not have start at the value that changes least on the user's machine
//! without being asked: nothing starts with the system, updates are
//! installed.
//!
//! Settings that are `None` or empty by default are not listed: devices
//! follow the system, the language follows the system, the display name is
//! not chosen. Shortcuts default to [`HotkeyBinding::Default`], whose keys
//! the platform shell supplies.
//!
//! [`HotkeyBinding::Default`]: super::HotkeyBinding::Default

use super::{
    CameraResolution, CodecChoice, FrameRate, InputMode, Light, ShareScale, UpdateChannel,
};

// --- Voice and audio ---

/// Voice activity, as in 1.x.
pub const INPUT_MODE: InputMode = InputMode::VoiceActivity;

/// The 1.x threshold of 0.10 on its meter, which runs from -60 dB to 0 dB.
pub const SENSITIVITY_DB: i32 = -54;

/// On, as in 1.x.
pub const NOISE_SUPPRESSION: bool = true;

/// Off, as in 1.x.
pub const ECHO_CANCELLATION: bool = false;

/// Off, as in 1.x (there: "normalise").
pub const AUTOMATIC_GAIN: bool = false;

/// Every volume starts unchanged: 100 percent.
pub const VOLUME: u16 = 100;

/// The microphone closes as soon as the push-to-talk key is released.
pub const PUSH_TO_TALK_RELEASE_MS: u16 = 0;

// --- Video and sharing ---

/// 720p, as in 1.x.
pub const CAMERA_RESOLUTION: CameraResolution = CameraResolution::P720;

/// 30 frames per second, which is what 1.x captures.
pub const CAMERA_FRAME_RATE: FrameRate = FrameRate::Fps30;

/// The best codec everyone in the room can decode.
pub const CODEC: CodecChoice = CodecChoice::Automatic;

/// The size of the source, as in 1.x.
pub const SHARE_SCALE: ShareScale = ShareScale::Source;

/// 60 frames per second, as in 1.x.
pub const SHARE_FRAME_RATE: FrameRate = FrameRate::Fps60;

/// 8 Mbit/s. 1.x has 2, which is too little for a whole screen at 60
/// frames a second: its encoder leaves pictures out.
pub const SHARE_BITRATE_KBPS: u32 = 8000;

/// A share sends the sound of what is shared.
pub const SHARE_AUDIO: bool = true;

// --- App and notifications ---

/// Mentions notify.
pub const NOTIFY_MENTIONS: bool = true;

/// Someone joining the user's room plays a sound, as in 1.x.
pub const NOTIFY_ROOM_JOINS: bool = true;

/// A stream going live does not notify.
pub const NOTIFY_STREAMS: bool = false;

/// The sound played with notifications.
pub const NOTIFICATION_SOUND: &str = "soft-chime";

/// The sound that is none: the client plays no sound at all.
pub const NO_SOUND: &str = "off";

/// "Do not disturb" is off.
pub const DO_NOT_DISTURB: bool = false;

/// The client does not register itself to start with the system.
pub const START_WITH_SYSTEM: bool = false;

/// The window opens when the client starts.
pub const START_MINIMISED: bool = false;

/// Closing the window keeps the client in the tray, as in 1.x.
pub const CLOSE_TO_TRAY: bool = true;

/// The diagnostics overlay is hidden, as in 1.x.
pub const DIAGNOSTICS_OVERLAY: bool = false;

/// The client updates to releases that are for everyone.
pub const UPDATE_CHANNEL: UpdateChannel = UpdateChannel::Stable;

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
