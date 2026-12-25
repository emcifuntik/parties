//! The round button over the lower right corner of the messages: it goes to
//! the newest one from where the user reads, and says what came since the
//! end of the chat was in view.

use std::sync::{
    Mutex, PoisonError,
    atomic::{AtomicBool, Ordering},
};

use lurq::{
    app::{component::Component, ctx::Ctx, events::ScrollEvent},
    components::{Rect, Row, Stack},
    core::{ElementRef, Signal},
    layout::{
        Alignment,
        layout_kind::{Justify, ScrollState},
    },
    node::{Element, HitTestBehavior, padding::Padding},
};

use super::{
    COUNT_BADGE,
    control::{Named, control_around},
    count_badge,
    icon::{Icon, icon},
    surface::{FILL, glass},
    tokens,
};
use crate::{
    commands::Command,
    model::{TextChannel, Unseen, counted},
    msg,
    theme::{
        Animated, Enter, Exit, Tokens,
        motion::{clear, fill},
        tokens::RADIUS_MENU,
    },
    view_model::ShellModel,
};

/// The side of the disc.
const DISC: f32 = 32.0;
/// How far the count stands out over the upper edge of the disc.
const RISE: f32 = 12.0;
/// What parts the button from the right and the lower edge of the messages.
const RIGHT: f32 = 20.0;
const BELOW: f32 = 8.0;
/// The side of the dot, and where it begins.
const DOT: f32 = 8.0;
const DOT_TOP: f32 = 8.0;

/// The list the button lies over: always the one of its panel, so that no
/// two of them differ.
#[derive(Clone)]
pub(crate) struct Messages(pub(crate) ScrollState);

impl PartialEq for Messages {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

#[derive(Clone, PartialEq)]
pub(crate) struct ToNewestProps {
    pub(crate) model: ShellModel,
    /// What the button says; `None` while there is none.
    pub(crate) shown: Option<Unseen>,
    /// The messages under it, which the wheel turns over it too.
    pub(crate) messages: Messages,
}

/// The button of one chat.
pub(crate) struct ToNewest {
    model: ShellModel,
    hovered: Signal<bool>,
    came: Mutex<Came>,
    /// The button, for what it says of the keyboard.
    button: ElementRef,
    /// The button went while it had the keyboard: the composer gets it.
    left_the_keyboard: AtomicBool,
}

/// What the button and what stands over it came with, which must not
/// change in the middle of their motions.
#[derive(Clone, Copy, Default)]
struct Came {
    drawn: bool,
    /// The button was there when the chat was opened.
    button_at_once: bool,
    /// What stands over it came with the button.
    mark_with_button: bool,
    button: bool,
}

impl Came {
    fn next(self, shown: Option<Unseen>) -> Self {
        let button = shown.is_some();
        let mark = shown.is_some_and(|unseen| unseen != Unseen::Nothing);
        Self {
            drawn: true,
            button_at_once: button && (self.button_at_once || !self.drawn),
            mark_with_button: mark && (self.mark_with_button || !self.button),
            button,
        }
    }
}

impl Component for ToNewest {
    type Props = ToNewestProps;

    fn create(ctx: &mut Ctx) -> Self {
        Self {
            model: ctx.props::<ToNewestProps>().model.clone(),
            hovered: ctx.signal(false),
            came: Mutex::default(),
            button: ElementRef::new(),
            left_the_keyboard: AtomicBool::new(false),
        }
    }

    fn render(&self, ctx: &mut Ctx) -> impl Into<Element> {
        let tokens = tokens(ctx);
        let ToNewestProps {
            shown, messages, ..
        } = ctx.props::<ToNewestProps>().clone();
        let came = {
            let mut came = self.came.lock().unwrap_or_else(PoisonError::into_inner);
            *came = came.next(shown);
            *came
        };
        let layer = Row::new()
            .width(FILL)
            .height(FILL)
            .padding_custom(Padding::new().right(RIGHT).bottom(BELOW))
            .align_items(Alignment::End)
            .justify(Justify::End)
            .hit_test(HitTestBehavior::ContentOnly)
            .keeps_leaving();
        let Some(unseen) = shown else {
            if self.button.focus_signal().get_untracked() {
                self.left_the_keyboard.store(true, Ordering::Relaxed);
            }
            return layer;
        };
        let place = Stack::new()
            .id("chat-to-newest")
            .size(DISC, DISC + RISE)
            .leaving(tokens.motion, Exit::Fade)
            .child(self.button(&tokens, unseen, came, messages));
        layer.child(if came.button_at_once {
            place
        } else {
            place.entering(tokens.motion, Enter::Fade)
        })
    }

