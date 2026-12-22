//! Global shortcuts: push to talk and the others, while any program has
//! the focus.
//!
//! # How keys are read
//!
//! The state of the keys is *polled*, every [`POLL_INTERVAL`], as the C++
//! client does (`App::poll_hotkeys`, `GetAsyncKeyState`). Polling is what
//! works while a full-screen game has the focus and what gives a key going
//! up as well as down, which push to talk needs; a registered system
//! hotkey gives neither a bare key nor its release. The operating system
//! is behind [`KeySource`]; everything else here is plain logic that takes
//! the keys and the time as arguments.
//!
//! # The rules, from `client/include/client/hotkey_combo.h`
//!
//! - **Held actions** (push to talk, push to mute): the chord engages when
//!   its keys are down together with at least its modifiers, and once
//!   engaged it stays engaged until one of its keys is released. Games
//!   bind Shift, Ctrl and Alt to sprint, crouch and walk: pressing or
//!   releasing a modifier in mid-sentence never cuts the transmission.
//! - **Toggles** fire on the press of the exact chord: `M` does not toggle
//!   while a capital `M` is typed, and Ctrl+M does not fire a plain `M`.
//! - **Push to talk** stays open for the release delay of the settings
//!   after the key went up.
//!
//! # Capturing a chord
//!
//! The Hotkeys page asks for the next keys the user presses. As in the
//! C++: the largest set of keys held at once is the chord, with the
//! modifiers held at that moment, and it is taken when every key is up
//! again. Escape cancels. The left and right mouse buttons are not taken:
//! they are what the user clicks the page with.
//!
//! A capture also ends without a chord when the window no longer shows it
//! (the page or the view changed), when the window loses the focus, and
//! after [`CAPTURE_TIMEOUT`] ([`capture_ends`]): keys pressed in another
//! program are not an answer to the page. A chord another action already
//! has is not taken from it: the page asks which of the two keeps it
//! ([`holder_of`]).
//!
//! # Key codes
//!
//! A [`Key::Code`] is the code of the system that captured it
//! (`parties_store::settings`): a virtual-key code on Windows. The names
//! in [`key_name`] and the chords of a new installation
//! ([`default_chord`]) are for those codes; a shell for another system
//! brings its own table.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use parties_store::limits::MAX_CHORD_KEYS;
use parties_store::settings::{
    Chord, HotkeyAction, HotkeyBinding, HotkeySettings, InputMode, Key, Modifiers,
};
use parties_ui::model::{KeyChord, KeyName};

/// How often the keys are read while a shortcut is registered or a chord
/// is being captured: the cadence of the C++ client's message loop.
pub const POLL_INTERVAL: Duration = Duration::from_millis(8);

/// How long a capture waits for keys before it ends by itself.
pub const CAPTURE_TIMEOUT: Duration = Duration::from_secs(10);

/// How often the system is asked whether the keys may be read everywhere,
/// while they are read.
const LOOK_AT_PERMISSION: Duration = Duration::from_secs(1);

/// The most keys a capture looks at in one reading. More than a chord
/// holds, so that a hand on the keyboard does not hide the keys that
/// matter.
pub const MAX_KEYS_READ: usize = 8;

/// Virtual-key codes this module names.
pub mod vk {
    /// Escape: cancels a capture.
    pub const ESCAPE: u32 = 0x1B;
    /// Enter and Space: press the field that starts a capture.
    pub const ENTER: u32 = 0x0D;
    pub const SPACE: u32 = 0x20;
    /// `D`.
    pub const D: u32 = 0x44;
    /// `E`.
    pub const E: u32 = 0x45;
    /// `M`.
    pub const M: u32 = 0x4D;
    /// `S`.
    pub const S: u32 = 0x53;
    /// F1; the function keys follow it.
    pub const F1: u32 = 0x70;
    /// F3.
    pub const F3: u32 = 0x72;
}

/// The keys of the machine, as they are right now.
///
/// An implementation reads the system; the fake of the tests is a set the
/// test writes.
pub trait KeySource: Send {
    /// The modifier keys that are down.
    fn modifiers(&mut self) -> Modifiers;

    /// Whether a key or a mouse button is down.
    fn is_down(&mut self, key: Key) -> bool;

    /// Every key and mouse button that is down, modifiers left out, at
    /// most `limit` of them. Only a capture asks for it.
    fn all_down(&mut self, limit: usize) -> Vec<Key>;

    /// Whether the system lets the client read the keys while another
    /// program has the focus. Only macOS asks its user about that.
    fn read_everywhere(&mut self) -> bool {
        true
    }

    /// Asks the user to allow it, where they were not asked yet. With
    /// `insist` the user wants to allow it now, and one who refused before
    /// is shown where the system keeps the answer. Does not wait for them.
    fn ask_to_read_everywhere(&mut self, _insist: bool) {}
}

/// The chord an action has in a new installation: the keys the Hotkeys
/// page of the window shows as its defaults
/// (`parties_ui::model::HotkeyAction::default_keys`).
#[must_use]
pub fn default_chord(action: HotkeyAction) -> Option<Chord> {
    let ctrl_shift = Modifiers::CTRL.with(Modifiers::SHIFT);
    match action {
        HotkeyAction::PushToTalk => Chord::new(Modifiers::NONE, &[Key::Mouse(4)]),
        HotkeyAction::ToggleMute => Chord::new(ctrl_shift, &[Key::Code(vk::M)]),
        HotkeyAction::ToggleDeafen => Chord::new(ctrl_shift, &[Key::Code(vk::D)]),
        HotkeyAction::ToggleScreenShare => Chord::new(ctrl_shift, &[Key::Code(vk::S)]),
        HotkeyAction::ShareActiveWindow => Chord::new(ctrl_shift, &[Key::Code(vk::E)]),
        HotkeyAction::DiagnosticsOverlay => Chord::new(ctrl_shift, &[Key::Code(vk::F3)]),
        HotkeyAction::ToggleCamera | HotkeyAction::PushToMute => None,
    }
}

