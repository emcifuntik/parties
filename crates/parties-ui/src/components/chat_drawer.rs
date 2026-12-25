//! The lists that hang from the header of a chat: the pinned messages, and
//! the search with what it found.
//!
//! A list is a panel of the chat and not a lurq popup: its rows show
//! pictures, which a popup did not draw (see the member card).

use lurq::{
    components::{Button, Column, Row, ScrollVertical, Spacer, Stack},
    layout::{Alignment, layout_kind::Justify},
    node::{Element, HitTestBehavior},
};

use super::{
    avatar::{AvatarLook, avatar},
    control::{Grouped, Said, control},
    enter_does,
    icon::{Icon, icon},
    surface::{FILL, glass, scrollbar, surfaced},
};
use crate::{
    commands::Command,
    model::{ChatDrawer, ChatSearch, MessageSummary},
    msg,
    theme::{
        Animated, Enter, Exit, Surface, TextRole, Tokens,
        typography::{excerpt, text, text_input},
    },
    view_model::ShellModel,
};

/// The panel: its width, the space around its content, and how far it
/// stands from the right edge of the chat and from the header.
pub(crate) const WIDTH: f32 = 380.0;
const PADDING: f32 = 12.0;
const MARGIN: (f32, f32) = (10.0, 6.0);
const TITLE: f32 = 20.0;
const FIELD: f32 = 36.0;
/// A message of the list: who and when, and the start of its text.
const ROW: f32 = 52.0;
/// The rows a list shows before it scrolls.
const VISIBLE_ROWS: usize = 6;
/// The line that stands in for an empty list.
const EMPTY: f32 = 44.0;

/// The layer of the open list over the messages: the panel at the right,
/// under the header. The layer takes no presses but those on the panel: one
/// beside it closes the list and does what it is on, as beside a menu
/// (`view_model::menus`). `top` is where the messages start.
pub(crate) fn drawer_layer(
    tokens: &Tokens,
    model: &ShellModel,
    drawer: &ChatDrawer,
    top: f32,
) -> Column {
    let (content, height) = match drawer {
        ChatDrawer::Pinned(pinned) => {
            let (list, list_height) = summaries(tokens, model, pinned, msg::chat_nothing_pinned());
            (
                Column::new()
                    .width(FILL)
                    .child(title(tokens, msg::chat_pinned_messages()))
                    .child(Spacer::new().height(8.0))
                    .child(list),
                TITLE + 8.0 + list_height,
            )
        }
        ChatDrawer::Search(search) => searching(tokens, model, search),
    };
    let on_list = model.press_on_chat_drawer();
    // The layer ends where the chat ends: it starts under the header, so
    // it is laid out under a space as high as the header.
    let layer = Row::new()
        .id("chat-drawer-layer")
        .width(FILL)
        .flex(1.0)
        .hit_test(HitTestBehavior::ContentOnly)
        .justify(Justify::End)
        .padding_right(MARGIN.0)
        .padding_top(MARGIN.1)
        .padding_bottom(MARGIN.1)
        .child(
            glass(
                &tokens.menu,
                Column::new()
                    .width(FILL)
                    .height(FILL)
                    .padding(PADDING)
                    .child(content),
            )
            .id("chat-drawer")
            .width(WIDTH)
            .height(height + PADDING * 2.0)
            // Never wider than the chat.
            .flex_shrink(1.0)
            .entering(tokens.motion, Enter::MenuBelow)
            // A press inside the panel is not a press beside it.
            .on_mouse_down(move |_| on_list()),
        );
    Column::new()
        .key("chat-drawer-layer")
        .absolute(0.0, 0.0, FILL, FILL)
        .hit_test(HitTestBehavior::ContentOnly)
        // The panel drops in like a menu; the whole layer fades as it
        // closes.
        .leaving(tokens.motion, Exit::Fade)
        .child(Spacer::new().height(top))
        .child(layer)
}

fn title(tokens: &Tokens, content: &str) -> Row {
    Row::new()
        .height(TITLE)
        .align_items(Alignment::Center)
        .child(text(TextRole::LabelStrong, tokens.text, content).id("chat-drawer-title"))
}

