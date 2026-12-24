//! What Java tells the client at a time of its own: the buttons of the
//! notification, whether somebody sees the window, and that the activity
//! ends.
//!
//! A button becomes a [`Command`], like everything else the user does. It is
//! dispatched by the task that follows the engine ([`crate::call_watch`])
//! and not on the window's thread, which sleeps while the window is in the
//! background.
//!
//! Who looks is a value and not a queue: the client is told the last one, also
//! when it starts after it was said.
//!
//! The end of the activity may come before there is a window, or a client.
//! It is remembered then, and heeded by the next step of the start.

use std::sync::{Mutex, MutexGuard, PoisonError};

use parties_ui::Command;
use tokio::sync::{mpsc, watch};

use crate::call::Call;

/// How many presses wait for the task that carries them out. It has nothing
/// else to do, so more is a finger that hammers.
pub const MAX_WAITING_ORDERS: usize = 8;

/// A button of the notification. The numbers are those of `CallService.java`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Order {
    /// Mute the microphone.
    Mute = 1,
    /// Lift the user's own mute.
    Unmute = 2,
    /// Leave the voice room.
    Leave = 3,
}

impl Order {
    /// The order Java names by its number.
    #[must_use]
    pub const fn of_java(number: i32) -> Option<Self> {
        match number {
            1 => Some(Self::Mute),
            2 => Some(Self::Unmute),
            3 => Some(Self::Leave),
            _ => None,
        }
    }

    /// The command that carries it out in `call`; nothing when the user left
    /// meanwhile. It names what is to be and not a change of what is: a
    /// button pressed twice at once, or shown a moment too long, does what
    /// it says and no more.
    #[must_use]
    pub fn command(self, call: Option<&Call>) -> Option<Command> {
        call?;
        Some(match self {
            Self::Mute => Command::SetMuted(true),
            Self::Unmute => Command::SetMuted(false),
            // A server that is away cannot be told, and the session would
            // come back into the room: it is given up.
            Self::Leave => Command::GiveUpRoom,
        })
    }
}

/// Whether somebody sees the window, as the activity says it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Attention {
    /// The window is on the screen, whole or in part.
    pub shown: bool,
    /// The user is at it: it has the focus. Never without `shown`.
    pub attended: bool,
}

impl Default for Attention {
    /// What the feed of the window assumes until it is told.
    fn default() -> Self {
        Self {
            shown: true,
            attended: true,
        }
    }
}

impl Attention {
    /// For a window that is on the screen or not, with the focus or without.
    #[must_use]
    pub const fn of(shown: bool, focused: bool) -> Self {
        Self {
            shown,
            attended: shown && focused,
        }
    }
}

type CloseWindow = Box<dyn FnOnce() + Send>;

#[derive(Default)]
struct State {
    orders: Option<mpsc::Sender<Order>>,
    /// What Java said last, if it said anything yet.
    attention: Option<Attention>,
    attention_goes_to: Option<watch::Sender<Attention>>,
    close: Option<CloseWindow>,
    ends: bool,
}

/// The way from Java to the running client.
pub struct Line(Mutex<State>);

impl Default for Line {
    fn default() -> Self {
        Self::new()
    }
}

