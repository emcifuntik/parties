//! The parts that lie on a picture which fills the phone: there as it comes,
//! gone after a while, and back with a tap on the picture or with Tab.

use std::sync::{
    Arc,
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
    components::{stream_view::FULLSCREEN_BAR_LINGER, surface::FILL},
    theme::{Animated, Enter, Exit, Tokens},
};

pub(super) struct Parts {
    are_shown: Signal<bool>,
    /// Takes them away again.
    hide: Timeout,
    /// Tab brought them, and the render that draws them gives the first of
    /// them the keyboard.
    enters: Arc<AtomicBool>,
    first: ElementRef,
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
            hide,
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

    /// What the first of the parts is known by.
    pub(super) fn first(&self) -> ElementRef {
        self.first.clone()
    }

    /// `all` with what the keyboard does to the parts: Tab brings them where
    /// they are gone, and they stay while it is in one of them.
    pub(super) fn heard(&self, all: Stack) -> Stack {
        let (shown, enters) = (self.are_shown.clone(), Arc::clone(&self.enters));
        let (stay, hide) = (self.hide.clone(), self.hide.clone());
        all.on_key_down(move |event: KeyboardEvent| {
            if event.key == "Tab" && !shown.get_untracked() {
                event.prevent_default();
                enters.store(true, Ordering::Relaxed);
                shown.set(true);
            }
        })
        .on_focus(move || stay.cancel())
        .on_blur(move || hide.restart())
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
        let (hide, shown) = (self.hide.clone(), self.are_shown.clone());
        // No wider than what is in it: beside that the picture is pressed.
        let content = Row::new()
            .max_width(FILL)
            .height(FILL)
            .on_mouse_down(move |_: MouseEvent| {
                if shown.get_untracked() {
                    hide.restart();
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
        let (shown, hide) = (self.are_shown.clone(), self.hide.clone());
        move |_: MouseEvent| {
            let show = !shown.get_untracked();
            shown.set(show);
            if show {
                hide.restart();
            } else {
                hide.cancel();
            }
        }
    }
}
