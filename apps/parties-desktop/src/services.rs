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
pub use parties_shell::facts::Notification;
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
    /// shows it cleaned ([`parties_shell::file_names`]) and builds no path
    /// from it.
    fn save_download(&self, suggested: &str) -> Option<PathBuf>;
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
