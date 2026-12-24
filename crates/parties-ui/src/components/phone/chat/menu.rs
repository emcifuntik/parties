//! The sheet of a message: six emoji to react with, the message it is about,
//! and what can be done with it.

use lurq::{
    app::events::MouseEvent,
    components::{Button, Column, Row, Text},
    layout::{Alignment, layout_kind::Justify},
};

use crate::{
    commands::Command,
    components::{
        control::{Said, control},
        emoji_picker::cell_id,
        icon::{Icon, icon},
        message_facts::Saving,
        phone::{
            buttons::able,
            connection_lost::lost_in_front,
            frame::{Frame, TARGET},
            sheet_parts::{chosen, group_row, grouped, sheet},
        },
        surface::FILL,
    },
    model::{Attachment, Delivery, Message, Reaction, emoji::name_of},
    msg,
    theme::{
        TextRole, Tokens,
        tokens::RADIUS_CONTROL,
        typography::{EXCERPT_CLASS, fixed, paragraph, text},
    },
    view_model::ShellModel,
};

/// How many emoji the sheet offers without the others.
const OFFERED: usize = 6;
/// What it offers to who used fewer so far.
const COMMON: [&str; OFFERED] = [
    Reaction::THUMBS_UP,
    Reaction::FIRE,
    "\u{2764}\u{fe0f}",
    "\u{1f602}",
    "\u{1f389}",
    "\u{1f440}",
];
/// The space between two of them, where the sheet has it.
const BETWEEN: f32 = 4.0;
/// The most lines of the message that are shown.
const LINES: u32 = 2;

/// The emoji to react with: the ones the user used last, newest first, and
/// then the common ones.
fn offered(recent: &[String]) -> Vec<String> {
    let mut offered: Vec<String> = Vec::with_capacity(OFFERED);
    let common = COMMON.iter().map(|emoji| (*emoji).to_owned());
    for emoji in recent.iter().cloned().chain(common) {
        if offered.len() < OFFERED && !offered.contains(&emoji) {
            offered.push(emoji);
        }
    }
    offered
}

/// The sheet of `entry`. `moderates` says that the user may pin it, and
/// delete it whoever wrote it.
pub(in crate::components::phone) fn message_sheet(
    tokens: &Tokens,
    frame: &Frame,
    model: &ShellModel,
    entry: &Message,
    moderates: bool,
) -> Column {
    let is_here = lost_in_front(model).is_none();
    let mut content = sheet(frame).id("phone-message-sheet");
    if entry.delivery == Delivery::Sent {
        content = content.child(reactions(tokens, model, entry, is_here));
    }
    content = content.child(about(tokens, entry));
    let rows = rows(tokens, model, entry, moderates, is_here);
    if rows.is_empty() {
        content
    } else {
        content.child(grouped(tokens, rows))
    }
}

fn reactions(tokens: &Tokens, model: &ShellModel, entry: &Message, is_here: bool) -> Row {
    let message = entry.id;
    let place = || {
        control(tokens)
            .size(TARGET, TARGET)
            .align_items(Alignment::Center)
            .justify(Justify::Center)
            .rounded(RADIUS_CONTROL)
    };
    let mut row = Row::new()
        .id("phone-message-emoji")
        .width(FILL)
        .max_width((OFFERED + 1) as f32 * TARGET + OFFERED as f32 * BETWEEN)
        .justify(Justify::SpaceBetween);
    for emoji in offered(&model.recent_emoji()) {
        let react = chosen(
            model,
            Command::React {
                message,
                emoji: emoji.clone(),
            },
        );
        let used = model.clone();
        let button = place()
            .id(format!("phone-message-{}", cell_id(&emoji)))
            .called(name_of(&emoji))
            .child(fixed(TextRole::HeadingPage, tokens.text, &emoji));
        row = row.child(able(button, is_here, move |event: MouseEvent| {
            react(event);
            used.dispatch(Command::EmojiUsed(emoji.clone()));
        }));
    }
    let all = model.clone();
    let button = place()
        .id("phone-message-emoji-all")
        .called(msg::message_menu_react())
        .child(icon(Icon::Emoji, 22.0, tokens.text_secondary));
    row.child(able(button, is_here, move |event: MouseEvent| {
        event.stop_propagation();
        all.pressed(&event);
        all.open_reaction_picker(message);
    }))
}

