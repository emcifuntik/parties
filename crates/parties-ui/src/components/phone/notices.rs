//! The short notices at the upper edge, over the page and over a sheet.

use lurq::{
    app::{
        component::Component,
        ctx::{CollisionStrategy, Ctx, Overlay},
        events::{SwipeDirection, SwipeEvent},
    },
    components::{Button, Column, Stack},
    core::ElementRef,
    layout::Alignment,
    node::{Element, HitTestBehavior},
};

use super::frame::{Frame, GAP, ICON, MARGIN};
use crate::{
    commands::Command,
    components::{
        avatar::{AvatarLook, avatar},
        control::control,
        icon::{Icon, icon},
        surface::{FILL, surfaced},
        tokens,
    },
    model::{Toast, ToastKind},
    theme::{
        Animated, Enter, Exit, Surface, TextRole, Tokens, tokens::RADIUS_BLOCK,
        typography::paragraph,
    },
    view_model::ShellModel,
};

/// Space between the room of the system and the first notice.
const TOP: f32 = 8.0;
const PADDING: (f32, f32) = (14.0, 12.0);
/// Side of the picture of a member.
const PICTURE: f32 = 24.0;
/// The longest reason the core gives, that a party makes no join code, takes
/// five in a narrow window with wide letters.
const MAX_LINES: u32 = 6;

pub(super) struct Notices {
    /// What the layer of the notices hangs from.
    place: ElementRef,
}

impl Component for Notices {
    type Props = ShellModel;

    fn create(_ctx: &mut Ctx) -> Self {
        Self {
            place: ElementRef::new(),
        }
    }

    fn render(&self, ctx: &mut Ctx) -> impl Into<Element> {
        let tokens = tokens(ctx);
        let model = ctx.props::<ShellModel>().clone();
        let frame = Frame::of(ctx);
        let toasts = model.toasts();
        let width = frame.width - frame.left - frame.right - 2.0 * MARGIN;
        // As high as what it holds: a layer over the whole window would take
        // the presses meant for the page.
        let mut column = Column::new()
            .id("phone-notices")
            .width(width.max(0.0))
            .spacing(GAP)
            .overflow_visible()
            .hit_test(HitTestBehavior::ContentOnly)
            .keeps_leaving();
        // The state has the newest last.
        for toast in toasts.iter().rev().take(frame.notices()) {
            column = column.child(notice(&tokens, &model, toast));
        }
        // A sheet is a layer over the whole window, and over everything in it.
        // The notices are one too, which comes after it (see the shell).
        let at = (frame.left + MARGIN, frame.covered_top + TOP);
        let layer = Overlay::new(column)
            .anchor(self.place.clone())
            .at(Some(at))
            .collision(CollisionStrategy::None)
            .hit_test(HitTestBehavior::ContentOnly);
        Stack::new()
            .absolute(0.0, 0.0, 1.0, 1.0)
            .pointer_events_none()
            .ref_element(self.place.clone())
            .child(layer)
    }
}

/// One notice. A press sends it away, and so does a flick upwards.
fn notice(tokens: &Tokens, model: &ShellModel, toast: &Toast) -> Button {
    let mark: Element = match &toast.kind {
        ToastKind::Done => icon(Icon::Check, ICON, tokens.online).into(),
        ToastKind::Moved => icon(Icon::ArrowRight, ICON, tokens.accent).into(),
        ToastKind::Member(picture) => avatar(tokens, picture, AvatarLook::plain(PICTURE)).into(),
        ToastKind::Failed => icon(Icon::Warning, ICON, tokens.danger_label).into(),
    };
    let away = Command::DismissToast(toast.id);
    let flicked = (model.clone(), away.clone());
    surfaced!(
        control(tokens)
            .id(format!("phone-notice-{}", toast.id))
            .width(FILL)
            .padding_horizontal(PADDING.0)
            .padding_vertical(PADDING.1)
            .spacing(MARGIN)
            .align_items(Alignment::Center),
        // It lies over the words of the head, which must not show in its own.
        Surface {
            radius: RADIUS_BLOCK,
            ..tokens.overlay_panel.opaque()
        }
    )
    // Not `Enter::Notice`: its height is one of the desktop's column, and a
    // notice here is as high as its words make it.
    .entering(tokens.motion, Enter::MenuBelow)
    .leaving(tokens.motion, Exit::MenuBelow)
    .on_click(model.command(away))
    .on_swipe(move |event: SwipeEvent| {
        if event.direction == SwipeDirection::Up {
            flicked.0.dispatch(flicked.1.clone());
        }
    })
    .child(mark)
    .child(
        paragraph(TextRole::Detail, tokens.text, &toast.text)
            .max_lines(MAX_LINES)
            .id(format!("phone-notice-{}-text", toast.id))
            .flex(1.0),
    )
}
