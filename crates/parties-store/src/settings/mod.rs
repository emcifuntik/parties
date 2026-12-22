//! Typed application settings: one group for every page of Settings.
//!
//! | Group | Page of Settings | Rows |
//! |---|---|---|
//! | [`AccountSettings`] | Profile, Keys | `account.*` |
//! | [`VoiceSettings`] | Voice and audio | `voice.*` |
//! | [`VideoSettings`] | Video and sharing | `video.*` |
//! | [`HotkeySettings`] | Hotkeys | `hotkeys.*` |
//! | [`AppSettings`] | App and notifications | `app.*` |
//! | [`AppearanceSettings`] | Appearance | `appearance.*` |
//! | [`StorageSettings`] | Storage | `storage.*` |
//!
//! The pages also show things that are not settings and are stored
//! elsewhere or not at all: the picture ([`crate::picture`]), the name in
//! each party ([`crate::parties`]), the keys ([`crate::identity`]), and what
//! the client measures or finds (the microphone level, the encoder, the
//! version).
//!
//! # Defaults
//!
//! Every default is a constant in [`defaults`], and `Default` of each group
//! is built from them. The table keeps one row per value that differs from
//! its default: a setting the user never touched has no row and follows the
//! default of the version that reads it.
//!
//! # Bounds
//!
//! Numbers have a range, named next to the group. A number outside its
//! range is brought to the nearest bound when a group is written and when
//! it is read. A row this version cannot use (a type it does not expect, a
//! name a later version added) reads as the default.

use std::ops::RangeInclusive;

use crate::db::Store;
use crate::error::StoreError;
use crate::limits::{MAX_DISPLAY_NAME_CHARS, MAX_SETTING_TEXT_CHARS};