/// Which message it is: who wrote it, and how it begins.
fn about(tokens: &Tokens, entry: &Message) -> Column {
    let words = if entry.text.trim().is_empty() {
        entry.attachments.first().map_or("", |file| match file {
            Attachment::Image { name, .. } | Attachment::File { name, .. } => name,
        })
    } else {
        &entry.text
    };
    let begins: Text = paragraph(TextRole::Caption, tokens.text_muted, words)
        .id("phone-message-about")
        .class(EXCERPT_CLASS)
        .width(FILL)
        .max_lines(LINES);
    Column::new()
        .width(FILL)
        .spacing(2.0)
        .child(text(
            TextRole::CaptionStrong,
            tokens.text_secondary,
            &entry.author,
        ))
        .child(begins)
}

/// What can be done with the message: by whom it is, by what the user may,
/// and by how far it got. Of a lost party no more than the text can
/// be had.
fn rows(
    tokens: &Tokens,
    model: &ShellModel,
    entry: &Message,
    moderates: bool,
    is_here: bool,
) -> Vec<Button> {
    let id = entry.id;
    let row = |name: &str, glyph, label: &str, command: Command, is_able| {
        let sign = Some((glyph, tokens.text_secondary));
        let row =
            group_row(tokens, sign, tokens.text, label).id(format!("phone-message-menu-{name}"));
        able(row, is_able, chosen(model, command))
    };
    let is_sent = entry.delivery == Delivery::Sent;
    let writes = is_sent && model.chat().may_write;
    let mut rows = Vec::new();
    if entry.delivery == Delivery::Failed {
        let again = Command::RetryMessage(id);
        let label = msg::common_try_again();
        rows.push(row("retry", Icon::Retry, label, again, is_here));
    }
    if writes {
        let label = msg::message_menu_reply();
        rows.push(row(
            "reply",
            Icon::Reply,
            label,
            Command::ReplyTo(id),
            is_here,
        ));
    }
    if model.copies_texts() && !entry.text.trim().is_empty() {
        let label = msg::message_menu_copy();
        rows.push(row(
            "copy",
            Icon::Copy,
            label,
            Command::CopyMessage(id),
            true,
        ));
    }
    if writes && entry.mine {
        let label = msg::message_menu_edit();
        rows.push(row(
            "edit",
            Icon::Edit,
            label,
            Command::EditMessage(id),
            is_here,
        ));
    }
    if is_sent && moderates {
        let label = if entry.pinned {
            msg::message_menu_unpin()
        } else {
            msg::message_menu_pin()
        };
        rows.push(row(
            "pin",
            Icon::Pin,
            label,
            Command::TogglePin(id),
            is_here,
        ));
    }
    if is_sent {
        for file in &entry.attachments {
            let (Attachment::Image {
                id,
                name,
                size,
                download,
                ..
            }
            | Attachment::File {
                id,
                name,
                size,
                download,
                ..
            }) = file;
            let saving = Saving::of(*id, (name, size), *download);
            if let Some(press) = saving.press {
                let place = format!("download-{id}");
                rows.push(row(&place, Icon::Download, &saving.called, press, is_here));
            }
        }
    }
    if entry.mine || moderates {
        let danger = tokens.danger_label;
        let sign = Some((Icon::Trash, danger));
        let delete = group_row(tokens, sign, danger, msg::message_menu_delete())
            .id("phone-message-menu-delete");
        let ask = chosen(model, Command::AskDeleteMessage(id));
        rows.push(able(delete, is_here, ask));
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_emoji_used_last_come_first_and_the_common_ones_fill_up() {
        assert_eq!(offered(&[]), COMMON);
        let recent = ["\u{1f600}", Reaction::FIRE].map(str::to_owned);
        assert_eq!(
            offered(&recent)[..4],
            [
                "\u{1f600}",
                Reaction::FIRE,
                Reaction::THUMBS_UP,
                "\u{2764}\u{fe0f}"
            ]
        );
        assert_eq!(offered(&recent).len(), OFFERED);
        let many: Vec<String> = (0..9).map(|number| number.to_string()).collect();
        assert_eq!(offered(&many), many[..OFFERED]);
    }
}
