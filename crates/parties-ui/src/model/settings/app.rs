//! What the App and notifications page shows and edits: its switches, the
//! sound of the client, the language, the build and its updates.

use super::super::Updates;
use crate::{ON_A_MAC, msg};

/// What the App and notifications page shows and edits.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppSettings {
    /// The switches of the page that are on.
    pub switches: Vec<AppSwitch>,
    /// The name of the language the user chose, or that it follows the
    /// system. `None` in a program with one language: nothing to choose.
    pub language: Option<String>,
    /// The name of the sound of the cues, or "Off".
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
    /// This client can send crash reports, and so has a switch for them. A
    /// build from source has nobody to send them to.
    pub reports_crashes: bool,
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

/// The settings of the App and notifications page that are on or off.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AppSwitch {
    /// A sound when somebody mentions the user.
    SoundMentions,
    /// A sound when somebody joins the user's room or leaves it.
    SoundRoom,
    /// A sound when a stream starts in the user's room.
    SoundStreams,
    /// The system says that somebody mentioned the user.
    NoticeMentions,
    /// The system says that somebody joined the user's room.
    NoticeRoom,
    /// The system says that a stream started in the user's room.
    NoticeStreams,
    /// The system says that the user's own stream lags.
    NoticeOwnStream,
    StartWithSystem,
    StartMinimised,
    CloseToTray,
    DiagnosticsOverlay,
    CrashReports,
}

impl AppSwitch {
    /// Every switch, in the order of the page.
    pub const ALL: [Self; 12] = [
        Self::SoundMentions,
        Self::SoundRoom,
        Self::SoundStreams,
        Self::NoticeMentions,
        Self::NoticeRoom,
        Self::NoticeStreams,
        Self::NoticeOwnStream,
        Self::StartWithSystem,
        Self::StartMinimised,
        Self::CloseToTray,
        Self::DiagnosticsOverlay,
        Self::CrashReports,
    ];

    /// The name of the setting.
    pub fn title(self) -> &'static str {
        match self {
            Self::SoundMentions | Self::NoticeMentions => msg::app_event_mentions(),
            Self::SoundRoom => msg::app_sound_room(),
            Self::NoticeRoom => msg::app_notice_room(),
            Self::SoundStreams | Self::NoticeStreams => msg::app_event_streams(),
            Self::NoticeOwnStream => msg::app_notice_own_stream(),
            Self::StartWithSystem => msg::app_start_with_system(),
            Self::StartMinimised => msg::app_start_minimised(),
            Self::CloseToTray if ON_A_MAC => msg::app_close_to_tray_mac(),
            Self::CloseToTray => msg::app_close_to_tray(),
            Self::DiagnosticsOverlay => msg::app_overlay(),
            Self::CrashReports => msg::app_crash_reports(),
        }
    }

    /// The line under the name.
    pub fn hint(self) -> &'static str {
        match self {
            Self::SoundMentions => msg::app_sound_mentions_hint(),
            Self::NoticeMentions => msg::app_notice_mentions_hint(),
            Self::SoundRoom => msg::app_sound_room_hint(),
            Self::NoticeRoom => msg::app_notice_room_hint(),
            Self::SoundStreams | Self::NoticeStreams => msg::app_event_streams_hint(),
            Self::NoticeOwnStream => msg::app_notice_own_stream_hint(),
            Self::StartWithSystem => msg::app_start_with_system_hint(),
            Self::StartMinimised if ON_A_MAC => msg::app_start_minimised_hint_mac(),
            Self::StartMinimised => msg::app_start_minimised_hint(),
            Self::CloseToTray => msg::app_close_to_tray_hint(),
            Self::DiagnosticsOverlay => msg::app_overlay_hint(),
            Self::CrashReports => msg::app_crash_reports_hint(),
        }
    }

    /// What a screen reader calls a switch of an event: its title alone is
    /// that of two switches, one of the sound and one of the notification.
    /// `None` for a switch that its title tells from every other.
    pub fn spoken_name(self) -> Option<String> {
        match self {
            Self::SoundMentions | Self::SoundRoom | Self::SoundStreams => {
                Some(msg::app_switch_of_sound(self.title()))
            }
            Self::NoticeMentions
            | Self::NoticeRoom
            | Self::NoticeStreams
            | Self::NoticeOwnStream => Some(msg::app_switch_of_notification(self.title())),
            Self::StartWithSystem
            | Self::StartMinimised
            | Self::CloseToTray
            | Self::DiagnosticsOverlay
            | Self::CrashReports => None,
        }
    }

    /// A short name for element ids: "start-with-system".
    pub const fn slug(self) -> &'static str {
        match self {
            Self::SoundMentions => "sound-mentions",
            Self::SoundRoom => "sound-room",
            Self::SoundStreams => "sound-streams",
            Self::NoticeMentions => "notice-mentions",
            Self::NoticeRoom => "notice-room",
            Self::NoticeStreams => "notice-streams",
            Self::NoticeOwnStream => "notice-own-stream",
            Self::StartWithSystem => "start-with-system",
            Self::StartMinimised => "start-minimised",
            Self::CloseToTray => "close-to-tray",
            Self::DiagnosticsOverlay => "diagnostics-overlay",
            Self::CrashReports => "crash-reports",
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
            reports_crashes: false,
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
    fn no_two_switches_are_called_the_same() {
        let called = |switch: AppSwitch| {
            let title = || switch.title().to_owned();
            switch.spoken_name().unwrap_or_else(title)
        };
        let mut names: Vec<String> = AppSwitch::ALL.into_iter().map(called).collect();
        assert_eq!(names[0], "Mentions, sound");
        assert_eq!(names[3], "Mentions, notification");
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), AppSwitch::ALL.len());
    }
}
