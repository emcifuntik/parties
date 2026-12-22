//! The composition: the engine, the client database, the audio devices,
//! the video and the window's feed put together, with the services of the
//! system.
//!
//! [`Shell::start`] is what `main` runs and what the wiring test runs: the
//! same code with other [`Services`]. Nothing here opens a window; the
//! window is `main`'s, and it reaches the shell through a handful of
//! methods ([`Shell::close_requested`], [`Shell::tray_event`],
//! [`Shell::run_ui`]).
//!
//! # Start
//!
//! 1. The data directory is made; the keystore and the client database are
//!    opened (a new database is created, with its migrations).
//! 2. The engine is made on the platform services
//!    ([`crate::platform::DesktopPlatform`]), and `parties_ui::live` is
//!    started on it. The shell gives it the clipboard, the time zone, an
//!    observer of the user's commands, and the way to make the window fill
//!    its screen for a stream.
//! 3. The shortcuts stored in the database are shown on the Hotkeys page
//!    and registered; the autostart entry and the link handler are brought
//!    in line, where this client may touch them.
//! 4. A task follows the engine for cues and notifications, and another
//!    looks for updates, in a client that has an updater
//!    ([`crate::updates`]).
//!
//! # Threads
//!
//! | Thread | What runs on it |
//! |---|---|
//! | The window's | The commands of the user, and with them the observer; what the tray reports; every job of the [`UiQueue`] |
//! | Runtime workers | The engine, the driver of `live`, the follower, the listener of the second instance |
//! | The blocking pool | File dialogs, the file manager, the registry, the database, the check for updates and their download |
//! | `parties-hotkeys` | Reading the keys |
//! | `parties-cues` | The output of the interface sounds |
//!
//! A command for the window that does not come from the window's thread (a
//! shortcut, a link from a second instance) is a job of the [`UiQueue`]:
//! the window's thread runs it. Push to talk does not take that way: the
//! key sets the engine's audio directly, from the thread that read it.
//!
//! # Stop
//!
//! [`Shell::stop`]: the shortcuts are released and their thread ends, the
//! follower and the watch on the window's focus end, the place of the
//! window is written, `live` is stopped
//! (it saves what the sliders hold, waits for what is under way and gives
//! the engine up, which closes the sessions and with them the database),
//! and the output of the cues is closed.

use std::collections::{BTreeMap, VecDeque};
use std::io::Read as _;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, RwLock, Weak};
use std::time::{Duration, Instant};

use parties_core::{
    AudioControl, Engine, EngineConfig, EngineError, PlatformServices, StateReader,
};
use parties_l10n::Language;
use parties_store::settings::{
    Chord, HotkeyAction, HotkeyBinding, HotkeySettings, InputMode, UpdateChannel,
};
use parties_store::{KeystoreError, Store, StoreError, Window, WindowState};
use parties_ui::live::{FileRequest, LiveCore, LiveError, LiveOptions};
use parties_ui::model::{self, AppSwitch, KeyDialog, Onboarding, RestoreMethod, StreamSource};
use parties_ui::{Command, ShellModel};
use tokio::runtime::Handle;
use tokio::sync::Notify;
use tokio::task::JoinHandle;
use zeroize::Zeroizing;

use crate::facts::{self, Facts, NotifyFor};
use crate::hotkeys::{self, HotkeyEvent, HotkeyService, HotkeySignal};
use crate::instance::{Answer, Handover};
use crate::l10n::msg;
use crate::paths::DataDir;
use crate::platform::{AudioChoice, DesktopPlatform, KeystoreChoice, VideoChoice};
use crate::policy::{self, AutostartStep, Awake, Close, Start};
use crate::services::{
    Autostart, Clipboard, CueSink, FileDialogs, FileManager, LinkHandler, Notifier, Services,
    TrayEvent, Wakefulness, WindowControl,
};
use crate::updates::{UpdateSetup, Updater};

/// The most jobs that may wait for the window's thread. One more is
/// dropped and logged: the window's thread is not running.
pub const MAX_UI_JOBS: usize = 256;

/// The longest file that is read as a key file. A recovery phrase is a
/// few dozen bytes.
pub const MAX_KEY_FILE_BYTES: usize = 4096;

/// The name the dialog suggests for the file of a recovery phrase.
pub const PHRASE_FILE_NAME: &str = "parties-recovery-phrase.txt";

/// How long [`Shell::stop`] waits for work of the shell that still holds
/// the live core (a write of the database) before it stops without it.
const STOP_WAIT: Duration = Duration::from_secs(5);

/// How often it looks.
const STOP_POLL: Duration = Duration::from_millis(5);

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What a client is started with.
#[derive(Clone, Debug)]
pub struct Setup {
    /// The data directory.
    pub data: DataDir,
    /// Where identity keys are kept.
    pub keystore: KeystoreChoice,
    /// Which audio devices the engine runs on.
    pub audio: AudioChoice,
    /// What the engine shares and which codecs it runs on.
    pub video: VideoChoice,
    /// How the client was started.
    pub start: Start,
    /// Whether this client may write the autostart entry and the link
    /// handler ([`policy::may_register`]).
    pub may_register: bool,
    /// Turn the setting "start with the system" on: the user said so to
    /// the installer.
    pub start_with_system: bool,
    /// The updater; `None` in a client that has none
    /// ([`UpdateSetup::of_this_build`]).
    pub updates: Option<UpdateSetup>,
    /// The configuration of the engine. Where it names no folder for the
    /// pictures kept on disk, they go to the data directory
    /// ([`DataDir::picture_cache`]).
    pub engine: EngineConfig,
}

