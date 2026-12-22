//! The services of [`crate::services`] on a real system.
//!
//! [`system`] puts them together for `main`. Some are the same on every
//! desktop because a cross-platform crate does the work (the clipboard,
//! the file dialogs, the time zone, the tray); the rest is in
//! [`windows`], the passkeys and security keys of the system among it
//! (`windows::webauthn`; another system has none yet, and the window says
//! so when one is asked for). On another system the Windows-only ones answer
//! [`ServiceError::Unsupported`], which the shell logs and lives with:
//! adding macOS means writing those implementations, nothing above this
//! module changes.
//!
//! **Nothing in this module has run in a test.** Every item here reaches
//! the user's desktop (the clipboard, a dialog, the registry, the tray, a
//! toast, the speakers), and the tests of this crate do not. What is pure
//! in them (the commands of the registry, the mapping of keys, the menu's
//! events, the picture of the icon) is tested next to it.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use parties_audio::device::cpal_backend::CpalBackend;
use parties_audio::sounds::Cue;
use parties_ui::live::authenticator::Authenticator;
use parties_ui::window::{Host, PopOutPlatform};

use crate::cues::{CueDevices, CueOutput};
use crate::services::{
    Autostart, Clipboard, CueSink, FileDialogs, FileManager, Installer, LinkHandler, Notification,
    Notifier, ServiceError, Services, TimeZone, WindowControl, suggested_file_name,
};

pub mod tray;
#[cfg(windows)]
pub mod windows;

/// The clipboard of the system, through `arboard`.
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemClipboard;

impl Clipboard for SystemClipboard {
    fn set_text(&self, text: &str) -> Result<(), ServiceError> {
        // Opened for the one text and closed again: the clipboard is the
        // system's, not the client's to hold.
        arboard::Clipboard::new()
            .and_then(|mut clipboard| clipboard.set_text(text))
            .map_err(ServiceError::failed)
    }
}

/// The file dialogs of the system, through `rfd`.
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemDialogs;

impl FileDialogs for SystemDialogs {
    fn open_key_file(&self) -> Option<PathBuf> {
        rfd::FileDialog::new()
            .set_title("Choose a key file")
            .add_filter("Text files", &["txt"])
            .add_filter("All files", &["*"])
            .pick_file()
    }

    fn save_recovery_phrase(&self, suggested: &str) -> Option<PathBuf> {
        rfd::FileDialog::new()
            .set_title("Save your recovery phrase")
            .set_file_name(suggested)
            .add_filter("Text files", &["txt"])
            .save_file()
    }

    fn open_picture(&self) -> Option<PathBuf> {
        rfd::FileDialog::new()
            .set_title("Choose a picture")
            .add_filter("Pictures", &["png", "jpg", "jpeg", "webp", "gif"])
            .pick_file()
    }

    fn open_attachments(&self) -> Vec<PathBuf> {
        rfd::FileDialog::new()
            .set_title("Attach files")
            .pick_files()
            .unwrap_or_default()
    }

    fn save_download(&self, suggested: &str) -> Option<PathBuf> {
        rfd::FileDialog::new()
            .set_title("Save file")
            // The name is another member's text: cleaned, never a path.
            .set_file_name(suggested_file_name(suggested))
            .save_file()
    }
}

/// The file manager of the system.
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemFiles;

impl FileManager for SystemFiles {
    fn open_folder(&self, path: &Path) -> Result<(), ServiceError> {
        let program = if cfg!(windows) {
            "explorer.exe"
        } else if cfg!(target_os = "macos") {
            "open"
        } else {
            "xdg-open"
        };
        // Started and left alone: the file manager is its own program.
        std::process::Command::new(program)
            .arg(path)
            .spawn()
            .map(|_| ())
            .map_err(ServiceError::failed)
    }
}

/// The time zone the system is set to.
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemZone;

impl TimeZone for SystemZone {
    fn offset_seconds(&self, unix_ms: i64) -> i32 {
        time::OffsetDateTime::from_unix_timestamp(unix_ms.div_euclid(1000))
            .ok()
            .and_then(|instant| time::UtcOffset::local_offset_at(instant).ok())
            .map_or(0, time::UtcOffset::whole_seconds)
    }
}

/// The main window: lurq's, plus what only the system can do to it.
#[derive(Default)]
pub struct SystemWindow {
    /// The window, once its event loop is about to run.
    host: Mutex<Option<Host>>,
}

impl core::fmt::Debug for SystemWindow {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("SystemWindow").finish_non_exhaustive()
    }
}

impl SystemWindow {
    /// The window is about to open.
    pub fn attach(&self, host: Host) {
        *self.host.lock().unwrap_or_else(PoisonError::into_inner) = Some(host);
    }
}

