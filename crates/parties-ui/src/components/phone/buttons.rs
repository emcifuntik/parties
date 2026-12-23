//! The two shapes of button a phone has: one that shows an icon, and one as
//! wide as what it stands in.

use lurq::{
    components::Button,
    layout::{Alignment, layout_kind::Justify},
    node::color::Color,
};

use super::frame::{ICON, TARGET};
use crate::{
    components::{
        control::control,
        icon::Icon,
        icon_button,
        surface::{FILL, surfaced},
    },
    theme::{Surface, TextRole, Tokens, tokens::RADIUS_CONTROL, typography::text},
};

/// Height of a wide button.
const WIDE: f32 = 52.0;

/// A button that shows `glyph`, as large as a finger needs it, on a surface
/// and in a colour. The caller names it and says what it does.
pub(super) fn icon_target(
    tokens: &Tokens,
    (surface, color): (Surface, Color),
    glyph: Icon,
) -> Button {
    surfaced!(
        icon_button(
            tokens,
            glyph,
            ICON,
            color,
            (TARGET, TARGET),
            RADIUS_CONTROL,
            surface.fill,
        ),
        surface
    )
}

/// A button over the whole width, with `label` in the middle of it.
pub(super) fn wide_button(
    tokens: &Tokens,
    (surface, color): (Surface, Color),
    label: &str,
) -> Button {
    surfaced!(
        control(tokens)
            .width(FILL)
            .height(WIDE)
            .align_items(Alignment::Center)
            .justify(Justify::Center),
        surface
    )
    .child(text(TextRole::LabelStrong, color, label))
}