/// Why the client could not start.
#[derive(Debug, thiserror::Error)]
pub enum StartError {
    /// The data directory could not be made.
    #[error("the data directory could not be made: {0}")]
    DataDir(#[source] std::io::Error),
    /// The keystore could not be opened.
    #[error("the keystore could not be opened: {0}")]
    Keystore(#[from] KeystoreError),
    /// The client database could not be opened or read.
    #[error("the client database could not be opened: {0}")]
    Store(#[from] StoreError),
    /// The engine could not be made.
    #[error("the engine could not be started: {0}")]
    Engine(#[from] EngineError),
    /// The window's feed could not be started.
    #[error("the window could not be fed: {0}")]
    Live(#[source] LiveError),
    /// The runtime is shutting down.
    #[error("the runtime is shutting down")]
    ShuttingDown,
    /// The thread that reads the keys could not be started.
    #[error("the shortcuts could not be started: {0}")]
    Hotkeys(#[source] std::io::Error),
}

/// A job for the window's thread.
type Job = Box<dyn FnOnce() + Send>;

/// What wakes the window's thread.
type Wake = Arc<dyn Fn() + Send + Sync>;

/// Work that must run on the window's thread, from whichever thread it is
/// asked for.
///
/// While a window is attached ([`UiQueue::attach`]) a job waits until the
/// window's thread runs the queue ([`UiQueue::run`]). Without a window
/// (before it opens, after it closed, in a test) the thread that posts is
/// the window's thread for that job: it runs at once.
#[derive(Default)]
pub struct UiQueue {
    jobs: Mutex<VecDeque<Job>>,
    wake: RwLock<Option<Wake>>,
}

impl core::fmt::Debug for UiQueue {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("UiQueue")
            .field("waiting", &lock(&self.jobs).len())
            .finish_non_exhaustive()
    }
}

impl UiQueue {
    /// Queues a job. At most [`MAX_UI_JOBS`] wait; one more is dropped.
    pub fn post(&self, job: impl FnOnce() + Send + 'static) {
        // Held until the job waits, so that a window that goes meanwhile
        // runs it on its way out.
        let attached = self.wake.read().unwrap_or_else(PoisonError::into_inner);
        let Some(wake) = attached.clone() else {
            drop(attached);
            // Not through the queue: another thread that runs it would take
            // the job, and what this one posts from inside a turn would
            // overtake the turn.
            return job();
        };
        {
            let mut jobs = lock(&self.jobs);
            if jobs.len() >= MAX_UI_JOBS {
                tracing::warn!("the window's thread is not taking jobs: one was dropped");
                return;
            }
            jobs.push_back(Box::new(job));
        }
        drop(attached);
        wake();
    }

    /// Runs every job that waits. The window's thread calls it when it was
    /// woken.
    pub fn run(&self) {
        loop {
            // The lock is not held while a job runs: a job may post.
            let Some(job) = lock(&self.jobs).pop_front() else {
                return;
            };
            job();
        }
    }

    /// A window is open: `wake` makes its thread call [`UiQueue::run`].
    pub fn attach(&self, wake: Wake) {
        *self.wake.write().unwrap_or_else(PoisonError::into_inner) = Some(wake);
    }

    /// The window is gone: jobs run where they are posted again.
    pub fn detach(&self) {
        *self.wake.write().unwrap_or_else(PoisonError::into_inner) = None;
        self.run();
    }
}

/// The shortcuts as the shell holds them.
struct Shortcuts {
    settings: HotkeySettings,
    input_mode: InputMode,
    release_delay: Duration,
}

/// The place of the window, as the window last reported it.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Place {
    position: Option<(i32, i32)>,
    size: Option<(u32, u32)>,
}

struct Inner {
    runtime: Handle,
    data: DataDir,
    may_register: bool,
    start: Start,
    clipboard: Arc<dyn Clipboard>,
    dialogs: Arc<dyn FileDialogs>,
    autostart: Arc<dyn Autostart>,
    links: Arc<dyn LinkHandler>,
    notifier: Arc<dyn Notifier>,
    cues: Arc<dyn CueSink>,
    files: Arc<dyn FileManager>,
    wakefulness: Arc<dyn Wakefulness>,
    window: Arc<dyn WindowControl>,
    /// The engine's audio: push to talk sets it.
    audio: AudioControl,
    /// The live core, until the shell stops.
    core: Mutex<Option<Arc<LiveCore>>>,
    model: OnceLock<ShellModel>,
    ui: UiQueue,
    shortcuts: Mutex<Shortcuts>,
    /// The thread that reads the keys; `None` without shortcuts.
    hotkeys: Mutex<Option<HotkeyService>>,
    /// The capture of a shortcut under way: for which action, and since
    /// when.
    capture: Mutex<Option<(HotkeyAction, Instant)>>,
    /// A chord captured for an action that another action has, while the
    /// page asks which keeps it: the action, the other, the chord.
    clash: Mutex<Option<(HotkeyAction, HotkeyAction, Chord)>>,
    /// Whether there is a tray icon.
    tray: AtomicBool,
    /// A link that waits for an identity: the join dialog cannot open
    /// before the user has one.
    pending_link: Mutex<Option<String>>,
    /// Whether one waits: what every turn of the window's core looks at.
    link_waits: AtomicBool,
    /// A `SetHotkey` the shell itself is sending: it is not the user
    /// taking a shortcut away.
    showing_hotkeys: AtomicBool,
    /// Push to mute muted the user, and lifts it when the key goes up.
    push_muted: AtomicBool,
    /// Where the window was when the client last ran.
    stored_place: Option<WindowState>,
    place: Mutex<Place>,
    /// The window fills its screen for a stream, or is on its way there or
    /// back: where it is and how large is the screen's, not its own place.
    full_screen: AtomicBool,
    stopping: AtomicBool,
    /// The window closed: the client is ending.
    window_gone: AtomicBool,
    /// The updater, in a client that has one.
    updater: OnceLock<Arc<Updater>>,
    /// The language the shell last showed anything in.
    language: Mutex<Language>,
    follower: Mutex<Option<JoinHandle<()>>>,
    /// The task that tells `live` whether somebody looks at the window.
    attention: Mutex<Option<JoinHandle<()>>>,
}

/// The action of the Hotkeys page as the database names it.
const fn stored(action: model::HotkeyAction) -> HotkeyAction {
    match action {
        model::HotkeyAction::PushToTalk => HotkeyAction::PushToTalk,
        model::HotkeyAction::ToggleMute => HotkeyAction::ToggleMute,
        model::HotkeyAction::ToggleDeafen => HotkeyAction::ToggleDeafen,
        model::HotkeyAction::ToggleScreenShare => HotkeyAction::ToggleScreenShare,
        model::HotkeyAction::ShareActiveWindow => HotkeyAction::ShareActiveWindow,
        model::HotkeyAction::ToggleCamera => HotkeyAction::ToggleCamera,
        model::HotkeyAction::DiagnosticsOverlay => HotkeyAction::DiagnosticsOverlay,
        model::HotkeyAction::PushToMute => HotkeyAction::PushToMute,
    }
}

/// The action of the database as the Hotkeys page names it.
const fn shown(action: HotkeyAction) -> model::HotkeyAction {
    match action {
        HotkeyAction::PushToTalk => model::HotkeyAction::PushToTalk,
        HotkeyAction::ToggleMute => model::HotkeyAction::ToggleMute,
        HotkeyAction::ToggleDeafen => model::HotkeyAction::ToggleDeafen,
        HotkeyAction::ToggleScreenShare => model::HotkeyAction::ToggleScreenShare,
        HotkeyAction::ShareActiveWindow => model::HotkeyAction::ShareActiveWindow,
        HotkeyAction::ToggleCamera => model::HotkeyAction::ToggleCamera,
        HotkeyAction::DiagnosticsOverlay => model::HotkeyAction::DiagnosticsOverlay,
        HotkeyAction::PushToMute => model::HotkeyAction::PushToMute,
    }
}

impl Inner {
    fn core(&self) -> Option<Arc<LiveCore>> {
        if self.stopping.load(Ordering::Acquire) {
            return None;
        }
        lock(&self.core).clone()
    }

    fn model(&self) -> Option<&ShellModel> {
        self.model.get()
    }

    /// A notice in the window.
    fn notice(&self, failed: bool, text: &str) {
        if let Some(core) = self.core() {
            core.notice(failed, text);
        }
    }

    /// Sends a command as the user would, on the window's thread.
    fn send(self: &Arc<Self>, command: Command) {
        let inner = Arc::clone(self);
        self.ui.post(move || {
            if let Some(model) = inner.model() {
                model.dispatch(command);
            }
        });
    }

    // ----- The commands that are the shell's to carry out -----

    /// Every command of the user, before the window's core routes it. On
    /// the window's thread: nothing here waits.
    fn observe(self: &Arc<Self>, command: &Command) {
        match command {
            Command::OpenLogsFolder => self.open_logs(),
            Command::SaveRecoveryPhrase => self.save_phrase(),
            Command::ChooseKeyFile => self.choose_key_file(),
            Command::CaptureHotkey(action) => {
                *lock(&self.clash) = None;
                self.capture(Some(stored(*action)));
            }
            Command::KeepHotkeyFor(keep) => self.keep_hotkey_for(stored(*keep)),
            Command::CancelHotkeyCapture => self.capture(None),
            Command::SetHotkey(action, None) if !self.showing_hotkeys.load(Ordering::Acquire) => {
                self.bind(stored(*action), HotkeyBinding::Unset);
            }
            Command::ResetHotkeys => {
                lock(&self.shortcuts).settings.reset();
                self.shortcuts_changed();
            }
            Command::SetInputMode(mode) => {
                lock(&self.shortcuts).input_mode = match mode {
                    model::InputMode::VoiceActivity => InputMode::VoiceActivity,
                    model::InputMode::PushToTalk => InputMode::PushToTalk,
                };
                self.register();
                if *mode == model::InputMode::PushToTalk {
                    self.ask_for_keys(false);
                }
            }
            Command::AllowHotkeysEverywhere => self.ask_for_keys(true),
            Command::SetAppSwitch(AppSwitch::StartWithSystem, on) => self.set_autostart(*on),
            Command::CheckForUpdates => {
                if let Some(updater) = self.updater.get() {
                    updater.check_now();
                }
            }
            Command::SetUpdateChannel(channel) => {
                if let Some(updater) = self.updater.get() {
                    updater.set_channel(match channel {
                        model::UpdateChannel::Stable => UpdateChannel::Stable,
                        model::UpdateChannel::Beta => UpdateChannel::Beta,
                    });
                }
            }
            _ => {}
        }
    }

    fn open_logs(self: &Arc<Self>) {
        let inner = Arc::clone(self);
        self.runtime.spawn_blocking(move || {
            if let Err(error) = inner.files.open_folder(&inner.data.logs()) {
                tracing::warn!(%error, "the logs folder could not be opened");
                inner.notice(true, msg::logs_not_opened());
            }
        });
    }

    /// The words of the recovery phrase the window shows right now.
    fn phrase_in_view(&self) -> Option<Zeroizing<String>> {
        let state = self.model()?.snapshot();
        let words = match (&state.onboarding, &state.key_dialog) {
            (Some(Onboarding::Backup(backup)), _) => &backup.words,
            (_, Some(KeyDialog::RecoveryPhrase(words))) => words,
            _ => return None,
        };
        Some(Zeroizing::new(words.join(" ")))
    }

    fn save_phrase(self: &Arc<Self>) {
        let Some(phrase) = self.phrase_in_view() else {
            return;
        };
        let inner = Arc::clone(self);
        self.runtime.spawn_blocking(move || {
            let Some(path) = inner.dialogs.save_recovery_phrase(PHRASE_FILE_NAME) else {
                return;
            };
            let mut text = Zeroizing::new(String::with_capacity(phrase.len() + 1));
            text.push_str(&phrase);
            text.push('\n');
            match std::fs::write(&path, text.as_bytes()) {
                Ok(()) => inner.notice(false, msg::phrase_saved()),
                Err(error) => {
                    tracing::warn!(%error, "the recovery phrase could not be saved");
                    inner.notice(true, msg::phrase_not_saved());
                }
            }
        });
    }

    /// A key file is, for now, the file [`Inner::save_phrase`] writes: the
    /// recovery phrase as text. It goes into the boxes of the phrase, and
    /// the user restores from there.
    fn choose_key_file(self: &Arc<Self>) {
        let inner = Arc::clone(self);
        self.runtime.spawn_blocking(move || {
            let Some(path) = inner.dialogs.open_key_file() else {
                return;
            };
            match read_phrase_file(&path) {
                Some(phrase) => {
                    let ui = Arc::clone(&inner);
                    inner.ui.post(move || {
                        if let Some(model) = ui.model() {
                            model.dispatch(Command::SetRestoreMethod(RestoreMethod::Phrase));
                            model.onboarding_phrase_signal().set(phrase.to_string());
                        }
                    });
                }
                None => inner.notice(true, msg::key_file_unknown()),
            }
        });
    }

    fn set_autostart(self: &Arc<Self>, on: bool) {
        if !self.may_register {
            if on {
                self.notice(true, msg::autostart_own_data());
            }
            return;
        }
        let inner = Arc::clone(self);
        self.runtime.spawn_blocking(move || {
            if let Err(error) = inner.autostart.set_enabled(on) {
                tracing::warn!(%error, "the autostart entry could not be changed");
                inner.notice(true, msg::autostart_refused());
            }
        });
    }

    // ----- Updates -----

    /// The user restarts into the update that is ready: its installer is
    /// started, and the client ends for it. Whatever is wrong with the
    /// update, the client stays.
    fn restart_to_update(self: &Arc<Self>) {
        let Some(updater) = self.updater.get().cloned() else {
            return;
        };
        let inner = Arc::clone(self);
        self.runtime
            .spawn_blocking(move || match updater.install() {
                Ok(false) => {}
                Ok(true) => {
                    let ui = Arc::clone(&inner);
                    inner.ui.post(move || ui.window.quit());
                }
                Err(error) => inner.notice(true, &error.to_string()),
            });
    }

    // ----- Shortcuts -----

    /// Tells the thread that reads the keys what to watch for.
    fn register(&self) {
        let (bindings, release_delay) = {
            let shortcuts = lock(&self.shortcuts);
            (
                hotkeys::registered(&shortcuts.settings, shortcuts.input_mode),
                shortcuts.release_delay,
            )
        };
        if let Some(service) = &*lock(&self.hotkeys) {
            service.set_bindings(bindings, release_delay);
        }
    }

    /// Has the user asked whether the shortcuts may work while another
    /// program has the focus: they have just shown that they use them.
    fn ask_for_keys(&self, insist: bool) {
        if let Some(service) = &*lock(&self.hotkeys) {
            service.ask_to_read_everywhere(insist);
        }
    }

    /// The shortcuts changed: they are watched for and written.
    fn shortcuts_changed(self: &Arc<Self>) {
        self.register();
        let settings = lock(&self.shortcuts).settings.clone();
        let Some(core) = self.core() else { return };
        let inner = Arc::clone(self);
        self.runtime.spawn(async move {
            let saved = core
                .with_store(move |store| store.set_hotkey_settings(&settings))
                .await;
            if let Some(Err(error)) = saved {
                tracing::warn!(%error, "the shortcuts could not be saved");
                inner.notice(true, msg::shortcuts_not_saved());
            }
        });
    }

    fn bind(self: &Arc<Self>, action: HotkeyAction, binding: HotkeyBinding) {
        lock(&self.shortcuts).settings.set(action, binding);
        self.shortcuts_changed();
    }

    fn capture(self: &Arc<Self>, action: Option<HotkeyAction>) {
        *lock(&self.capture) = action.map(|action| (action, Instant::now()));
        let reading = match &*lock(&self.hotkeys) {
            Some(service) => {
                service.capture(action);
                true
            }
            None => false,
        };
        if !reading && action.is_some() {
            // Nothing reads the keys in this run: the page must not wait
            // for them.
            self.send(Command::CancelHotkeyCapture);
            self.notice(true, msg::shortcuts_off());
        }
    }

    /// Shows on the Hotkeys page what the database holds for one action.
    /// On the window's thread.
    fn show_hotkey(&self, action: HotkeyAction) {
        let Some(model) = self.model() else { return };
        let keys = hotkeys::chord_of(&lock(&self.shortcuts).settings, action)
            .as_ref()
            .map(hotkeys::shown);
        let on_page = model
            .hotkeys()
            .shortcut(shown(action))
            .and_then(|shortcut| shortcut.keys.clone());
        let capturing = model.hotkeys().capturing == Some(shown(action));
        if keys != on_page || capturing {
            self.showing_hotkeys.store(true, Ordering::Release);
            model.dispatch(Command::SetHotkey(shown(action), keys));
            self.showing_hotkeys.store(false, Ordering::Release);
        }
    }

    /// Shows every shortcut. On the window's thread.
    fn show_hotkeys(&self) {
        for action in HotkeyAction::ALL {
            self.show_hotkey(*action);
        }
    }

    /// What the thread that reads the keys says. On that thread.
    fn hotkey_signal(self: &Arc<Self>, signal: HotkeySignal) {
        match signal {
            HotkeySignal::Event(HotkeyEvent::Talking(talking)) => self.audio.set_talking(talking),
            HotkeySignal::Event(HotkeyEvent::PushToMute(down)) => {
                let inner = Arc::clone(self);
                self.ui.post(move || inner.push_to_mute(down));
            }
            HotkeySignal::Event(HotkeyEvent::Toggle(action)) => {
                let inner = Arc::clone(self);
                self.ui.post(move || inner.toggle(action));
            }
            HotkeySignal::Captured(action, chord) => {
                let inner = Arc::clone(self);
                self.ui.post(move || inner.captured(action, chord));
            }
            HotkeySignal::CaptureCancelled(_) => {
                *lock(&self.capture) = None;
                self.send(Command::CancelHotkeyCapture);
            }
            HotkeySignal::HeldBack(held_back) => {
                if held_back {
                    tracing::info!("the shortcuts work only while the client is in front");
                }
                self.send(Command::SetHotkeysHeldBack(held_back));
            }
        }
    }

    /// The thread that reads the keys took a chord. On the window's thread.
    /// The chord is the answer only while the capture still stands: the
    /// window shows it, is in front, and the time is not up. A chord that
    /// another action has is not taken from it: the page asks.
    fn captured(self: &Arc<Self>, action: HotkeyAction, chord: Chord) {
        let Some(model) = self.model() else { return };
        let started = lock(&self.capture).take();
        let stands = started.is_some_and(|(asked, since)| {
            asked == action
                && !hotkeys::capture_ends(
                    since.elapsed(),
                    self.window.is_in_front(),
                    model.hotkeys().capturing == Some(shown(action)),
                )
        });
        if !stands {
            return;
        }
        let holder = hotkeys::holder_of(&lock(&self.shortcuts).settings, action, &chord);
        match holder {
            None => {
                lock(&self.shortcuts)
                    .settings
                    .set(action, HotkeyBinding::Chord(chord));
                self.shortcuts_changed();
                self.show_hotkey(action);
                self.ask_for_keys(false);
            }
            Some(holder) => {
                let keys = hotkeys::shown(&chord);
                *lock(&self.clash) = Some((action, holder, chord));
                model.dispatch(Command::HotkeyClash {
                    action: shown(action),
                    holder: shown(holder),
                    keys,
                });
            }
        }
    }

    /// The user answered which action keeps a chord two of them wanted. On
    /// the window's thread, before the window routes the answer.
    fn keep_hotkey_for(self: &Arc<Self>, keep: HotkeyAction) {
        let Some((action, holder, chord)) = lock(&self.clash).take() else {
            return;
        };
        if keep == action {
            {
                let mut shortcuts = lock(&self.shortcuts);
                shortcuts.settings.set(holder, HotkeyBinding::Unset);
                shortcuts.settings.set(action, HotkeyBinding::Chord(chord));
            }
            self.shortcuts_changed();
            self.ask_for_keys(false);
        }
        // The page shows what the database holds now, once the answer is
        // routed.
        let inner = Arc::clone(self);
        self.runtime.spawn(async move {
            let ui = Arc::clone(&inner);
            inner.ui.post(move || {
                ui.show_hotkey(action);
                ui.show_hotkey(holder);
            });
        });
    }

    /// Ends a capture that no longer stands. On the window's thread; the
    /// watch on the window asks twice a second while one runs.
    fn check_capture(self: &Arc<Self>) {
        let Some(model) = self.model() else { return };
        let Some((action, since)) = *lock(&self.capture) else {
            return;
        };
        let shown_capturing = model.hotkeys().capturing == Some(shown(action));
        if hotkeys::capture_ends(since.elapsed(), self.window.is_in_front(), shown_capturing) {
            self.capture(None);
            if shown_capturing {
                model.dispatch(Command::CancelHotkeyCapture);
            }
        }
    }
    /// A toggle was pressed. On the window's thread.
    fn toggle(&self, action: HotkeyAction) {
        let Some(model) = self.model() else { return };
        let command = match action {
            HotkeyAction::ToggleMute => Command::ToggleMute,
            HotkeyAction::ToggleDeafen => Command::ToggleDeafen,
            HotkeyAction::ToggleScreenShare => Command::ChooseShare(StreamSource::Screen),
            HotkeyAction::ShareActiveWindow => Command::ShareActiveWindow,
            HotkeyAction::ToggleCamera => Command::ChooseShare(StreamSource::Camera),
            HotkeyAction::DiagnosticsOverlay => {
                let on = model.app().is_on(AppSwitch::DiagnosticsOverlay);
                Command::SetAppSwitch(AppSwitch::DiagnosticsOverlay, !on)
            }
            HotkeyAction::PushToTalk | HotkeyAction::PushToMute => return,
        };
        model.dispatch(command);
    }

    /// The push-to-mute key went down or up. On the window's thread. It
    /// mutes a user who is not muted, and lifts only what it muted.
    fn push_to_mute(&self, down: bool) {
        let Some(model) = self.model() else { return };
        let muted = model.me().muted;
        if down {
            if !muted {
                self.push_muted.store(true, Ordering::Release);
                model.dispatch(Command::ToggleMute);
            }
        } else if self.push_muted.swap(false, Ordering::AcqRel) && muted {
            model.dispatch(Command::ToggleMute);
        }
    }

    // ----- The whole screen -----

    /// The stream on show is to fill the screen, or to go back into the
    /// window. Called inside a turn of the window's core, from whichever
    /// thread ran it: the window is told by a job of its own thread.
    ///
    /// While the window fills the screen, where it is and how large is not
    /// its place: what it reports then is not kept
    /// ([`Shell::window_moved`], [`Shell::window_resized`]). On the way
    /// back the reports count again once the window was told, so the first
    /// one kept is of the place the system put it back to.
    fn set_full_screen(self: &Arc<Self>, on: bool) {
        if on {
            self.full_screen.store(true, Ordering::Release);
        }
        let inner = Arc::clone(self);
        self.ui.post(move || {
            inner.window.set_full_screen(on);
            if !on {
                inner.full_screen.store(false, Ordering::Release);
            }
        });
    }

    // ----- Links -----

    /// A join link from outside, already checked. From any thread.
    fn open_link(self: &Arc<Self>, link: String) {
        *lock(&self.pending_link) = Some(link);
        self.link_waits.store(true, Ordering::Release);
        let inner = Arc::clone(self);
        self.ui.post(move || {
            inner.window.show(true);
            inner.open_pending_link();
        });
    }

    /// Opens the join dialog with the link that waits, once the user has
    /// an identity: the dialog cannot open during the first run. On the
    /// window's thread, and never from inside a command: the dialog must
    /// be open before the link is put into it.
    fn open_pending_link(&self) {
        let Some(model) = self.model() else { return };
        if model.onboarding_shown() {
            return;
        }
        let Some(link) = lock(&self.pending_link).take() else {
            return;
        };
        self.link_waits.store(false, Ordering::Release);
        model.dispatch(Command::JoinWithCode);
        // The field of the dialog is a text input over this signal: this
        // is the link pasted into it.
        model.join_code_dialog_signal().set(link.clone());
        // The link names a host its author chose: the window is told not
        // to ask that host anything before the user acts.
        if let Some(core) = self.core() {
            core.link_from_outside(&link);
        }
    }

    /// The window's core finished a turn. Called inside the turn, from
    /// whichever thread ran it, so nothing is done here: while a link
    /// waits, a job for the window's thread looks whether the first run is
    /// over, from a task of its own.
    fn turn_ended(self: &Arc<Self>) {
        let language = parties_l10n::language();
        if core::mem::replace(&mut *lock(&self.language), language) != language {
            // The names of the keys are the shell's. The job wakes the
            // window's thread, where the tray's menu follows too.
            let inner = Arc::clone(self);
            self.runtime.spawn(async move {
                let ui = Arc::clone(&inner);
                inner.ui.post(move || ui.show_hotkeys());
            });
        }
        if !self.link_waits.load(Ordering::Acquire) {
            return;
        }
        let inner = Arc::clone(self);
        self.runtime.spawn(async move {
            let ui = Arc::clone(&inner);
            inner.ui.post(move || ui.open_pending_link());
        });
    }

    // ----- The system -----

    /// Brings the autostart entry and the link handler in line with the
    /// settings. On the blocking pool.
    fn register_with_system(&self, start_with_system: bool) {
        if !self.may_register {
            return;
        }
        match self.autostart.is_enabled() {
            Ok(present) => {
                let step = policy::autostart_step(true, start_with_system, present);
                let changed = match step {
                    AutostartStep::Keep => Ok(()),
                    AutostartStep::Enable => self.autostart.set_enabled(true),
                    AutostartStep::Disable => self.autostart.set_enabled(false),
                };
                if let Err(error) = changed {
                    tracing::warn!(%error, "the autostart entry could not be changed");
                }
            }
            Err(error) => tracing::warn!(%error, "the autostart entry could not be read"),
        }
        if let Err(error) = self.links.register() {
            tracing::warn!(%error, "the handler of parties:// links could not be registered");
        }
    }

    // ----- Cues and notifications -----

    /// What happened in the engine: its sounds and its notifications.
    fn happened(&self, happenings: &[facts::Happening]) {
        if happenings.is_empty() {
            return;
        }
        // The settings as the window holds them now: a switch, the volume
        // slider or "Do not disturb" counts from the next sound on.
        let Some(app) = self.model().map(|model| model.app()) else {
            return;
        };
        let volume = facts::cue_volume(app.sounds, app.sound_volume);
        let wanted = NotifyFor {
            mentions: app.is_on(AppSwitch::NotifyMentions),
            room_joins: app.is_on(AppSwitch::NotifyRoomJoins),
            streams: app.is_on(AppSwitch::NotifyStreams),
            do_not_disturb: app.do_not_disturb,
        };
        let in_front = self.window.is_in_front();
        for happening in happenings {
            if let (Some(volume), Some(cue)) = (volume, facts::cue(happening, wanted)) {
                self.cues.play(cue, volume);
            }
            if let Some(notification) = facts::notification(happening, wanted, in_front)
                && let Err(error) = self.notifier.notify(&notification)
            {
                tracing::warn!(%error, "a notification could not be shown");
            }
        }
    }
}

/// Reads a file as a recovery phrase: text of at most
/// [`MAX_KEY_FILE_BYTES`] that the identity crate takes as one.
fn read_phrase_file(path: &Path) -> Option<Zeroizing<String>> {
    let file = std::fs::File::open(path).ok()?;
    let mut bytes = Zeroizing::new(Vec::with_capacity(MAX_KEY_FILE_BYTES + 1));
    file.take(MAX_KEY_FILE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() > MAX_KEY_FILE_BYTES {
        return None;
    }
    let text = core::str::from_utf8(&bytes).ok()?;
    let words: Vec<&str> = text.split_whitespace().collect();
    let phrase = Zeroizing::new(words.join(" "));
    parties_identity::PhraseV2::parse(&phrase)
        .is_ok()
        .then_some(phrase)
}

/// Follows the engine: the facts of every session, and what changed.
/// How often the shell asks the system whether its window is the one the
/// user works in.
const ATTENTION_PERIOD: Duration = Duration::from_millis(500);

/// Tells `live` whether somebody looks at the window
/// ([`LiveCore::set_attended`]): what arrives in the chat on show is read
/// only then. The window keeps its focus to itself, and one that opened
/// without the focus believes it has it, so the shell asks the system,
/// twice a second, and says so when the answer changed.
///
/// It also tells `live` whether the window is on the screen at all
/// ([`LiveCore::set_shown`]): the saved parties are asked how they are
/// only while Home is on show in a window somebody can see. A window in
/// the tray, or a minimised one, asks nobody anything; one that is on a
/// second monitor without the focus still does.
///
/// And it keeps the computer awake during a call ([`policy::stays_awake`]).
async fn attend(inner: Weak<Inner>) {
    let mut tick = tokio::time::interval(ATTENTION_PERIOD);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    // What the core assumes until it is told.
    let mut attended = true;
    let mut shown = true;
    let mut awake = Awake::No;
    loop {
        tick.tick().await;
        let Some(inner) = inner.upgrade() else {
            return;
        };
        let now = inner.window.is_in_front();
        if now != attended
            && let Some(core) = inner.core()
        {
            attended = now;
            core.set_attended(now);
        }
        // A capture of a shortcut ends with the focus, the page or its time.
        if lock(&inner.capture).is_some() {
            let ui = Arc::clone(&inner);
            inner.ui.post(move || ui.check_capture());
        }
        let visible = inner.window.is_visible();
        if visible != shown
            && let Some(core) = inner.core()
        {
            shown = visible;
            core.set_shown(visible);
        }
        if let Some(model) = inner.model() {
            let now = policy::stays_awake(model.me().room.is_some(), model.stream_view().is_some());
            if now != awake {
                awake = now;
                if let Err(error) = inner.wakefulness.stay(now) {
                    tracing::warn!(%error, ?now, "the computer may go to sleep");
                }
            }
        }
    }
}

async fn follow(inner: Weak<Inner>, mut state: StateReader) {
    let changed = Arc::new(Notify::new());
    // One small task per session wakes this one when the session's state
    // changed. The engine holds at most `parties_core::limits::MAX_SESSIONS`.
    let mut watchers: BTreeMap<u32, JoinHandle<()>> = BTreeMap::new();
    let mut before = Facts::new();
    loop {
        let engine = state.engine();
        watchers.retain(|id, watcher| {
            let alive = engine
                .sessions
                .iter()
                .any(|session| session.id.get() == *id);
            if !alive {
                watcher.abort();
            }
            alive
        });
        let mut facts = Facts::new();
        for session in &engine.sessions {
            let Some(mut reader) = state.session(session.id) else {
                continue;
            };
            facts.insert(session.id.get(), facts::of_session(&reader.snapshot()));
            watchers.entry(session.id.get()).or_insert_with(|| {
                let changed = Arc::clone(&changed);
                tokio::spawn(async move {
                    while reader.changed().await.is_some() {
                        changed.notify_one();
                    }
                    // The session ended: its last state is looked at once.
                    changed.notify_one();
                })
            });
        }
        let happened = facts::changes(&before, &facts);
        before = facts;
        match inner.upgrade() {
            Some(inner) => inner.happened(&happened),
            None => break,
        }
        tokio::select! {
            _ = state.engine_changed() => {}
            () = changed.notified() => {}
        }
    }
    for watcher in watchers.into_values() {
        watcher.abort();
    }
}

/// The running client, without its window.
#[derive(Clone)]
pub struct Shell {
    inner: Arc<Inner>,
}

impl core::fmt::Debug for Shell {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Shell")
            .field("data", &self.inner.data)
            .finish_non_exhaustive()
    }
}

impl Shell {
    /// Starts the client on the tokio runtime this is called in.
    ///
    /// # Errors
    ///
    /// A [`StartError`]; nothing is left running then.
    pub async fn start(setup: Setup, services: Services) -> Result<Self, StartError> {
        let runtime = Handle::current();
        setup.data.create().map_err(StartError::DataDir)?;
        let keystore = setup.keystore.open(&setup.data.keystore())?;

        // The database: opened, and what the shell needs of it read. On the
        // blocking pool.
        let opened = {
            let path = setup.data.database();
            let start_with_system = setup.start_with_system;
            runtime
                .spawn_blocking(move || -> Result<_, StoreError> {
                    let mut store = Store::open(path)?;
                    let mut settings = store.settings()?;
                    if start_with_system && !settings.app.start_with_system {
                        // The entry itself follows the setting, below.
                        settings.app.start_with_system = true;
                        store.set_app_settings(&settings.app)?;
                    }
                    let place = store.window_state(Window::Main)?;
                    Ok((store, settings, place))
                })
                .await
                .map_err(|_| StartError::ShuttingDown)?
        };
        let (store, settings, stored_place) = opened?;

        let platform: Arc<dyn PlatformServices> = Arc::new(DesktopPlatform::new(
            keystore,
            setup.audio.clone(),
            setup.video.clone(),
        ));
        // The pictures the engine keeps on disk live in the data directory,
        // unless whoever set the engine up named another folder.
        let mut engine_config = setup.engine.clone();
        engine_config
            .picture_cache
            .get_or_insert_with(|| setup.data.picture_cache());
        let engine = Engine::with_config(Arc::clone(&platform), store, engine_config)?;
        let audio = engine.audio();
        let state = engine.state();

        let Services {
            clipboard,
            dialogs,
            keys,
            autostart,
            links,
            notifier,
            cues,
            files,
            wakefulness,
            time_zone,
            window,
            installer,
            languages,
            authenticator,
        } = services;
        let inner = Arc::new(Inner {
            runtime: runtime.clone(),
            data: setup.data.clone(),
            may_register: setup.may_register,
            start: setup.start,
            clipboard,
            dialogs,
            autostart,
            links,
            notifier,
            cues,
            files,
            wakefulness,
            window,
            audio,
            core: Mutex::new(None),
            model: OnceLock::new(),
            ui: UiQueue::default(),
            shortcuts: Mutex::new(Shortcuts {
                settings: settings.hotkeys.clone(),
                input_mode: settings.voice.input_mode,
                release_delay: Duration::from_millis(u64::from(
                    settings.voice.push_to_talk_release_ms,
                )),
            }),
            hotkeys: Mutex::new(None),
            capture: Mutex::new(None),
            clash: Mutex::new(None),
            tray: AtomicBool::new(false),
            pending_link: Mutex::new(None),
            link_waits: AtomicBool::new(false),
            showing_hotkeys: AtomicBool::new(false),
            push_muted: AtomicBool::new(false),
            stored_place,
            // What the window reports replaces this bit by bit: a window
            // that only moved keeps the size it had.
            place: Mutex::new(Place {
                position: stored_place.and_then(|place| place.position),
                size: stored_place.map(|place| (place.width, place.height)),
            }),
            full_screen: AtomicBool::new(false),
            stopping: AtomicBool::new(false),
            window_gone: AtomicBool::new(false),
            updater: OnceLock::new(),
            language: Mutex::new(parties_l10n::language()),
            follower: Mutex::new(None),
            attention: Mutex::new(None),
        });

        // Dates in the user's time.
        parties_ui::live::text::set_local_offset(Some(Arc::new(move |unix_ms| {
            time_zone.offset_seconds(unix_ms)
        })));

        let options = LiveOptions {
            languages,
            // The dialogs of the system for a passkey or a hardware key
            // belong to the main window.
            authenticator,
            clipboard: Some({
                let clipboard = Arc::clone(&inner.clipboard);
                Arc::new(move |text: &str| {
                    if let Err(error) = clipboard.set_text(text) {
                        tracing::warn!(%error, "the clipboard did not take a text");
                    }
                })
            }),
            observe: Some({
                // Weak: the live core holds this closure, and the shell
                // holds the live core.
                let inner = Arc::downgrade(&inner);
                Arc::new(move |command: &Command| {
                    if let Some(inner) = inner.upgrade() {
                        inner.observe(command);
                    }
                })
            }),
            wake: Some({
                let inner = Arc::downgrade(&inner);
                Arc::new(move || {
                    if let Some(inner) = inner.upgrade() {
                        inner.turn_ended();
                    }
                })
            }),
            files: Some({
                // Called on the blocking pool: a dialog may stay open.
                let dialogs = Arc::clone(&inner.dialogs);
                Arc::new(move |request: &FileRequest| match request {
                    FileRequest::Attach => dialogs.open_attachments(),
                    FileRequest::Picture => dialogs.open_picture().into_iter().collect(),
                    FileRequest::Save { name } => dialogs.save_download(name).into_iter().collect(),
                })
            }),
            full_screen: Some({
                let inner = Arc::downgrade(&inner);
                Arc::new(move |on: bool| {
                    if let Some(inner) = inner.upgrade() {
                        inner.set_full_screen(on);
                    }
                })
            }),
            restart_to_update: Some({
                let inner = Arc::downgrade(&inner);
                Arc::new(move || {
                    if let Some(inner) = inner.upgrade() {
                        inner.restart_to_update();
                    }
                })
            }),
            #[cfg(windows)]
            card: parties_ui::live::video::CardOpener::new(crate::os::windows::win32::card_frames),
            #[cfg(target_os = "macos")]
            card: parties_ui::live::video::CardOpener::new(crate::os::macos::native::drawn_buffer),
            ..LiveOptions::default()
        };
        let core = LiveCore::start(engine, platform, options)
            .await
            .map_err(StartError::Live)?;
        let _ = inner.model.set(core.model());
        *lock(&inner.core) = Some(Arc::new(core));

        // The shortcuts: what the database holds is shown and watched for.
        if let Some(keys) = keys {
            let sink: hotkeys::HotkeySink = {
                let inner = Arc::downgrade(&inner);
                Arc::new(move |signal| {
                    if let Some(inner) = inner.upgrade() {
                        inner.hotkey_signal(signal);
                    }
                })
            };
            let service = HotkeyService::start(keys, sink).map_err(StartError::Hotkeys)?;
            *lock(&inner.hotkeys) = Some(service);
            inner.register();
        }
        inner.show_hotkeys();

        // The autostart entry and the link handler.
        {
            let inner = Arc::clone(&inner);
            let start_with_system = settings.app.start_with_system;
            let _ = runtime
                .spawn_blocking(move || inner.register_with_system(start_with_system))
                .await;
        }

        // The updates. It holds the shell weakly: a download that is under
        // way does not keep the client from stopping.
        if let Some(updates) = setup.updates {
            let weak = Arc::downgrade(&inner);
            let updater = Arc::new(Updater::new(
                updates,
                setup.data.updates(),
                settings.app.update_channel,
                installer,
                Box::new(move |state| {
                    if let Some(core) = weak.upgrade().and_then(|inner| inner.core()) {
                        core.set_updates(state);
                    }
                }),
            ));
            tokio::spawn(Arc::clone(&updater).run());
            let _ = inner.updater.set(updater);
        }

        *lock(&inner.follower) = Some(tokio::spawn(follow(Arc::downgrade(&inner), state)));
        *lock(&inner.attention) = Some(tokio::spawn(attend(Arc::downgrade(&inner))));
        tracing::info!(
            version = env!("CARGO_PKG_VERSION"),
            default_data_dir = setup.data.is_default(),
            "the client started"
        );
        Ok(Self { inner })
    }

    /// The view model of the window.
    ///
    /// # Panics
    ///
    /// Never: a shell that started has a model.
    #[must_use]
    pub fn model(&self) -> ShellModel {
        self.inner
            .model()
            .cloned()
            .expect("a shell that started has a model")
    }

    /// The live core, until the shell stops: for a test that waits for the
    /// effects of a command or reads the database.
    #[must_use]
    pub fn core(&self) -> Option<Arc<LiveCore>> {
        self.inner.core()
    }

    /// Whether push to talk holds the microphone open right now.
    #[must_use]
    pub fn talking(&self) -> bool {
        self.inner.audio.state().talking
    }

    /// Whether the thread that reads the keys is asleep: nothing is
    /// watched for. `true` without shortcuts.
    #[must_use]
    pub fn hotkeys_idle(&self) -> bool {
        lock(&self.inner.hotkeys)
            .as_ref()
            .is_none_or(HotkeyService::is_idle)
    }

    /// Whether the shell is capturing a shortcut for the Hotkeys page.
    #[must_use]
    pub fn capturing_shortcut(&self) -> bool {
        lock(&self.inner.capture).is_some()
    }

    /// Says whether there is a tray icon. Without one a close quits.
    pub fn set_tray_available(&self, available: bool) {
        self.inner.tray.store(available, Ordering::Release);
    }

    /// Whether the window starts hidden in the tray
    /// ([`policy::starts_hidden`]). Asked once the tray is known.
    #[must_use]
    pub fn starts_hidden(&self) -> bool {
        policy::starts_hidden(
            self.model().app().is_on(AppSwitch::StartMinimised),
            self.inner.tray.load(Ordering::Acquire),
            self.inner.start,
        )
    }

    /// Where the window was when the client last ran, if that place is
    /// still on a screen.
    #[must_use]
    pub fn window_place(&self) -> Option<(i32, i32)> {
        self.inner
            .stored_place
            .filter(WindowState::is_valid)
            .and_then(|place| place.position)
            .filter(|(x, y)| self.inner.window.on_screen(*x, *y))
    }

    /// The window moved. Not kept while it fills the screen for a stream:
    /// that is the screen's corner, not the window's place.
    pub fn window_moved(&self, x: i32, y: i32) {
        if !self.inner.full_screen.load(Ordering::Acquire) {
            lock(&self.inner.place).position = Some((x, y));
        }
    }

    /// The window changed its size. Not kept while it fills the screen
    /// for a stream.
    pub fn window_resized(&self, width: u32, height: u32) {
        if !self.inner.full_screen.load(Ordering::Acquire) {
            lock(&self.inner.place).size = Some((width, height));
        }
    }

    /// The window's event loop runs: `wake` makes its thread call
    /// [`Shell::run_ui`].
    pub fn window_started(&self, wake: Arc<dyn Fn() + Send + Sync>) {
        self.inner.ui.attach(wake);
    }

    /// The window is gone.
    pub fn window_closed(&self) {
        self.inner.window_gone.store(true, Ordering::Release);
        self.inner.ui.detach();
    }

    /// Runs the jobs that wait for the window's thread. On that thread.
    pub fn run_ui(&self) {
        self.inner.ui.run();
    }

    /// The user closed the window. On the window's thread. `true` ends the
    /// client; `false` keeps it: the window was hidden in the tray.
    #[must_use]
    pub fn close_requested(&self) -> bool {
        let close_to_tray = self.model().app().is_on(AppSwitch::CloseToTray);
        match policy::on_close(close_to_tray, self.inner.tray.load(Ordering::Acquire)) {
            Close::ToTray => {
                self.inner.window.hide();
                false
            }
            Close::Quit => true,
        }
    }

    /// What the tray reports. On the window's thread.
    pub fn tray_event(&self, event: TrayEvent) {
        match event {
            TrayEvent::Open => self.inner.window.show(true),
            TrayEvent::ToggleMute => self.model().dispatch(Command::ToggleMute),
            TrayEvent::ToggleDeafen => self.model().dispatch(Command::ToggleDeafen),
            TrayEvent::Quit => self.inner.window.quit(),
        }
    }

    /// Opens the join dialog with a link. The link must have been checked
    /// ([`crate::links::check`]). From any thread.
    pub fn open_link(&self, link: String) {
        self.inner.open_link(link);
    }

    /// What a second start handed over, or an installer asked. From any
    /// thread. Once the window closed the client is ending, and takes
    /// nothing (the start then waits for it to end and runs itself). A
    /// client whose user is in a voice room does not close because an
    /// installer asked: a call is the user's to end.
    pub fn handover(&self, handover: Handover) -> Answer {
        if self.inner.window_gone.load(Ordering::Acquire)
            || self.inner.stopping.load(Ordering::Acquire)
        {
            return Answer::Leaving;
        }
        match handover {
            Handover::Activate => {
                let inner = Arc::clone(&self.inner);
                self.inner.ui.post(move || inner.window.show(true));
            }
            Handover::Link(link) => self.open_link(link),
            Handover::Close if self.model().snapshot().me.room.is_some() => return Answer::Busy,
            Handover::Close => {
                tracing::info!("an installer asked the client to close");
                let inner = Arc::clone(&self.inner);
                self.inner.ui.post(move || inner.window.quit());
            }
        }
        Answer::Taken
    }

    /// Stops the client: see the module documentation. A second call does
    /// nothing.
    pub async fn stop(&self) {
        let inner = &self.inner;
        // The place of the window, while the core still takes work.
        let place = *lock(&inner.place);
        let core = inner.core();
        if inner.stopping.swap(true, Ordering::AcqRel) {
            return;
        }
        inner.ui.detach();
        if let Some(updater) = inner.updater.get() {
            updater.stop();
        }
        let hotkeys = lock(&inner.hotkeys).take();
        if let Some(service) = hotkeys {
            // Joins a thread that sleeps a few milliseconds at most.
            service.stop();
        }
        let follower = lock(&inner.follower).take();
        if let Some(follower) = follower {
            follower.abort();
            let _ = follower.await;
        }
        let attention = lock(&inner.attention).take();
        if let Some(attention) = attention {
            attention.abort();
            let _ = attention.await;
        }
        if let (Some(core), Some((x, y)), Some((width, height))) =
            (&core, place.position, place.size)
        {
            let state = WindowState {
                position: Some((x, y)),
                width,
                height,
                maximised: false,
            };
            if state.is_valid() && inner.stored_place != Some(state) {
                let saved = core
                    .with_store(move |store| store.set_window_state(Window::Main, &state))
                    .await;
                if let Some(Err(error)) = saved {
                    tracing::warn!(%error, "the place of the window could not be saved");
                }
            }
        }
        drop(core);

        // The live core is stopped once nothing of the shell holds it any
        // more: a write of the database that is under way finishes first.
        let held = lock(&inner.core).take();
        if let Some(mut shared) = held {
            let deadline = tokio::time::Instant::now() + STOP_WAIT;
            let core = loop {
                match Arc::try_unwrap(shared) {
                    Ok(core) => break Some(core),
                    Err(still_shared) if tokio::time::Instant::now() < deadline => {
                        shared = still_shared;
                        tokio::time::sleep(STOP_POLL).await;
                    }
                    Err(_) => break None,
                }
            };
            match core {
                Some(core) => core.stop().await,
                // Dropped by its last holder, which stops it at once.
                None => tracing::warn!("the client stopped while work of the shell was under way"),
            }
        }
        inner.cues.stop();
        tracing::info!("the client stopped");
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::thread;

    use super::*;

    #[test]
    fn without_a_window_a_job_runs_on_the_thread_that_posts_it() {
        let queue = Arc::new(UiQueue::default());
        let (started, has_started) = mpsc::channel();
        let (go_on, may_go_on) = mpsc::channel::<()>();
        // One thread is in the middle of a job,
        let busy = {
            let queue = Arc::clone(&queue);
            thread::spawn(move || {
                queue.post(move || {
                    started.send(()).unwrap();
                    may_go_on.recv().unwrap();
                });
            })
        };
        has_started.recv().unwrap();
        // and what another posts is done when `post` returns, by itself.
        let (say, said) = mpsc::channel();
        queue.post(move || say.send(thread::current().id()).unwrap());
        assert_eq!(said.try_recv(), Ok(thread::current().id()));
        go_on.send(()).unwrap();
        busy.join().unwrap();
    }

    #[test]
    fn a_window_that_goes_runs_what_waits() {
        let queue = UiQueue::default();
        let woken = Arc::new(Mutex::new(0));
        let wake = Arc::clone(&woken);
        queue.attach(Arc::new(move || *lock(&wake) += 1));
        let (say, said) = mpsc::channel();
        queue.post(move || say.send(()).unwrap());
        assert!(said.try_recv().is_err());
        assert_eq!(*lock(&woken), 1);
        queue.detach();
        assert!(said.try_recv().is_ok());
    }
}
