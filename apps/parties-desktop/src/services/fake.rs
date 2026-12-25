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
use crate::updates::fake::FakeInstaller;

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

/// A browser that keeps the addresses it was asked to open.
#[derive(Debug, Default)]
pub struct FakeBrowser {
    opened: Mutex<Vec<String>>,
    broken: AtomicBool,
}

impl FakeBrowser {
    /// Every address, oldest first.
    pub fn opened(&self) -> Vec<String> {
        lock(&self.opened).clone()
    }

    /// From now on it opens nothing and says so.
    pub fn breaks(&self) {
        self.broken.store(true, Ordering::Release);
    }
}

impl Browser for FakeBrowser {
    fn open(&self, address: &str) -> Result<(), ServiceError> {
        if self.broken.load(Ordering::Acquire) {
            return Err(ServiceError::failed("no browser"));
        }
        lock(&self.opened).push(address.to_owned());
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

    /// How often the window was told to fill its screen or to leave it.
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

    fn set_full_screen(&self, full_screen: bool, carried_out: Box<dyn Fn() + Send>) {
        self.full_screen.store(full_screen, Ordering::Release);
        self.full_screen_changes.fetch_add(1, Ordering::AcqRel);
        carried_out();
    }

    fn quit(&self) {
        self.quit.store(true, Ordering::Release);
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
    /// The browser.
    pub browser: Arc<FakeBrowser>,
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
            browser: self.browser.clone(),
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