/// The chord an action is bound to: the user's, the default one, or none.
#[must_use]
pub fn chord_of(settings: &HotkeySettings, action: HotkeyAction) -> Option<Chord> {
    match settings.binding(action) {
        HotkeyBinding::Default => default_chord(action),
        HotkeyBinding::Unset => None,
        HotkeyBinding::Chord(chord) => Some(chord.clone()),
    }
}

/// Whether a capture that runs must end without a chord: `elapsed` since
/// it started, whether the window is the one in front, and whether the
/// window still shows the capture.
#[must_use]
pub fn capture_ends(elapsed: Duration, window_in_front: bool, window_shows_it: bool) -> bool {
    elapsed >= CAPTURE_TIMEOUT || !window_in_front || !window_shows_it
}

/// The action other than `action` that has `chord` now, if one has.
#[must_use]
pub fn holder_of(
    settings: &HotkeySettings,
    action: HotkeyAction,
    chord: &Chord,
) -> Option<HotkeyAction> {
    HotkeyAction::ALL
        .iter()
        .copied()
        .filter(|other| *other != action)
        .find(|other| chord_of(settings, *other).as_ref() == Some(chord))
}
/// A shortcut that is watched for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Binding {
    /// What it does.
    pub action: HotkeyAction,
    /// The keys.
    pub chord: Chord,
}

/// The shortcuts to watch for, given the settings and the input mode.
///
/// Push to talk is watched only while the input mode is push to talk, and
/// push to mute only while it is voice activity: the Hotkeys page says so
/// under each. Every other action that has a chord is watched.
#[must_use]
pub fn registered(settings: &HotkeySettings, input_mode: InputMode) -> Vec<Binding> {
    HotkeyAction::ALL
        .iter()
        .copied()
        .filter(|action| match action {
            HotkeyAction::PushToTalk => input_mode == InputMode::PushToTalk,
            HotkeyAction::PushToMute => input_mode == InputMode::VoiceActivity,
            _ => true,
        })
        .filter_map(|action| chord_of(settings, action).map(|chord| Binding { action, chord }))
        .collect()
}

/// Whether an action is held (push to talk, push to mute) and not a
/// toggle.
#[must_use]
pub const fn is_held(action: HotkeyAction) -> bool {
    matches!(action, HotkeyAction::PushToTalk | HotkeyAction::PushToMute)
}

/// `hold_combo_active` of the C++: whether a held chord is engaged.
#[must_use]
pub fn hold_active(was_active: bool, keys_down: bool, modifiers: Modifiers, chord: &Chord) -> bool {
    keys_down && (was_active || modifiers.contains(chord.modifiers()))
}

/// `toggle_combo_down` of the C++: whether the exact chord is down.
#[must_use]
pub fn toggle_down(keys_down: bool, modifiers: Modifiers, chord: &Chord) -> bool {
    keys_down && modifiers == chord.modifiers()
}

/// The name of a key, as the Hotkeys page shows it.
#[must_use]
pub fn key_name(key: Key) -> KeyName {
    let code = match key {
        Key::Mouse(1) => return KeyName::LeftClick,
        Key::Mouse(2) => return KeyName::RightClick,
        Key::Mouse(3) => return KeyName::MiddleClick,
        Key::Mouse(button) => return KeyName::Mouse(button),
        Key::Code(code) => code,
    };
    let sign = |code: u32| char::from_u32(code).unwrap_or_default();
    match code {
        0x08 => KeyName::Backspace,
        0x09 => KeyName::Tab,
        0x0D => KeyName::Enter,
        0x13 => KeyName::Pause,
        0x14 => KeyName::CapsLock,
        0x1B => KeyName::Escape,
        0x20 => KeyName::Space,
        0x21 => KeyName::PageUp,
        0x22 => KeyName::PageDown,
        0x23 => KeyName::End,
        0x24 => KeyName::Home,
        0x25 => KeyName::Left,
        0x26 => KeyName::Up,
        0x27 => KeyName::Right,
        0x28 => KeyName::Down,
        0x2C => KeyName::PrintScreen,
        0x2D => KeyName::Insert,
        0x2E => KeyName::Delete,
        0x6A => KeyName::Pad('*'),
        0x6B => KeyName::Pad('+'),
        0x6D => KeyName::Pad('-'),
        0x6E => KeyName::Pad('.'),
        0x6F => KeyName::Pad('/'),
        0x90 => KeyName::NumLock,
        0x91 => KeyName::ScrollLock,
        0xBA => KeyName::Printed(';'),
        0xBB => KeyName::Printed('='),
        0xBC => KeyName::Printed(','),
        0xBD => KeyName::Printed('-'),
        0xBE => KeyName::Printed('.'),
        0xBF => KeyName::Printed('/'),
        0xC0 => KeyName::Printed('`'),
        0xDB => KeyName::Printed('['),
        0xDC => KeyName::Printed('\\'),
        0xDD => KeyName::Printed(']'),
        0xDE => KeyName::Printed('\''),
        // Digits and letters have the code of their character.
        0x30..=0x39 | 0x41..=0x5A => KeyName::Printed(sign(code)),
        0x60..=0x69 => KeyName::Pad(sign(code - 0x60 + 0x30)),
        0x70..=0x87 => KeyName::Function(code - vk::F1 + 1),
        _ => KeyName::Code(code),
    }
}

/// A chord as the window has it, which shows it on the Hotkeys page.
#[must_use]
pub fn shown(chord: &Chord) -> KeyChord {
    let down = chord.modifiers();
    let modifiers = [
        (Modifiers::CTRL, KeyName::Ctrl),
        (Modifiers::SHIFT, KeyName::Shift),
        (Modifiers::ALT, KeyName::Alt),
        (Modifiers::META, KeyName::Meta),
    ]
    .into_iter()
    .filter(|(modifier, _)| down.contains(*modifier))
    .map(|(_, name)| name);
    KeyChord::new(modifiers.chain(chord.keys().iter().copied().map(key_name)))
}

