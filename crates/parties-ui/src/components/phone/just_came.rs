//! What has just come to the front hears no finger. A page of the whole window
//! comes and goes at any moment, and its buttons stand where those of the page
//! before it were, or the tabs and the controls of a room: the second tap of
//! two, which was meant for what stood there before, would press them.

use std::{
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicU32, Ordering},
    },
    time::Duration,
};

use lurq::{
    app::{
        component::Component,
        ctx::{Ctx, Timeout},
    },
    components::Stack,
    core::Signal,
    node::Element,
};

use super::{navigation::Navigation, whole::Whole};
use crate::{
    components::surface::FILL,
    model::{JoinHolds, JoinServer, TrustDialog},
    view_model::ShellModel,
};

/// How long it has to be on show first: longer than the second tap of two
/// takes to come, and short enough not to lose a tap that was meant for it.
const LONG_ENOUGH: Duration = Duration::from_millis(400);

/// What is in front: a page of the whole window, or the pages with their bars.
struct Front {
    whole: Option<Whole>,
    /// What the page asks about, or else what it asked about last.
    about: Option<About>,
}

/// What a page asks about. Another one may take its place on the same page.
#[derive(PartialEq)]
enum About {
    Key(TrustDialog),
    /// The address of the party a link leads to.
    Link(String),
}

impl Front {
    fn of(model: &ShellModel) -> Self {
        let whole = Whole::of(model);
        let about = match whole {
            Some(Whole::CheckKey | Whole::KeyChanged) => model.trust().map(About::Key),
            Some(Whole::Join) => model.join_dialog().and_then(|dialog| {
                match (dialog.server, dialog.holds) {
                    // Of a code that was typed the party is looked at at once.
                    (JoinServer::NotAsked, JoinHolds::Party { address, .. }) => {
                        Some(About::Link(address))
                    }
                    _ => None,
                }
            }),
            _ => None,
        };
        Self { whole, about }
    }

    /// Whether this took the place of what was there `before`. A page that asks
    /// about nothing for now is the one it was, and so it is when it asks
    /// about the same again: a join with the code of a link failed.
    fn took_the_place_of(&mut self, before: Self) -> bool {
        if self.whole != before.whole {
            return true;
        }
        if self.about.is_none() {
            self.about = before.about;
            return false;
        }
        self.about != before.about
    }
}

/// Lies over what has just come, is not seen, and goes by itself.
pub(super) struct JustCame {
    front: Mutex<Option<Front>>,
    /// Counts what came to the front, and how much of that was there long
    /// enough.
    came: Arc<AtomicU32>,
    seen: Signal<u32>,
    after: Timeout,
}

impl Component for JustCame {
    type Props = Navigation;

    fn create(ctx: &mut Ctx) -> Self {
        let (came, seen) = (Arc::new(AtomicU32::new(0)), ctx.signal(0));
        let (now, long_enough) = (Arc::clone(&came), seen.clone());
        let after = ctx.create_timeout(LONG_ENOUGH, move || {
            long_enough.set(now.load(Ordering::Relaxed));
        });
        Self {
            front: Mutex::default(),
            came,
            seen,
            after,
        }
    }

    fn render(&self, ctx: &mut Ctx) -> impl Into<Element> {
        let mut front = Front::of(ctx.props::<Navigation>().model());
        let mut before = self.front.lock().unwrap_or_else(PoisonError::into_inner);
        // Nobody can have tapped before the first.
        let is_new = before
            .take()
            .is_some_and(|before| front.took_the_place_of(before));
        *before = Some(front);
        if is_new {
            self.came.fetch_add(1, Ordering::Relaxed);
            self.after.restart();
        }
        if self.seen.get() == self.came.load(Ordering::Relaxed) {
            return Element::new();
        }
        Stack::new()
            .id("phone-just-came")
            .absolute(0.0, 0.0, FILL, FILL)
            // A press on what takes no focus would send the keyboard away that
            // came with the page.
            .focusable(false)
            .into()
    }
}
