//! What the App and notifications page edits.

use super::access::{Access, Group};
use super::{VOLUME_RANGE, defaults};
use crate::limits::MAX_SETTING_TEXT_CHARS;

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
    /// Send a report when the client crashes. Kept by every build, and
    /// without effect in one that has nobody to send it to.
    pub crash_reports: bool,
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
            crash_reports: defaults::CRASH_REPORTS,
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
        access.bool("crash_reports", &mut self.crash_reports);
        access.parsed(
            "recent_emoji",
            &mut self.recent_emoji,
            recent_emoji_to_text,
            recent_emoji_from_text,
        );
    }
}
