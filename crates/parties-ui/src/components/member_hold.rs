//! The rows of the members, as what the left button holds and takes to
//! another voice room: how they are pressed, how a held one looks, and what
//! follows the pointer.

use lurq::{
    app::{
        component::Component,
        ctx::Ctx,
        events::{MouseButton, MouseEvent, PointerKind, ScrollEvent},
    },
    components::{Button, Column, Row, Stack},
    core::ElementRef,
    layout::{Alignment, layout_kind::Justify},
    node::{CursorIcon, Element, padding::Padding},
};

use super::{
    avatar::{AvatarLook, avatar},
    icon::{Icon, icon},
    layer_host,
    surface::{FILL, surfaced},
    tokens,
};
use crate::{
    model::{Avatar, Movable, UserId, why_not_here},
    msg,
    theme::{
        Animated, Enter, Exit, Surface, TextRole, Tokens,
        motion::dim,
        tokens::RADIUS_CONTROL,
        typography::{fixed, text},
    },
    view_model::{Held, Over, ShellModel},
};

/// The opacity of what is held, and of what does not take it.
pub(super) const DIM: f32 = 0.45;
/// Side of the sign that a row can be held.
pub(super) const GRIP: f32 = 14.0;

/// From the tip of the pointer to the corner of what follows it.
const BESIDE: (f32, f32) = (10.0, 16.0);
/// The least space between it and the edge of the window.
const MARGIN: f32 = 8.0;
const MOST_WIDTH: f32 = 240.0;
const WHO: f32 = 32.0;
const WHY: f32 = 22.0;
/// The space under the reason.
const UNDER_WHY: f32 = 6.0;
const AVATAR: f32 = 20.0;

/// `row`, the row of a member, which the left button holds while the user
/// may take them to another room. Then the press is kept from the toolkit,
/// which would select text of the chat with it (`view_model::holding`). A
/// finger holds nobody: it scrolls the list. The right button ends a hold, and
/// so a press that is none yet.
pub(super) fn holds(row: Button, model: &ShellModel, (user, name, face): Whom<'_>) -> Button {
    let pressed = model.clone();
    let (name, face) = (name.to_owned(), face.clone());
    row.on_mouse_down(move |event: MouseEvent| {
        pressed.hold_new_press();
        if event.button == MouseButton::Left
            && event.pointer_kind == PointerKind::Mouse
            && pressed.hold_pressed((user, &name, &face), (event.x, event.y))
        {
            event.prevent_default();
        }
    })
}

/// Lies over everything while somebody is held, so that nothing under it
/// hears of the pointer. The right button ends the hold and does nothing
/// else, and the wheel scrolls the rooms wherever the pointer is.
fn takes_pointer(model: &ShellModel) -> Stack {
    let (moved, let_go, pressed) = (model.clone(), model.clone(), model.clone());
    let turned = model.clone();
    Stack::new()
        .absolute(0.0, 0.0, FILL, FILL)
        .cursor(CursorIcon::Default)
        .on_mouse_move(move |event: MouseEvent| {
            event.stop_propagation();
            moved.hold_moved((event.x, event.y));
        })
        .on_mouse_up(move |event: MouseEvent| {
            event.stop_propagation();
            if event.button == MouseButton::Left {
                let_go.hold_let_go((event.x, event.y));
            }
        })
        .on_mouse_down(move |event: MouseEvent| {
            event.stop_propagation();
            if event.button == MouseButton::Right {
                pressed.end_hold();
            }
        })
        .on_wheel(move |event: ScrollEvent| {
            event.prevent_default();
            turned.hold_scrolled(-event.delta_y);
        })
}

/// A member as their row draws them.
pub(super) type Whom<'a> = (UserId, &'a str, &'a Avatar);

/// Where in a row its grip stands.
pub(super) enum GripAt {
    /// So far from the left edge.
    Left(f32),
    /// So far from the right edge.
    Right(f32),
}

/// The sign that the row it is in can be held: there while the pointer is on
/// the row. It lies over the whole of it and so has the hover of the row.
/// What the toolkit lights by the hover of a group stays dark in a panel:
/// the grid of [`super::surface::glass`] takes no pointer, and the toolkit
/// looks for groups no deeper than that.
pub(super) fn grip(tokens: &Tokens, at: GripAt) -> Row {
    let (justify, padding) = match at {
        GripAt::Left(inset) => (Justify::Start, Padding::new().left(inset)),
        GripAt::Right(inset) => (Justify::End, Padding::new().right(inset)),
    };
    Row::new()
        .class("grip")
        .absolute(0.0, 0.0, FILL, FILL)
        .padding_custom(padding)
        .justify(justify)
        .align_items(Alignment::Center)
        .opacity(0.0)
        .hovered(|style| style.opacity(1.0))
        .transition(dim())
        .child(icon(Icon::Drag, GRIP, tokens.text_muted))
}

/// What a row holds, dim while the member is held. The ring of who speaks
/// reaches out of the picture and is not cut.
pub(super) fn dimmed(contents: Row, held: bool) -> Row {
    contents
        .class(if held { "dim" } else { "whole" })
        .overflow_visible()
        .opacity(if held { DIM } else { 1.0 })
        .transition(dim())
}

