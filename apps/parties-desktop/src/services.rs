//! What the shell asks of the operating system, each behind a small trait.
//!
//! "The shell knows the operating system"
//! (`docs/rust-rewrite/08-client-design.md` section 1), and this module is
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
//! | [`TimeZone`] | The user's offset from UTC at an instant | The `time` crate |
//! | [`Installer`] | Start the installer of an update, and say who signed it | `CreateProcess`, `WinVerifyTrust` |
//! | [`WindowControl`] | Show, hide and end the main window, and make it fill its screen | lurq and three Win32 calls |
//!
//! The tray is not here: its icon lives on the window's thread and is made
//! by `main` ([`crate::os::tray`]); what it reports is a [`TrayEvent`] for
//! [`crate::shell::Shell::tray_event`].

use std::ffi::OsString;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use parties_audio::sounds::Cue;
use parties_ui::live::authenticator::Authenticator;

use crate::hotkeys::KeySource;
use crate::policy::Awake;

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

    /// Makes the window fill the monitor it is on, over the taskbar and
    /// without a frame, or brings it back to the place, the size and the
    /// maximised state it had before.
    fn set_full_screen(&self, full_screen: bool);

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

/// The installer of an update ([`crate::updates`]).
pub trait Installer: Send + Sync {
    /// Whether the executable `file`, which is open and lies at `path`, is
    /// signed by `publisher`, with a certificate the system trusts.
    fn is_signed_by(&self, file: &File, path: &Path, publisher: &str) -> bool;

    /// Starts the installer `setup`, and does not wait for it.
    ///
    /// # Errors
    ///
    /// What the system reports.
    fn start(&self, setup: &Path, args: &[OsString]) -> Result<(), ServiceError>;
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

pub mod fake {
    //! The services as tests see them: they do nothing to the machine and
    //! remember what they were asked.
    //!
    //! [`Fakes::new`] gives a [`Services`] made of them and keeps a handle
    //! on each, so that a test reads what the shell did and plays the
    //! system's part: holds keys down, answers a dialog, puts the window
    //! in front.

    use std::collections::BTreeSet;
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
    use std::sync::{Mutex, MutexGuard, PoisonError};

    use parties_store::settings::{Key, Modifiers};
    use parties_ui::live::authenticator::FakeAuthenticator;

    use super::*;

    fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
        mutex.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A clipboard that keeps every text it was given.
    #[derive(Debug, Default)]
    pub struct FakeClipboard {
        texts: Mutex<Vec<String>>,
    }

    impl FakeClipboard {
        /// Every text that was copied, oldest first.
        pub fn texts(&self) -> Vec<String> {
            lock(&self.texts).clone()
        }
    }

    impl Clipboard for FakeClipboard {
        fn set_text(&self, text: &str) -> Result<(), ServiceError> {
            lock(&self.texts).push(text.to_owned());
            Ok(())
        }
    }

    /// Dialogs a test answers ahead of time.
    #[derive(Debug, Default)]
    pub struct FakeDialogs {
        /// What the next "open a key file" answers.
        pub key_file: Mutex<Option<PathBuf>>,
        /// What the next "save the recovery phrase" answers.
        pub phrase_file: Mutex<Option<PathBuf>>,
        asked: Mutex<Vec<&'static str>>,
    }

    impl FakeDialogs {
        /// The dialogs that were opened, by name, oldest first.
        pub fn asked(&self) -> Vec<&'static str> {
            lock(&self.asked).clone()
        }

        fn ask(&self, dialog: &'static str) {
            lock(&self.asked).push(dialog);
        }
    }

    impl FileDialogs for FakeDialogs {
        fn open_key_file(&self) -> Option<PathBuf> {
            self.ask("key file");
            lock(&self.key_file).take()
        }

        fn save_recovery_phrase(&self, _suggested: &str) -> Option<PathBuf> {
            self.ask("recovery phrase");
            lock(&self.phrase_file).take()
        }

        fn open_picture(&self) -> Option<PathBuf> {
            self.ask("picture");
            None
        }

        fn open_attachments(&self) -> Vec<PathBuf> {
            self.ask("attachments");
            Vec::new()
        }

        fn save_download(&self, _suggested: &str) -> Option<PathBuf> {
            self.ask("download");
            None
        }
    }

