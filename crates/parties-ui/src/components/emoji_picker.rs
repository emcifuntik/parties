//! The emoji picker: a search field, a tab for each page, and the emoji of
//! the page or of the search.
//!
//! It is a popup of the chat panel. Opened by the emoji button of the
//! composer it hangs above that button, and what is picked goes into the
//! message being written where its caret is; opened by "Add reaction" of
//! the menu of a message it hangs from that message, and what is picked
//! becomes the user's reaction. Either way a pick closes it, and so do
//! Escape and a press beside it.
//!
//! As it opens the keyboard goes into its search field: a name, or a part
//! of one, narrows the emoji, and Enter takes the first of them. The
//! picker is the view model's and not part of the state
//! ([`ShellModel::emoji`]).
//!
//! The keyboard is asked for once the field has a place: what a popup
//! holds is put into the window after the render that opened it, and a
//! request for a field that is not there yet is dropped.

use std::sync::atomic::{AtomicBool, Ordering};

use lurq::{
    app::{component::Component, ctx::Ctx, events::MouseEvent},
    components::{Column, Row, ScrollVertical, Stack, TextInputController},
    core::Signal,
    layout::{Alignment, layout_kind::Justify},
    node::{CursorIcon, Element},
};

use super::{
    icon::{Icon, icon},
    on_enter,
    surface::{FILL, glass, scrollbar, surfaced},
    tokens,
};
use crate::{
    model::{EmojiChoice, EmojiGroup, EmojiPicker},
    msg,
    theme::{
        Animated, TextRole, Tokens,
        tokens::RADIUS_CHIP,
        typography::{text, text_input},
    },
    view_model::ShellModel,
};

/// The side of an emoji of the grid, and of a tab.
const CELL: f32 = 34.0;
/// The space around what the picker holds.
const PADDING: f32 = 8.0;
/// The search field, the title above the emoji, and the space between the
/// parts.
const SEARCH: f32 = 34.0;
const TITLE: f32 = 22.0;
const GAP: f32 = 6.0;
/// The rows of emoji on show before the grid scrolls.
const VISIBLE_ROWS: usize = 6;
/// The room the scrollbar of the grid takes beside the emoji.
const SCROLLBAR: f32 = 10.0;

/// Width and height of the picker.
pub(crate) const SIZE: (f32, f32) = (
    EmojiPicker::COLUMNS as f32 * CELL + SCROLLBAR + PADDING * 2.0,
    PADDING * 2.0 + SEARCH + GAP + CELL + GAP + TITLE + VISIBLE_ROWS as f32 * CELL,
);

/// The id of the cell of an emoji: its code points, "emoji-1f525".
pub fn cell_id(emoji: &str) -> String {
    let points: Vec<String> = emoji
        .chars()
        .map(|point| format!("{:x}", u32::from(point)))
        .collect();
    format!("emoji-{}", points.join("-"))
}

/// What the popup of the picker holds. Mounted while the picker is open.
pub(crate) struct EmojiPickerView {
    /// The search field, which takes the keyboard as the picker opens.
    search: TextInputController,
    /// The search field has been laid out: it is in the window.
    placed: Signal<bool>,
    /// The keyboard was asked for: once for a picker.
    asked: AtomicBool,
}

impl Component for EmojiPickerView {
    type Props = ShellModel;

    fn create(_ctx: &mut Ctx) -> Self {
        let search = TextInputController::new();
        let placed = Signal::new(false);
        let seen = placed.clone();
        search.element_ref().observe_rect(move |rect| {
            if rect.width > 0.0 && !seen.get_untracked() {
                seen.set(true);
            }
        });
        Self {
            search,
            placed,
            asked: AtomicBool::new(false),
        }
    }