impl Line {
    /// A line nobody answers yet.
    #[must_use]
    pub const fn new() -> Self {
        Self(Mutex::new(State {
            orders: None,
            attention: None,
            attention_goes_to: None,
            close: None,
            ends: false,
        }))
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Where the presses go from now on, and where it is said who looks:
    /// what was said before is said there at once.
    pub fn answer(&self, orders: mpsc::Sender<Order>, attention: watch::Sender<Attention>) {
        let mut state = self.state();
        state.orders = Some(orders);
        if let Some(said) = state.attention {
            attention.send_replace(said);
        }
        state.attention_goes_to = Some(attention);
    }

    /// A button was pressed. Never waits.
    pub fn press(&self, order: Order) {
        if let Some(orders) = &self.state().orders
            && orders.try_send(order).is_err()
        {
            tracing::warn!(?order, "a button of the notification was not heeded");
        }
    }

    /// Somebody sees the window, or nobody does any more. Never waits: only
    /// the last word is kept.
    pub fn attend(&self, attention: Attention) {
        let mut state = self.state();
        state.attention = Some(attention);
        if let Some(goes_to) = &state.attention_goes_to {
            goes_to.send_replace(attention);
        }
    }

    /// The window is there, and closes with `close`; at once when the
    /// activity has ended already.
    pub fn window_opens(&self, close: impl FnOnce() + Send + 'static) {
        let mut state = self.state();
        if state.ends {
            drop(state);
            close();
        } else {
            state.close = Some(Box::new(close));
        }
    }

    /// The activity ends: closes the window, or the one that opens next.
    pub fn end(&self) {
        let mut state = self.state();
        state.ends = true;
        let close = state.close.take();
        drop(state);
        if let Some(close) = close {
            close();
        }
    }

    /// Whether the activity has ended.
    #[must_use]
    pub fn has_ended(&self) -> bool {
        self.state().ends
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU32, Ordering};

    use super::*;
    use crate::call::tests::{call, in_a_room};

    #[test]
    fn a_button_says_what_is_to_be_and_after_the_call_nothing() {
        let mut facts = in_a_room();
        for muted in [false, true] {
            facts.muted = muted;
            let call = call(facts.clone());
            for (order, command) in [
                (Order::Mute, Command::SetMuted(true)),
                (Order::Unmute, Command::SetMuted(false)),
                (Order::Leave, Command::GiveUpRoom),
            ] {
                assert_eq!(order.command(call.as_ref()), Some(command));
                assert_eq!(order.command(None), None);
            }
        }
    }

    #[test]
    fn the_numbers_of_java_are_the_buttons() {
        for order in [Order::Mute, Order::Unmute, Order::Leave] {
            assert_eq!(Order::of_java(order as i32), Some(order));
        }
        for number in [-1, 0, 4] {
            assert_eq!(Order::of_java(number), None);
        }
    }

    #[test]
    fn a_press_never_waits_and_only_so_many_are_kept() {
        let line = Line::new();
        // Before there is a client.
        line.press(Order::Mute);
        let (orders, mut pressed) = mpsc::channel(MAX_WAITING_ORDERS);
        line.answer(orders, watch::Sender::default());
        for _ in 0..MAX_WAITING_ORDERS + 3 {
            line.press(Order::Leave);
        }
        let mut kept = 0;
        while pressed.try_recv() == Ok(Order::Leave) {
            kept += 1;
        }
        assert_eq!(kept, MAX_WAITING_ORDERS);
    }

    #[test]
    fn the_last_word_on_who_looks_is_kept_before_the_client_and_after() {
        let line = Line::new();
        // The phone was locked while the client was starting.
        line.attend(Attention::of(true, true));
        line.attend(Attention::of(false, false));
        let (attention, mut said) = watch::channel(Attention::default());
        line.answer(mpsc::channel(1).0, attention);
        let away = Attention::of(false, false);
        assert_eq!(*said.borrow_and_update(), away);

        // Unlocked and locked again before the client looked, then unlocked.
        let back = Attention::of(true, true);
        for attention in [back, away, back] {
            line.attend(attention);
        }
        assert_eq!(*said.borrow_and_update(), back);
        assert!(!said.has_changed().expect("the line is there"));
    }

    /// Java has said nothing: what the client assumes stays.
    #[test]
    fn a_line_that_heard_nothing_says_nothing() {
        let (attention, said) = watch::channel(Attention::default());
        let line = Line::new();
        line.answer(mpsc::channel(1).0, attention);
        assert!(!said.has_changed().expect("the line is there"));
    }

    #[test]
    fn nobody_is_at_a_window_that_is_not_on_the_screen() {
        assert!(!Attention::of(false, true).attended);
        assert!(!Attention::of(true, false).attended);
        assert!(Attention::of(true, true).attended);
    }

    #[test]
    fn the_end_closes_the_window_once_whichever_comes_first() {
        let closed = Arc::new(AtomicU32::new(0));
        let close = || {
            let closed = Arc::clone(&closed);
            move || {
                closed.fetch_add(1, Ordering::Relaxed);
            }
        };
        let line = Line::new();
        line.window_opens(close());
        assert!(!line.has_ended());
        assert_eq!(closed.load(Ordering::Relaxed), 0);
        line.end();
        line.end();
        assert!(line.has_ended());
        assert_eq!(closed.load(Ordering::Relaxed), 1);

        // The activity ended while the client was starting.
        let line = Line::new();
        line.end();
        assert!(line.has_ended());
        line.window_opens(close());
        assert_eq!(closed.load(Ordering::Relaxed), 2);
    }
}