    #[derive(Default)]
    struct Held {
        modifiers: Modifiers,
        keys: BTreeSet<(bool, u32)>,
        /// How often the keys were read: once a turn of the thread that
        /// reads them.
        readings: u64,
        /// How often a capture read every key that is down.
        capture_readings: u64,
        /// The user does not let the keys be read everywhere.
        held_back: bool,
        /// How the user was asked for that: whether the client insisted.
        asked: Vec<bool>,
    }

    const fn id(key: Key) -> (bool, u32) {
        match key {
            Key::Code(code) => (false, code),
            Key::Mouse(button) => (true, button as u32),
        }
    }

    const fn key_of((mouse, code): (bool, u32)) -> Key {
        if mouse {
            // Made from a `u8` by `id`.
            Key::Mouse(code as u8)
        } else {
            Key::Code(code)
        }
    }

    /// A keyboard and a mouse a test presses. Clones share the keys: one
    /// goes to the shell as its [`KeySource`], the test keeps the other.
    #[derive(Clone, Default)]
    pub struct FakeKeys {
        held: Arc<Mutex<Held>>,
    }

    impl FakeKeys {
        /// Holds exactly these keys and modifiers down.
        pub fn hold(&self, modifiers: Modifiers, keys: &[Key]) {
            let mut held = lock(&self.held);
            held.modifiers = modifiers;
            held.keys = keys.iter().copied().map(id).collect();
        }

        /// Lets go of everything.
        pub fn release(&self) {
            self.hold(Modifiers::NONE, &[]);
        }

        /// How often the keys were read so far: a test that waits for two
        /// more readings knows that the reader saw what it holds now.
        pub fn readings(&self) -> u64 {
            lock(&self.held).readings
        }

        /// Whether the user keeps the client from reading the keys of
        /// other programs.
        pub fn hold_back(&self, held_back: bool) {
            lock(&self.held).held_back = held_back;
        }

        /// How the user was asked for them so far: whether the client
        /// insisted.
        pub fn asked(&self) -> Vec<bool> {
            lock(&self.held).asked.clone()
        }

        /// How often a capture read the keys so far: it grows while a
        /// capture runs, and only then.
        pub fn capture_readings(&self) -> u64 {
            lock(&self.held).capture_readings
        }
    }

    impl KeySource for FakeKeys {
        fn modifiers(&mut self) -> Modifiers {
            let mut held = lock(&self.held);
            held.readings += 1;
            held.modifiers
        }

        fn is_down(&mut self, key: Key) -> bool {
            lock(&self.held).keys.contains(&id(key))
        }

        fn all_down(&mut self, limit: usize) -> Vec<Key> {
            let mut held = lock(&self.held);
            held.capture_readings += 1;
            held.keys.iter().copied().map(key_of).take(limit).collect()
        }

        fn read_everywhere(&mut self) -> bool {
            !lock(&self.held).held_back
        }

        fn ask_to_read_everywhere(&mut self, insist: bool) {
            lock(&self.held).asked.push(insist);
        }
    }

    /// An autostart entry that is a flag.
    #[derive(Debug, Default)]
    pub struct FakeAutostart {
        enabled: AtomicBool,
        writes: AtomicU32,
    }

    impl FakeAutostart {
        /// Whether the entry is there.
        pub fn enabled(&self) -> bool {
            self.enabled.load(Ordering::Acquire)
        }

        /// How often the entry was written or removed.
        pub fn writes(&self) -> u32 {
            self.writes.load(Ordering::Acquire)
        }
    }

    impl Autostart for FakeAutostart {
        fn is_enabled(&self) -> Result<bool, ServiceError> {
            Ok(self.enabled())
        }

        fn set_enabled(&self, enabled: bool) -> Result<(), ServiceError> {
            self.enabled.store(enabled, Ordering::Release);
            self.writes.fetch_add(1, Ordering::AcqRel);
            Ok(())
        }
    }

    /// A link handler that counts its registrations.
    #[derive(Debug, Default)]
    pub struct FakeLinks {
        registered: AtomicU32,
    }

    impl FakeLinks {
        /// How often the handler was registered.
        pub fn registered(&self) -> u32 {
            self.registered.load(Ordering::Acquire)
        }
    }

    impl LinkHandler for FakeLinks {
        fn register(&self) -> Result<(), ServiceError> {
            self.registered.fetch_add(1, Ordering::AcqRel);
            Ok(())
        }
    }

