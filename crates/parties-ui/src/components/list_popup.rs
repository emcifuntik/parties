//! The list behind a field that shows one of several choices: a device, a
//! format, a sound.
//!
//! [`opens_list`] makes the closed field open its list, and close it on
//! the next press; [`ListLayer`] is the list itself, which the shell mounts
//! once and which hangs under whichever field is open.
//!
//! The list is as wide as its longest choice needs and never narrower than
//! its field: a choice is read whole, whatever the width of the field.

use lurq::{
    app::{component::Component, ctx::Ctx, events::MouseEvent},
    components::{Button, Column, Placement, Popup, ScrollVertical, Spacer, Stack},
    layout::{Alignment, layout_kind::Justify},
    node::Element,
};

use super::{
    control::{Grouped, Role, Said, control, hangs},
    icon::{Icon, icon},
    menu_below,
    surface::{FILL, glass_fitted, scrollbar},
    tokens,
};
use crate::{
    commands::Command,
    model::{ListField, ListOption, OpenList},
    theme::{Animated, TextRole, Tokens, typography::text},
    view_model::ShellModel,
};

const ROW: f32 = 32.0;
const PADDING: f32 = 6.0;
/// The rows a list shows before it scrolls.
const VISIBLE_ROWS: usize = 8;
/// From the field to its list.
const GAP: f32 = 4.0;
/// The mark of the choice in use.
const MARK: f32 = 14.0;

/// The closed field `row`, made to open the list of `field` on a press,
/// and to close it on the next one.
///
/// The toolkit closes a list on a press outside it, but a press on the
/// field the list hangs from is not one outside: it comes here. The list
/// is closed the way the toolkit closes it, through the signal it
/// follows, and the owner of the state learns of it the same way.
///
/// A press on this field while another list or a menu is open closes
/// that one and opens this list, in the one press. The toolkit does that
/// for what it knows to open a popup: something a press belongs to, with
/// a popup declared for it. So the field declares its list while it is
/// closed
/// ([`ShellModel::closed_list_signal`]); [`ListLayer`] declares the open
/// one.
pub(crate) fn opens_list(model: &ShellModel, field: ListField, row: Button) -> Button {
    let model_of_press = model.clone();
    let anchor = model.list_anchor(field);
    row.ref_element(anchor.clone())
        .role(Role::Field)
        .on_click(move |event: MouseEvent| {
            let model = &model_of_press;
            model.pressed(&event);
            if model.list_open_of(field) {
                model.list_open_signal().set(false);
            } else {
                model.dispatch(Command::OpenList(field));
            }
        })
        .child(Popup::new(anchor, Stack::new()).open_signal(model.closed_list_signal()))
}

/// The open list, under its field and at least as wide. The shell mounts
/// it; it follows the list's state itself.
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
        let anchor = model.list_anchor(list.field);
        // The field was laid out before its list could be opened.
        let field_width = anchor.bounds().width;
        Stack::new().child(
            hangs(
                ctx,
                &model,
                anchor,
                model.list_open_signal(),
                menu_below(&tokens, options(&tokens, &model, &list, field_width)),
            )
            .placement(Placement::BottomStart)
            .offset(0.0, GAP),
        )
    }
}

/// The choices, on the glass of a menu: as wide as the longest of them
/// needs, and no narrower than `field_width`.
fn options(tokens: &Tokens, model: &ShellModel, list: &OpenList, field_width: f32) -> Stack {
    let mut rows = Column::new().align_items(Alignment::Stretch).menu_arrows();
    for (index, entry) in list.options.iter().enumerate() {
        rows = rows.child(option(tokens, model, index, entry));
    }
    let count = list.options.len();
    let shown = count.clamp(1, VISIBLE_ROWS) as f32 * ROW;
    let content: Element = if count > VISIBLE_ROWS {
        ScrollVertical::new(rows)
            .scrollbar(scrollbar(tokens))
            .height(shown)
            .into()
    } else {
        rows.into()
    };
    // A popup is measured without a height limit, so the glass needs its
    // height spelled out.
    glass_fitted(
        &tokens.menu,
        Column::new()
            .min_width(field_width)
            .height(FILL)
            .padding(PADDING)
            .align_items(Alignment::Stretch)
            .child(content),
    )
    .id("list-popup")
    .min_width(field_width)
    .height(shown + PADDING * 2.0)
}

/// One choice. The row is as wide as its words and the room of the mark
/// need; the column stretches it to the widest of them. The mark of the
/// choice in use has its room in every row, so that a list is as wide
/// whichever of its choices is in use.
fn option(tokens: &Tokens, model: &ShellModel, index: usize, entry: &ListOption) -> Button {
    let hover = tokens.row_hover.fill;
    let row = control(tokens)
        .role(Role::Choice)
        .id(format!("list-option-{index}"))
        .height(ROW)
        .padding_horizontal(8.0)
        .spacing(8.0)
        .rounded(tokens.row_hover.radius)
        .align_items(Alignment::Center)
        .justify(Justify::SpaceBetween)
        .hover_fill(hover)
        .on_click(model.command(Command::ChooseListOption(index)))
        .child(
            text(TextRole::Body, tokens.text, &entry.label)
                .id(format!("list-option-{index}-label")),
        );
    if entry.selected {
        row.class("selected")
            .chosen(true)
            .child(icon(Icon::Check, MARK, tokens.accent))
    } else {
        row.child(Spacer::new().width(MARK))
    }
}
