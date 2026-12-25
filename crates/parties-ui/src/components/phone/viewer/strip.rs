//! The strip of the viewer: the pictures of the message beside each other,
//! each as large as the window, of which one is in it.
//!
//! It is no `Pager` of the toolkit. That one writes down where it sent its
//! pages and not where they are, so that a page asked for while a finger's
//! throw still glides is lost for good. Here there is one rule: every render
//! sends the pages to the page [`Steps`] says, unless a finger has them
//! ([`Hand`]), and a list whose next gesture would not begin where its pages
//! are is replaced by another one ([`Begins`]).

use std::{
    collections::BTreeSet,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use lurq::{
    app::{
        component::Component,
        ctx::{Ctx, FrameCallback},
        events::{ScrollEvent, ScrollSource, TouchEvent},
    },
    components::{Row, ScrollHorizontal, Stack},
    core::Signal,
    layout::{layout_kind::ScrollState, scrollbar::ScrollBarStyle},
    node::Element,
};

use super::{
    page::{Page, PageProps},
    steps::{Steps, pictures_of},
};
use crate::components::surface::FILL;

/// What the strip is told.
#[derive(Clone)]
pub(super) struct StripProps {
    pub(super) steps: Steps,
    pub(super) pages: Pages,
    /// What every page is told, each with its own place.
    pub(super) page: PageProps,
}

/// It is drawn again whenever the viewer is, as its pages are.
impl PartialEq for StripProps {
    fn eq(&self, _: &Self) -> bool {
        false
    }
}

/// What a finger does with the pages.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Hand {
    /// Nothing: they are where they were sent, or on their way there.
    #[default]
    Off,
    /// It drags them, or threw them.
    Turning,
    /// The page they come to was told, and the rest of the way is left.
    Told,
    /// The pages were laid out anew under it: where they are on their way
    /// stands for another picture now. It turns nothing until they rest,
    /// whatever it does.
    Ended,
}

/// How the pages come to where they are sent.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Travel {
    /// They travel there.
    #[default]
    Along,
    /// They mean other pictures than when they came to where they are, or
    /// have another width: they are put there.
    AtOnce,
    /// They were put somewhere, and the next layout has them there. They
    /// travel on after it.
    Put,
}

/// Where the next gesture of a finger on the list begins.
///
/// The toolkit keeps the page a list glided to when a finger stopped it, in
/// pixels, until a finger scrolls again. It does not say when one stopped it.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Begins {
    /// Where the pages are: they did not glide since a finger last moved them.
    #[default]
    Here,
    /// At this page, if the glide to it was stopped.
    At(usize),
    /// Maybe at another place than the one the pages are at, or are sent to.
    Elsewhere,
}

/// The list the pages are in, and what moves it.
struct List {
    scroll: ScrollState,
    /// How many states there were before this one.
    before: u64,
    hand: Hand,
    travel: Travel,
    begins: Begins,
    /// The fingers on the viewer.
    fingers: BTreeSet<u64>,
}

impl List {
    fn new() -> Self {
        Self {
            scroll: paged(),
            before: 0,
            hand: Hand::default(),
            travel: Travel::default(),
            begins: Begins::default(),
            fingers: BTreeSet::new(),
        }
    }

    /// The pages glide: a gesture that stops them now is followed by one that
    /// begins at the page they glide to.
    fn glides(&mut self) {
        if !self.scroll.moving() {
            return;
        }
        let to = self.scroll.target_page().0;
        self.begins = match self.begins {
            Begins::Here => Begins::At(to),
            Begins::At(page) if page == to => return,
            _ => Begins::Elsewhere,
        };
    }

    /// Ends the gesture of a finger whose pages rest. Whether they do.
    fn let_go(&mut self) -> bool {
        let rests = !self.scroll.moving();
        if rests {
            self.hand = Hand::Off;
        }
        rests
    }

    /// The pages get a new state, and with it a new list, at the place they are
    /// at: the next gesture on it begins there. All elements in it are new, and
    /// lose what the toolkit knows of them.
    ///
    /// This is for a render, which is laid out before anything else is heard. A
    /// state that is not has no width, and a gesture on it would count from the
    /// first page.
    fn renew(&mut self) {
        let at = self.scroll.scroll_x();
        self.scroll = paged();
        self.scroll.set_scroll_pending(at, 0.0);
        self.before += 1;
        self.begins = Begins::Here;
        if self.travel == Travel::Along {
            self.travel = Travel::Put;
        }
    }