/// Declares a setting that is one of a few named values.
macro_rules! choice {
    (
        $(#[$meta:meta])*
        $name:ident {
            $($(#[$variant_meta:meta])* $variant:ident => $text:literal),+ $(,)?
        }
    ) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum $name {
            $($(#[$variant_meta])* $variant),+
        }

        impl $name {
            /// Every value, in the order of the page that shows them.
            pub const ALL: &[Self] = &[$(Self::$variant),+];

            /// The stable name the database keeps.
            #[must_use]
            pub const fn name(self) -> &'static str {
                match self {
                    $(Self::$variant => $text),+
                }
            }

            /// The value with that name.
            #[must_use]
            pub fn from_name(name: &str) -> Option<Self> {
                Self::ALL.iter().copied().find(|value| value.name() == name)
            }
        }

        impl $crate::settings::access::Choice for $name {
            fn name(self) -> &'static str {
                Self::name(self)
            }

            fn from_name(name: &str) -> Option<Self> {
                Self::from_name(name)
            }
        }
    };
}

mod access;
pub mod defaults;
mod hotkeys;

use access::{Access, Group};
pub use hotkeys::{Chord, HotkeyAction, HotkeyBinding, HotkeySettings, Key, Modifiers};

/// The range of every volume, in percent. 100 is unchanged; above it the
/// sound is amplified.
pub const VOLUME_RANGE: RangeInclusive<u16> = 0..=200;

/// The range of the voice-activity sensitivity, in dB: the floor of the
/// input meter to full scale.
pub const SENSITIVITY_RANGE: RangeInclusive<i32> = -60..=0;

/// The range of the push-to-talk release delay, in milliseconds.
pub const PUSH_TO_TALK_RELEASE_RANGE: RangeInclusive<u16> = 0..=1000;

/// The range of the average bitrate of a screen share, in kbit/s.
pub const SHARE_BITRATE_RANGE: RangeInclusive<u32> = 500..=50_000;

/// The range of the limit of the picture cache on disk, in mebibytes.
///
/// The floor is twice what the engine holds of such pictures in memory
/// (eight of the longest images a chat shows in place): a cache on disk
/// that held less than memory does would save no fetch. The ceiling keeps
/// a setting that was written wrong from filling a disk: at the size of a
/// usual screenshot it is some ten thousand images.
pub const PICTURE_CACHE_RANGE_MIB: RangeInclusive<u32> = 64..=4096;

choice! {
    /// How the microphone is opened.
    InputMode {
        /// Transmit when the user speaks.
        VoiceActivity => "voice-activity",
        /// Transmit while a key is held.
        PushToTalk => "push-to-talk",
    }
}

choice! {
    /// The picture size a camera is asked for.
    CameraResolution {
        /// 640 by 480.
        P480 => "480p",
        /// 1280 by 720.
        P720 => "720p",
        /// 1920 by 1080.
        P1080 => "1080p",
    }
}

impl CameraResolution {
    /// The height in pixels.
    #[must_use]
    pub const fn height(self) -> u32 {
        match self {
            Self::P480 => 480,
            Self::P720 => 720,
            Self::P1080 => 1080,
        }
    }
}

choice! {
    /// Frames per second of a camera or a screen share.
    FrameRate {
        /// 15 frames per second.
        Fps15 => "15",
        /// 30 frames per second.
        Fps30 => "30",
        /// 60 frames per second.
        Fps60 => "60",
        /// 120 frames per second.
        Fps120 => "120",
    }
}

impl FrameRate {
    /// Frames per second.
    #[must_use]
    pub const fn fps(self) -> u32 {
        match self {
            Self::Fps15 => 15,
            Self::Fps30 => 30,
            Self::Fps60 => 60,
            Self::Fps120 => 120,
        }
    }
}

choice! {
    /// The codec a screen share asks for. Whatever is chosen, the publisher
    /// falls back to H.264 when someone in the room cannot decode it.
    CodecChoice {
        /// The best one everyone in the room can decode.
        Automatic => "automatic",
        /// AV1.
        Av1 => "av1",
        /// H.265.
        H265 => "h265",
        /// H.264.
        H264 => "h264",
    }
}

choice! {
    /// The size of a screen share, relative to what is shared.
    ShareScale {
        /// The size of the source.
        Source => "source",
        /// Three quarters of the width and the height.
        ThreeQuarters => "three-quarters",
        /// Half of the width and the height.
        Half => "half",
        /// A quarter of the width and the height.
        Quarter => "quarter",
    }
}

choice! {
    /// Which releases the client updates to.
    UpdateChannel {
        /// The releases for everyone.
        Stable => "stable",
        /// Releases before they are for everyone.
        Beta => "beta",
    }
}

choice! {
    /// The light of the Glass design: the backdrop and the accent colour.
    Light {
        /// Night.
        Night => "night",
        /// Ember.
        Ember => "ember",
        /// Smoke.
        Smoke => "smoke",
        /// Ocean.
        Ocean => "ocean",
        /// Dusk.
        Dusk => "dusk",
        /// Rose.
        Rose => "rose",
        /// Honey.
        Honey => "honey",
        /// Moss.
        Moss => "moss",
    }
}

/// What the Profile and Keys pages edit that is not a picture, a party or a
/// key.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AccountSettings {
    /// The name the user goes by wherever a party has no nickname. Empty
    /// until the user has chosen one.
    pub display_name: String,
}

impl Group for AccountSettings {
    const PREFIX: &'static str = "account";

    fn fields(&mut self, access: &mut Access<'_>) {
        access.name(
            "display_name",
            &mut self.display_name,
            "display name",
            MAX_DISPLAY_NAME_CHARS,
        );
    }
}

/// What the Voice and audio page edits, and the other volumes of the
/// mixer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VoiceSettings {
    /// The name of the microphone; `None` follows the system's default.
    pub input_device: Option<String>,
    /// The name of the speakers or headphones; `None` follows the system's
    /// default.
    pub output_device: Option<String>,
    /// How the microphone is opened.
    pub input_mode: InputMode,
    /// Anything quieter than this is not sent, in dB
    /// ([`SENSITIVITY_RANGE`]).
    pub sensitivity_db: i32,
    /// Noise suppression.
    pub noise_suppression: bool,
    /// Echo cancellation.
    pub echo_cancellation: bool,
    /// Automatic gain control.
    pub automatic_gain: bool,
    /// The volume of voices, in percent ([`VOLUME_RANGE`]).
    pub output_volume: u16,
    /// How long the microphone stays open after the push-to-talk key is
    /// released, in milliseconds ([`PUSH_TO_TALK_RELEASE_RANGE`]).
    pub push_to_talk_release_ms: u16,
    /// The volume of the sound of a watched stream, in percent.
    pub stream_volume: u16,
    /// The volume of auxiliary audio others send, in percent.
    pub auxiliary_volume: u16,
    /// The gain of the auxiliary audio this client sends, in percent.
    pub auxiliary_send_volume: u16,
}

