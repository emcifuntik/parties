//! What has just come to the front hears no tap. A page of the whole window
//! comes and goes at any moment, and its buttons stand where those of the page
//! before it were, or the tabs and the controls of a room: the second tap of
//! two, which was meant for what stood there before, would press them. The same
//! holds of a sheet, whose "Kick" gives way to the question about it, of the
//! page under a sheet that was put away, of a page that opens over the one
//! with the row that leads to it, and of the viewer of a picture both ways:
//! its cross stands where the page under it has a button.
//!
//! There are two ways to be deaf. A page is made so itself ([`Hearing`]), and
//! a finger that scrolls it goes on doing that: the toolkit scrolls what is in
//! an element that takes no input. A sheet, and a page with a text field that
//! is written into, are covered and hear nothing at all: a sheet is a layer of
//! the toolkit's, and an element that takes no input loses the focus and the
//! keyboard with it.

use std::{
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
    time::Duration,
};

use lurq::{
    app::{
        component::Component,
        ctx::{CollisionStrategy, Ctx, Overlay, Timeout},
        events::{TapEvent, TouchEvent},
    },
    components::Stack,
    core::{ElementRef, Signal},
    node::Element,
};

use super::{
    frame::Frame, navigation::Navigation, places::Place, shows::Shows, viewer, whole::Whole,
};
use crate::{
    components::surface::FILL,
    model::{JoinHolds, JoinServer, TrustDialog},
};

/// How long it has to be on show first: longer than the second tap of two
/// takes to come, and short enough not to lose a tap that was meant for it.
const LONG_ENOUGH: Duration = Duration::from_millis(400);

/// What is in front: a page of the whole window, or the pages with their bars,
/// and a sheet over it.
struct Front {
    place: Place,
    /// The sheet the state asks for, and whether it is that one that is up.
    sheet: Option<String>,
    is_up: bool,
    whole: Option<Whole>,
    /// The viewer of a picture lies over the pages.
    has_viewer: bool,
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
    fn of(navigation: &Navigation) -> Self {
        let model = navigation.model();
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
        let sheet = Shows::of(model).map(|shows| shows.key());
        Self {
            place: navigation.place(),
            is_up: sheet.is_some() && navigation.sheet_up() == sheet,
            sheet,
            whole,
            has_viewer: viewer::is_open(navigation),
            about,
        }
    }

    /// Whether this took the place of what was there `before`. A page that asks
    /// about nothing for now is the one it was, and so it is when it asks
    /// about the same again: a join with the code of a link failed.
    fn took_the_place_of(&mut self, before: Self) -> bool {
        if self.whole != before.whole || self.has_viewer != before.has_viewer {
            return true;
        }
        // A sheet that waited for another one to go came only now.
        let came_up = self.is_up && !before.is_up;
        let is_another = came_up || self.sheet != before.sheet || self.place.is_over(before.place);
        if self.about.is_none() {
            self.about = before.about;
            return is_another;
        }
        is_another || self.about != before.about
    }
}

/// Whether the page in front hears a tap.
#[derive(Clone)]
pub(super) struct Hearing {
    is_deaf: Signal<bool>,
    /// Something on the page has the focus.
    has_focus: Signal<bool>,
    /// The finger that is down landed while the page was deaf.
    landed_early: Arc<AtomicBool>,
}

impl Hearing {
    pub(super) fn new(ctx: &mut Ctx) -> Self {
        Self {
            is_deaf: ctx.signal(false),
            has_focus: ctx.signal(false),
            landed_early: Arc::default(),
        }
    }

