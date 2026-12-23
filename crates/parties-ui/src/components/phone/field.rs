//! A field to write one line into, at the size of the phone.

use lurq::{
    components::{Column, Row, TextInput},
    core::Signal,
    layout::Alignment,
};

use crate::{
    components::{
        control::Said,
        surface::{FILL, surfaced},
    },
    theme::{
        Surface, TextRole, Tokens,
        typography::{TypeScale, text},
    },
};

/// Height of the box, and the space at its sides.
const BOX: f32 = 52.0;
const SIDE: f32 = 14.0;
/// Space above and under the text in the box.
const OVER_TEXT: f32 = 15.0;

/// An input over `value`, called `label`, which says `placeholder` while it
/// is empty.
pub(super) fn input(
    tokens: &Tokens,
    value: Signal<String>,
    (label, placeholder): (&str, &str),
) -> TextInput {
    // An input takes a whole style and not the name of a role, so the scale
    // has to be said here.
    let mut style = TextRole::Body.style_in(TypeScale::Phone);
    let mut empty = style.clone();
    style.color = tokens.text;
    empty.color = tokens.text_muted;
    TextInput::styled(value, style)
        .placeholder_style(empty)
        .placeholder(placeholder)
        .caret_color(tokens.accent)
        .selection_color(tokens.accent_line)
        .tab_index(0)
        .single_line()
        .called(label)
        // A finger finds it anywhere in its box.
        .padding_vertical(OVER_TEXT)
        .flex(1.0)
}

/// `input` in its box under `label`. The box is lit while the keyboard is in
/// it.
pub(super) fn field(tokens: &Tokens, label: &str, input: TextInput, is_focused: bool) -> Column {
    let border = if is_focused {
        tokens.accent
    } else {
        tokens.field.border
    };
    let surface = Surface {
        border,
        ..tokens.field
    };
    let place = surfaced!(
        Row::new()
            .width(FILL)
            .height(BOX)
            .padding_horizontal(SIDE)
            .align_items(Alignment::Center),
        surface
    );
    Column::new()
        .width(FILL)
        .spacing(6.0)
        .child(text(TextRole::Control, tokens.text_secondary, label))
        .child(place.child(input))
}
