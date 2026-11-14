//! The list behind a field that shows one of several choices: a device, a
//! format, a sound, a language.
//!
//! [`opens_list`] makes the closed field open its list; [`ListLayer`] is
//! the list itself, which the shell mounts once and which hangs under
//! whichever field is open.

use lurq::{
    app::{component::Component, ctx::Ctx},
    components::{Column, Placement, Popup, Row, ScrollVertical, Spacer, Stack},
    layout::Alignment,
    node::{CursorIcon, Element},
};

use super::{
    icon::{Icon, icon},
    surface::{FILL, glass, scrollbar},
    tokens,
};
use crate::{
    commands::Command,
    model::{ListField, ListOption, OpenList},
    theme::{TextRole, Tokens, typography::text},
    view_model::ShellModel,
};

const ROW: f32 = 32.0;
const PADDING: f32 = 6.0;
/// The rows a list shows before it scrolls.
const VISIBLE_ROWS: usize = 8;
/// From the field to its list.
const GAP: f32 = 4.0;

/// The closed field `row`, made to open the list of `field` on a press.
pub(crate) fn opens_list(model: &ShellModel, field: ListField, row: Row) -> Row {
    row.ref_element(model.list_anchor(field))
        .cursor(CursorIcon::Pointer)
        .on_click(model.command(Command::OpenList(field)))
}

/// The open list, under its field and as wide. The shell mounts it; it
/// follows the list's state itself.
pub(crate) struct ListLayer;

impl Component for ListLayer {
    type Props = ShellModel;

    fn create(_ctx: &mut Ctx) -> Self {
        Self
    }

    fn render(&self, ctx: &mut Ctx) -> impl Into<Element> {
        let tokens = tokens(ctx);
        let model = ctx.props::<ShellModel>().clone();
        let Some(list) = model.open_list() else {
            // Closed between two state updates: nothing to draw.
            return Stack::new();
        };
        Stack::new().child(
            Popup::new(
                model.list_anchor(list.field),
                options(&tokens, &model, &list),
            )
            .open_signal(model.list_open_signal())
            .placement(Placement::BottomStart)
            .offset(0.0, GAP)
            .match_anchor_width(true),
        )
    }
}

/// The choices, on the glass of a menu.
fn options(tokens: &Tokens, model: &ShellModel, list: &OpenList) -> Stack {
    let mut rows = Column::new().width(FILL);
    for (index, entry) in list.options.iter().enumerate() {
        rows = rows.child(option(tokens, model, index, entry));
    }
    let count = list.options.len();
    let shown = count.clamp(1, VISIBLE_ROWS) as f32 * ROW;
    let content: Element = if count > VISIBLE_ROWS {
        ScrollVertical::new(rows)
            .scrollbar(scrollbar(tokens))
            .width(FILL)
            .height(shown)
            .into()
    } else {
        rows.into()
    };
    // A popup is measured without a height limit, so the glass needs its
    // height spelled out.
    glass(
        &tokens.menu,
        Column::new()
            .width(FILL)
            .height(FILL)
            .padding(PADDING)
            .child(content),
    )
    .id("list-popup")
    .width(FILL)
    .height(shown + PADDING * 2.0)
}

fn option(tokens: &Tokens, model: &ShellModel, index: usize, entry: &ListOption) -> Row {
    let hover = tokens.row_hover.fill;
    let mut row = Row::new()
        .id(format!("list-option-{index}"))
        .width(FILL)
        .height(ROW)
        .padding_horizontal(8.0)
        .spacing(8.0)
        .rounded(tokens.row_hover.radius)
        .align_items(Alignment::Center)
        .cursor(CursorIcon::Pointer)
        .hovered(move |style| style.background(hover))
        .on_click(model.command(Command::ChooseListOption(index)))
        .child(
            text(TextRole::Body, tokens.text, &entry.label)
                .id(format!("list-option-{index}-label")),
        )
        .child(Spacer::new().flex(1.0));
    if entry.selected {
        row = row
            .class("selected")
            .child(icon(Icon::Check, 14.0, tokens.accent));
    }
    row
}
