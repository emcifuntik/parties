//! What lies on a picture: the chips that say something and the buttons.

use lurq::{
    components::{Button, Column, Row, Stack},
    layout::{Alignment, layout_kind::Justify, text_style::TextAlign},
    node::{Element, HitTestBehavior, color::Color},
};

use super::buttons::icon_target;
use crate::{
    components::{
        icon::Icon,
        surface::{FILL, surfaced},
    },
    model::StreamSource,
    msg,
    theme::{
        Surface, TextRole, Tokens,
        tokens::{RADIUS_CHIP, RADIUS_CONTROL},
        typography::{paragraph, text},
    },
};

/// The widest the sentence about a problem gets, with the space around it.
const PROBLEM: (f32, f32) = (280.0, 12.0);

/// A chip `height` high, empty.
pub(super) fn chip(tokens: &Tokens, height: f32, padding: f32, spacing: f32) -> Row {
    surfaced!(
        Row::new()
            .height(height)
            .padding_horizontal(padding)
            .spacing(spacing)
            .align_items(Alignment::Center),
        Surface {
            // One as high as a button has its corners.
            radius: if height >= super::frame::TARGET {
                RADIUS_CONTROL
            } else {
                RADIUS_CHIP
            },
            ..tokens.overlay_chip
        }
    )
}

/// A button on a picture.
pub(super) fn over_button(tokens: &Tokens, color: Color, glyph: Icon) -> Button {
    let surface = Surface {
        radius: RADIUS_CONTROL,
        ..tokens.overlay_chip
    };
    icon_target(tokens, (surface, color), glyph)
}

pub(super) const fn sign_of(source: StreamSource) -> Icon {
    match source {
        StreamSource::Screen => Icon::Sharing,
        StreamSource::Camera => Icon::Camera,
        StreamSource::Music => Icon::Music,
    }
}

/// `part` in its place on a picture, known by `key`.
pub(super) fn part(
    key: &str,
    (x, y): (f32, f32),
    (width, height): (f32, f32),
    part: impl Into<Element>,
) -> Stack {
    Stack::new()
        .key(key)
        .absolute(x, y, width, height)
        .hit_test(HitTestBehavior::ContentOnly)
        .child(part)
}

/// `content` in the middle of the picture, for the eye alone.
fn in_middle(content: impl Into<Element>) -> Column {
    Column::new()
        .size(FILL, FILL)
        .align_items(Alignment::Center)
        .justify(Justify::Center)
        .pointer_events_none()
        .child(content)
}

/// Says that the first live picture is on its way.
pub(super) fn starting(tokens: &Tokens) -> Column {
    let words = text(TextRole::Caption, tokens.text, msg::phone_stream_starting());
    in_middle(words.id("phone-stream-starting"))
}

/// Why the watched stream has no live picture.
pub(super) fn problem(tokens: &Tokens, said: &str) -> Column {
    let (widest, padding) = PROBLEM;
    let words = paragraph(TextRole::Detail, tokens.text, said)
        .max_width(widest - 2.0 * padding)
        .text_align(TextAlign::Center);
    let panel = surfaced!(Stack::new().padding(padding), tokens.overlay_panel);
    in_middle(panel.child(words).id("phone-stream-problem")).padding(padding)
}