impl Default for VoiceSettings {
    fn default() -> Self {
        Self {
            input_device: None,
            output_device: None,
            input_mode: defaults::INPUT_MODE,
            sensitivity_db: defaults::SENSITIVITY_DB,
            noise_suppression: defaults::NOISE_SUPPRESSION,
            echo_cancellation: defaults::ECHO_CANCELLATION,
            automatic_gain: defaults::AUTOMATIC_GAIN,
            output_volume: defaults::VOLUME,
            push_to_talk_release_ms: defaults::PUSH_TO_TALK_RELEASE_MS,
            stream_volume: defaults::VOLUME,
            auxiliary_volume: defaults::VOLUME,
            auxiliary_send_volume: defaults::VOLUME,
        }
    }
}

impl Group for VoiceSettings {
    const PREFIX: &'static str = "voice";

    fn fields(&mut self, access: &mut Access<'_>) {
        let device = MAX_SETTING_TEXT_CHARS;
        access.text(
            "input_device",
            &mut self.input_device,
            "input device",
            device,
        );
        access.text(
            "output_device",
            &mut self.output_device,
            "output device",
            device,
        );
        access.choice("input_mode", &mut self.input_mode);
        access.int(
            "sensitivity_db",
            &mut self.sensitivity_db,
            SENSITIVITY_RANGE,
        );
        access.bool("noise_suppression", &mut self.noise_suppression);
        access.bool("echo_cancellation", &mut self.echo_cancellation);
        access.bool("automatic_gain", &mut self.automatic_gain);
        access.int("output_volume", &mut self.output_volume, VOLUME_RANGE);
        access.int(
            "push_to_talk_release_ms",
            &mut self.push_to_talk_release_ms,
            PUSH_TO_TALK_RELEASE_RANGE,
        );
        access.int("stream_volume", &mut self.stream_volume, VOLUME_RANGE);
        access.int("auxiliary_volume", &mut self.auxiliary_volume, VOLUME_RANGE);
        access.int(
            "auxiliary_send_volume",
            &mut self.auxiliary_send_volume,
            VOLUME_RANGE,
        );
    }
}

/// What the Video and sharing page edits.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VideoSettings {
    /// The name of the camera; `None` takes the first one.
    pub camera_device: Option<String>,
    /// The picture size the camera is asked for.
    pub camera_resolution: CameraResolution,
    /// The frame rate the camera is asked for.
    pub camera_frame_rate: FrameRate,
    /// The codec a screen share asks for.
    pub codec: CodecChoice,
    /// The size a screen share starts with.
    pub share_scale: ShareScale,
    /// The frame rate a screen share starts with.
    pub share_frame_rate: FrameRate,
    /// The average bitrate of a screen share, in kbit/s
    /// ([`SHARE_BITRATE_RANGE`]).
    pub share_bitrate_kbps: u32,
    /// Whether a share sends the sound of what is shared.
    pub share_audio: bool,
}

impl Default for VideoSettings {
    fn default() -> Self {
        Self {
            camera_device: None,
            camera_resolution: defaults::CAMERA_RESOLUTION,
            camera_frame_rate: defaults::CAMERA_FRAME_RATE,
            codec: defaults::CODEC,
            share_scale: defaults::SHARE_SCALE,
            share_frame_rate: defaults::SHARE_FRAME_RATE,
            share_bitrate_kbps: defaults::SHARE_BITRATE_KBPS,
            share_audio: defaults::SHARE_AUDIO,
        }
    }
}