    /// The pages were laid out anew.
    fn laid(&mut self) {
        if self.hand != Hand::Off {
            self.hand = Hand::Ended;
        }
        if self.begins != Begins::Here {
            self.begins = Begins::Elsewhere;
        }
        self.travel = Travel::AtOnce;
    }

    /// Sends the pages to `page`, one `width` after the other. Where they are,
    /// or on their way to, already, this does nothing. A finger that has them
    /// keeps them until the frame after they rest.
    fn send(&mut self, ctx: &Ctx, page: usize, width: f32) {
        if self.hand != Hand::Off {
            return;
        }
        if self.begins != Begins::Here && self.begins != Begins::At(page) {
            self.begins = Begins::Elsewhere;
            // What a finger does to a picture ends with the element it does it
            // to: the list waits for the last one.
            if self.fingers.is_empty() {
                self.renew();
            }
        }
        let to = page as f32 * width;
        match self.travel {
            Travel::Along => ctx.scroll_state_to(&self.scroll, to, 0.0),
            Travel::AtOnce => {
                self.scroll.set_scroll_pending(to, 0.0);
                self.travel = Travel::Put;
            }
            Travel::Put => {}
        }
    }
}

/// The state of a list that rests on whole pages.
fn paged() -> ScrollState {
    let scroll = ScrollState::new();
    scroll.set_paging(true);
    scroll
}

/// The pages, for who steps, for the strip that draws them, and for the viewer
/// that hears the fingers.
#[derive(Clone)]
pub(super) struct Pages {
    list: Arc<Mutex<List>>,
    /// Draws the pages again, once they were let go of or put somewhere.
    again: Signal<u64>,
    /// Lets go of them at the start of the next frame.
    let_go: FrameCallback,
}

impl Pages {
    pub(super) fn new(ctx: &mut Ctx) -> Self {
        let list = Arc::new(Mutex::new(List::new()));
        let again = ctx.signal(0);
        let let_go = ctx.on_frame({
            let (list, again) = (Arc::clone(&list), again.clone());
            move |_| {
                if locked(&list).let_go() {
                    draw(&again);
                }
                false
            }
        });
        Self {
            list,
            again,
            let_go,
        }
    }

    fn list(&self) -> MutexGuard<'_, List> {
        locked(&self.list)
    }

    /// Which list the pages are in. In another one all elements are new.
    pub(super) fn number(&self) -> u64 {
        self.list().before
    }

    /// A finger scrolls the pages, or a picture in one. Pages it stopped before
    /// go on beside it, and the toolkit keeps nothing of them.
    pub(super) fn scrolled(&self) {
        self.list().begins = Begins::Here;
    }

    /// Hears every finger on `viewer`, which has the pages and what lies over
    /// them.
    pub(super) fn heard(&self, viewer: Stack) -> Stack {
        let lifts = || {
            let pages = self.clone();
            move |event: TouchEvent| {
                pages.list().fingers.remove(&event.id);
                pages.let_go.start();
            }
        };
        let pages = self.clone();
        viewer
            .on_touch_start(move |event: TouchEvent| {
                let mut list = pages.list();
                list.fingers.insert(event.id);
                // Before the first step of the glide, no other tells of it.
                list.glides();
            })
            .on_touch_end(lifts())
            .on_touch_cancel(lifts())
    }

    /// The page a finger is bringing and nobody was told of yet. It counts as
    /// told from here on: who steps, steps from there.
    pub(super) fn coming(&self) -> Option<usize> {
        let mut list = self.list();
        if list.hand != Hand::Turning || !list.scroll.moving() {
            return None;
        }
        list.hand = Hand::Told;
        Some(list.scroll.target_page().0)
    }
}

/// What the pages were laid out for.
#[derive(Default, PartialEq)]
struct Laid {
    pictures: Vec<u64>,
    width: f32,
}

pub(super) struct Strip {
    pages: Pages,
    laid: Mutex<Laid>,
}

