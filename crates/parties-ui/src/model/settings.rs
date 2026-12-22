//! Settings: which page is open, and what the Voice and audio page, the Video
//! and sharing page, the App and notifications page and the Storage page edit. The light and the blur of the Appearance
//! page, and its switch for the images of a chat, are fields of
//! [`ShellState`](super::ShellState).

use crate::{ON_A_MAC, msg};

/// The pages of Settings, in the order of its navigation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SettingsPage {
    Profile,
    Keys,
    #[default]
    VoiceAndAudio,
    VideoAndSharing,
    Hotkeys,
    AppAndNotifications,
    Appearance,
    Storage,
}

/// The two groups of the navigation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsGroup {
    You,
    App,
}

impl SettingsGroup {
    pub const ALL: [SettingsGroup; 2] = [Self::You, Self::App];

    pub fn label(self) -> &'static str {
        match self {
            Self::You => msg::settings_group_you(),
            Self::App => msg::settings_group_app(),
        }
    }
}

impl SettingsPage {
    pub const ALL: [SettingsPage; 8] = [
        Self::Profile,
        Self::Keys,
        Self::VoiceAndAudio,
        Self::VideoAndSharing,
        Self::Hotkeys,
        Self::AppAndNotifications,
        Self::Appearance,
        Self::Storage,
    ];

    /// The name in the navigation and the title of the page.
    pub fn label(self) -> &'static str {
        match self {
            Self::Profile => msg::settings_page_profile(),
            Self::Keys => msg::settings_page_keys(),
            Self::VoiceAndAudio => msg::settings_page_voice(),
            Self::VideoAndSharing => msg::settings_page_video(),
            Self::Hotkeys => msg::settings_page_hotkeys(),
            Self::AppAndNotifications => msg::settings_page_app(),
            Self::Appearance => msg::settings_page_appearance(),
            Self::Storage => msg::settings_page_storage(),
        }
    }

    pub const fn group(self) -> SettingsGroup {
        match self {
            Self::Profile | Self::Keys => SettingsGroup::You,
            Self::VoiceAndAudio
            | Self::VideoAndSharing
            | Self::Hotkeys
            | Self::AppAndNotifications
            | Self::Appearance
            | Self::Storage => SettingsGroup::App,
        }
    }

    /// A short name for element ids: "voice-and-audio".
    pub const fn slug(self) -> &'static str {
        match self {
            Self::Profile => "profile",
            Self::Keys => "keys",
            Self::VoiceAndAudio => "voice-and-audio",
            Self::VideoAndSharing => "video-and-sharing",
            Self::Hotkeys => "hotkeys",
            Self::AppAndNotifications => "app-and-notifications",
            Self::Appearance => "appearance",
            Self::Storage => "storage",
        }
    }
}

/// What the Voice and audio page shows and edits.
#[derive(Clone, Debug, PartialEq)]
pub struct VoiceSettings {
    /// The name of the microphone in use;
    /// [`VoiceSettings::no_microphone`] where there is none.
    pub input_device: String,
    /// There is no microphone: the system has none to list and none
    /// opens, or it does not let the client hear one. The field of the device says so and opens no list, and what
    /// only a microphone gives (its test, its level, the sensitivity) is
    /// shown as not available. What is kept for the day one is plugged in
    /// (how it opens, what cleans it up) stays as it is.
    pub no_microphone: bool,
    /// The name of the speakers or headphones in use.
    pub output_device: String,
    pub input_mode: InputMode,
    /// The microphone level right now: 0 is the bottom of the meter
    /// ([`VoiceSettings::METER_FLOOR_DB`]), 1 is 0 dB.
    pub input_level: f32,
    /// Anything quieter than this is not sent, in dB (the meter's floor to 0).
    pub sensitivity_db: i32,
    pub noise_suppression: bool,
    pub echo_cancellation: bool,
    pub automatic_gain: bool,
    /// Output volume in percent.
    pub output_volume: i32,
    /// The microphone test is on: the user hears their own microphone on
    /// the output device, as a room would hear it.
    pub microphone_test: bool,
    /// The test sound plays on the output device right now.
    pub output_test: bool,
}

impl VoiceSettings {
    /// The level at the left end of the input meter.
    pub const METER_FLOOR_DB: i32 = -60;

