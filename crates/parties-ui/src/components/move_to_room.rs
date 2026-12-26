//! "Move to another room" in the card of a member: the button, and what it
//! says while they are on the way. Its list is a [`super::list_popup`].

use lurq::{
    components::Button,
    layout::{Alignment, layout_kind::Justify},
};

use super::{
    control::{Waits, control, stop},
    icon::{Icon, icon},
    list_popup::opens_list,
    member_hold::DIM,
    surface::{FILL, surfaced},
};
use crate::{
    model::{ListField, ProfileCard},
    msg,
    theme::{Animated, TextRole, Tokens, motion::dim, typography::text},
    view_model::ShellModel,
};

const CARET: f32 = 12.0;
/// From an edge of the button to what it holds, the caret too.
const PADDING: f32 = 12.0;

/// The button of `card`, `size` wide and high; `None` where there is nobody
/// to move.
pub(super) fn move_button(
    tokens: &Tokens,
    model: &ShellModel,
    card: &ProfileCard,
    (width, height): (f32, f32),
) -> Option<Button> {
    let way = model.moves().way_of(card.user).copied();
    if way.is_none() && !card.actions.moves {
        return None;
    }
    let pressable = if way.is_some() {
        stop(tokens).waits()
    } else {
        control(tokens)
    };
    let button = surfaced!(
        pressable
            .id("profile-card-move")
            .width(FILL)
            .height(height)
            .padding_horizontal(PADDING)
            .spacing(8.0)
            .align_items(Alignment::Center)
            .justify(Justify::Center)
            .transition(dim()),
        tokens.control
    )
    .child(icon(Icon::ArrowRight, 14.0, tokens.text));
    let label = |said: &str| text(TextRole::Label, tokens.text, said).id("profile-card-move-label");
    if let Some(way) = way {
        let rooms = model.voice_rooms();
        let to = rooms.iter().find(|room| room.id == way.to);
        let name = to.map_or("", |room| room.name.as_str());
        return Some(
            button
                .opacity(DIM)
                .child(label(&msg::member_moving_to(name))),
        );
    }
    let hover = tokens.control_hover.fill;
    let button = button.child(label(msg::member_move())).child(
        icon(Icon::CaretDown, CARET, tokens.text_muted)
            .id("profile-card-move-caret")
            // Counted from inside the padding of the button.
            .absolute(
                width - 2.0 * PADDING - CARET,
                (height - CARET) / 2.0,
                CARET,
                CARET,
            ),
    );
    let open = model.open_list();
    let button = if open.is_some_and(|list| list.field == ListField::MoveTo) {
        button.background(hover)
    } else {
        button.hover_tint(hover)
    };
    Some(opens_list(model, ListField::MoveTo, button))
}