    /// Notifications that are kept, not shown.
    #[derive(Debug, Default)]
    pub struct FakeNotifier {
        shown: Mutex<Vec<Notification>>,
    }

    impl FakeNotifier {
        /// Every notification, oldest first.
        pub fn shown(&self) -> Vec<Notification> {
            lock(&self.shown).clone()
        }
    }

    impl Notifier for FakeNotifier {
        fn notify(&self, notification: &Notification) -> Result<(), ServiceError> {
            lock(&self.shown).push(notification.clone());
            Ok(())
        }
    }

    /// Cues that are kept, not played.
    #[derive(Debug, Default)]
    pub struct FakeCues {
        played: Mutex<Vec<(Cue, f32)>>,
    }

    impl FakeCues {
        /// Every cue with its volume, oldest first.
        pub fn played(&self) -> Vec<(Cue, f32)> {
            lock(&self.played).clone()
        }

        /// The cues alone.
        pub fn cues(&self) -> Vec<Cue> {
            lock(&self.played).iter().map(|(cue, _)| *cue).collect()
        }
    }

    impl CueSink for FakeCues {
        fn play(&self, cue: Cue, volume: f32) {
            lock(&self.played).push((cue, volume));
        }
    }

    /// A file manager that keeps the folders it was asked to open.
    #[derive(Debug, Default)]
    pub struct FakeFiles {
        opened: Mutex<Vec<PathBuf>>,
    }

    impl FakeFiles {
        /// Every folder, oldest first.
        pub fn opened(&self) -> Vec<PathBuf> {
            lock(&self.opened).clone()
        }
    }

    impl FileManager for FakeFiles {
        fn open_folder(&self, path: &Path) -> Result<(), ServiceError> {
            lock(&self.opened).push(path.to_owned());
            Ok(())
        }
    }

    /// A computer that keeps what it was told.
    #[derive(Debug, Default)]
    pub struct FakeWakefulness {
        told: Mutex<Vec<Awake>>,
    }

    impl FakeWakefulness {
        /// Everything it was told, oldest first.
        pub fn told(&self) -> Vec<Awake> {
            lock(&self.told).clone()
        }
    }

    impl Wakefulness for FakeWakefulness {
        fn stay(&self, awake: Awake) -> Result<(), ServiceError> {
            lock(&self.told).push(awake);
            Ok(())
        }
    }

    /// A time zone with one offset all year.
    #[derive(Clone, Copy, Debug, Default)]
    pub struct FixedZone(pub i32);

    impl TimeZone for FixedZone {
        fn offset_seconds(&self, _unix_ms: i64) -> i32 {
            self.0
        }
    }

    /// A window that is a few flags.
    #[derive(Debug)]
    pub struct FakeWindow {
        visible: AtomicBool,
        in_front: AtomicBool,
        quit: AtomicBool,
        shown: AtomicU32,
        full_screen: AtomicBool,
        full_screen_changes: AtomicU32,
    }

    impl Default for FakeWindow {
        fn default() -> Self {
            Self {
                visible: AtomicBool::new(true),
                in_front: AtomicBool::new(true),
                quit: AtomicBool::new(false),
                shown: AtomicU32::new(0),
                full_screen: AtomicBool::new(false),
                full_screen_changes: AtomicU32::new(0),
            }
        }
    }

    impl FakeWindow {
        /// Whether the window is shown.
        pub fn visible(&self) -> bool {
            self.visible.load(Ordering::Acquire)
        }

        /// Whether the client was asked to end.
        pub fn has_quit(&self) -> bool {
            self.quit.load(Ordering::Acquire)
        }

        /// How often the window was brought to the front.
        pub fn shown(&self) -> u32 {
            self.shown.load(Ordering::Acquire)
        }

        /// Plays the user: another program is in front, or this one.
        pub fn set_in_front(&self, in_front: bool) {
            self.in_front.store(in_front, Ordering::Release);
        }

        /// Whether the window fills its screen.
        pub fn full_screen(&self) -> bool {
            self.full_screen.load(Ordering::Acquire)
        }

        /// How often the window was told to fill its screen or to come
        /// back from it.
        pub fn full_screen_changes(&self) -> u32 {
            self.full_screen_changes.load(Ordering::Acquire)
        }
    }

    impl WindowControl for FakeWindow {
        fn show(&self, activate: bool) {
            self.visible.store(true, Ordering::Release);
            if activate {
                self.in_front.store(true, Ordering::Release);
                self.shown.fetch_add(1, Ordering::AcqRel);
            }
        }

