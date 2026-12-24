//! The strip of the viewer: the pictures of the message beside each other,
//! each as large as the window, of which one is in it.
//!
//! It is no `Pager` of the toolkit. That one writes down where it sent its
//! pages and not where they are, so that a page asked for while a finger's
//! throw still glides is lost for good. Here there is one rule: every render
//! sends the pages to the page [`Steps`] says, unless a finger has them, and
//! what a finger had is drawn again as soon as it rests ([`Hand`]).

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use lurq::{
    app::{
        component::Component,
        ctx::Ctx,
        events::{ScrollEvent, ScrollSource},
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

/// The list the pages are in, and the hand on it.
#[derive(Clone)]
pub(super) struct Pages {
    scroll: ScrollState,
    hand: Arc<Mutex<Hand>>,
}

impl Pages {
    pub(super) fn new() -> Self {
        let scroll = ScrollState::new();
        scroll.set_paging(true);
        Self {
            scroll,
            hand: Arc::default(),
        }
    }

    /// The page a finger is bringing and nobody was told of yet. It counts as
    /// told from here on: who steps, steps from there.
    pub(super) fn coming(&self) -> Option<usize> {
        let mut hand = locked(&self.hand);
        if *hand != Hand::Turning || !self.scroll.moving() {
            return None;
        }
        *hand = Hand::Told;
        Some(self.scroll.target_page().0)
    }

    /// Whether a finger has the pages: until they rest, what else moves them is
    /// written over.
    fn is_held(&self) -> bool {
        *locked(&self.hand) != Hand::Off && self.scroll.moving()
    }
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
    /// They were put, and the next layout has them there. What is drawn again
    /// before it puts them once more.
    Put,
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
    travel: Mutex<Travel>,
    /// Counts how often the pages came to rest.
    rests: Signal<u64>,
}

fn locked<T>(of: &Mutex<T>) -> MutexGuard<'_, T> {
    of.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Component for Strip {
    type Props = StripProps;

    fn create(ctx: &mut Ctx) -> Self {
        Self {
            pages: ctx.props::<StripProps>().pages.clone(),
            laid: Mutex::default(),
            travel: Mutex::default(),
            rests: ctx.signal(0),
        }
    }

    fn render(&self, ctx: &mut Ctx) -> impl Into<Element> {
        let StripProps { steps, page, .. } = ctx.props::<StripProps>().clone();
        let _ = self.rests.get();
        let front = steps.page();
        let pictures = pictures_of(&page.viewer);
        let (count, (width, height)) = (pictures.len(), page.window);
        self.lay(Laid { pictures, width });
        self.send(ctx, front as f32 * width);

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
            .size(FILL, FILL)
            .with_scroll_state(self.pages.scroll.clone())
            .scrollbar(ScrollBarStyle::hidden())
            .on_scroll(self.moved())
            .on_page_change(self.arrived(&steps))
            .on_scroll_end(self.rested(&steps));
        Stack::new().size(FILL, FILL).child(pages)
    }

    fn after_layout(&self) {
        let mut travel = locked(&self.travel);
        if *travel == Travel::Put {
            *travel = Travel::Along;
        }
    }
}

impl Strip {
    fn lay(&self, now: Laid) {
        let mut laid = locked(&self.laid);
        if *laid == now {
            return;
        }
        let mut hand = locked(&self.pages.hand);
        if *hand != Hand::Off {
            *hand = Hand::Ended;
        }
        *laid = now;
        *locked(&self.travel) = Travel::AtOnce;
    }

    /// Sends the pages to the one that begins at `to`. Where they are, or on
    /// their way to, already, this does nothing.
    fn send(&self, ctx: &Ctx, to: f32) {
        if self.pages.is_held() {
            return;
        }
        *locked(&self.pages.hand) = Hand::Off;
        let mut travel = locked(&self.travel);
        if *travel == Travel::Along {
            ctx.scroll_state_to(&self.pages.scroll, to, 0.0);
        } else {
            self.pages.scroll.set_scroll_pending(to, 0.0);
            *travel = Travel::Put;
        }
    }

    /// Something moves the pages.
    fn moved(&self) -> impl Fn(ScrollEvent) + Send + Sync + 'static {
        let hand = Arc::clone(&self.pages.hand);
        move |event: ScrollEvent| match event.source {
            // The lift is one too.
            ScrollSource::Finger => {
                let mut hand = locked(&hand);
                if *hand != Hand::Ended {
                    *hand = Hand::Turning;
                }
            }
            // It would leave them between two.
            ScrollSource::Wheel => event.prevent_default(),
            _ => {}
        }
    }

    /// The pages are at another one than they rested on, to the eye: a finger
    /// that brought them there turned to it.
    fn arrived(&self, steps: &Steps) -> impl Fn(usize) + Send + Sync + 'static {
        let (hand, steps) = (Arc::clone(&self.pages.hand), steps.clone());
        move |page| {
            let mut now = locked(&hand);
            let has_turned = *now == Hand::Turning;
            if has_turned {
                *now = Hand::Told;
            }
            drop(now);
            if has_turned {
                steps.turned(page);
            }
        }
    }

    /// Nothing moves the pages any more: they are drawn again, and what is left
    /// of a finger's hand on them ends there ([`Self::send`]). A finger may have
    /// caught them on their way and brought them back to where they rested
    /// last, which is no other page and still a turn.
    fn rested(&self, steps: &Steps) -> impl Fn(ScrollEvent) + Send + Sync + 'static {
        let (scroll, arrived) = (self.pages.scroll.clone(), self.arrived(steps));
        let rests = self.rests.clone();
        move |_| {
            arrived(scroll.page().0);
            rests.set(rests.get_untracked().wrapping_add(1));
        }
    }
}
