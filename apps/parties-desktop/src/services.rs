//! What the shell asks of the operating system, each behind a small trait.
//!
//! "The shell knows the operating system"
//! (`docs/architecture/08-client-design.md` section 1), and this module is
//! where that knowledge is fenced in. Everything above it is written
//! against these traits; [`crate::os`] implements them for Windows, and
//! [`fake`] for tests. A shell for macOS is another set of implementations
//! and nothing else: the composition ([`crate::shell`]) does not change.
//!
//! | Trait | What | Windows |
//! |---|---|---|
//! | [`Clipboard`] | Put a text on the clipboard | `arboard` |
//! | [`FileDialogs`] | The system's open and save dialogs | `rfd` |
//! | [`crate::hotkeys::KeySource`] | The keys that are down right now | `GetAsyncKeyState` |
//! | [`Autostart`] | Start the client when the user signs in | The per-user `Run` key |
//! | [`LinkHandler`] | Be the program that opens `parties://` links | `HKCU\Software\Classes\parties` |
//! | [`Notifier`] | A notification of the system | A toast |
//! | [`CueSink`] | Play an interface sound | An output stream of `parties-audio` |
//! | [`FileManager`] | Show a folder | Explorer |
//! | [`Browser`] | Open a web address | `ShellExecute`, through lurq |
//! | [`TimeZone`] | The user's offset from UTC at an instant | The `time` crate |
//! | [`crate::updates::Installer`] | Install an update, and say who signed it | `CreateProcess`, `WinVerifyTrust` |
//! | [`WindowControl`] | Show, hide and end the main window, and make it fill its screen | lurq and three Win32 calls |
//!
//! The tray is not here: its icon lives on the window's thread and is made
//! by `main` ([`crate::os::tray`]); what it reports is a [`TrayEvent`] for
//! [`crate::shell::Shell::tray_event`].

use std::path::{Path, PathBuf};
use std::sync::Arc;

use parties_audio::sounds::Cue;
use parties_ui::live::authenticator::Authenticator;

use crate::hotkeys::KeySource;
use crate::policy::Awake;
use crate::updates::Installer;

/// Why the system did not do what was asked. The text is the system's own
/// description, for the log; it holds nothing of the user.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ServiceError {
    /// There is no implementation for this system yet.
    #[error("not available on this system")]
    Unsupported,
    /// The system reported a failure.
    #[error("{0}")]
    Failed(String),
}

impl ServiceError {
    /// A failure with the system's description of it.
    pub fn failed(error: impl core::fmt::Display) -> Self {
        Self::Failed(error.to_string())
    }
}

/// The clipboard.
pub trait Clipboard: Send + Sync {
    /// Replaces what the clipboard holds with `text`.
    ///
    /// # Errors
    ///
    /// What the system reports.
    fn set_text(&self, text: &str) -> Result<(), ServiceError>;
}

/// The file dialogs of the system. Every method blocks until the user has
/// answered, so the shell never calls one on the window's thread; `None`
/// (or nothing) is the user closing the dialog.
pub trait FileDialogs: Send + Sync {
    /// A file to restore an identity from.
    fn open_key_file(&self) -> Option<PathBuf>;

    /// Where the recovery phrase is saved; `suggested` is the file name
    /// the dialog starts with.
    fn save_recovery_phrase(&self, suggested: &str) -> Option<PathBuf>;

    /// A picture for a profile.
    fn open_picture(&self) -> Option<PathBuf>;

    /// Files to attach to a message.
    fn open_attachments(&self) -> Vec<PathBuf>;

    /// Where a file of a message is saved. `suggested` is the name the
    /// file has in the party: text of another member. An implementation
    /// shows it cleaned ([`suggested_file_name`]) and builds no path from
    /// it.
    fn save_download(&self, suggested: &str) -> Option<PathBuf>;
}

/// The longest file name a save dialog is opened with, in characters.
const MAX_SUGGESTED_NAME: usize = 120;

/// What a save dialog is opened with when the name of the file is of no
/// use.
const FALLBACK_NAME: &str = "download";