impl Group for VideoSettings {
    const PREFIX: &'static str = "video";

    fn fields(&mut self, access: &mut Access<'_>) {
        access.text(
            "camera_device",
            &mut self.camera_device,
            "camera",
            MAX_SETTING_TEXT_CHARS,
        );
        access.choice("camera_resolution", &mut self.camera_resolution);
        access.choice("camera_frame_rate", &mut self.camera_frame_rate);
        access.choice("codec", &mut self.codec);
        access.choice("share_scale", &mut self.share_scale);
        access.choice("share_frame_rate", &mut self.share_frame_rate);
        access.int(
            "share_bitrate_kbps",
            &mut self.share_bitrate_kbps,
            SHARE_BITRATE_RANGE,
        );
        access.bool("share_audio", &mut self.share_audio);
    }
}

/// What the App and notifications page edits.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppSettings {
    /// Notify when someone mentions the user.
    pub notify_mentions: bool,
    /// Play a sound when someone joins the user's voice room.
    pub notify_room_joins: bool,
    /// Notify when a screen share or a camera goes live.
    pub notify_streams: bool,
    /// The name of the sound played with notifications.
    pub notification_sound: String,
    /// The volume of notification sounds, in percent ([`VOLUME_RANGE`]).
    pub notification_volume: u16,
    /// "Do not disturb": no notification and no sound of what others do,
    /// and the presence sent to every party the client connects to.
    pub do_not_disturb: bool,
    /// Open the client when the user signs in to the system.
    pub start_with_system: bool,
    /// Open straight to the tray.
    pub start_minimised: bool,
    /// Closing the window keeps the client running in the tray.
    pub close_to_tray: bool,
    /// The language of the interface as a language tag ("en"); `None`
    /// follows the system.
    pub language: Option<String>,
    /// Show the diagnostics overlay.
    pub diagnostics_overlay: bool,
    /// Which releases the client updates to. Kept by every build, and
    /// without effect in one that has no updater.
    pub update_channel: UpdateChannel,
    /// The emoji the user picked last, newest first: the first page of
    /// the emoji picker. At most [`MAX_RECENT_EMOJI`], each at most
    /// [`MAX_EMOJI_LEN`] bytes and without white space; what does not fit
    /// is not kept.
    pub recent_emoji: Vec<String>,
}

/// How many picked emoji the settings keep.
pub const MAX_RECENT_EMOJI: usize = 32;
/// The longest emoji the settings keep, in bytes: the bound a party puts
/// on the emoji of a reaction.
pub const MAX_EMOJI_LEN: usize = 32;

/// The row of the recent emoji: the emoji with a space between them.
/// `None` for none, which has no row.
#[allow(
    clippy::ptr_arg,
    reason = "the shape `Access::parsed` writes with: the field as it is"
)]
fn recent_emoji_to_text(recent: &Vec<String>) -> Option<String> {
    let kept: Vec<&str> = recent
        .iter()
        .map(String::as_str)
        .filter(|emoji| is_kept_emoji(emoji))
        .take(MAX_RECENT_EMOJI)
        .collect();
    (!kept.is_empty()).then(|| kept.join(" "))
}

/// The recent emoji of a row. A row is read whatever it holds: a part
/// that is not what [`recent_emoji_to_text`] writes is left out.
#[allow(
    clippy::unnecessary_wraps,
    reason = "the shape `Access::parsed` reads with"
)]
fn recent_emoji_from_text(text: &str) -> Option<Vec<String>> {
    Some(
        text.split(' ')
            .filter(|emoji| is_kept_emoji(emoji))
            .take(MAX_RECENT_EMOJI)
            .map(str::to_owned)
            .collect(),
    )
}