        fn hide(&self) {
            self.visible.store(false, Ordering::Release);
            self.in_front.store(false, Ordering::Release);
        }

        fn is_in_front(&self) -> bool {
            self.in_front.load(Ordering::Acquire)
        }

        fn is_visible(&self) -> bool {
            self.visible.load(Ordering::Acquire)
        }

        fn on_screen(&self, x: i32, y: i32) -> bool {
            // One monitor of 1920 by 1080 at the origin.
            (0..1920).contains(&x) && (0..1080).contains(&y)
        }

        fn set_full_screen(&self, full_screen: bool) {
            self.full_screen.store(full_screen, Ordering::Release);
            self.full_screen_changes.fetch_add(1, Ordering::AcqRel);
        }

        fn quit(&self) {
            self.quit.store(true, Ordering::Release);
        }
    }

    /// An installer that is started only in name.
    #[derive(Debug, Default)]
    pub struct FakeInstaller {
        /// Who signed every installer; `None` is nobody.
        pub signed_by: Mutex<Option<String>>,
        /// The system refuses to start it.
        pub refuses: AtomicBool,
        started: Mutex<Vec<(PathBuf, Vec<OsString>)>>,
    }

    impl FakeInstaller {
        /// The installers that were started, with their arguments.
        pub fn started(&self) -> Vec<(PathBuf, Vec<OsString>)> {
            lock(&self.started).clone()
        }
    }

    impl Installer for FakeInstaller {
        fn is_signed_by(&self, _file: &File, _path: &Path, publisher: &str) -> bool {
            lock(&self.signed_by).as_deref() == Some(publisher)
        }

        fn start(&self, setup: &Path, args: &[OsString]) -> Result<(), ServiceError> {
            // It is still held: nobody can have changed it.
            if cfg!(windows) {
                assert!(std::fs::OpenOptions::new().write(true).open(setup).is_err());
            }
            if self.refuses.load(Ordering::Acquire) {
                return Err(ServiceError::Failed("refused".to_owned()));
            }
            lock(&self.started).push((setup.to_owned(), args.to_vec()));
            Ok(())
        }
    }

    /// The fake services, each with a handle for the test.
    #[derive(Clone, Default)]
    pub struct Fakes {
        /// The clipboard.
        pub clipboard: Arc<FakeClipboard>,
        /// The file dialogs.
        pub dialogs: Arc<FakeDialogs>,
        /// The keyboard and the mouse.
        pub keys: FakeKeys,
        /// The autostart entry.
        pub autostart: Arc<FakeAutostart>,
        /// The link handler.
        pub links: Arc<FakeLinks>,
        /// The notifications.
        pub notifier: Arc<FakeNotifier>,
        /// The interface sounds.
        pub cues: Arc<FakeCues>,
        /// The file manager.
        pub files: Arc<FakeFiles>,
        /// What keeps the computer awake.
        pub wakefulness: Arc<FakeWakefulness>,
        /// The main window.
        pub window: Arc<FakeWindow>,
        /// The installer of an update.
        pub installer: Arc<FakeInstaller>,
        /// The passkeys and the security keys: credentials in memory,
        /// and no dialog.
        pub authenticator: FakeAuthenticator,
    }

    impl Fakes {
        /// A new set of fakes.
        #[must_use]
        pub fn new() -> Self {
            Self::default()
        }

        /// The services a shell is started with: these fakes, and a time
        /// zone of `offset_seconds`.
        #[must_use]
        pub fn services(&self, offset_seconds: i32) -> Services {
            Services {
                clipboard: self.clipboard.clone(),
                dialogs: self.dialogs.clone(),
                keys: Some(Box::new(self.keys.clone())),
                autostart: self.autostart.clone(),
                links: self.links.clone(),
                notifier: self.notifier.clone(),
                cues: self.cues.clone(),
                files: self.files.clone(),
                wakefulness: self.wakefulness.clone(),
                time_zone: Arc::new(FixedZone(offset_seconds)),
                window: self.window.clone(),
                installer: self.installer.clone(),
                languages: Vec::new(),
                authenticator: Some(Arc::new(self.authenticator.clone())),
            }
        }
    }

    impl core::fmt::Debug for Fakes {
        fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
            f.debug_struct("Fakes").finish_non_exhaustive()
        }
    }
}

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