    fn after_layout(&self) {
        if self.left_the_keyboard.swap(false, Ordering::Relaxed) {
            self.model.focus_composer();
        }
    }
}

impl ToNewest {
    fn button(&self, tokens: &Tokens, unseen: Unseen, came: Came, messages: Messages) -> Element {
        let hovers = |to: bool| {
            let hovered = self.hovered.clone();
            move || {
                if hovered.get_untracked() != to {
                    hovered.set(to);
                }
            }
        };
        let turn = move |event: ScrollEvent| {
            event.prevent_default();
            messages.0.scroll_by(0.0, -event.delta_y);
        };
        let state = Shown {
            unseen,
            hovered: self.hovered.get(),
            ringed: self.button.focus_visible(),
        };
        // As high as the disc and what stands over it: a press on the
        // count is a press on the button.
        let button = control_around()
            .id("chat-to-newest-button")
            .size(DISC, DISC + RISE)
            .ref_element(self.button.clone())
            .on_mouse_enter(hovers(true))
            .on_mouse_leave(hovers(false))
            .on_wheel(turn)
            .on_click(self.model.command(Command::ShowNewestMessages))
            .child(disc(tokens, state));
        let button = match mark(tokens, unseen) {
            Some(mark) if came.mark_with_button => button.child(mark),
            Some(mark) => button.child(mark.entering(tokens.motion, Enter::Fade)),
            None => button,
        };
        button.named(&name(unseen))
    }
}

/// How the button is drawn.
#[derive(Clone, Copy)]
struct Shown {
    unseen: Unseen,
    /// The pointer is over any part of it.
    hovered: bool,
    ringed: bool,
}

/// The glass with the arrow on it.
fn disc(tokens: &Tokens, shown: Shown) -> Stack {
    let light = tokens.control_hover.fill;
    let arrow = if shown.unseen == Unseen::Nothing {
        tokens.text_muted
    } else {
        tokens.text
    };
    let face = Row::new()
        .id("chat-to-newest-face")
        .class(if shown.hovered { "lit" } else { "unlit" })
        .width(FILL)
        .height(FILL)
        .align_items(Alignment::Center)
        .justify(Justify::Center)
        .rounded(RADIUS_MENU)
        .background(if shown.hovered { light } else { clear(light) })
        .transition(fill())
        .child(icon(Icon::ArrowDown, 16.0, arrow));
    glass(&tokens.menu, face)
        .id("chat-to-newest-disc")
        .absolute(0.0, RISE, DISC, DISC)
        .ringed_while(shown.ringed, tokens.focus_ring)
}

/// What stands over the disc: how many messages came, or that some did.
fn mark(tokens: &Tokens, unseen: Unseen) -> Option<Row> {
    // Centred over the disc, and as wide as it: the widest count is.
    let place = |id: &str, top: f32| {
        Row::new()
            .id(id)
            .absolute(0.0, top, DISC, COUNT_BADGE)
            .justify(Justify::Center)
            .align_items(Alignment::Start)
    };
    match unseen {
        Unseen::Nothing => None,
        Unseen::Count(count) => Some(place("chat-to-newest-mark-count", 0.0).child(count_badge(
            tokens,
            "chat-to-newest-count",
            &counted(count),
        ))),
        Unseen::Unknown => Some(
            place("chat-to-newest-mark-dot", DOT_TOP).child(
                Rect::new(DOT, DOT)
                    .rounded(DOT / 2.0)
                    .background(tokens.accent)
                    .id("chat-to-newest-dot"),
            ),
        ),
    }
}

fn name(unseen: Unseen) -> String {
    const MOST: u32 = TextChannel::MAX_COUNTED_MENTIONS;
    match unseen {
        Unseen::Nothing => msg::control_chat_newest().to_owned(),
        Unseen::Count(count) if count > MOST => msg::control_chat_newest_many(MOST),
        Unseen::Count(count) => msg::control_chat_newest_count(count),
        Unseen::Unknown => msg::control_chat_newest_some().to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_chat_opens_with_is_there_at_once_and_what_comes_later_fades_in() {
        let (quiet, new) = (Some(Unseen::Nothing), Some(Unseen::Count(2)));
        let at_once = |came: Came| (came.button_at_once, came.mark_with_button);
        // It opens with both, and a render in between changes neither.
        let opened = Came::default().next(new);
        assert_eq!(at_once(opened), (true, true));
        assert_eq!(at_once(opened.next(new)), (true, true));
        // The count comes to a button that is there: it fades in alone.
        let counted = Came::default().next(quiet).next(new);
        assert_eq!(at_once(counted), (true, false));
        // Both come later: the button takes the count with it.
        let came = Came::default().next(None).next(new);
        assert_eq!(at_once(came), (false, true));
        assert_eq!(at_once(came.next(new)), (false, true));
        // One that was gone comes anew.
        assert_eq!(at_once(opened.next(None).next(quiet)), (false, false));
    }

    #[test]
    fn the_name_says_what_a_press_does_and_how_much_is_new() {
        for (unseen, said) in [
            (Unseen::Nothing, "Go to the newest messages"),
            (Unseen::Count(1), "1 new message. Go to it"),
            (Unseen::Count(3), "3 new messages. Go to the newest"),
            (Unseen::Count(99), "99 new messages. Go to the newest"),
            (
                Unseen::Count(100),
                "More than 99 new messages. Go to the newest",
            ),
            (Unseen::Unknown, "New messages. Go to the newest"),
        ] {
            assert_eq!(name(unseen), said);
        }
    }
}