/// What follows the pointer that holds a member: who it is, and why what is
/// under it does not take them. The shell mounts it; it alone follows each
/// move of the pointer.
pub(crate) struct HeldMember {
    /// The panel, for its width: it goes to the other side of the pointer
    /// where it would leave the window.
    panel: ElementRef,
}

impl Component for HeldMember {
    type Props = ShellModel;

    fn create(_ctx: &mut Ctx) -> Self {
        Self {
            panel: ElementRef::new(),
        }
    }

    fn render(&self, ctx: &mut Ctx) -> impl Into<Element> {
        let tokens = tokens(ctx);
        let model = ctx.props::<ShellModel>().clone();
        let steps = model.clone();
        let frames = ctx.on_frame(move |frame| steps.step_hold(frame.delta_secs()));
        let Some(held) = model.held() else {
            frames.cancel();
            return layer_host(None);
        };
        // The rooms may have moved under a pointer that stands still, and
        // the pointer to the edge of their list.
        model.voice_rooms();
        frames.start();
        let refusal = refusal(&model, &held);
        let window = ctx.window();
        let height = if refusal.is_some() {
            WHO + WHY + UNDER_WHY
        } else {
            WHO
        };
        let drawn = self.panel.bounds().width;
        let width = if self.panel.is_attached() && drawn > 0.0 {
            drawn
        } else {
            MOST_WIDTH
        };
        let at = model.held_at();
        let (left, y) = place(
            at,
            (width, height),
            (window.logical_width(), window.logical_height()),
        );
        let panel = panel(&tokens, &held, refusal).ref_element(self.panel.clone());
        // On the left of the pointer it ends beside it, however wide it is.
        let (x, justify) = if left {
            (at.0 - BESIDE.0 - MOST_WIDTH, Justify::End)
        } else {
            (at.0 + BESIDE.0, Justify::Start)
        };
        let layer = Stack::new()
            .id("held-member-layer")
            .absolute(0.0, 0.0, FILL, FILL)
            .pointer_events_none()
            .entering(tokens.motion, Enter::Fade)
            .leaving(tokens.motion, Exit::Fade)
            .child(
                Row::new()
                    .absolute(x, y, MOST_WIDTH, height)
                    .justify(justify)
                    .align_items(Alignment::Start)
                    .child(panel),
            );
        layer_host(Some(layer.into())).child(takes_pointer(&model))
    }
}

/// Why what is under the pointer does not take `held`; `None` over what does
/// and over anything that is no channel.
fn refusal(model: &ShellModel, held: &Held) -> Option<&'static str> {
    match model.held_over()? {
        Over::TextChannels => Some(msg::move_not_voice()),
        Over::Room(room) => {
            let moves = model.moves();
            let taken = moves
                .movable(held.user)
                .map(|held: &Movable| held.taken_by(room))?;
            taken.err().map(why_not_here)
        }
    }
}

fn panel(tokens: &Tokens, held: &Held, refusal: Option<&'static str>) -> Column {
    let who = Row::new()
        .height(WHO)
        .padding_left(MARK_INSET)
        .padding_right(12.0)
        .spacing(8.0)
        .align_items(Alignment::Center)
        .child(avatar(tokens, &held.avatar, AvatarLook::plain(AVATAR)))
        .child(text(TextRole::Label, tokens.text, &held.name).id("held-member-name"));
    let panel = surfaced!(
        Column::new()
            .id("held-member")
            .max_width(MOST_WIDTH)
            .keeps_leaving()
            .child(who),
        Surface {
            radius: RADIUS_CONTROL,
            ..tokens.overlay_panel
        }
    );
    let Some(reason) = refusal else {
        return panel;
    };
    panel.child(
        Row::new()
            .key("why")
            .height(WHY + UNDER_WHY)
            .padding_left(MARK_INSET + (AVATAR - GRIP) / 2.0)
            .padding_right(12.0)
            .padding_bottom(UNDER_WHY)
            .spacing(8.0 + (AVATAR - GRIP) / 2.0)
            .align_items(Alignment::Center)
            .entering(tokens.motion, Enter::Fade)
            .child(icon(Icon::Ban, GRIP, tokens.text_secondary))
            .child(fixed(TextRole::Caption, tokens.text_secondary, reason).id("held-member-why")),
    )
}

/// From the left edge of the panel to the picture.
const MARK_INSET: f32 = 6.0;

/// Whether what follows the pointer at `at` stands to the left of it, and
/// the top of it: beside and under the pointer, and on the other side of it
/// where the window ends.
fn place(at: (f32, f32), size: (f32, f32), window: (f32, f32)) -> (bool, f32) {
    let left = at.0 + BESIDE.0 + size.0 > window.0 - MARGIN;
    let under = at.1 + BESIDE.1;
    let y = if under + size.1 > window.1 - MARGIN {
        at.1 - BESIDE.1 - size.1
    } else {
        under
    };
    (left, y.max(MARGIN))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_follows_the_pointer_stays_in_the_window() {
        let (window, size) = ((1020.0, 640.0), (120.0, WHO));
        assert_eq!(place((300.0, 200.0), size, window), (false, 216.0));
        assert_eq!(place((950.0, 200.0), size, window), (true, 216.0));
        // 32 high, it would end below the window: it stands over the pointer.
        assert_eq!(place((300.0, 600.0), size, window), (false, 552.0));
    }
}