impl WindowControl for SystemWindow {
    fn show(&self, activate: bool) {
        #[cfg(windows)]
        windows::win32::show_own_window(parties_ui::window::TITLE, activate);
        #[cfg(not(windows))]
        {
            let _ = activate;
            if let Some(host) = &*self.host.lock().unwrap_or_else(PoisonError::into_inner) {
                host.set_minimized(false);
            }
        }
    }

    fn hide(&self) {
        #[cfg(windows)]
        windows::win32::hide_own_window(parties_ui::window::TITLE);
        #[cfg(not(windows))]
        if let Some(host) = &*self.host.lock().unwrap_or_else(PoisonError::into_inner) {
            host.set_minimized(true);
        }
    }

    fn is_in_front(&self) -> bool {
        #[cfg(windows)]
        {
            windows::win32::own_window_in_front(parties_ui::window::TITLE)
        }
        #[cfg(not(windows))]
        {
            true
        }
    }

    fn is_visible(&self) -> bool {
        #[cfg(windows)]
        {
            windows::win32::own_window_visible(parties_ui::window::TITLE)
        }
        #[cfg(not(windows))]
        {
            true
        }
    }

    fn set_full_screen(&self, full_screen: bool) {
        // lurq's borderless full screen on the monitor the window is on;
        // leaving it puts the window back where the system remembers it.
        if let Some(host) = &*self.host.lock().unwrap_or_else(PoisonError::into_inner) {
            host.set_full_screen(full_screen);
        }
    }

    fn set_pointer_hidden(&self, hidden: bool) {
        // lurq has no way to hide the pointer, and does not hand out the
        // window it would be asked of: the system is asked.
        #[cfg(windows)]
        {
            windows::win32::set_pointer_hidden(hidden);
        }
        #[cfg(not(windows))]
        {
            let _ = hidden;
        }
    }

    fn on_screen(&self, x: i32, y: i32) -> bool {
        #[cfg(windows)]
        {
            windows::win32::point_on_monitor(x, y)
        }
        #[cfg(not(windows))]
        {
            let _ = (x, y);
            false
        }
    }

    fn quit(&self) {
        if let Some(host) = &*self.host.lock().unwrap_or_else(PoisonError::into_inner) {
            host.close();
        }
    }
}