    fn render(&self, ctx: &mut Ctx) -> impl Into<Element> {
        let tokens = tokens(ctx);
        let model = ctx.props::<ShellModel>().clone();
        let placed = self.placed.get();
        let Some(picker) = model.emoji() else {
            // Closed between two renders: nothing to draw.
            return Stack::new();
        };
        if placed && !self.asked.swap(true, Ordering::Relaxed) {
            self.search.focus(ctx);
        }
        let shown = picker.shown();
        let searching = !picker.query().is_empty();

        let first = shown.first().map(|choice| choice.emoji);
        let take_first = model.clone();
        let field = surfaced!(
            Row::new()
                .id("emoji-search")
                .width(FILL)
                .height(SEARCH)
                .padding_horizontal(10.0)
                .spacing(8.0)
                .align_items(Alignment::Center),
            tokens.field
        )
        .child(icon(Icon::Search, 14.0, tokens.text_muted))
        .child(on_enter(
            text_input(
                TextRole::Label,
                tokens.text,
                tokens.text_muted,
                model.emoji_search_signal(),
            )
            .id("emoji-search-input")
            .controller(self.search.clone())
            .placeholder(msg::emoji_search_placeholder())
            .caret_color(tokens.accent)
            .selection_color(tokens.accent_line)
            .flex(1.0),
            &self.search.element_ref(),
            // Enter takes the first emoji the search found.
            move || {
                if let Some(first) = first {
                    take_first.pick_emoji(first);
                }
            },
        ));

        let mut tabs = Row::new().id("emoji-tabs").width(FILL).height(CELL);
        for group in EmojiGroup::ALL {
            tabs = tabs.child(tab(
                &tokens,
                &model,
                group,
                !searching && group == picker.group,
            ));
        }

        let title = Row::new()
            .width(FILL)
            .height(TITLE)
            .padding_horizontal(4.0)
            .align_items(Alignment::Center)
            .child(
                text(TextRole::Control, tokens.text_secondary, &picker.title()).id("emoji-title"),
            );

        let mut grid = Column::new().id("emoji-grid").width(FILL);
        for line in shown.chunks(EmojiPicker::COLUMNS) {
            let mut row = Row::new().height(CELL);
            for choice in line {
                row = row.child(cell(&tokens, &model, *choice));
            }
            grid = grid.child(row);
        }
        let grid: Element = if shown.is_empty() {
            Row::new()
                .width(FILL)
                .height(VISIBLE_ROWS as f32 * CELL)
                .align_items(Alignment::Center)
                .justify(Justify::Center)
                .child(
                    text(
                        TextRole::Caption,
                        tokens.text_muted,
                        if searching {
                            msg::emoji_try_another()
                        } else {
                            msg::emoji_recent_empty()
                        },
                    )
                    .id("emoji-empty"),
                )
                .into()
        } else {
            ScrollVertical::new(grid)
                .scrollbar(scrollbar(&tokens))
                .height(VISIBLE_ROWS as f32 * CELL)
                .into()
        };

        let (width, height) = SIZE;
        // A popup is measured without a height limit, so the glass needs
        // its size spelled out.
        glass(
            &tokens.menu,
            Column::new()
                .width(FILL)
                .height(FILL)
                .padding(PADDING)
                .spacing(GAP)
                .child(field)
                .child(tabs)
                .child(Column::new().width(FILL).child(title).child(grid)),
        )
        .id("emoji-picker")
        .class(if searching {
            "searching"
        } else {
            picker.group.slug()
        })
        .width(width)
        .height(height)
        // A press inside the picker is not a press on what lies under it.
        .on_click(|event: MouseEvent| event.stop_propagation())
    }
}

/// The tab of a page: the emoji that stands for it. The page on show is
/// lit.
fn tab(tokens: &Tokens, model: &ShellModel, group: EmojiGroup, current: bool) -> Row {
    let model = model.clone();
    let tab = Row::new()
        .id(format!("emoji-tab-{}", group.slug()))
        .class("emoji-tab")
        // Ten tabs share the width of nine emoji.
        .flex(1.0)
        .height(CELL)
        .align_items(Alignment::Center)
        .justify(Justify::Center)
        .rounded(RADIUS_CHIP)
        .cursor(CursorIcon::Pointer)
        .pressable()
        // The keyboard stays in the search field.
        .focusable(false)
        .on_click(move |event: MouseEvent| {
            event.stop_propagation();
            model.set_emoji_group(group);
        })
        .child(text(TextRole::Title, tokens.text, group.sign()));
    if current {
        tab.class("on").background(tokens.row_selected.fill)
    } else {
        tab.hover_fill(tokens.row_hover.fill)
    }
}

/// One emoji of the grid.
fn cell(tokens: &Tokens, model: &ShellModel, choice: EmojiChoice) -> Row {
    let model = model.clone();
    Row::new()
        .id(cell_id(choice.emoji))
        .class("emoji")
        .size(CELL, CELL)
        .align_items(Alignment::Center)
        .justify(Justify::Center)
        .rounded(RADIUS_CHIP)
        .cursor(CursorIcon::Pointer)
        .pressable()
        .focusable(false)
        .hover_fill(tokens.row_hover.fill)
        .on_click(move |event: MouseEvent| {
            event.stop_propagation();
            model.pick_emoji(choice.emoji);
        })
        .child(text(TextRole::HeadingPage, tokens.text, choice.emoji))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cell_is_named_by_the_code_points_of_its_emoji() {
        assert_eq!(cell_id("\u{1f525}"), "emoji-1f525");
        assert_eq!(cell_id("\u{2764}\u{fe0f}"), "emoji-2764-fe0f");
    }
}