/// The name a save dialog starts with for a file another member sent.
///
/// The name is that member's text. A dialog takes a path where it takes a
/// name, so `..\\Startup\\x.exe` would point it at another folder, and a
/// user who only presses "Save" would write there. So only what follows
/// the last separator is kept; the characters a file name cannot hold,
/// control characters and the marks that turn the direction of text
/// (which hide an extension) are dropped; spaces and dots are trimmed
/// from the ends; the length is bounded; and a name of a device of
/// Windows (`CON`, `NUL`, `COM1`) or nothing at all becomes `download`.
#[must_use]
pub fn suggested_file_name(name: &str) -> String {
    let last = name.rsplit(['/', '\\', ':']).next().unwrap_or("");
    let kept: String = last
        .chars()
        .filter(|c| {
            !c.is_control()
                && !matches!(c, '<' | '>' | '"' | '|' | '?' | '*')
                && !matches!(
                    c,
                    '\u{200e}' | '\u{200f}' | '\u{061c}' | '\u{202a}'..='\u{202e}'
                        | '\u{2066}'..='\u{2069}'
                )
        })
        .take(MAX_SUGGESTED_NAME)
        .collect();
    let trimmed = kept.trim_matches([' ', '.']);
    // `NUL.txt` is the device as much as `NUL` is.
    let stem = trimmed
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end()
        .to_ascii_uppercase();
    let mut number = stem
        .strip_prefix("COM")
        .or_else(|| stem.strip_prefix("LPT"))
        .unwrap_or("")
        .chars();
    // Windows takes the superscript digits of Latin-1 for digits here.
    let device = matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || matches!(
        (number.next(), number.next()),
        (Some('0'..='9' | '¹' | '²' | '³'), None)
    );
    if trimmed.is_empty() || device {
        FALLBACK_NAME.to_owned()
    } else {
        trimmed.to_owned()
    }
}

/// Starting the client when the user signs in to the system. Per user,
/// without elevation.
pub trait Autostart: Send + Sync {
    /// Whether the system starts the client at sign-in.
    ///
    /// # Errors
    ///
    /// What the system reports.
    fn is_enabled(&self) -> Result<bool, ServiceError>;

    /// Makes the system start the client at sign-in, or not.
    ///
    /// # Errors
    ///
    /// What the system reports.
    fn set_enabled(&self, enabled: bool) -> Result<(), ServiceError>;
}

/// Being the program the system opens `parties://` links with. Per user.
pub trait LinkHandler: Send + Sync {
    /// Registers this executable as the handler.
    ///
    /// # Errors
    ///
    /// What the system reports.
    fn register(&self) -> Result<(), ServiceError>;
}

/// A notification of the system.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notification {
    /// The headline: the party.
    pub title: String,
    /// What happened: "Mila joined Lobby".
    pub body: String,
}

/// The notifications of the system.
pub trait Notifier: Send + Sync {
    /// Shows a notification.
    ///
    /// # Errors
    ///
    /// What the system reports.
    fn notify(&self, notification: &Notification) -> Result<(), ServiceError>;
}

/// Where interface sounds are played.
pub trait CueSink: Send + Sync {
    /// Plays a cue at a volume given as a slider position, 0 to 2.
    fn play(&self, cue: Cue, volume: f32);

    /// The client ends: whatever plays is cut off and the device closed.
    fn stop(&self) {}
}

/// The file manager of the system.
pub trait FileManager: Send + Sync {
    /// Opens a folder in the file manager.
    ///
    /// # Errors
    ///
    /// What the system reports.
    fn open_folder(&self, path: &Path) -> Result<(), ServiceError>;
}

/// The browser of the system.
pub trait Browser: Send + Sync {
    /// Opens a web address. It was checked before it came here
    /// ([`parties_proto::links::is_link`]), and may take the system a
    /// moment: not for the window's thread.
    ///
    /// # Errors
    ///
    /// What the system reports.
    fn open(&self, address: &str) -> Result<(), ServiceError>;
}

/// Keeps the computer awake.
pub trait Wakefulness: Send + Sync {
    /// From now on the computer is kept from doing this by itself, until
    /// the next call or the end of the process.
    ///
    /// # Errors
    ///
    /// What the system reports.
    fn stay(&self, awake: Awake) -> Result<(), ServiceError>;
}

/// The time zone of the user.
pub trait TimeZone: Send + Sync {
    /// How far the user's clock is ahead of UTC at an instant, in seconds;
    /// 0 when the system does not say.
    fn offset_seconds(&self, unix_ms: i64) -> i32;
}

/// The main window, as far as the shell moves it.
pub trait WindowControl: Send + Sync {
    /// Shows the window; with `activate`, in front and with the focus.
    fn show(&self, activate: bool);

    /// Hides the window: it is in the tray only.
    fn hide(&self);

    /// Whether the window is the one the user is looking at.
    fn is_in_front(&self) -> bool;

    /// Whether the window is on the screen: shown and not minimised,
    /// whether or not it is in front. A window in the tray is not.
    fn is_visible(&self) -> bool;

    /// Whether a point of the screen is on a monitor that is plugged in.
    fn on_screen(&self, x: i32, y: i32) -> bool;

    /// Makes the window fill its monitor, without a frame, or brings it back
    /// to the place, the size and the maximised state it had: once it is on
    /// the screen, if it is not now. Then `carried_out` is called.
    fn set_full_screen(&self, full_screen: bool, carried_out: Box<dyn Fn() + Send>);

