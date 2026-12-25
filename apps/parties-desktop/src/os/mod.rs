//! The services of [`crate::services`] on a real system.
//!
//! [`system`] puts them together for `main`. Some are the same on every
//! desktop because a cross-platform crate does the work (the clipboard,
//! the file dialogs, the time zone, the tray); the rest is in
//! [`windows`], the passkeys and security keys of the system among it
//! (`windows::webauthn`; another system has none yet, and the window says
//! so when one is asked for), and in `macos`. What a system lacks answers
//! [`ServiceError::Unsupported`], which the shell logs and lives with.
//!
//! **Nearly nothing in this module has run in a test.** An item here reaches
//! the user's desktop (the clipboard, a dialog, the registry, the tray, a
//! toast, the speakers), and the tests of this crate do not. What is pure
//! in them (the commands of the registry, the mapping of keys, the menu's
//! events, the picture of the icon) is tested next to it. The exceptions are
//! three of macOS: what it starts at sign-in and how it installs an update,
//! which work on files, and their tests give them files of their own; and
//! the window of a popped-out stream, whose test (`tests/stream_window.rs`)
//! puts windows of its own on the desktop, wholly transparent. And one of
//! Windows: the client's window in full screen, whose test
//! (`tests/full_screen.rs`) has a desktop of its own for it.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use parties_audio::device::cpal_backend::CpalBackend;
use parties_audio::sounds::Cue;
use parties_ui::live::authenticator::Authenticator;
#[cfg(windows)]
use parties_ui::window::NativeWindow;
use parties_ui::window::{ChangeFullScreen, HoldShape, Host};

use crate::cues::{CueDevices, CueOutput};
use crate::l10n::msg;
use crate::policy::Awake;
use crate::services::{
    Autostart, Clipboard, CueSink, FileDialogs, FileManager, LinkHandler, Notification, Notifier,
    ServiceError, Services, TimeZone, Wakefulness, WindowControl, suggested_file_name,
};
use crate::updates::{Installer, MayEnd, StartError, Update};