fn locked<T>(of: &Mutex<T>) -> MutexGuard<'_, T> {
    of.lock().unwrap_or_else(PoisonError::into_inner)
}

fn draw(again: &Signal<u64>) {
    again.set(again.get_untracked().wrapping_add(1));
}

impl Component for Strip {
    type Props = StripProps;

    fn create(ctx: &mut Ctx) -> Self {
        Self {
            pages: ctx.props::<StripProps>().pages.clone(),
            laid: Mutex::default(),
        }
    }

    fn render(&self, ctx: &mut Ctx) -> impl Into<Element> {
        let StripProps { steps, page, .. } = ctx.props::<StripProps>().clone();
        let _ = self.pages.again.get();
        let front = steps.page();
        let pictures = pictures_of(&page.viewer);
        let (count, (width, height)) = (pictures.len(), page.window);
        self.lay(Laid { pictures, width });
        let (scroll, before) = {
            let mut list = self.pages.list();
            list.send(ctx, front, width);
            (list.scroll.clone(), list.before)
        };

        let mut row = Row::new();
        for place in 0..count {
            let props = PageProps {
                place,
                ..page.clone()
            };
            let content = ctx.mount_keyed::<Page>(&format!("page-{place}"), props);
            let slot = Stack::new()
                .id(format!("phone-viewer-strip-page-{place}"))
                .key(format!("page-{place}"))
                .size(width, height)
                .flex_shrink(0.0)
                .clip()
                // A finger and the keyboard are the page's in front.
                .inert(place != front)
                .child(content);
            row = row.child(slot);
        }
        let pages = ScrollHorizontal::new(row)
            .id("phone-viewer-strip")
            // The toolkit leaves a list the state it was drawn with first, so
            // with another state it is another list.
            .key(format!("list-{before}"))
            .size(FILL, FILL)
            .with_scroll_state(scroll)
            .scrollbar(ScrollBarStyle::hidden())
            .on_scroll(self.moved())
            .on_page_change(self.arrived(&steps))
            .on_scroll_end(self.rested(&steps));
        Stack::new().size(FILL, FILL).child(pages)
    }

    fn after_layout(&self) {
        let mut list = self.pages.list();
        if list.travel == Travel::Put {
            list.travel = Travel::Along;
            drop(list);
            draw(&self.pages.again);
        }
    }
}

impl Strip {
    fn lay(&self, now: Laid) {
        let mut laid = locked(&self.laid);
        if *laid == now {
            return;
        }
        *laid = now;
        self.pages.list().laid();
    }

    /// Something moves the pages.
    fn moved(&self) -> impl Fn(ScrollEvent) + Send + Sync + 'static {
        let pages = self.pages.clone();
        move |event: ScrollEvent| match event.source {
            // The lift is one too.
            ScrollSource::Finger => {
                let mut list = pages.list();
                list.begins = Begins::Here;
                if list.hand != Hand::Ended {
                    list.hand = Hand::Turning;
                }
            }
            ScrollSource::Snap => pages.list().glides(),
            // It would leave them between two.
            ScrollSource::Wheel => event.prevent_default(),
            _ => {}
        }
    }

    /// The pages are at another one than they rested on, to the eye: a finger
    /// that brought them there turned to it.
    fn arrived(&self, steps: &Steps) -> impl Fn(usize) + Send + Sync + 'static {
        let (pages, steps) = (self.pages.clone(), steps.clone());
        move |page| {
            let mut list = pages.list();
            let has_turned = list.hand == Hand::Turning;
            if has_turned {
                list.hand = Hand::Told;
            }
            drop(list);
            if has_turned {
                steps.turned(page);
            }
        }
    }

    /// Nothing moves the pages any more: what is left of a finger's hand on
    /// them ends with the next frame ([`List::let_go`]). A finger may have
    /// caught them on their way and brought them back to where they rested
    /// last, which is no other page and still a turn.
    fn rested(&self, steps: &Steps) -> impl Fn(ScrollEvent) + Send + Sync + 'static {
        let (pages, arrived) = (self.pages.clone(), self.arrived(steps));
        move |_| {
            let page = pages.list().scroll.page().0;
            arrived(page);
            pages.let_go.start();
        }
    }
}