/// What the shortcuts say happened.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HotkeyEvent {
    /// Push to talk: the microphone opens (`true`) or closes.
    Talking(bool),
    /// Push to mute: its key went down (`true`) or up.
    PushToMute(bool),
    /// A toggle was pressed.
    Toggle(HotkeyAction),
}

/// Follows the keys and says what the shortcuts mean. Pure: the keys and
/// the time are arguments.
#[derive(Debug)]
pub struct Matcher {
    bindings: Vec<Binding>,
    /// Whether each binding's chord was down at the last reading.
    down: Vec<bool>,
    release_delay: Duration,
    /// Push to talk is open.
    talking: bool,
    /// When the push-to-talk chord went up while still talking.
    released_at: Option<Instant>,
}

impl Matcher {
    /// A matcher of `bindings`. Push to talk stays open for
    /// `release_delay` after its chord went up.
    #[must_use]
    pub fn new(bindings: Vec<Binding>, release_delay: Duration) -> Self {
        Self {
            down: vec![false; bindings.len()],
            bindings,
            release_delay,
            talking: false,
            released_at: None,
        }
    }

    /// The shortcuts that are watched for.
    #[must_use]
    pub fn bindings(&self) -> &[Binding] {
        &self.bindings
    }

    /// One reading of the keys at `now`: what happened since the last one
    /// is added to `events`.
    pub fn step(&mut self, keys: &mut dyn KeySource, now: Instant, events: &mut Vec<HotkeyEvent>) {
        let modifiers = keys.modifiers();
        for (binding, was_down) in self.bindings.iter().zip(&mut self.down) {
            let keys_down = binding.chord.keys().iter().all(|key| keys.is_down(*key));
            if is_held(binding.action) {
                let is_down = hold_active(*was_down, keys_down, modifiers, &binding.chord);
                if is_down != *was_down {
                    *was_down = is_down;
                    match binding.action {
                        HotkeyAction::PushToTalk if is_down => {
                            self.released_at = None;
                            if !self.talking {
                                self.talking = true;
                                events.push(HotkeyEvent::Talking(true));
                            }
                        }
                        HotkeyAction::PushToTalk => self.released_at = Some(now),
                        _ => events.push(HotkeyEvent::PushToMute(is_down)),
                    }
                }
            } else {
                let is_down = toggle_down(keys_down, modifiers, &binding.chord);
                if is_down && !*was_down {
                    events.push(HotkeyEvent::Toggle(binding.action));
                }
                *was_down = is_down;
            }
        }
        if let Some(released) = self.released_at
            && now.saturating_duration_since(released) >= self.release_delay
        {
            self.released_at = None;
            self.talking = false;
            events.push(HotkeyEvent::Talking(false));
        }
    }

    /// Ends what is held: the bindings are about to change, or the keys
    /// are no longer watched. A microphone that push to talk holds open is
    /// closed, a push to mute is lifted.
    pub fn release(&mut self, events: &mut Vec<HotkeyEvent>) {
        for (binding, was_down) in self.bindings.iter().zip(&mut self.down) {
            if *was_down && binding.action == HotkeyAction::PushToMute {
                events.push(HotkeyEvent::PushToMute(false));
            }
            *was_down = false;
        }
        if self.talking {
            events.push(HotkeyEvent::Talking(false));
        }
        self.talking = false;
        self.released_at = None;
    }
}

/// Where a capture stands after a reading of the keys.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CaptureStep {
    /// The user has not finished: keys are still down, or none was
    /// pressed yet.
    Waiting,
    /// Escape was pressed.
    Cancelled,
    /// Every key is up again: this is the chord.
    Done(Chord),
}

/// Takes the next chord the user presses.
#[derive(Clone, Debug, Default)]
pub struct Capture {
    /// The largest set of keys seen down at once.
    peak: Vec<Key>,
    /// The modifiers that were down with it.
    modifiers: Modifiers,
    /// A reading saw neither Enter nor Space: from then on they are keys
    /// like any other.
    opener_up: bool,
}

impl Capture {
    /// A capture that has seen nothing yet.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// One reading: the modifiers that are down, and every other key and
    /// button that is.
    pub fn step(&mut self, modifiers: Modifiers, down: &[Key]) -> CaptureStep {
        if down.contains(&Key::Code(vk::ESCAPE)) {
            return CaptureStep::Cancelled;
        }
        // The key the field was pressed with may still be down.
        let opens = |key: &Key| matches!(key, Key::Code(vk::ENTER | vk::SPACE));
        self.opener_up |= !down.iter().any(opens);
        let opener_up = self.opener_up;
        // The buttons the page is clicked with are not part of a chord.
        let mut keys: Vec<Key> = down
            .iter()
            .copied()
            .filter(|key| !matches!(key, Key::Mouse(1 | 2)))
            .filter(|key| opener_up || !opens(key))
            .collect();
        keys.dedup();
        keys.truncate(MAX_CHORD_KEYS);
        if keys.is_empty() {
            if self.peak.is_empty() {
                return CaptureStep::Waiting;
            }
            return match Chord::new(self.modifiers, &self.peak) {
                Some(chord) => CaptureStep::Done(chord),
                // Unreachable with what `keys` can hold; a chord that the
                // store would not take is not one.
                None => CaptureStep::Cancelled,
            };
        }
        if keys.len() > self.peak.len() {
            self.peak = keys;
            self.modifiers = modifiers;
        }
        CaptureStep::Waiting
    }
}

/// What the service tells whoever listens.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HotkeySignal {
    /// A shortcut did something.
    Event(HotkeyEvent),
    /// The chord for an action was captured.
    Captured(HotkeyAction, Chord),
    /// The capture for an action was cancelled with Escape.
    CaptureCancelled(HotkeyAction),
    /// The shortcuts work only while the client is in front (`true`), or
    /// everywhere again: the user of a Mac decides it. Said when it
    /// changes, and everywhere is what holds until then.
    HeldBack(bool),
}

/// Where the signals of the service go. Called on the service's thread.
pub type HotkeySink = Arc<dyn Fn(HotkeySignal) + Send + Sync>;