    /// What the field of the input device says where there is no
    /// microphone ([`VoiceSettings::no_microphone`]).
    pub fn no_microphone() -> &'static str {
        msg::voice_no_microphone()
    }

    /// The microphone level in dB.
    #[cfg(test)]
    pub fn input_level_db(&self) -> f32 {
        Self::METER_FLOOR_DB as f32 * (1.0 - self.input_level.clamp(0.0, 1.0))
    }

    /// Where the sensitivity sits on the meter, from 0 to 1.
    pub fn sensitivity_position(&self) -> f32 {
        let floor = Self::METER_FLOOR_DB as f32;
        ((self.sensitivity_db as f32 - floor) / -floor).clamp(0.0, 1.0)
    }

    /// The microphone is louder than the sensitivity: the voice is sent.
    pub fn voice_detected(&self) -> bool {
        self.input_level > 0.0 && self.input_level >= self.sensitivity_position()
    }
}

/// How the microphone is opened.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputMode {
    /// Transmit when the user speaks.
    VoiceActivity,
    /// Transmit while a key is held.
    PushToTalk,
}

impl InputMode {
    pub const ALL: [InputMode; 2] = [Self::VoiceActivity, Self::PushToTalk];

    pub fn label(self) -> &'static str {
        match self {
            Self::VoiceActivity => msg::voice_activity(),
            Self::PushToTalk => msg::voice_push_to_talk(),
        }
    }

    /// The line under the name.
    pub fn hint(self) -> &'static str {
        match self {
            Self::VoiceActivity => msg::voice_activity_hint(),
            Self::PushToTalk => msg::voice_push_to_talk_hint(),
        }
    }
}

/// What the Video and sharing page shows and edits.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VideoSettings {
    /// The name of the camera in use, and its format, ready to show:
    /// "1280 \u{d7} 720 (720p)", "30 fps". Where there is no camera the
    /// name says so ([`VideoSettings::no_camera`]).
    pub camera: String,
    pub camera_resolution: String,
    pub camera_frame_rate: String,
    /// The preview on the page is on: its camera runs, or is being
    /// opened. The picture has its own way to the page
    /// ([`ShellModel::camera_preview_surface`](crate::view_model::ShellModel::camera_preview_surface)).
    pub camera_preview: bool,
    /// The codec a screen share asks for.
    pub codec: CodecChoice,
    /// The encoder a share with that codec gets on this machine:
    /// "NVENC (GeForce RTX 5090), hardware". While the machine is
    /// still asked it says so ([`VideoSettings::looking_for_encoder`]).
    pub encoder: String,
    /// The format a screen share starts with, ready to show.
    pub share_resolution: String,
    pub share_frame_rate: String,
    /// The average bitrate of a screen share, in Mbps.
    pub share_bitrate_mbps: i32,
    /// The highest bitrate the user's roles allow where the user shares,
    /// in whole Mbps, when the slider reaches above it.
    pub share_bitrate_limit_mbps: Option<i32>,
    /// The highest picture the user's roles allow where the user shares,
    /// in pixels, when they limit it: a higher one is scaled down before
    /// it is sent. `None` without a limit, which is never a number.
    pub share_height_limit: Option<u32>,
    /// A share sends the sound of what is shared, unless turned off.
    pub share_audio: bool,
}

impl VideoSettings {
    /// What the field of the camera says where there is none.
    pub fn no_camera() -> &'static str {
        msg::video_no_camera()
    }

    /// What the field of the camera says until the cameras were listed.
    pub fn looking_for_cameras() -> &'static str {
        msg::camera_looking()
    }

    /// What the encoder read-out says until the encoders of the machine
    /// were found.
    pub fn looking_for_encoder() -> &'static str {
        msg::video_looking_for_encoder()
    }

    /// What it says on a machine that encodes nothing.
    pub fn no_encoder() -> &'static str {
        msg::video_no_encoder()
    }
}

/// The codec a screen share asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CodecChoice {
    /// The best one everyone in the room can decode.
    Automatic,
    Av1,
    H265,
    H264,
}

impl CodecChoice {
    pub const ALL: [CodecChoice; 4] = [Self::Automatic, Self::Av1, Self::H265, Self::H264];

    pub fn label(self) -> &'static str {
        match self {
            Self::Automatic => msg::video_codec_automatic(),
            Self::Av1 => "AV1",
            Self::H265 => "H.265",
            Self::H264 => "H.264",
        }
    }

    /// The line under the choices.
    pub fn hint(self) -> &'static str {
        match self {
            Self::Automatic => msg::video_codec_automatic_hint(),
            Self::Av1 | Self::H265 | Self::H264 => msg::video_codec_chosen_hint(),
        }
    }

    /// A short name for element ids.
    pub const fn slug(self) -> &'static str {
        match self {
            Self::Automatic => "automatic",
            Self::Av1 => "av1",
            Self::H265 => "h265",
            Self::H264 => "h264",
        }
    }
}