    /// The place of `page`, which hears what this says.
    pub(super) fn page(&self, page: impl Into<Element>) -> Stack {
        let (comes, goes) = (self.has_focus.clone(), self.has_focus.clone());
        let is_deaf = self.is_deaf.get();
        let mut hears = Stack::new()
            .id("phone-front")
            .size(FILL, FILL)
            .disabled(is_deaf)
            .on_focus(move || comes.set(true))
            .on_blur(move || goes.set(false))
            .child(page);
        if is_deaf {
            hears = hears.class("deaf");
        }
        let (is_deaf, landed) = (self.is_deaf.clone(), Arc::clone(&self.landed_early));
        let landed_early = Arc::clone(&self.landed_early);
        Stack::new()
            .size(FILL, FILL)
            .on_touch_start(move |_: TouchEvent| {
                landed.store(is_deaf.get_untracked(), Ordering::Relaxed);
            })
            // By the time it lifts the page may hear again.
            .on_tap(move |event: TapEvent| {
                if landed_early.load(Ordering::Relaxed) {
                    event.prevent_default();
                }
            })
            .child(hears)
    }

    fn set(&self, is_deaf: bool) {
        if self.is_deaf.get_untracked() != is_deaf {
            self.is_deaf.set(is_deaf);
        }
    }
}

/// Sees to it that what has just come hears nothing: tells the page in front,
/// or lies over it, is not seen, and goes by itself.
pub(super) struct JustCame {
    /// What its layer hangs from.
    hangs_from: ElementRef,
    front: Mutex<Option<Front>>,
    /// Counts what came to the front, how much of that was drawn, and how
    /// much was there long enough.
    came: Arc<AtomicU32>,
    drawn: Signal<u32>,
    seen: Signal<u32>,
    at_once: Timeout,
    after: Timeout,
}

impl Component for JustCame {
    type Props = Navigation;

    fn create(ctx: &mut Ctx) -> Self {
        let came = Arc::new(AtomicU32::new(0));
        let mut counts = |after: Duration| {
            let (count, now) = (ctx.signal(0), Arc::clone(&came));
            let counted = count.clone();
            let timeout = ctx.create_timeout(after, move || {
                counted.set(now.load(Ordering::Relaxed));
            });
            (count, timeout)
        };
        let (drawn, at_once) = counts(Duration::ZERO);
        let (seen, after) = counts(LONG_ENOUGH);
        Self {
            hangs_from: ElementRef::new(),
            front: Mutex::default(),
            came,
            drawn,
            seen,
            at_once,
            after,
        }
    }

    fn render(&self, ctx: &mut Ctx) -> impl Into<Element> {
        let navigation = ctx.props::<Navigation>().clone();
        let hearing = ctx.use_context::<Hearing>().expect("the phone gives it");
        let mut front = Front::of(&navigation);
        let frame = Frame::of(ctx);
        let has_sheet = front.sheet.is_some();
        let waits = has_sheet && !front.is_up;
        let mut before = self.front.lock().unwrap_or_else(PoisonError::into_inner);
        // Nobody can have tapped before the first.
        let is_new = before
            .take()
            .is_some_and(|before| front.took_the_place_of(before));
        *before = Some(front);
        drop(before);
        if is_new {
            self.came.fetch_add(1, Ordering::Relaxed);
            self.at_once.restart();
            self.after.restart();
        }
        let place = Stack::new()
            .absolute(0.0, 0.0, 1.0, 1.0)
            .pointer_events_none()
            .ref_element(self.hangs_from.clone());
        let came = self.came.load(Ordering::Relaxed);
        let is_deaf = waits || self.seen.get() != came;
        // A page that asks for the keyboard has it once it was drawn. Who came
        // by a key goes on by keys, which tap nothing.
        let is_drawn = self.drawn.get() == came;
        let is_written_into = hearing.has_focus.get();
        let by_key = navigation.model().pressed_by_key();
        let is_page = !has_sheet && is_drawn && !is_written_into && !by_key;
        hearing.set(is_deaf && is_page);
        if !is_deaf || is_page {
            return place;
        }
        // A sheet is a layer over the window, so what lies over it is one too.
        let deaf = Stack::new()
            .id("phone-just-came")
            .size(frame.width, frame.height)
            // A press on what takes no focus would send the keyboard away that
            // came with the page.
            .focusable(false);
        place.child(
            Overlay::new(deaf)
                .anchor(self.hangs_from.clone())
                .at(Some((0.0, 0.0)))
                .collision(CollisionStrategy::None),
        )
    }
}
