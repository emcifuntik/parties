//! What the content of a page is made of: the panels its rows lie on, and
//! the sentences of a page that has none to show.

use lurq::{
    components::{Column, Stack},
    layout::{Alignment, text_style::TextAlign},
    node::{Element, padding::Padding},
};

use super::frame::{Frame, GAP, MARGIN};
use crate::{
    components::surface::{FILL, glass},
    theme::{
        TextRole, Tokens,
        typography::{paragraph, text},
    },
};

/// Space above the first panel of a page.
const OVER: f32 = 4.0;
/// The widest a panel gets in a window turned sideways.
const LOW_WIDTH: f32 = 640.0;

/// The place of the panels of a page, under each other.
pub(super) fn panels() -> Column {
    Column::new()
        .width(FILL)
        .spacing(BETWEEN)
        .padding_custom(
            Padding::new()
                .top(OVER)
                .right(MARGIN)
                .bottom(GAP)
                .left(MARGIN),
        )
        // The shadow of the last one goes on under it.
        .overflow_visible()
}

/// Where the first panel begins in [`panels`].
pub(super) const FIRST_PANEL: f32 = OVER;
/// From one panel to the next.
const BETWEEN: f32 = OVER + GAP;

/// `content` as wide as the page, or in the middle of one that lies on its
/// side.
pub(super) fn middle(frame: &Frame, content: Column) -> Column {
    let content = if frame.low {
        // The margins of the panels are inside of it.
        content.max_width(LOW_WIDTH + 2.0 * MARGIN)
    } else {
        content
    };
    Column::new()
        .width(FILL)
        .align_items(Alignment::Center)
        .overflow_visible()
        .child(content)
}

/// A panel around `content`: as wide as its place, and as high as its content
/// where the caller gives it no height.
pub(super) fn panel(tokens: &Tokens, content: impl Into<Element>) -> Stack {
    glass(&tokens.panel_reading, content).width(FILL)
}

/// What a page says where there is nothing of what it is for: a title and,
/// under it, what to do about it.
pub(super) fn says(tokens: &Tokens, title: &str, hint: &str) -> Column {
    Column::new()
        .width(FILL)
        .padding_custom(Padding::new().top(28.0).right(20.0).bottom(20.0).left(20.0))
        .child(paragraph(TextRole::HeadingLarge, tokens.text, title).width(FILL))
        .child(paragraph(TextRole::Body, tokens.text_secondary, hint).width(FILL))
}

/// The one sentence of a page that has nothing to list.
pub(super) fn nothing(tokens: &Tokens, words: &str) -> Column {
    Column::new().width(FILL).padding(20.0).child(
        paragraph(TextRole::Body, tokens.text_muted, words)
            .width(FILL)
            .text_align(TextAlign::Center),
    )
}

/// Height of the title of a group.
pub(super) const GROUP_TITLE: f32 = 32.0;

/// The title over a group of rows.
pub(super) fn group_title(tokens: &Tokens, title: &str) -> Column {
    Column::new()
        .width(FILL)
        .height(GROUP_TITLE)
        .padding_custom(Padding::new().top(6.0).right(10.0).bottom(6.0).left(10.0))
        .child(text(TextRole::Control, tokens.text_muted, title))
}