/// What the App and notifications page shows and edits.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppSettings {
    /// The switches of the page that are on.
    pub switches: Vec<AppSwitch>,
    /// The name of the language the user chose, or that it follows the
    /// system. `None` in a program with one language: nothing to choose.
    pub language: Option<String>,
    /// The name of the sound played with notifications and the other cues,
    /// or "Off".
    pub notification_sound: String,
    /// The cues play: a sound other than "Off" is chosen.
    pub sounds: bool,
    /// How loud the cues play, in percent. Stale here: its slider owns it.
    pub sound_volume: i32,
    /// "Do not disturb" is on: no notification and no sound of what others
    /// do.
    pub do_not_disturb: bool,
    /// The version that runs: "0.8.0".
    pub version: String,
    /// What a bug report should quote: "Parties 0.8.0 · protocol 2.0".
    pub build: String,
    /// The updater of this client. `None` in a build that has none, and in
    /// a copy no installer put where it is: the window then says nothing
    /// about updates.
    pub updates: Option<Updates>,
}

/// What the window knows about updates.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Updates {
    /// Which releases the client updates to.
    pub channel: UpdateChannel,
    /// What the updater does or found.
    pub state: UpdateState,
}

/// Which releases the client updates to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpdateChannel {
    Stable,
    /// Gets features earlier.
    Beta,
}

impl UpdateChannel {
    pub const ALL: [UpdateChannel; 2] = [Self::Stable, Self::Beta];

    pub fn label(self) -> &'static str {
        match self {
            Self::Stable => msg::app_channel_stable(),
            Self::Beta => msg::app_channel_beta(),
        }
    }

    pub const fn slug(self) -> &'static str {
        match self {
            Self::Stable => "stable",
            Self::Beta => "beta",
        }
    }
}

/// What the updater does or found. A version is ready to show: "0.8.1".
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdateState {
    /// It asks the feed.
    Checking,
    /// There is nothing newer.
    UpToDate,
    /// There is a newer version, and its staged rollout has not reached
    /// this computer.
    HeldBack(String),
    /// A newer version is on its way.
    Downloading(String),
    /// A newer version is on the disk, verified: a restart installs it.
    Ready(String),
    /// The last check came to no answer.
    Failed,
}

impl UpdateState {
    /// The version a restart installs.
    pub fn ready(&self) -> Option<&str> {
        match self {
            Self::Ready(version) => Some(version),
            _ => None,
        }
    }

    /// What the Updates card says of it.
    pub fn sentence(&self) -> String {
        match self {
            Self::Checking => msg::update_checking().to_owned(),
            Self::UpToDate => msg::update_none().to_owned(),
            Self::HeldBack(version) => msg::update_held_back(version),
            Self::Downloading(version) => msg::update_downloading(version),
            Self::Ready(version) => msg::update_installs(version),
            Self::Failed => msg::update_failed().to_owned(),
        }
    }
}

impl AppSettings {
    pub fn is_on(&self, switch: AppSwitch) -> bool {
        self.switches.contains(&switch)
    }

    pub fn set(&mut self, switch: AppSwitch, on: bool) {
        self.switches.retain(|entry| *entry != switch);
        if on {
            self.switches.push(switch);
        }
    }
}

/// What the Storage page shows and edits: the pictures kept on this
/// computer (the profile pictures of others and the images of chats), so
/// that they are not fetched again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StorageSettings {
    /// The most room the pictures may take, ready to show: "256 MB".
    pub picture_limit: String,
    /// How much is kept right now, ready to show: "38.2 MB in 412
    /// pictures", or [`StorageSettings::nothing_kept`].
    pub pictures_kept: String,
    /// There is something to clear.
    pub can_clear: bool,
    /// Pictures are kept on this computer at all. A client that was given
    /// no folder for them keeps none: the list of limits does not open and
    /// there is nothing to clear.
    pub keeps_pictures: bool,
}

impl StorageSettings {
    /// What the page says is kept while nothing is.
    pub fn nothing_kept() -> &'static str {
        msg::storage_nothing_kept()
    }

    /// What it says of a client that keeps no pictures on this computer.
    pub fn not_kept() -> &'static str {
        msg::storage_not_kept()
    }

    /// The limits the list offers, in mebibytes, smallest first: from the
    /// floor of the setting to its ceiling.
    pub const LIMITS_MIB: [u32; 7] = [64, 128, 256, 512, 1024, 2048, 4096];

    /// A limit as the list and its field show it: "256 MB", "1 GB".
    pub fn limit_label(mebibytes: u32) -> String {
        if mebibytes >= 1024 && mebibytes.is_multiple_of(1024) {
            msg::common_gigabytes(mebibytes / 1024)
        } else {
            msg::common_megabytes(mebibytes)
        }
    }
}

/// The settings of the App and notifications page that are on or off.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AppSwitch {
    NotifyMentions,
    NotifyRoomJoins,
    NotifyStreams,
    StartWithSystem,
    StartMinimised,
    CloseToTray,
    DiagnosticsOverlay,
}