/// Whether `emoji` is something the row of the recent emoji keeps: not
/// empty, not long, and without a letter, a digit, white space or a
/// control character. Which emoji there are is for the window to know.
fn is_kept_emoji(emoji: &str) -> bool {
    !emoji.is_empty()
        && emoji.len() <= MAX_EMOJI_LEN
        && !emoji.chars().any(|character| {
            character.is_alphanumeric() || character.is_whitespace() || character.is_control()
        })
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            notify_mentions: defaults::NOTIFY_MENTIONS,
            notify_room_joins: defaults::NOTIFY_ROOM_JOINS,
            notify_streams: defaults::NOTIFY_STREAMS,
            notification_sound: defaults::NOTIFICATION_SOUND.to_owned(),
            notification_volume: defaults::VOLUME,
            do_not_disturb: defaults::DO_NOT_DISTURB,
            start_with_system: defaults::START_WITH_SYSTEM,
            start_minimised: defaults::START_MINIMISED,
            close_to_tray: defaults::CLOSE_TO_TRAY,
            language: None,
            diagnostics_overlay: defaults::DIAGNOSTICS_OVERLAY,
            update_channel: defaults::UPDATE_CHANNEL,
            recent_emoji: Vec::new(),
        }
    }
}

impl Group for AppSettings {
    const PREFIX: &'static str = "app";

    fn fields(&mut self, access: &mut Access<'_>) {
        access.bool("notify_mentions", &mut self.notify_mentions);
        access.bool("notify_room_joins", &mut self.notify_room_joins);
        access.bool("notify_streams", &mut self.notify_streams);
        access.name(
            "notification_sound",
            &mut self.notification_sound,
            "notification sound",
            MAX_SETTING_TEXT_CHARS,
        );
        access.int(
            "notification_volume",
            &mut self.notification_volume,
            VOLUME_RANGE,
        );
        access.bool("do_not_disturb", &mut self.do_not_disturb);
        access.bool("start_with_system", &mut self.start_with_system);
        access.bool("start_minimised", &mut self.start_minimised);
        access.bool("close_to_tray", &mut self.close_to_tray);
        access.text(
            "language",
            &mut self.language,
            "language",
            MAX_SETTING_TEXT_CHARS,
        );
        access.bool("diagnostics_overlay", &mut self.diagnostics_overlay);
        access.choice("update_channel", &mut self.update_channel);
        access.parsed(
            "recent_emoji",
            &mut self.recent_emoji,
            recent_emoji_to_text,
            recent_emoji_from_text,
        );
    }
}

/// What the Appearance page edits.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppearanceSettings {
    /// The light.
    pub light: Light,
    /// Whether glass blurs what is behind it. The page shows the opposite,
    /// as "Reduce transparency".
    pub backdrop_blur: bool,
    /// Whether the images of the chat on show are fetched and drawn where
    /// their messages are. Off, an image is a file like any other until
    /// the user asks to see it.
    pub show_chat_images: bool,
    /// Whether the interface moves less ("Reduce motion"): what would
    /// slide or grow fades or is there at once. The system's own setting
    /// asks for the same without this.
    pub reduce_motion: bool,
}

impl Default for AppearanceSettings {
    fn default() -> Self {
        Self {
            light: defaults::LIGHT,
            backdrop_blur: defaults::BACKDROP_BLUR,
            show_chat_images: defaults::SHOW_CHAT_IMAGES,
            reduce_motion: defaults::REDUCE_MOTION,
        }
    }
}

impl Group for AppearanceSettings {
    const PREFIX: &'static str = "appearance";

    fn fields(&mut self, access: &mut Access<'_>) {
        access.choice("light", &mut self.light);
        access.bool("backdrop_blur", &mut self.backdrop_blur);
        access.bool("show_chat_images", &mut self.show_chat_images);
        access.bool("reduce_motion", &mut self.reduce_motion);
    }
}

/// What the Storage page edits.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StorageSettings {
    /// The most the pictures kept on disk may take (the profile pictures
    /// of others and the images of chats), in mebibytes
    /// ([`PICTURE_CACHE_RANGE_MIB`]). What was used longest ago goes
    /// first.
    pub picture_cache_mib: u32,
}

