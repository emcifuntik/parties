//! What a page says of something that lasts: only once it has for a while, as
//! most of it is over by then, and with a ring that turns.

use std::time::Duration;

use lurq::{
    app::ctx::{Ctx, Timeout},
    components::{Rect, Stack},
    core::Signal,
    ui::{Spinner, SpinnerPart},
};

use crate::theme::Tokens;

/// The line of the ring, and how much larger the toolkit's icon is whose own
/// ring is as large as it.
const RING_LINE: f32 = 2.0;
const RING_ICON: f32 = 1.2;

/// Tells when something has lasted for a while.
#[derive(Clone)]
pub(super) struct Wait {
    is_long: Signal<bool>,
    long: Timeout,
}

impl Wait {
    /// `after` is how long it may last without a word.
    pub(super) fn new(ctx: &mut Ctx, after: Duration) -> Self {
        let is_long = ctx.signal(false);
        let say = is_long.clone();
        let long = ctx.create_timeout(after, move || say.set(true));
        Self { is_long, long }
    }

    /// Goes on with whether it `lasts`. Whether to say so.
    pub(super) fn follow(&self, lasts: bool) -> bool {
        let is_long = self.is_long.get();
        if !lasts {
            self.long.cancel();
            if is_long {
                self.is_long.set(false);
            }
            return false;
        }
        if !is_long && !self.long.is_active() {
            self.long.start();
        }
        is_long
    }

    /// Whether to say so, as of the last time. A render that asks follows it.
    pub(super) fn is_long(&self) -> bool {
        self.is_long.get()
    }
}

/// A ring as wide as `side`, of which a part is lit and goes round.
pub(super) fn turning_ring(tokens: &Tokens, side: f32) -> Stack {
    let track = Rect::new(side, side)
        .rounded(side / 2.0)
        .border_inside(RING_LINE, tokens.switch_track);
    let (lit, icon) = (tokens.accent, side * RING_ICON);
    let spinner = Spinner::new()
        .decorative(true)
        .style(SpinnerPart::Indicator, move |style| {
            style.square(icon).foreground(lit)
        });
    let around = (side - icon) / 2.0;
    Stack::new().size(side, side).child(track).child(
        Stack::new()
            .absolute(around, around, icon, icon)
            .child(spinner),
    )
}