    /// Closes the window for good, which ends the client.
    fn quit(&self);
}

/// What the tray reports.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayEvent {
    /// A click on the icon, or "Open Parties".
    Open,
    /// "Mute or unmute".
    ToggleMute,
    /// "Deafen or undeafen".
    ToggleDeafen,
    /// "Quit".
    Quit,
}

/// Everything the shell asks of the system.
pub struct Services {
    /// The clipboard.
    pub clipboard: Arc<dyn Clipboard>,
    /// The file dialogs.
    pub dialogs: Arc<dyn FileDialogs>,
    /// The keys, for the global shortcuts; `None` runs without them.
    pub keys: Option<Box<dyn KeySource>>,
    /// The autostart entry.
    pub autostart: Arc<dyn Autostart>,
    /// The handler of `parties://` links.
    pub links: Arc<dyn LinkHandler>,
    /// The notifications.
    pub notifier: Arc<dyn Notifier>,
    /// The interface sounds.
    pub cues: Arc<dyn CueSink>,
    /// The file manager.
    pub files: Arc<dyn FileManager>,
    /// The browser.
    pub browser: Arc<dyn Browser>,
    /// What keeps the computer awake.
    pub wakefulness: Arc<dyn Wakefulness>,
    /// The time zone.
    pub time_zone: Arc<dyn TimeZone>,
    /// The main window.
    pub window: Arc<dyn WindowControl>,
    /// The installer of an update.
    pub installer: Arc<dyn Installer>,
    /// The languages the user set in the system, as tags ("de-AT"), best
    /// first. Asked once: a client follows a change at its next start.
    pub languages: Vec<String>,
    /// The passkeys and the security keys of the system; `None` on a
    /// system that has none, where the window says so.
    pub authenticator: Option<Arc<dyn Authenticator>>,
}

impl core::fmt::Debug for Services {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Services")
            .field("keys", &self.keys.is_some())
            .finish_non_exhaustive()
    }
}

pub mod fake;

#[cfg(test)]
mod tests {
    use super::suggested_file_name;

    #[test]
    fn an_ordinary_name_is_kept() {
        assert_eq!(suggested_file_name("notes.txt"), "notes.txt");
        assert_eq!(
            suggested_file_name("Holiday 2026 (1).jpeg"),
            "Holiday 2026 (1).jpeg"
        );
        assert_eq!(
            suggested_file_name("\u{444}\u{430}\u{439}\u{43b}.zip"),
            "\u{444}\u{430}\u{439}\u{43b}.zip"
        );
        // A leading dot goes with the dots of the ends.
        assert_eq!(suggested_file_name(".gitignore"), "gitignore");
    }

    #[test]
    fn a_path_leaves_only_its_last_part() {
        assert_eq!(suggested_file_name(r"..\..\Startup\x.exe"), "x.exe");
        assert_eq!(suggested_file_name("../../etc/passwd"), "passwd");
        assert_eq!(suggested_file_name(r"C:\Windows\system32\a.dll"), "a.dll");
        assert_eq!(suggested_file_name("a.txt:hidden"), "hidden");
        assert_eq!(suggested_file_name(r"\server\share\"), "download");
        assert_eq!(suggested_file_name(".."), "download");
    }

    #[test]
    fn what_a_name_cannot_hold_is_dropped() {
        assert_eq!(suggested_file_name("a<b>c|d?e*f\"g.txt"), "abcdefg.txt");
        assert_eq!(suggested_file_name("line\nbreak\t.txt\0"), "linebreak.txt");
        // The mark that makes "exe.jpg" read as "gpj.exe" in a list.
        assert_eq!(suggested_file_name("photo\u{202e}gpj.exe"), "photogpj.exe");
        assert_eq!(suggested_file_name("  name.txt .. "), "name.txt");
    }

    #[test]
    fn a_device_or_nothing_becomes_download() {
        for name in [
            "",
            "   ",
            "...",
            "CON",
            "nul",
            "NUL.txt",
            "com1",
            "LPT9.log",
            "aux .",
            "COM¹",
            "lpt³.txt",
            "conin$",
            "CONOUT$.log",
        ] {
            assert_eq!(suggested_file_name(name), "download", "{name:?}");
        }
        assert_eq!(suggested_file_name("COM10"), "COM10");
        assert_eq!(suggested_file_name("COM"), "COM");
        assert_eq!(suggested_file_name("console.log"), "console.log");
    }

    #[test]
    fn the_length_is_bounded() {
        let long = "x".repeat(10_000);
        assert_eq!(suggested_file_name(&long).chars().count(), 120);
    }
}