/// What the service is asked to do; changed from outside, read by its
/// thread.
#[derive(Default)]
struct Wanted {
    bindings: Vec<Binding>,
    release_delay: Duration,
    /// Incremented when the bindings change: the thread makes a new
    /// matcher.
    generation: u64,
    capture: Option<HotkeyAction>,
    /// The user is to be asked for the keys of other programs; whether to
    /// insist.
    ask: Option<bool>,
    stop: bool,
}

struct Shared {
    wanted: Mutex<Wanted>,
    changed: Condvar,
    /// Whether the thread has anything to read keys for.
    idle: AtomicBool,
}

impl Shared {
    fn wanted(&self) -> MutexGuard<'_, Wanted> {
        self.wanted.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The thread that reads the keys.
///
/// It sleeps while there is nothing to watch for: no shortcut registered
/// and no capture under way. Otherwise it reads the keys every
/// [`POLL_INTERVAL`].
pub struct HotkeyService {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

impl core::fmt::Debug for HotkeyService {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("HotkeyService").finish_non_exhaustive()
    }
}

impl HotkeyService {
    /// Starts the thread on `keys`. Nothing is watched for until
    /// [`HotkeyService::set_bindings`] says what.
    ///
    /// # Errors
    ///
    /// What the system reports when the thread cannot be started.
    pub fn start(keys: Box<dyn KeySource>, sink: HotkeySink) -> std::io::Result<Self> {
        let shared = Arc::new(Shared {
            wanted: Mutex::new(Wanted::default()),
            changed: Condvar::new(),
            idle: AtomicBool::new(true),
        });
        let thread = std::thread::Builder::new()
            .name("parties-hotkeys".to_owned())
            .spawn({
                let shared = Arc::clone(&shared);
                move || run(&shared, keys, &sink)
            })?;
        Ok(Self {
            shared,
            thread: Some(thread),
        })
    }

    /// Replaces the shortcuts that are watched for. What was held is
    /// released first.
    pub fn set_bindings(&self, bindings: Vec<Binding>, release_delay: Duration) {
        let mut wanted = self.shared.wanted();
        if wanted.bindings != bindings || wanted.release_delay != release_delay {
            wanted.bindings = bindings;
            wanted.release_delay = release_delay;
            wanted.generation += 1;
            self.shared.changed.notify_all();
        }
    }

    /// Starts capturing the chord for an action, or stops (`None`). While
    /// a capture runs no shortcut fires: the keys are the user's answer.
    pub fn capture(&self, action: Option<HotkeyAction>) {
        let mut wanted = self.shared.wanted();
        if wanted.capture != action {
            wanted.capture = action;
            self.shared.changed.notify_all();
        }
    }

    /// Has the user asked whether the keys may be read while another
    /// program has the focus ([`KeySource::ask_to_read_everywhere`]).
    pub fn ask_to_read_everywhere(&self, insist: bool) {
        let mut wanted = self.shared.wanted();
        wanted.ask = Some(insist || wanted.ask.unwrap_or(false));
        self.shared.changed.notify_all();
    }

    /// Whether the thread is asleep: nothing registered, nothing captured.
    #[must_use]
    pub fn is_idle(&self) -> bool {
        self.shared.idle.load(Ordering::Acquire)
    }

    /// Stops the thread and waits for it. What was held is released.
    pub fn stop(mut self) {
        self.end();
    }

