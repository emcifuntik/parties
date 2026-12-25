//! What the viewer of a picture is on every window: the wait before it says
//! that a picture is on its way, the line that fills meanwhile, and what the
//! keyboard does in it. The viewer of the desktop is
//! [`picture_viewer`](super::picture_viewer), the one of a phone
//! `phone/viewer.rs`.

use std::{
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use lurq::{
    app::ctx::{Ctx, FocusHandle, Timeout},
    components::{Rect, Stack},
    core::{ElementRef, Signal},
    node::dimension::Dimension,
};

use super::surface::FILL;
use crate::theme::Tokens;

/// How long a picture may take before the viewer says that it is on its
/// way: one the engine still holds shows no flash of it.
const LOADING_AFTER: Duration = Duration::from_millis(200);
/// Height of the line that fills while a picture comes.
const LINE: f32 = 3.0;

/// The wait before the viewer says that a picture is on its way.
pub(crate) struct LongWait {
    /// Counts the pictures that were turned to, the same one again too.
    turn: Arc<AtomicU64>,
    /// The turn that has lasted for [`LOADING_AFTER`].
    late: Signal<u64>,
    wait: Timeout,
}

impl LongWait {
    pub(crate) fn new(ctx: &mut Ctx) -> Self {
        let turn = Arc::new(AtomicU64::new(0));
        let late = ctx.signal(0);
        let wait = ctx.create_timeout(LOADING_AFTER, {
            let (turn, late) = (Arc::clone(&turn), late.clone());
            move || late.set(turn.load(Ordering::Relaxed))
        });
        Self { turn, late, wait }
    }

    /// Begins with a picture that was turned to.
    pub(crate) fn begin(&self) {
        self.turn.fetch_add(1, Ordering::Relaxed);
        self.wait.restart();
    }

    pub(crate) fn cancel(&self) {
        self.wait.cancel();
    }

    /// Whether the picture that was turned to last takes long. A render that
    /// asks follows it.
    pub(crate) fn is_over(&self) -> bool {
        self.late.get() == self.turn.load(Ordering::Relaxed)
    }
}

/// The line that is filled as far as `percent` says, as wide as what it is
/// in.
pub(crate) fn progress_line(tokens: &Tokens, percent: u8) -> Stack {
    Stack::new()
        .width(FILL)
        .height(LINE)
        .rounded(LINE / 2.0)
        .background(tokens.switch_track)
        .child(
            Rect::new(Dimension::Pct(f32::from(percent.min(100))), LINE)
                .rounded(LINE / 2.0)
                .background(tokens.accent),
        )
}

/// Goes to the next of `stops`, or back, and round at either end.
pub(crate) fn go_round(focus: &FocusHandle, stops: &[ElementRef], back: bool) {
    let count = stops.len();
    if count == 0 {
        return;
    }
    let here = stops
        .iter()
        .position(|stop| stop.focus_signal().get_untracked());
    let to = match (here, back) {
        (Some(at), false) => (at + 1) % count,
        (Some(at), true) => (at + count - 1) % count,
        (None, false) => 0,
        (None, true) => count - 1,
    };
    focus.focus_visible(&stops[to]);
}
