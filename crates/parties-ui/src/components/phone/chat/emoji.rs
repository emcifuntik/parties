//! Every emoji, for a reaction: the picker of a desktop at the sizes of a
//! finger, over the height a sheet may have.

use lurq::{
    app::events::{MouseEvent, TextInputEvent},
    components::{Button, Column, Row, ScrollHorizontal, Stack},
    core::Signal,
    layout::{
        Alignment,
        layout_kind::{Justify, ScrollState},
    },
    node::Element,
};

use crate::{
    components::{
        control::{Grouped, Named, Said, control},
        emoji_picker::cell_id,
        enter_does,
        icon::{Icon, icon},
        phone::{
            buttons::able,
            connection_lost::lost_in_front,
            field::input,
            frame::{Frame, GAP, ICON, MARGIN, TARGET},
            long_list::{LongList, in_columns, no_bar},
            panel::nothing,
            sheet_parts::{SPACE, sheet},
            sheets::hides_bar,
        },
        surface::{FILL, surfaced},
    },
    model::{EmojiChoice, EmojiGroup},
    msg,
    theme::{
        Animated, TextRole, Tokens,
        tokens::RADIUS_CONTROL,
        typography::{fixed, text},
    },
    view_model::ShellModel,
};

/// Height of the search field.
const SEARCH: f32 = 48.0;

/// The columns of emoji in a sheet as wide as the window allows, and the
/// space between two of them that uses the width up.
fn columns(frame: &Frame, widest: f32) -> (usize, f32) {
    let width = frame.width.min(widest) - 2.0 * SPACE;
    let columns = ((width / TARGET) as usize).max(2);
    let spare = (width - columns as f32 * TARGET).max(0.0);
    (columns, spare / (columns - 1) as f32)
}

/// The emoji over the search and their groups, which stay while the emoji
/// scroll through `list`. The sheet is `widest` at most.
pub(in crate::components::phone) fn emoji_sheet(
    tokens: &Tokens,
    frame: &Frame,
    model: &ShellModel,
    list: &LongList,
    widest: f32,
) -> Element {
    let Some(picker) = model.emoji() else {
        // On its way out after a pick.
        return Column::new().width(FILL).height(frame.sheet()).into();
    };
    let is_here = lost_in_front(model).is_none();
    let shown = picker.shown();
    let is_searching = !picker.query().is_empty();
    let scroll = list.scroll();
    let first = shown.first().map(|choice| choice.emoji).filter(|_| is_here);
    let group = (!is_searching).then_some(picker.group);

    let emoji: Element = if shown.is_empty() {
        let words = if is_searching {
            msg::emoji_try_another()
        } else {
            msg::emoji_recent_empty()
        };
        nothing(tokens, words).id("phone-emoji-empty").into()
    } else {
        let (columns, between) = columns(frame, widest);
        let tiles = in_columns(shown, columns, (TARGET, TARGET), between);
        let grid = list.tiles(
            &tiles,
            (0.0, frame.height),
            |_| true,
            |choice, stop| {
                let cell = cell(tokens, model, *choice, is_here).focus_row(stop);
                let cell = Stack::new().size(FILL, FILL).child(cell);
                (cell_id(choice.emoji), cell)
            },
        );
        hides_bar(list.scrolls(tokens, grid)).height(FILL).into()
    };
    sheet(frame)
        .id("phone-emoji-sheet")
        .height(frame.sheet())
        .spacing(MARGIN)
        .child(search(tokens, model, first, scroll))
        .child(groups(tokens, model, group, scroll))
        .child(
            text(TextRole::Control, tokens.text_secondary, &picker.title()).id("phone-emoji-title"),
        )
        .child(Column::new().width(FILL).flex(1.0).child(emoji))
        .into()
}

/// The field that narrows the emoji to a name. Enter takes the `first` that
/// was found.
fn search(
    tokens: &Tokens,
    model: &ShellModel,
    first: Option<&'static str>,
    scroll: &ScrollState,
) -> Row {
    let words: Signal<String> = model.emoji_search_signal();
    let label = msg::emoji_search_placeholder();
    let (top, picks) = (scroll.clone(), model.clone());
    let field = input(tokens, words, (label, label))
        .id("phone-emoji-search")
        .height(SEARCH)
        .on_input(move |_: TextInputEvent| top.set_scroll(0.0, 0.0));
    let field = enter_does(field, move || {
        if let Some(first) = first {
            picks.pick_emoji(first);
        }
    });
    let place = Row::new()
        .width(FILL)
        .height(SEARCH)
        .padding_horizontal(MARGIN)
        .spacing(GAP)
        .align_items(Alignment::Center);
    surfaced!(place, tokens.field)
        .child(icon(Icon::Search, ICON, tokens.text_muted))
        .child(field)
}

/// The groups beside each other. The one on show is lit.
fn groups(
    tokens: &Tokens,
    model: &ShellModel,
    on: Option<EmojiGroup>,
    scroll: &ScrollState,
) -> Element {
    let mut row = Row::new().height(TARGET).arrows();
    for group in EmojiGroup::ALL {
        let (shows, top) = (model.clone(), scroll.clone());
        let is_on = on == Some(group);
        let button = control(tokens)
            .shows_page(is_on)
            .id(format!("phone-emoji-group-{}", group.slug()))
            .size(TARGET, TARGET)
            .align_items(Alignment::Center)
            .justify(Justify::Center)
            .rounded(RADIUS_CONTROL)
            .selectable(is_on, tokens.row_selected, tokens.row_hover.fill)
            .on_click(move |event: MouseEvent| {
                event.stop_propagation();
                shows.pressed(&event);
                top.set_scroll(0.0, 0.0);
                shows.set_emoji_group(group);
            })
            .child(fixed(TextRole::Title, tokens.text, group.sign()));
        row = row.child(button.named(group.label()));
    }
    ScrollHorizontal::new(row)
        .scrollbar(no_bar())
        .id("phone-emoji-groups")
        .width(FILL)
        .height(TARGET)
        .into()
}

fn cell(tokens: &Tokens, model: &ShellModel, choice: EmojiChoice, is_here: bool) -> Button {
    let picks = model.clone();
    let cell = control(tokens)
        .called(choice.name)
        .id(format!("phone-{}", cell_id(choice.emoji)))
        .size(TARGET, TARGET)
        .align_items(Alignment::Center)
        .justify(Justify::Center)
        .rounded(RADIUS_CONTROL)
        .hover_fill(tokens.row_hover.fill)
        .child(fixed(TextRole::HeadingPage, tokens.text, choice.emoji));
    able(cell, is_here, move |event: MouseEvent| {
        event.stop_propagation();
        picks.pressed(&event);
        picks.pick_emoji(choice.emoji);
    })
}