    fn end(&mut self) {
        self.shared.wanted().stop = true;
        self.shared.changed.notify_all();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for HotkeyService {
    fn drop(&mut self) {
        self.end();
    }
}

/// The thread of the service.
fn run(shared: &Shared, mut keys: Box<dyn KeySource>, sink: &HotkeySink) {
    let mut matcher = Matcher::new(Vec::new(), Duration::ZERO);
    let mut generation = 0;
    let mut capturing: Option<(HotkeyAction, Capture)> = None;
    let mut events = Vec::new();
    let mut held_back = false;
    let mut look_at: Option<Instant> = None;
    loop {
        // What is wanted now. The lock is not held while keys are read or
        // the sink is called.
        let (wanted_capture, new_bindings, ask) = {
            let mut wanted = shared.wanted();
            loop {
                if wanted.stop {
                    drop(wanted);
                    matcher.release(&mut events);
                    for event in events.drain(..) {
                        sink(HotkeySignal::Event(event));
                    }
                    return;
                }
                let nothing_to_do = wanted.bindings.is_empty()
                    && wanted.capture.is_none()
                    && wanted.ask.is_none()
                    && wanted.generation == generation
                    && capturing.is_none();
                if !nothing_to_do {
                    break;
                }
                shared.idle.store(true, Ordering::Release);
                wanted = shared
                    .changed
                    .wait(wanted)
                    .unwrap_or_else(PoisonError::into_inner);
            }
            shared.idle.store(false, Ordering::Release);
            let new_bindings = (wanted.generation != generation).then(|| {
                generation = wanted.generation;
                (wanted.bindings.clone(), wanted.release_delay)
            });
            (wanted.capture, new_bindings, wanted.ask.take())
        };

        if let Some(insist) = ask {
            keys.ask_to_read_everywhere(insist);
        }
        if look_at.is_none_or(|at| Instant::now() >= at) {
            look_at = Some(Instant::now() + LOOK_AT_PERMISSION);
            let now_held_back = !keys.read_everywhere();
            if held_back != now_held_back {
                held_back = now_held_back;
                sink(HotkeySignal::HeldBack(held_back));
            }
        }

        if let Some((bindings, release_delay)) = new_bindings {
            matcher.release(&mut events);
            matcher = Matcher::new(bindings, release_delay);
        }
        match (wanted_capture, &capturing) {
            (Some(action), None) => {
                // The keys now belong to the capture.
                matcher.release(&mut events);
                capturing = Some((action, Capture::new()));
            }
            (Some(action), Some((current, _))) if action != *current => {
                capturing = Some((action, Capture::new()));
            }
            (None, Some(_)) => capturing = None,
            _ => {}
        }

        if let Some((action, capture)) = &mut capturing {
            let modifiers = keys.modifiers();
            let down = keys.all_down(MAX_KEYS_READ);
            let signal = match capture.step(modifiers, &down) {
                CaptureStep::Waiting => None,
                CaptureStep::Cancelled => Some(HotkeySignal::CaptureCancelled(*action)),
                CaptureStep::Done(chord) => Some(HotkeySignal::Captured(*action, chord)),
            };
            if let Some(signal) = signal {
                capturing = None;
                // Only if it is still the capture that was asked for: one
                // that was replaced meanwhile starts over at the next turn.
                let mut wanted = shared.wanted();
                if wanted.capture == wanted_capture {
                    wanted.capture = None;
                }
                drop(wanted);
                sink(signal);
            }
        } else {
            matcher.step(&mut *keys, Instant::now(), &mut events);
        }
        for event in events.drain(..) {
            sink(HotkeySignal::Event(event));
        }

        // Sleeps one interval, or less when something changes.
        let wanted = shared.wanted();
        let _ = shared
            .changed
            .wait_timeout(wanted, POLL_INTERVAL)
            .unwrap_or_else(PoisonError::into_inner);
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    /// Keys a test holds down.
    #[derive(Default)]
    struct Held {
        modifiers: Modifiers,
        keys: BTreeSet<u64>,
    }

    fn id(key: Key) -> u64 {
        match key {
            Key::Code(code) => u64::from(code),
            Key::Mouse(button) => (1 << 40) | u64::from(button),
        }
    }

    impl Held {
        fn of(modifiers: Modifiers, keys: &[Key]) -> Self {
            Self {
                modifiers,
                keys: keys.iter().copied().map(id).collect(),
            }
        }
    }

    impl KeySource for Held {
        fn modifiers(&mut self) -> Modifiers {
            self.modifiers
        }

        fn is_down(&mut self, key: Key) -> bool {
            self.keys.contains(&id(key))
        }

        fn all_down(&mut self, _limit: usize) -> Vec<Key> {
            Vec::new()
        }
    }

    const V: Key = Key::Code(0x56);
    const G: Key = Key::Code(0x47);
    const M: Key = Key::Code(vk::M);

    fn chord(modifiers: Modifiers, keys: &[Key]) -> Chord {
        Chord::new(modifiers, keys).expect("a chord")
    }

    fn step(matcher: &mut Matcher, held: &mut Held, now: Instant) -> Vec<HotkeyEvent> {
        let mut events = Vec::new();
        matcher.step(held, now, &mut events);
        events
    }

    #[test]
    fn the_defaults_are_the_ones_the_page_shows() {
        use parties_ui::model::HotkeyAction as Shown;
        let pairs = [
            (HotkeyAction::PushToTalk, Shown::PushToTalk),
            (HotkeyAction::ToggleMute, Shown::ToggleMute),
            (HotkeyAction::ToggleDeafen, Shown::ToggleDeafen),
            (HotkeyAction::ToggleScreenShare, Shown::ToggleScreenShare),
            (HotkeyAction::ShareActiveWindow, Shown::ShareActiveWindow),
            (HotkeyAction::ToggleCamera, Shown::ToggleCamera),
            (HotkeyAction::DiagnosticsOverlay, Shown::DiagnosticsOverlay),
            (HotkeyAction::PushToMute, Shown::PushToMute),
        ];
        assert_eq!(pairs.len(), HotkeyAction::ALL.len());
        for (stored, shown) in pairs {
            assert_eq!(
                default_chord(stored).as_ref().map(super::shown),
                shown.default_keys(),
                "{stored:?}"
            );
        }
    }

    #[test]
    fn keys_have_names() {
        assert_eq!(key_name(Key::Code(0x41)).label(), "A");
        assert_eq!(key_name(Key::Code(0x39)).label(), "9");
        assert_eq!(key_name(Key::Code(0x70)).label(), "F1");
        assert_eq!(key_name(Key::Code(0x87)).label(), "F24");
        assert_eq!(key_name(Key::Code(0x20)).label(), "Space");
        assert_eq!(key_name(Key::Code(0x65)).label(), "Num 5");
        assert_eq!(key_name(Key::Code(0xE7)).label(), "Key 231");
        assert_eq!(key_name(Key::Mouse(3)).label(), "Middle click");
        assert_eq!(key_name(Key::Mouse(5)).label(), "Mouse 5");
        assert_eq!(
            shown(&chord(
                Modifiers::ALT.with(Modifiers::META),
                &[G, Key::Mouse(4)]
            ))
            .label(),
            if cfg!(target_os = "macos") {
                "Option + Cmd + G + Mouse 4"
            } else {
                "Alt + Win + G + Mouse 4"
            }
        );
    }

    #[test]
    fn which_chords_are_watched_follows_the_settings_and_the_input_mode() {
        let mut settings = HotkeySettings::default();
        let actions = |settings: &HotkeySettings, mode| -> Vec<HotkeyAction> {
            registered(settings, mode)
                .into_iter()
                .map(|binding| binding.action)
                .collect()
        };
        // A new installation: the defaults, push to talk only in its mode.
        assert_eq!(
            actions(&settings, InputMode::VoiceActivity),
            [
                HotkeyAction::ToggleMute,
                HotkeyAction::ToggleDeafen,
                HotkeyAction::ToggleScreenShare,
                HotkeyAction::ShareActiveWindow,
                HotkeyAction::DiagnosticsOverlay,
            ]
        );
        assert_eq!(
            actions(&settings, InputMode::PushToTalk)[0],
            HotkeyAction::PushToTalk
        );
        // The user removes one, binds one that has no default, and binds
        // push to mute, which counts only with voice activity.
        settings.set(HotkeyAction::ToggleMute, HotkeyBinding::Unset);
        settings.set(
            HotkeyAction::ToggleCamera,
            HotkeyBinding::Chord(chord(Modifiers::ALT, &[G])),
        );
        settings.set(
            HotkeyAction::PushToMute,
            HotkeyBinding::Chord(chord(Modifiers::NONE, &[V])),
        );
        assert_eq!(
            actions(&settings, InputMode::VoiceActivity),
            [
                HotkeyAction::ToggleDeafen,
                HotkeyAction::ToggleScreenShare,
                HotkeyAction::ShareActiveWindow,
                HotkeyAction::ToggleCamera,
                HotkeyAction::DiagnosticsOverlay,
                HotkeyAction::PushToMute,
            ]
        );
        assert!(!actions(&settings, InputMode::PushToTalk).contains(&HotkeyAction::PushToMute));
        assert_eq!(
            chord_of(&settings, HotkeyAction::ToggleCamera),
            Some(chord(Modifiers::ALT, &[G]))
        );
        assert_eq!(chord_of(&settings, HotkeyAction::ToggleMute), None);
    }

    #[test]
    fn push_to_talk_survives_modifiers_and_closes_after_the_delay() {
        let binding = Binding {
            action: HotkeyAction::PushToTalk,
            chord: chord(Modifiers::NONE, &[V]),
        };
        let mut matcher = Matcher::new(vec![binding], Duration::from_millis(200));
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);

        assert_eq!(step(&mut matcher, &mut Held::default(), at(0)), []);
        let mut talking = Held::of(Modifiers::NONE, &[V]);
        assert_eq!(
            step(&mut matcher, &mut talking, at(10)),
            [HotkeyEvent::Talking(true)]
        );
        // Sprinting: Shift goes down and up while talking.
        let mut sprinting = Held::of(Modifiers::SHIFT, &[V]);
        assert_eq!(step(&mut matcher, &mut sprinting, at(20)), []);
        assert_eq!(step(&mut matcher, &mut talking, at(30)), []);
        // The key goes up: the microphone stays open for the delay.
        assert_eq!(step(&mut matcher, &mut Held::default(), at(40)), []);
        assert_eq!(step(&mut matcher, &mut Held::default(), at(239)), []);
        assert_eq!(
            step(&mut matcher, &mut Held::default(), at(240)),
            [HotkeyEvent::Talking(false)]
        );
        assert_eq!(step(&mut matcher, &mut Held::default(), at(500)), []);
    }

    #[test]
    fn pressing_again_within_the_delay_keeps_the_microphone_open() {
        let binding = Binding {
            action: HotkeyAction::PushToTalk,
            chord: chord(Modifiers::NONE, &[V]),
        };
        let mut matcher = Matcher::new(vec![binding], Duration::from_millis(200));
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let mut down = Held::of(Modifiers::NONE, &[V]);
        assert_eq!(
            step(&mut matcher, &mut down, at(0)),
            [HotkeyEvent::Talking(true)]
        );
        assert_eq!(step(&mut matcher, &mut Held::default(), at(10)), []);
        assert_eq!(step(&mut matcher, &mut down, at(100)), []);
        // Long after the first release: still open, the key is down.
        assert_eq!(step(&mut matcher, &mut down, at(900)), []);
        assert_eq!(step(&mut matcher, &mut Held::default(), at(910)), []);
        assert_eq!(
            step(&mut matcher, &mut Held::default(), at(1110)),
            [HotkeyEvent::Talking(false)]
        );
    }

    #[test]
    fn a_held_chord_needs_its_modifiers_to_engage_but_not_to_stay() {
        let binding = Binding {
            action: HotkeyAction::PushToTalk,
            chord: chord(Modifiers::CTRL, &[V]),
        };
        let mut matcher = Matcher::new(vec![binding], Duration::ZERO);
        let now = Instant::now();
        assert_eq!(
            step(&mut matcher, &mut Held::of(Modifiers::NONE, &[V]), now),
            []
        );
        assert_eq!(
            step(
                &mut matcher,
                &mut Held::of(Modifiers::CTRL.with(Modifiers::SHIFT), &[V]),
                now
            ),
            [HotkeyEvent::Talking(true)],
            "more modifiers than asked for are fine"
        );
        assert_eq!(
            step(&mut matcher, &mut Held::of(Modifiers::NONE, &[V]), now),
            [],
            "Ctrl went up: still talking"
        );
        assert_eq!(
            step(&mut matcher, &mut Held::default(), now),
            [HotkeyEvent::Talking(false)]
        );
    }

    #[test]
    fn a_toggle_fires_once_on_the_exact_chord() {
        let bindings = vec![
            Binding {
                action: HotkeyAction::ToggleMute,
                chord: chord(Modifiers::NONE, &[M]),
            },
            Binding {
                action: HotkeyAction::ToggleDeafen,
                chord: chord(Modifiers::CTRL, &[M]),
            },
        ];
        let mut matcher = Matcher::new(bindings, Duration::ZERO);
        let now = Instant::now();
        // A capital M is not the plain M.
        assert_eq!(
            step(&mut matcher, &mut Held::of(Modifiers::SHIFT, &[M]), now),
            []
        );
        assert_eq!(step(&mut matcher, &mut Held::default(), now), []);
        let mut plain = Held::of(Modifiers::NONE, &[M]);
        assert_eq!(
            step(&mut matcher, &mut plain, now),
            [HotkeyEvent::Toggle(HotkeyAction::ToggleMute)]
        );
        assert_eq!(step(&mut matcher, &mut plain, now), [], "held: once");
        assert_eq!(step(&mut matcher, &mut Held::default(), now), []);
        assert_eq!(
            step(&mut matcher, &mut Held::of(Modifiers::CTRL, &[M]), now),
            [HotkeyEvent::Toggle(HotkeyAction::ToggleDeafen)]
        );
    }

    #[test]
    fn push_to_mute_says_down_and_up() {
        let binding = Binding {
            action: HotkeyAction::PushToMute,
            chord: chord(Modifiers::NONE, &[G, V]),
        };
        let mut matcher = Matcher::new(vec![binding], Duration::ZERO);
        let now = Instant::now();
        assert_eq!(
            step(&mut matcher, &mut Held::of(Modifiers::NONE, &[G]), now),
            [],
            "half a chord is none"
        );
        assert_eq!(
            step(&mut matcher, &mut Held::of(Modifiers::NONE, &[G, V]), now),
            [HotkeyEvent::PushToMute(true)]
        );
        assert_eq!(
            step(&mut matcher, &mut Held::of(Modifiers::NONE, &[V]), now),
            [HotkeyEvent::PushToMute(false)]
        );
    }

    #[test]
    fn releasing_closes_what_is_held() {
        let bindings = vec![
            Binding {
                action: HotkeyAction::PushToTalk,
                chord: chord(Modifiers::NONE, &[V]),
            },
            Binding {
                action: HotkeyAction::PushToMute,
                chord: chord(Modifiers::NONE, &[G]),
            },
        ];
        let mut matcher = Matcher::new(bindings, Duration::from_secs(1));
        let mut events = Vec::new();
        matcher.step(
            &mut Held::of(Modifiers::NONE, &[V, G]),
            Instant::now(),
            &mut events,
        );
        events.clear();
        matcher.release(&mut events);
        assert_eq!(
            events,
            [HotkeyEvent::PushToMute(false), HotkeyEvent::Talking(false)]
        );
        events.clear();
        matcher.release(&mut events);
        assert!(events.is_empty(), "nothing is held any more");
    }

    #[test]
    fn a_capture_ends_with_its_page_its_focus_or_its_time() {
        let second = Duration::from_secs(1);
        assert!(!capture_ends(Duration::ZERO, true, true));
        assert!(!capture_ends(CAPTURE_TIMEOUT - second, true, true));
        assert!(capture_ends(CAPTURE_TIMEOUT, true, true), "ten seconds");
        assert!(capture_ends(second, false, true), "the focus went");
        assert!(capture_ends(second, true, false), "the page went");
        assert_eq!(CAPTURE_TIMEOUT, Duration::from_secs(10));
    }

    #[test]
    fn a_chord_has_one_holder_at_most() {
        let mut settings = HotkeySettings::default();
        let mute = default_chord(HotkeyAction::ToggleMute).expect("a default");
        // The default of another action is held by it.
        assert_eq!(
            holder_of(&settings, HotkeyAction::ToggleCamera, &mute),
            Some(HotkeyAction::ToggleMute)
        );
        // An action is not in its own way.
        assert_eq!(holder_of(&settings, HotkeyAction::ToggleMute, &mute), None);
        // Nobody holds keys nobody has; an unset action holds nothing.
        let free = chord(Modifiers::ALT, &[G]);
        assert_eq!(
            holder_of(&settings, HotkeyAction::ToggleCamera, &free),
            None
        );
        settings.set(HotkeyAction::ToggleMute, HotkeyBinding::Unset);
        assert_eq!(
            holder_of(&settings, HotkeyAction::ToggleCamera, &mute),
            None
        );
        settings.set(HotkeyAction::PushToMute, HotkeyBinding::Chord(free.clone()));
        assert_eq!(
            holder_of(&settings, HotkeyAction::ToggleCamera, &free),
            Some(HotkeyAction::PushToMute)
        );
    }

    #[test]
    fn the_key_that_starts_a_capture_is_no_answer_to_it() {
        for opener in [Key::Code(vk::ENTER), Key::Code(vk::SPACE)] {
            let mut capture = Capture::new();
            for down in [&[opener][..], &[opener], &[], &[opener]] {
                assert_eq!(capture.step(Modifiers::NONE, down), CaptureStep::Waiting);
            }
            // Pressed again, it is one.
            assert_eq!(
                capture.step(Modifiers::NONE, &[]),
                CaptureStep::Done(chord(Modifiers::NONE, &[opener]))
            );
        }
    }

    #[test]
    fn a_capture_takes_the_largest_set_held_at_once() {
        let mut capture = Capture::new();
        assert_eq!(
            capture.step(Modifiers::NONE, &[]),
            CaptureStep::Waiting,
            "nothing pressed yet"
        );
        // The click on the page is not a key.
        assert_eq!(
            capture.step(Modifiers::NONE, &[Key::Mouse(1)]),
            CaptureStep::Waiting
        );
        assert_eq!(capture.step(Modifiers::NONE, &[]), CaptureStep::Waiting);
        // Ctrl, then G, then M with it, then G alone again, then nothing.
        assert_eq!(capture.step(Modifiers::CTRL, &[]), CaptureStep::Waiting);
        assert_eq!(capture.step(Modifiers::CTRL, &[G]), CaptureStep::Waiting);
        assert_eq!(capture.step(Modifiers::CTRL, &[G, M]), CaptureStep::Waiting);
        assert_eq!(capture.step(Modifiers::NONE, &[G]), CaptureStep::Waiting);
        assert_eq!(
            capture.step(Modifiers::NONE, &[]),
            CaptureStep::Done(chord(Modifiers::CTRL, &[G, M]))
        );
    }

    #[test]
    fn escape_cancels_a_capture_and_a_chord_holds_at_most_four_keys() {
        let mut capture = Capture::new();
        capture.step(Modifiers::NONE, &[G]);
        assert_eq!(
            capture.step(Modifiers::NONE, &[G, Key::Code(vk::ESCAPE)]),
            CaptureStep::Cancelled
        );

        let mut capture = Capture::new();
        let many: Vec<Key> = (0x41..0x47).map(Key::Code).collect();
        capture.step(Modifiers::SHIFT, &many);
        let CaptureStep::Done(taken) = capture.step(Modifiers::NONE, &[]) else {
            panic!("a chord");
        };
        assert_eq!(taken.keys(), &many[..MAX_CHORD_KEYS]);
        assert_eq!(taken.modifiers(), Modifiers::SHIFT);
    }

    #[test]
    fn a_side_button_alone_is_a_chord() {
        let mut capture = Capture::new();
        capture.step(Modifiers::NONE, &[Key::Mouse(4)]);
        assert_eq!(
            capture.step(Modifiers::NONE, &[]),
            CaptureStep::Done(chord(Modifiers::NONE, &[Key::Mouse(4)]))
        );
    }

    /// A service on keys the test presses; its signals come out of the
    /// receiver.
    fn service() -> (
        HotkeyService,
        crate::services::fake::FakeKeys,
        std::sync::mpsc::Receiver<HotkeySignal>,
    ) {
        let keys = crate::services::fake::FakeKeys::default();
        let (signals, received) = std::sync::mpsc::channel();
        let signals = Mutex::new(signals);
        let service = HotkeyService::start(
            Box::new(keys.clone()),
            Arc::new(move |signal| {
                let _ = signals
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .send(signal);
            }),
        )
        .expect("a thread");
        (service, keys, received)
    }

    const STEP: Duration = Duration::from_secs(10);

    fn wait_until(what: &str, wanted: impl Fn() -> bool) {
        let deadline = Instant::now() + STEP;
        while !wanted() {
            assert!(Instant::now() < deadline, "it never happened: {what}");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn the_thread_sleeps_until_there_is_something_to_watch_for() {
        let (service, keys, received) = service();
        assert!(service.is_idle(), "nothing registered: asleep");
        // Keys that nobody watches for are not even read.
        keys.hold(Modifiers::NONE, &[M]);
        std::thread::sleep(POLL_INTERVAL * 4);
        assert!(service.is_idle());
        assert!(received.try_recv().is_err());
        keys.release();

        service.set_bindings(
            vec![Binding {
                action: HotkeyAction::ToggleMute,
                chord: chord(Modifiers::NONE, &[M]),
            }],
            Duration::ZERO,
        );
        wait_until("awake", || !service.is_idle());
        keys.hold(Modifiers::NONE, &[M]);
        assert_eq!(
            received.recv_timeout(STEP),
            Ok(HotkeySignal::Event(HotkeyEvent::Toggle(
                HotkeyAction::ToggleMute
            )))
        );
        keys.release();

        // Nothing to watch for again: back to sleep.
        service.set_bindings(Vec::new(), Duration::ZERO);
        wait_until("asleep again", || service.is_idle());
        service.stop();
    }

    #[test]
    fn changing_the_shortcuts_or_stopping_releases_what_is_held() {
        let (service, keys, received) = service();
        let talk = Binding {
            action: HotkeyAction::PushToTalk,
            chord: chord(Modifiers::NONE, &[V]),
        };
        // A release delay far longer than the test: only a release on
        // purpose closes the microphone in time.
        service.set_bindings(vec![talk.clone()], Duration::from_secs(600));
        keys.hold(Modifiers::NONE, &[V]);
        assert_eq!(
            received.recv_timeout(STEP),
            Ok(HotkeySignal::Event(HotkeyEvent::Talking(true)))
        );
        // The same bindings again change nothing.
        service.set_bindings(vec![talk.clone()], Duration::from_secs(600));
        std::thread::sleep(POLL_INTERVAL * 4);
        assert!(received.try_recv().is_err());
        // Other bindings: the microphone closes, and opens again under
        // the new ones because the key is still down.
        service.set_bindings(vec![talk], Duration::from_secs(500));
        assert_eq!(
            received.recv_timeout(STEP),
            Ok(HotkeySignal::Event(HotkeyEvent::Talking(false)))
        );
        assert_eq!(
            received.recv_timeout(STEP),
            Ok(HotkeySignal::Event(HotkeyEvent::Talking(true)))
        );
        service.stop();
        assert_eq!(
            received.recv_timeout(STEP),
            Ok(HotkeySignal::Event(HotkeyEvent::Talking(false)))
        );
    }

    #[test]
    fn a_capture_holds_the_shortcuts_back_and_reports_the_chord_or_the_escape() {
        let (service, keys, received) = service();
        service.set_bindings(
            vec![Binding {
                action: HotkeyAction::ToggleMute,
                chord: chord(Modifiers::NONE, &[M]),
            }],
            Duration::ZERO,
        );
        service.capture(Some(HotkeyAction::ToggleDeafen));
        // The capture is under way once a reading has seen no key.
        std::thread::sleep(POLL_INTERVAL * 4);
        // M is a shortcut, but now it is the user's answer.
        keys.hold(Modifiers::SHIFT, &[M]);
        std::thread::sleep(POLL_INTERVAL * 4);
        assert!(received.try_recv().is_err(), "nothing fires, nothing yet");
        keys.release();
        assert_eq!(
            received.recv_timeout(STEP),
            Ok(HotkeySignal::Captured(
                HotkeyAction::ToggleDeafen,
                chord(Modifiers::SHIFT, &[M])
            ))
        );
        // The capture is over: the shortcut is one again.
        std::thread::sleep(POLL_INTERVAL * 4);
        keys.hold(Modifiers::NONE, &[M]);
        assert_eq!(
            received.recv_timeout(STEP),
            Ok(HotkeySignal::Event(HotkeyEvent::Toggle(
                HotkeyAction::ToggleMute
            )))
        );
        keys.release();
        std::thread::sleep(POLL_INTERVAL * 4);

        // Escape ends a capture without a chord.
        service.capture(Some(HotkeyAction::PushToTalk));
        std::thread::sleep(POLL_INTERVAL * 4);
        keys.hold(Modifiers::NONE, &[Key::Code(vk::ESCAPE)]);
        assert_eq!(
            received.recv_timeout(STEP),
            Ok(HotkeySignal::CaptureCancelled(HotkeyAction::PushToTalk))
        );
        keys.release();
        std::thread::sleep(POLL_INTERVAL * 4);

        // A capture that is called off reports nothing.
        service.capture(Some(HotkeyAction::PushToTalk));
        std::thread::sleep(POLL_INTERVAL * 4);
        service.capture(None);
        std::thread::sleep(POLL_INTERVAL * 4);
        keys.hold(Modifiers::NONE, &[G]);
        std::thread::sleep(POLL_INTERVAL * 4);
        keys.release();
        std::thread::sleep(POLL_INTERVAL * 4);
        assert!(received.try_recv().is_err());
        service.stop();
    }
}
