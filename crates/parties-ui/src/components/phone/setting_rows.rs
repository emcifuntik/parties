//! The rows of the user's pages, and of what a moderator may do to a member:
//! one that leads on, one that is a switch, one that only says something.

use lurq::{
    components::{Button, Column, Rect, Row, Spacer, Stack},
    layout::Alignment,
    node::{Element, color::Color, dimension::Dimension, transform::Transform2D},
};

use super::{
    frame::{GAP, ICON, MARGIN},
    panel::panel,
    rows::row,
    sheet_parts::{RULE, SPACE},
};
use crate::{
    components::{
        control::Said,
        icon::{Icon, icon},
        surface::FILL,
    },
    theme::{
        TextRole, Tokens, motion,
        typography::{paragraph, text},
    },
};

/// The least height of a row.
pub(super) const SETTING: f32 = 52.0;
/// Space between a panel and its rows, which have the rest up to their words
/// for themselves: that is lit with them.
const AROUND: f32 = 4.0;

/// A switch: its track, its knob and the space around that.
const SWITCH: (f32, f32) = (52.0, 32.0);
const KNOB: f32 = 24.0;
const KNOB_IN: f32 = (SWITCH.1 - KNOB) / 2.0;

/// `rows` in a panel, with a line between them.
pub(super) fn rows_panel(tokens: &Tokens, rows: impl IntoIterator<Item = Element>) -> Stack {
    panel(tokens, ruled(tokens, rows).padding(AROUND))
}

/// `rows` under each other, with a line between them.
pub(super) fn ruled(tokens: &Tokens, rows: impl IntoIterator<Item = Element>) -> Column {
    let mut column = Column::new().width(FILL);
    for (index, row) in rows.into_iter().enumerate() {
        if index > 0 {
            let line = Rect::new(FILL, RULE).background(tokens.hairline);
            column = column.child(
                Row::new()
                    .width(FILL)
                    .padding_horizontal(MARGIN)
                    .child(line),
            );
        }
        column = column.child(row);
    }
    column
}

/// A row that leads to a page called `name`, before which `value` gives way.
pub(super) fn leads_to(
    tokens: &Tokens,
    sign: Icon,
    name: &str,
    value: Option<&str>,
    id: &str,
) -> Button {
    let mut row = row(tokens, SETTING)
        .id(id)
        .child(icon(sign, ICON, tokens.text_secondary))
        .child(text(TextRole::Label, tokens.text, name).flex_shrink(0.0))
        .child(Spacer::new().flex(1.0));
    if let Some(value) = value {
        row = row.child(
            text(TextRole::Control, tokens.text_muted, value)
                .id(format!("{id}-value"))
                .flex_shrink(1.0),
        );
    }
    row.child(icon(Icon::Next, SPACE, tokens.text_muted))
}

/// A row that grows with its words.
pub(super) fn grows(tokens: &Tokens, least: f32) -> Button {
    row(tokens, least)
        .height(Dimension::Auto)
        .min_height(least)
        .padding_vertical(GAP)
}

/// A row that is `on` or not, as a whole, after `sign` if it has one.
pub(super) fn switch_row(
    tokens: &Tokens,
    sign: Option<Icon>,
    (name, line): (&str, Option<&str>),
    on: bool,
    least: f32,
) -> Button {
    let mut row = grows(tokens, least).switched(on);
    if let Some(sign) = sign {
        row = row.child(icon(sign, ICON, tokens.text_secondary));
    }
    row.child(words(tokens, (name, tokens.text), line))
        .child(switch(tokens, on))
}

/// The name of a row, and under it what there is to say about it.
pub(super) fn words(tokens: &Tokens, (name, color): (&str, Color), line: Option<&str>) -> Column {
    let mut words =
        Column::new()
            .flex(1.0)
            .spacing(2.0)
            .child(paragraph(TextRole::Label, color, name));
    if let Some(line) = line {
        words = words.child(paragraph(TextRole::Detail, tokens.text_muted, line));
    }
    words
}

/// A row that says that `name` is `value`, whole. Nothing happens to it.
pub(super) fn says_that(
    tokens: &Tokens,
    name: &str,
    (role, value): (TextRole, &str),
    id: &str,
) -> Row {
    Row::new()
        .id(id)
        .width(FILL)
        .min_height(SETTING)
        .padding_horizontal(MARGIN)
        .padding_vertical(GAP)
        .spacing(MARGIN)
        .align_items(Alignment::Center)
        .child(text(TextRole::Label, tokens.text, name).flex_shrink(0.0))
        .child(Spacer::new().flex(1.0))
        .child(
            paragraph(role, tokens.text_muted, value)
                .id(format!("{id}-value"))
                .flex_shrink(1.0),
        )
}

/// What a switch shows. The row it stands in is what is pressed.
fn switch(tokens: &Tokens, on: bool) -> Row {
    let (track, shift) = if on {
        (tokens.accent, SWITCH.0 - 2.0 * KNOB_IN - KNOB)
    } else {
        (tokens.switch_track, 0.0)
    };
    let knob = Rect::new(KNOB, KNOB)
        .rounded(KNOB / 2.0)
        .background(tokens.switch_knob)
        .transform(Transform2D::translate(shift, 0.0))
        .transition(tokens.motion.slide());
    Row::new()
        .size(SWITCH.0, SWITCH.1)
        .padding(KNOB_IN)
        .align_items(Alignment::Center)
        .rounded(SWITCH.1 / 2.0)
        .background(track)
        .transition(motion::state_fill())
        .child(knob)
}