/// What the system does for the window of a stream that was popped out,
/// which the toolkit cannot: keep it from taking the keyboard focus when
/// it opens, keep it above the other windows, and keep the proportions of
/// its picture while one of its edges is dragged. `None` on a system that
/// has none of it yet: the window is then an ordinary one.
///
/// Both parts run on the window's thread, which the window makes sure of.
#[must_use]
pub fn stream_window() -> Option<PopOutPlatform> {
    #[cfg(windows)]
    {
        use parties_ui::model::PopOutPlace;
        Some(PopOutPlatform {
            opening: Arc::new(|| {
                // The main window may be clicked meanwhile; every other
                // window this thread opens is not activated.
                if !windows::win32::guard_focus(parties_ui::window::TITLE) {
                    tracing::warn!("the window of the stream may take the focus when it opens");
                }
            }),
            settle: Arc::new(|proportions| {
                windows::win32::settle_stream_window(
                    parties_ui::window::POP_OUT_TITLE,
                    proportions,
                    PopOutPlace::MIN_WIDTH,
                    PopOutPlace::MAX_WIDTH,
                )
            }),
        })
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// Cues that are not played: `--audio none`.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoCues;

impl CueSink for NoCues {
    fn play(&self, _cue: Cue, _volume: f32) {}
}

/// Notifications that are not shown: `--no-notifications`.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoNotifications;

impl Notifier for NoNotifications {
    fn notify(&self, _notification: &Notification) -> Result<(), ServiceError> {
        Ok(())
    }
}

/// A service this system has no implementation of yet.
#[derive(Clone, Copy, Debug, Default)]
pub struct Unsupported;

impl Autostart for Unsupported {
    fn is_enabled(&self) -> Result<bool, ServiceError> {
        Err(ServiceError::Unsupported)
    }

    fn set_enabled(&self, _enabled: bool) -> Result<(), ServiceError> {
        Err(ServiceError::Unsupported)
    }
}

impl LinkHandler for Unsupported {
    fn register(&self) -> Result<(), ServiceError> {
        Err(ServiceError::Unsupported)
    }
}

impl Installer for Unsupported {
    fn is_signed_by(&self, _file: &std::fs::File, _path: &Path, _publisher: &str) -> bool {
        false
    }

    fn start(&self, _setup: &Path, _args: &[std::ffi::OsString]) -> Result<(), ServiceError> {
        Err(ServiceError::Unsupported)
    }
}

impl Notifier for Unsupported {
    fn notify(&self, _notification: &Notification) -> Result<(), ServiceError> {
        Err(ServiceError::Unsupported)
    }
}

/// How the services of the system are set up.
#[derive(Clone, Debug)]
pub struct SystemOptions {
    /// Watch the keyboard and the mouse for the global shortcuts.
    pub hotkeys: bool,
    /// Play the interface sounds on the machine's output.
    pub sounds: bool,
    /// Show notifications of the system.
    pub notifications: bool,
    /// Whether this client may register itself with the system.
    pub may_register: bool,
    /// The executable the autostart entry and the link handler start;
    /// `None` when the system does not say where this program is.
    pub executable: Option<PathBuf>,
}

/// The services of the system, and the main window among them for `main`
/// to attach the real one to.
#[must_use]
pub fn system(options: &SystemOptions) -> (Services, Arc<SystemWindow>) {
    let window = Arc::new(SystemWindow::default());
    let cues: Arc<dyn CueSink> = if options.sounds {
        // The backend is made on the cue thread, which owns it from then
        // on; making it opens no device.
        match CueOutput::start(Box::new(|| CueDevices {
            backend: Box::new(CpalBackend::new()),
            pace: None,
        })) {
            Ok(output) => Arc::new(output),
            Err(error) => {
                tracing::warn!(%error, "the interface sounds could not be started");
                Arc::new(NoCues)
            }
        }
    } else {
        Arc::new(NoCues)
    };

    #[cfg(windows)]
    let (keys, autostart, links, notifier) = {
        let keys: Option<Box<dyn crate::hotkeys::KeySource>> = options
            .hotkeys
            .then(|| Box::new(windows::keys::SystemKeys) as _);
        let (autostart, links): (Arc<dyn Autostart>, Arc<dyn LinkHandler>) =
            match &options.executable {
                Some(executable) => (
                    Arc::new(windows::registry::RunKeyAutostart::new(executable)),
                    Arc::new(windows::registry::SchemeHandler::new(executable)),
                ),
                None => (Arc::new(Unsupported), Arc::new(Unsupported)),
            };
        let notifier: Arc<dyn Notifier> = if options.notifications {
            Arc::new(windows::toast::ToastNotifier::new(options.may_register))
        } else {
            Arc::new(NoNotifications)
        };
        (keys, autostart, links, notifier)
    };
    #[cfg(not(windows))]
    let (keys, autostart, links, notifier) = {
        let autostart: Arc<dyn Autostart> = Arc::new(Unsupported);
        let links: Arc<dyn LinkHandler> = Arc::new(Unsupported);
        let notifier: Arc<dyn Notifier> = Arc::new(Unsupported);
        (None, autostart, links, notifier)
    };

    // Nothing of the system is loaded or asked here: the first request
    // for a passkey or a hardware key does that.
    #[cfg(windows)]
    let authenticator: Option<Arc<dyn Authenticator>> =
        Some(Arc::new(windows::webauthn::SystemAuthenticator::new()));
    #[cfg(not(windows))]
    let authenticator: Option<Arc<dyn Authenticator>> = None;

    #[cfg(windows)]
    let installer: Arc<dyn Installer> = Arc::new(windows::installer::SystemInstaller);
    #[cfg(not(windows))]
    let installer: Arc<dyn Installer> = Arc::new(Unsupported);

    let services = Services {
        clipboard: Arc::new(SystemClipboard),
        dialogs: Arc::new(SystemDialogs),
        keys,
        autostart,
        links,
        notifier,
        cues,
        files: Arc::new(SystemFiles),
        time_zone: Arc::new(SystemZone),
        window: Arc::clone(&window) as Arc<dyn WindowControl>,
        installer,
        authenticator,
    };
    (services, window)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_zone_answers_within_what_a_zone_can_be() {
        // Reads the system's setting and nothing else. Any answer between
        // the two ends of the world is right; an instant outside what a
        // date can be is "no offset".
        let now = 1_780_000_000_000;
        let offset = SystemZone.offset_seconds(now);
        assert!((-18 * 3600..=18 * 3600).contains(&offset), "{offset}");
        assert_eq!(SystemZone.offset_seconds(i64::MAX), 0);
        assert_eq!(SystemZone.offset_seconds(i64::MIN), 0);
    }

    #[test]
    fn what_a_system_lacks_says_so() {
        assert_eq!(Unsupported.is_enabled(), Err(ServiceError::Unsupported));
        assert_eq!(
            Unsupported.set_enabled(true),
            Err(ServiceError::Unsupported)
        );
        assert_eq!(Unsupported.register(), Err(ServiceError::Unsupported));
        let notification = Notification {
            title: String::new(),
            body: String::new(),
        };
        assert_eq!(
            Notifier::notify(&Unsupported, &notification),
            Err(ServiceError::Unsupported)
        );
    }

    #[test]
    fn a_window_that_never_opened_takes_every_call() {
        // No window of this title belongs to the test process: nothing is
        // shown, hidden or closed.
        let window = SystemWindow::default();
        window.hide();
        window.quit();
        assert!(!window.is_in_front());
        // Where the system can say, a window that is not there is not on
        // the screen.
        assert_eq!(window.is_visible(), !cfg!(windows));
    }
}