impl Default for StorageSettings {
    fn default() -> Self {
        Self {
            picture_cache_mib: defaults::PICTURE_CACHE_MIB,
        }
    }
}

impl Group for StorageSettings {
    const PREFIX: &'static str = "storage";

    fn fields(&mut self, access: &mut Access<'_>) {
        access.int(
            "picture_cache_mib",
            &mut self.picture_cache_mib,
            PICTURE_CACHE_RANGE_MIB,
        );
    }
}

/// Every group of settings.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Settings {
    /// Profile and Keys.
    pub account: AccountSettings,
    /// Voice and audio.
    pub voice: VoiceSettings,
    /// Video and sharing.
    pub video: VideoSettings,
    /// Hotkeys.
    pub hotkeys: HotkeySettings,
    /// App and notifications.
    pub app: AppSettings,
    /// Appearance.
    pub appearance: AppearanceSettings,
    /// Storage.
    pub storage: StorageSettings,
}

/// Declares the two methods of [`Store`] that read and write one group.
macro_rules! group_methods {
    ($($page:literal: $get:ident, $set:ident => $group:ty;)+) => {
        impl Store {
            $(
                #[doc = concat!("The settings of ", $page, ".")]
                ///
                /// # Errors
                ///
                /// [`StoreError::Database`].
                pub fn $get(&self) -> Result<$group, StoreError> {
                    access::load(&self.conn)
                }

                #[doc = concat!("Writes the settings of ", $page, ".")]
                ///
                /// # Errors
                ///
                /// [`StoreError::Text`] for a text that does not fit its
                /// field; nothing is written then.
                pub fn $set(&mut self, settings: &$group) -> Result<(), StoreError> {
                    let transaction = self.conn.transaction()?;
                    access::save(&transaction, settings)?;
                    transaction.commit()?;
                    Ok(())
                }
            )+
        }
    };
}

group_methods! {
    "the Profile and Keys pages": account_settings, set_account_settings => AccountSettings;
    "the Voice and audio page": voice_settings, set_voice_settings => VoiceSettings;
    "the Video and sharing page": video_settings, set_video_settings => VideoSettings;
    "the Hotkeys page": hotkey_settings, set_hotkey_settings => HotkeySettings;
    "the App and notifications page": app_settings, set_app_settings => AppSettings;
    "the Appearance page": appearance_settings, set_appearance_settings => AppearanceSettings;
    "the Storage page": storage_settings, set_storage_settings => StorageSettings;
}

impl Store {
    /// Every group of settings.
    ///
    /// # Errors
    ///
    /// [`StoreError::Database`].
    pub fn settings(&self) -> Result<Settings, StoreError> {
        load_all(&self.conn)
    }

    /// Writes every group of settings, all of them or none.
    ///
    /// # Errors
    ///
    /// [`StoreError::Text`] for a text that does not fit its field.
    pub fn set_settings(&mut self, settings: &Settings) -> Result<(), StoreError> {
        let transaction = self.conn.transaction()?;
        save_all(&transaction, settings)?;
        transaction.commit()?;
        Ok(())
    }
}

/// Writes every group. For use inside a transaction.
pub(crate) fn save_all(conn: &rusqlite::Connection, settings: &Settings) -> Result<(), StoreError> {
    access::save(conn, &settings.account)?;
    access::save(conn, &settings.voice)?;
    access::save(conn, &settings.video)?;
    access::save(conn, &settings.hotkeys)?;
    access::save(conn, &settings.app)?;
    access::save(conn, &settings.appearance)?;
    access::save(conn, &settings.storage)
}

/// Reads every group. For use inside a transaction.
pub(crate) fn load_all(conn: &rusqlite::Connection) -> Result<Settings, StoreError> {
    Ok(Settings {
        account: access::load(conn)?,
        voice: access::load(conn)?,
        video: access::load(conn)?,
        hotkeys: access::load(conn)?,
        app: access::load(conn)?,
        appearance: access::load(conn)?,
        storage: access::load(conn)?,
    })
}