/// The search field, and under it what was found.
fn searching(tokens: &Tokens, model: &ShellModel, search: &ChatSearch) -> (Column, f32) {
    let keys = model.clone();
    let field = surfaced!(
        Row::new()
            .id("chat-search-field")
            .width(FILL)
            .height(FIELD)
            .padding_horizontal(10.0)
            .spacing(8.0)
            .align_items(Alignment::Center),
        Surface {
            border: tokens.accent,
            ..tokens.field
        }
    )
    .child(icon(Icon::Search, 14.0, tokens.text_muted))
    .child(enter_does(
        text_input(
            TextRole::Body,
            tokens.text,
            tokens.text_muted,
            model.chat_search_signal(),
        )
        .id("chat-search-input")
        .called(msg::chat_search_placeholder())
        .placeholder(msg::chat_search_placeholder())
        .caret_color(tokens.accent)
        .selection_color(tokens.accent_line)
        .flex(1.0),
        move || keys.dispatch(Command::RunSearch),
    ));
    let column = Column::new().width(FILL).child(field);
    match &search.results {
        // Nothing asked yet: the field is all there is.
        None => (column, FIELD),
        Some(found) => {
            let (list, height) = summaries(tokens, model, found, msg::chat_search_nothing());
            (
                column.child(Spacer::new().height(8.0)).child(list),
                FIELD + 8.0 + height,
            )
        }
    }
}

/// The messages of a list, or `empty` when there are none, and the height
/// they take.
fn summaries(
    tokens: &Tokens,
    model: &ShellModel,
    entries: &[MessageSummary],
    empty: &str,
) -> (Element, f32) {
    if entries.is_empty() {
        return (
            Row::new()
                .id("chat-drawer-empty")
                .width(FILL)
                .height(EMPTY)
                .align_items(Alignment::Center)
                .justify(Justify::Center)
                .child(text(TextRole::Detail, tokens.text_muted, empty))
                .into(),
            EMPTY,
        );
    }
    let mut rows = Column::new().width(FILL).arrows();
    for entry in entries {
        rows = rows.child(summary(tokens, model, entry));
    }
    let height = entries.len().min(VISIBLE_ROWS) as f32 * ROW;
    let list: Element = if entries.len() > VISIBLE_ROWS {
        ScrollVertical::new(rows)
            .scrollbar(scrollbar(tokens))
            .width(FILL)
            .height(height)
            .into()
    } else {
        rows.into()
    };
    (list, height)
}

/// A message of a list. A press goes to it in the chat.
fn summary(tokens: &Tokens, model: &ShellModel, entry: &MessageSummary) -> Button {
    let hover = tokens.row_hover.fill;
    control(tokens)
        .id(format!("chat-drawer-message-{}", entry.message.0))
        .width(FILL)
        .height(ROW)
        .padding_horizontal(8.0)
        .spacing(10.0)
        .rounded(tokens.row_hover.radius)
        .align_items(Alignment::Center)
        .hover_fill(hover)
        .on_click(model.command(Command::JumpToMessage(entry.message)))
        .child(avatar(tokens, &entry.avatar, AvatarLook::plain(28.0)))
        .child(
            Column::new()
                .flex(1.0)
                .spacing(2.0)
                .child(
                    Row::new()
                        .spacing(8.0)
                        .align_items(Alignment::Center)
                        .child(text(TextRole::LabelStrong, tokens.text, &entry.author))
                        .child(text(TextRole::Micro, tokens.text_muted, &entry.time)),
                )
                .child(
                    excerpt(TextRole::Caption, tokens.text_secondary, &entry.excerpt).width(FILL),
                ),
        )
}

/// A header button that has its list open: lit, like the members button
/// while the members panel shows.
pub(crate) fn lit(tokens: &Tokens, button: Button) -> Button {
    surfaced!(button, tokens.tile_on).class("on")
}

/// The layer of the chat, with the open list over the messages. `Stack`
/// is here so that callers need not name it.
pub(crate) fn over(content: Column, layer: Option<Column>) -> Stack {
    let stack = Stack::new()
        .width(FILL)
        .height(FILL)
        .keeps_leaving()
        .child(content);
    match layer {
        Some(layer) => stack.child(layer),
        None => stack,
    }
}
