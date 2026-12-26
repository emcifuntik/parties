//! The parts that lie on a picture which fills the phone: there as it comes,
//! gone after a while, and back with a tap on the picture or with Tab. They
//! stay while the keyboard is in one of them, and while there is something to
//! wait for or to answer ([`Stays`]).

use std::sync::{
    Arc, Mutex, PoisonError,
    atomic::{AtomicBool, Ordering},
};

use lurq::{
    app::{
        ctx::{Ctx, Timeout},
        events::{KeyboardEvent, MouseEvent},
    },
    components::{Row, Stack},
    core::{ElementRef, Signal},
    node::Element,
};

use super::over_picture::part;
use crate::{
    components::{stream_fullscreen::FULLSCREEN_BAR_LINGER, surface::FILL},
    theme::{Animated, Enter, Exit, Tokens},
};

/// Why the parts do not go by themselves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Stays {
    /// The picture is on its way.
    Coming,
    /// It did not come, or is none that can be shown.
    NotThere,
    Saving,
    /// Saving broke off.
    NotSaved,
}

pub(super) struct Parts {
    are_shown: Signal<bool>,
    linger: Linger,
    /// Tab brought them, and the render that draws them gives the first of
    /// them the keyboard.
    enters: Arc<AtomicBool>,
    first: ElementRef,
}

/// Takes the parts away after a while.
#[derive(Clone)]
struct Linger {
    hide: Timeout,
    stays: Arc<Mutex<Option<Stays>>>,
    /// The keyboard is in one of them.
    has_focus: Arc<AtomicBool>,
}

impl Linger {
    fn stays(&self) -> Option<Stays> {
        *self.stays.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// From now on they are there for as long again.
    fn restart(&self) {
        if self.stays().is_none() {
            self.hide.restart();
        }
    }

    /// The same for what changed without the user: the part the keyboard is in
    /// does not go from under it.
    fn go_on(&self) {
        if !self.has_focus.load(Ordering::Relaxed) {
            self.restart();
        }
    }
}

impl Parts {
    pub(super) fn new(ctx: &mut Ctx) -> Self {
        let are_shown = ctx.signal(true);
        let hide = ctx.create_timeout(FULLSCREEN_BAR_LINGER, {
            let are_shown = are_shown.clone();
            move || are_shown.set(false)
        });
        hide.start();
        Self {
            are_shown,
            linger: Linger {
                hide,
                stays: Arc::default(),
                has_focus: Arc::default(),
            },
            enters: Arc::default(),
            first: ElementRef::new(),
        }
    }

    /// Whether to draw them. A render that asks follows it.
    pub(super) fn are_shown(&self, ctx: &Ctx) -> bool {
        let shown = self.are_shown.get();
        if shown && self.enters.swap(false, Ordering::Relaxed) {
            ctx.focus_handle().focus_visible(&self.first);
        }
        shown
    }

    /// Whether they are there, for a handler to ask.
    pub(super) fn seen(&self) -> impl Fn() -> bool + Send + Sync + 'static {
        let shown = self.are_shown.clone();
        move || shown.get_untracked()
    }

    /// Shows them for as long as at first: another picture is there.
    pub(super) fn begin_anew(&self) {
        self.show();
        self.linger.go_on();
    }

    /// They stay for this reason, or go after a while where there is none. What
    /// begins to keep them brings them: there is something to see on them.
    pub(super) fn stay(&self, why: Option<Stays>) {
        let mut stays = (self.linger.stays.lock()).unwrap_or_else(PoisonError::into_inner);
        let before = std::mem::replace(&mut *stays, why);
        drop(stays);
        if before == why {
            return;
        }
        if why.is_some() {
            self.linger.hide.cancel();
            self.show();
        } else if self.are_shown.get_untracked() {
            self.linger.go_on();
        }
    }

    fn show(&self) {
        if !self.are_shown.get_untracked() {
            self.are_shown.set(true);
        }
    }

    /// What the first of the parts is known by.
    pub(super) fn first(&self) -> ElementRef {
        self.first.clone()
    }

    /// `all` with what the keyboard does to the parts: Tab brings them where
    /// they are gone, and they stay while it is in one of them.
    pub(super) fn heard(&self, all: Stack) -> Stack {
        let (shown, enters) = (self.are_shown.clone(), Arc::clone(&self.enters));
        let (comes, goes) = (self.linger.clone(), self.linger.clone());
        all.on_key_down(move |event: KeyboardEvent| {
            if event.key == "Tab" && !shown.get_untracked() {
                event.prevent_default();
                enters.store(true, Ordering::Relaxed);
                shown.set(true);
            }
        })
        .on_focus(move || {
            comes.has_focus.store(true, Ordering::Relaxed);
            comes.hide.cancel();
        })
        .on_blur(move || {
            goes.has_focus.store(false, Ordering::Relaxed);
            goes.restart();
        })
    }

    /// `content` as the part `key` in its place, as it comes over the picture
    /// and goes. A press on it keeps all of them for as long again.
    pub(super) fn over(
        &self,
        tokens: &Tokens,
        key: &str,
        at: (f32, f32),
        size: (f32, f32),
        content: impl Into<Element>,
    ) -> Stack {
        let (linger, shown) = (self.linger.clone(), self.are_shown.clone());
        // No wider than what is in it: beside that the picture is pressed.
        let content = Row::new()
            .max_width(FILL)
            .height(FILL)
            .on_mouse_down(move |_: MouseEvent| {
                if shown.get_untracked() {
                    linger.restart();
                }
            })
            .child(content);
        part(key, at, size, content)
            .entering(tokens.motion, Enter::Fade)
            .leaving(tokens.motion, Exit::Linger)
    }

    /// The handler of a tap on the picture, which clears it of them or covers
    /// it again.
    pub(super) fn toggle(&self) -> impl Fn(MouseEvent) + Send + Sync + 'static {
        let (shown, linger) = (self.are_shown.clone(), self.linger.clone());
        move |_: MouseEvent| {
            let show = !shown.get_untracked();
            shown.set(show);
            if show {
                linger.restart();
            } else {
                linger.hide.cancel();
            }
        }
    }
}