impl AppSwitch {
    /// The name of the setting.
    pub fn title(self) -> &'static str {
        match self {
            Self::NotifyMentions => msg::app_notify_mentions(),
            Self::NotifyRoomJoins => msg::app_notify_joins(),
            Self::NotifyStreams => msg::app_notify_streams(),
            Self::StartWithSystem => msg::app_start_with_system(),
            Self::StartMinimised => msg::app_start_minimised(),
            Self::CloseToTray if ON_A_MAC => msg::app_close_to_tray_mac(),
            Self::CloseToTray => msg::app_close_to_tray(),
            Self::DiagnosticsOverlay => msg::app_overlay(),
        }
    }

    /// The line under the name.
    pub fn hint(self) -> &'static str {
        match self {
            Self::NotifyMentions => msg::app_notify_mentions_hint(),
            Self::NotifyRoomJoins => msg::app_notify_joins_hint(),
            Self::NotifyStreams => msg::app_notify_streams_hint(),
            Self::StartWithSystem => msg::app_start_with_system_hint(),
            Self::StartMinimised if ON_A_MAC => msg::app_start_minimised_hint_mac(),
            Self::StartMinimised => msg::app_start_minimised_hint(),
            Self::CloseToTray => msg::app_close_to_tray_hint(),
            Self::DiagnosticsOverlay => msg::app_overlay_hint(),
        }
    }

    /// A short name for element ids: "start-with-system".
    pub const fn slug(self) -> &'static str {
        match self {
            Self::NotifyMentions => "notify-mentions",
            Self::NotifyRoomJoins => "notify-room-joins",
            Self::NotifyStreams => "notify-streams",
            Self::StartWithSystem => "start-with-system",
            Self::StartMinimised => "start-minimised",
            Self::CloseToTray => "close-to-tray",
            Self::DiagnosticsOverlay => "diagnostics-overlay",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_app_switch_is_on_once_or_not_at_all() {
        let mut app = AppSettings {
            switches: vec![AppSwitch::CloseToTray],
            language: None,
            notification_sound: String::new(),
            sounds: true,
            sound_volume: 100,
            do_not_disturb: false,
            version: String::new(),
            build: String::new(),
            updates: None,
        };
        assert!(app.is_on(AppSwitch::CloseToTray));
        app.set(AppSwitch::CloseToTray, true);
        app.set(AppSwitch::StartMinimised, true);
        assert_eq!(
            app.switches,
            [AppSwitch::CloseToTray, AppSwitch::StartMinimised]
        );
        app.set(AppSwitch::CloseToTray, false);
        assert!(!app.is_on(AppSwitch::CloseToTray));
        assert!(app.is_on(AppSwitch::StartMinimised));
    }

    #[test]
    fn the_voice_is_detected_above_the_sensitivity() {
        let mut voice = VoiceSettings {
            input_device: String::new(),
            no_microphone: false,
            output_device: String::new(),
            input_mode: InputMode::VoiceActivity,
            input_level: 0.6,
            sensitivity_db: -36,
            noise_suppression: true,
            echo_cancellation: true,
            automatic_gain: false,
            output_volume: 80,
            microphone_test: false,
            output_test: false,
        };
        assert!((voice.input_level_db() + 24.0).abs() < 1e-4);
        assert_eq!(voice.sensitivity_position(), 0.4);
        assert!(voice.voice_detected());

        voice.sensitivity_db = -12;
        assert!(!voice.voice_detected());
        // Silence is never a voice, wherever the sensitivity is.
        voice.sensitivity_db = VoiceSettings::METER_FLOOR_DB;
        voice.input_level = 0.0;
        assert!(!voice.voice_detected());
    }

    #[test]
    fn a_limit_is_shown_in_the_largest_unit_that_is_whole() {
        let labels: Vec<String> = StorageSettings::LIMITS_MIB
            .into_iter()
            .map(StorageSettings::limit_label)
            .collect();
        assert_eq!(
            labels,
            [
                "64 MB", "128 MB", "256 MB", "512 MB", "1 GB", "2 GB", "4 GB"
            ]
        );
        assert_eq!(StorageSettings::limit_label(1536), "1536 MB");
    }

    #[test]
    fn every_page_is_listed_once_and_grouped() {
        let mut slugs: Vec<_> = SettingsPage::ALL.iter().map(|page| page.slug()).collect();
        slugs.sort_unstable();
        slugs.dedup();
        assert_eq!(slugs.len(), SettingsPage::ALL.len());

        let you = SettingsPage::ALL
            .iter()
            .filter(|page| page.group() == SettingsGroup::You)
            .count();
        assert_eq!(you, 2);
    }
}