#[cfg(target_os = "macos")]
pub mod macos;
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
            .set_title(msg::dialog_key_file())
            .add_filter(msg::files_text(), &["txt"])
            .add_filter(msg::files_all(), &["*"])
            .pick_file()
    }

    fn save_recovery_phrase(&self, suggested: &str) -> Option<PathBuf> {
        rfd::FileDialog::new()
            .set_title(msg::dialog_save_phrase())
            .set_file_name(suggested)
            .add_filter(msg::files_text(), &["txt"])
            .save_file()
    }

    fn open_picture(&self) -> Option<PathBuf> {
        rfd::FileDialog::new()
            .set_title(msg::dialog_picture())
            .add_filter(
                msg::files_pictures(),
                &["png", "jpg", "jpeg", "webp", "gif"],
            )
            .pick_file()
    }

    fn open_attachments(&self) -> Vec<PathBuf> {
        rfd::FileDialog::new()
            .set_title(msg::dialog_attach())
            .pick_files()
            .unwrap_or_default()
    }

    fn save_download(&self, suggested: &str) -> Option<PathBuf> {
        rfd::FileDialog::new()
            .set_title(msg::dialog_save_file())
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

/// Keeps the computer awake as the system lets a program ask for it.
#[derive(Debug, Default)]
pub struct SystemWakefulness {
    #[cfg(any(windows, target_os = "macos"))]
    asked: Mutex<Option<native::StayAwake>>,
}

#[cfg(target_os = "macos")]
use macos::native;
#[cfg(windows)]
use windows::win32 as native;

impl Wakefulness for SystemWakefulness {
    #[cfg(any(windows, target_os = "macos"))]
    fn stay(&self, awake: Awake) -> Result<(), ServiceError> {
        let mut asked = self.asked.lock().unwrap_or_else(PoisonError::into_inner);
        // The new one is asked for before the old one ends.
        let new = match awake {
            Awake::No => None,
            Awake::System => Some(native::StayAwake::ask(false)?),
            Awake::Screen => Some(native::StayAwake::ask(true)?),
        };
        *asked = new;
        Ok(())
    }

    #[cfg(not(any(windows, target_os = "macos")))]
    fn stay(&self, _awake: Awake) -> Result<(), ServiceError> {
        Err(ServiceError::Unsupported)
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

    /// The system's handle of the window, while it is open.
    #[cfg(windows)]
    fn native(&self) -> Option<NativeWindow> {
        self.host()?.native()
    }

    /// The window, once it is about to open.
    fn host(&self) -> Option<Host> {
        self.host
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

impl WindowControl for SystemWindow {
    fn show(&self, activate: bool) {
        let Some(host) = self.host() else { return };
        host.show(activate);
        // The toolkit has no command that brings a window to the front:
        // the system is asked once the window is on the screen.
        #[cfg(windows)]
        if activate {
            host.when_drawn(windows::win32::bring_to_front);
        }
        #[cfg(target_os = "macos")]
        if activate {
            macos::app::bring_to_front();
        }
    }

    fn hide(&self) {
        if let Some(host) = self.host() {
            host.hide();
        }
    }

    fn is_in_front(&self) -> bool {
        #[cfg(windows)]
        {
            self.native().is_some_and(windows::win32::is_in_front)
        }
        #[cfg(not(windows))]
        {
            self.host().is_some_and(|host| host.is_focused())
        }
    }

    fn is_visible(&self) -> bool {
        #[cfg(windows)]
        {
            self.native().is_some_and(windows::win32::is_on_screen)
        }
        #[cfg(not(windows))]
        {
            self.host().is_some_and(|host| host.is_shown())
        }
    }

    fn set_full_screen(&self, full_screen: bool, carried_out: Box<dyn Fn() + Send>) {
        // lurq's borderless full screen on the monitor the window is on;
        // leaving it puts the window back where the system remembers it.
        if let Some(host) = self.host() {
            host.set_full_screen_and(full_screen, move |_| carried_out());
        }
    }

    fn on_screen(&self, x: i32, y: i32) -> bool {
        #[cfg(windows)]
        {
            windows::win32::point_on_monitor(x, y)
        }
        #[cfg(target_os = "macos")]
        {
            macos::app::point_on_screen(x, y)
        }
        #[cfg(not(any(windows, target_os = "macos")))]
        {
            let _ = (x, y);
            false
        }
    }

    fn quit(&self) {
        if let Some(host) = self.host() {
            host.close();
        }
    }
}

/// Keeps the window of a popped-out stream in the proportions of its
/// picture while one of its edges is dragged, which the toolkit cannot.
/// `None` on a system that has no such thing yet.
#[must_use]
pub fn hold_shape() -> Option<HoldShape> {
    #[cfg(any(windows, target_os = "macos"))]
    {
        #[cfg(target_os = "macos")]
        use macos::stream_window as shell;
        use parties_ui::model::PopOutPlace;
        #[cfg(windows)]
        use windows::win32 as shell;
        Some(Arc::new(|window, proportions| {
            window.is_some_and(|window| {
                if !shell::hold_shape(
                    window,
                    proportions,
                    PopOutPlace::MIN_WIDTH,
                    PopOutPlace::MAX_WIDTH,
                ) {
                    tracing::warn!("the window of the stream takes any shape");
                }
                true
            })
        }))
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        None
    }
}

/// When the main window changes its full screen, and what has to be done to
/// it so that it fills its monitor, where the toolkit falls short: on
/// Windows.
#[must_use]
pub fn change_full_screen() -> Option<ChangeFullScreen> {
    #[cfg(windows)]
    {
        Some(Arc::new(|window, ask| {
            if !windows::win32::full_screen::change(window, ask) {
                tracing::warn!("a maximised window may end at the taskbar in full screen");
            }
        }))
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

    fn start(&self, _update: &Update<'_>, _may_end: MayEnd<'_>) -> Result<(), StartError> {
        Err(ServiceError::Unsupported.into())
    }
}

impl Notifier for Unsupported {
    fn notify(&self, _notification: &Notification) -> Result<(), ServiceError> {
        Err(ServiceError::Unsupported)
    }
}

/// Whether the client that runs `executable` is where an update can replace
/// it. A copy started from a build directory or from an archive is not.
#[must_use]
pub fn is_installed(executable: &Path) -> bool {
    #[cfg(target_os = "macos")]
    return macos::installer::is_installed(executable);
    #[cfg(not(target_os = "macos"))]
    parties_update::desktop::is_installed(executable)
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

/// The languages the user set in the system, as tags, best first.
fn languages() -> Vec<String> {
    #[cfg(windows)]
    return windows::win32::languages::preferred_languages();
    #[cfg(target_os = "macos")]
    return macos::app::preferred_languages();
    #[cfg(not(any(windows, target_os = "macos")))]
    Vec::new()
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
    #[cfg(target_os = "macos")]
    let (keys, autostart, links, notifier) = {
        let keys: Option<Box<dyn crate::hotkeys::KeySource>> = options
            .hotkeys
            .then(|| Box::new(macos::keys::SystemKeys) as _);
        let home = std::env::var_os("HOME").filter(|home| !home.is_empty());
        let autostart: Arc<dyn Autostart> = match (&options.executable, home) {
            (Some(executable), Some(home)) => Arc::new(macos::launch_agent::LaunchAgent::new(
                Path::new(&home),
                executable,
            )),
            _ => Arc::new(Unsupported),
        };
        let links: Arc<dyn LinkHandler> = Arc::new(macos::app::BundleLinks);
        let notifier: Arc<dyn Notifier> = if options.notifications {
            Arc::new(macos::notifications::SystemNotifier::default())
        } else {
            Arc::new(NoNotifications)
        };
        (keys, autostart, links, notifier)
    };
    #[cfg(not(any(windows, target_os = "macos")))]
    let (keys, autostart, links, notifier) = {
        let autostart: Arc<dyn Autostart> = Arc::new(Unsupported);
        let links: Arc<dyn LinkHandler> = Arc::new(Unsupported);
        let notifier: Arc<dyn Notifier> = Arc::new(Unsupported);
        (None, autostart, links, notifier)
    };

    // Nothing of the system is loaded or asked here: the first request
    // for a passkey or a hardware key does that.
    #[cfg(windows)]
    let authenticator: Option<Arc<dyn Authenticator>> = Some(Arc::new(
        windows::webauthn::SystemAuthenticator::new(Arc::clone(&window)),
    ));
    #[cfg(not(windows))]
    let authenticator: Option<Arc<dyn Authenticator>> = None;

    #[cfg(windows)]
    let installer: Arc<dyn Installer> = Arc::new(windows::installer::SystemInstaller);
    #[cfg(target_os = "macos")]
    let installer: Arc<dyn Installer> = match &options.executable {
        Some(executable) => Arc::new(macos::installer::SystemInstaller::new(executable)),
        None => Arc::new(Unsupported),
    };
    #[cfg(not(any(windows, target_os = "macos")))]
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
        wakefulness: Arc::new(SystemWakefulness::default()),
        time_zone: Arc::new(SystemZone),
        window: Arc::clone(&window) as Arc<dyn WindowControl>,
        installer,
        languages: languages(),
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

    #[cfg(any(windows, target_os = "macos"))]
    #[test]
    fn the_system_takes_every_wish_to_stay_awake() {
        let system = SystemWakefulness::default();
        for awake in [Awake::System, Awake::Screen, Awake::System, Awake::No] {
            assert_eq!(system.stay(awake), Ok(()), "{awake:?}");
        }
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
        // There is no window to show, hide or close.
        let window = SystemWindow::default();
        window.show(true);
        window.hide();
        window.quit();
        // A window that is not there is not in front and not on the screen.
        assert!(!window.is_in_front());
        assert!(!window.is_visible());
    }
}
