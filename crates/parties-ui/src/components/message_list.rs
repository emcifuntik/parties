//! The message list of the chat panel: messages with attachments,
//! reactions and reply references, system lines and dividers.
//!
//! The fixture chat is a handful of rows, so this is a plain scrolling
//! column that sticks to the bottom. A real channel history wants lurq's
//! `VirtualizedList`.

use std::collections::HashSet;

use lurq::{
    app::events::MouseEvent,
    components::{Button, Column, Rect, Row, ScrollVertical, Spacer, Stack},
    core::ElementRef,
    layout::{
        Alignment,
        layout_kind::{Justify, ScrollState},
    },
    node::{CursorIcon, Element, padding::Padding},
    ui::PictureFit,
};

use super::{
    avatar::{AvatarLook, avatar},
    channel_list::{MENU_PADDING, MENU_ROW, MENU_RULE, menu_row},
    control::{Grouped, HasMenu, InGrid, Named, Said, control, grid, grid_row, readable},
    file_name::file_name,
    icon::{Icon, icon},
    icon_button,
    picture::picture as pictured,
    surface::{FILL, glass, scrollbar, surfaced},
};
use crate::{
    commands::Command,
    model::{
        Attachment, Chat, ChatItem, Delivery, FileKind, Message, MessageId, Picture, Reaction,
        ReplyReference, SystemLine, SystemPart, Transfer,
    },
    msg,
    theme::{
        Animated, Enter, TextRole, Tokens,
        tokens::{RADIUS_CHIP, RADIUS_CONTROL},
        typography::{excerpt, fixed, paragraph, text},
    },
    view_model::ShellModel,
};

/// Side of a message author's picture.
const AVATAR: f32 = 36.0;
/// Space between the picture column and the message.
const GUTTER: f32 = 12.0;
/// Size of an image attachment's preview.
const IMAGE_PREVIEW: (f32, f32) = (248.0, 140.0);
/// Width of a file attachment card.
const FILE_CARD: f32 = 340.0;
/// Space above a file of a message: under its text, or under the file
/// before it.
const FILE_GAP: f32 = 5.0;
/// Width of the menu of a message.
const MENU_WIDTH: f32 = 208.0;
/// How much of a message shows while it is being sent.
const SENDING: f32 = 0.6;
/// The line that says who is typing.
pub(crate) const TYPING_LINE: f32 = 20.0;

/// The messages the chat has now, for [`message_list`] to tell the ones
/// that come later from.
pub(crate) fn listed(chat: &Chat) -> HashSet<MessageId> {
    chat.items
        .iter()
        .filter_map(|item| match item {
            ChatItem::Message(entry) => Some(entry.id),
            _ => None,
        })
        .collect()
}

/// The messages. `menu` is what the menu of a message hangs from: the
/// message whose menu is open takes it. A message that is not among
/// `opened_with`, the ones the chat was first drawn with, comes in with a
/// motion.
pub(crate) fn message_list(
    tokens: &Tokens,
    model: &ShellModel,
    chat: &Chat,
    (scroll, menu): (&ScrollState, &ElementRef),
    opened_with: &HashSet<MessageId>,
    reacting: Option<MessageId>,
) -> Column {
    let mut rows = Column::new()
        .id("messages")
        .width(FILL)
        .padding_custom(Padding::new().top(12.0).right(20.0).bottom(10.0).left(20.0))
        .spacing(12.0);
    // The keyboard goes from message to message, and into a message to
    // what is in it; it comes in at the newest.
    let mut line = 0;
    if chat.has_older {
        rows = rows.child(load_older(tokens, model));
        line += 1;
    }
    let newest = chat.items.iter().rev().find_map(|item| match item {
        ChatItem::Message(entry) => Some(entry.id),
        _ => None,
    });
    for item in &chat.items {
        rows = match item {
            ChatItem::DayDivider(day) => rows.child(day_divider(tokens, day)),
            ChatItem::Message(entry) => {
                // The menu of a message hangs from it, and so does the
                // emoji picker that its "Add reaction" opened.
                let anchor =
                    (chat.menu == Some(entry.id) || reacting == Some(entry.id)).then_some(menu);
                let lit = chat.highlighted == Some(entry.id);
                let came = !opened_with.contains(&entry.id);
                let row = message(
                    tokens,
                    model,
                    entry,
                    anchor,
                    (lit, came),
                    (line, newest == Some(entry.id)),
                );
                line += 1;
                rows.child(row)
            }
            ChatItem::System(line) => rows.child(system_line(tokens, line)),
            ChatItem::NewMessages => rows.child(new_messages(tokens)),
        };
    }
    let rows = grid(rows, line);
    // A short chat sits at the bottom of the panel, above the composer. A
    // scroll area gives its content unbounded height, so the content cannot
    // align itself to the bottom: a spacer above the scroll area takes the
    // free space, and the scroll area shrinks (and scrolls) once the rows no
    // longer fit.
    Column::new()
        .width(FILL)
        .flex(1.0)
        .child(Spacer::new().flex(1.0))
        .child(
            ScrollVertical::new(rows)
                .with_scroll_state(scroll.clone())
                .scrollbar(scrollbar(tokens))
                .width(FILL)
                .flex_shrink(1.0),
        )
}

fn rule(tokens: &Tokens) -> Rect {
    Rect::new(FILL, 1.0).background(tokens.hairline).flex(1.0)
}

fn day_divider(tokens: &Tokens, day: &str) -> Row {
    Row::new()
        .width(FILL)
        .spacing(12.0)
        .align_items(Alignment::Center)
        .child(rule(tokens))
        .child(text(TextRole::Control, tokens.text_muted, day))
        .child(rule(tokens))
}

fn new_messages(tokens: &Tokens) -> Row {
    Row::new()
        .class("new-messages")
        .width(FILL)
        .spacing(10.0)
        .align_items(Alignment::Center)
        .child(
            Rect::new(FILL, 1.0)
                .background(tokens.accent_line)
                .flex(1.0),
        )
        .child(text(
            TextRole::MicroStrong,
            tokens.accent,
            msg::chat_new_messages(),
        ))
}

fn system_line(tokens: &Tokens, line: &SystemLine) -> Row {
    let mut words = Row::new().spacing(4.0).align_items(Alignment::Center);
    for part in &line.parts {
        words = words.child(match part {
            SystemPart::Name(name) => text(TextRole::LabelStrong, tokens.text_secondary, name),
            SystemPart::Text(plain) => text(TextRole::Detail, tokens.text_muted, plain),
        });
    }
    Row::new()
        .class("system-line")
        .width(FILL)
        .spacing(GUTTER)
        .align_items(Alignment::Center)
        .child(
            Row::new()
                .size(AVATAR, 20.0)
                .align_items(Alignment::Center)
                .justify(Justify::Center)
                .child(icon(Icon::Ticket, 16.0, tokens.text_muted)),
        )
        .child(words)
        .child(fixed(TextRole::Micro, tokens.text_muted, &line.time))
}

/// The row at the top of a chat that has messages before its first.
fn load_older(tokens: &Tokens, model: &ShellModel) -> Row {
    let hover = tokens.row_hover.fill;
    Row::new().width(FILL).justify(Justify::Center).child(
        control(tokens)
            .id("chat-load-older")
            .height(28.0)
            .padding_horizontal(12.0)
            .align_items(Alignment::Center)
            .rounded(RADIUS_CHIP)
            .hover_fill(hover)
            .on_click(model.command(Command::LoadOlderMessages))
            .cell(0, 0)
            .child(text(
                TextRole::Control,
                tokens.text_secondary,
                msg::chat_load_older(),
            )),
    )
}

/// A message. `lit` marks the one a list of the header led to; one that
/// `came` after the chat was opened rises into its place. It is the row
/// `line` of the grid of the messages, where the keyboard enters it if it is
/// the `newest`, and what can be pressed in it stands
/// in that row behind it.
fn message(
    tokens: &Tokens,
    model: &ShellModel,
    entry: &Message,
    anchor: Option<&ElementRef>,
    (lit, came): (bool, bool),
    (line, newest): (usize, bool),
) -> Row {
    // The places in the row: the message is the first.
    let mut place = 0;
    let mut next = || {
        place += 1;
        (line, place)
    };
    let mut heading = Row::new()
        .spacing(8.0)
        .align_items(Alignment::Center)
        .child(text(TextRole::BodyStrong, tokens.text, &entry.author))
        .child(fixed(TextRole::Micro, tokens.text_muted, &entry.time));
    if entry.edited {
        heading = heading.child(
            fixed(TextRole::Micro, tokens.text_muted, msg::chat_edited())
                .id(format!("message-{}-edited", entry.id.0)),
        );
    }
    if entry.pinned {
        heading = heading.child(
            Row::new()
                .id(format!("message-{}-pinned", entry.id.0))
                .child(icon(Icon::Pin, 12.0, tokens.accent)),
        );
    }
    let mut body = Column::new().flex(1.0).spacing(3.0).child(heading);
    // A message that is only its files has no row for a text, and no gap
    // for one: its first file stands where the text would.
    let worded = !entry.text.trim().is_empty() || entry.attachments.is_empty();
    if worded {
        body = body.child(
            paragraph(TextRole::Body, tokens.text_body, &entry.text)
                .id(format!("message-text-{}", entry.id.0))
                .selectable(true)
                .selection_color(tokens.accent_line)
                .width(FILL),
        );
    }
    for (place, attachment) in entry.attachments.iter().enumerate() {
        let gap = if worded || place > 0 { FILE_GAP } else { 0.0 };
        body = body.child(Row::new().padding_top(gap).child(match attachment {
            Attachment::Image {
                id,
                name,
                size,
                picture,
                download,
            } => image_attachment(
                tokens,
                model,
                *id,
                (name, size),
                picture.as_ref(),
                *download,
                next(),
            ),
            Attachment::File {
                id,
                name,
                size,
                download,
                kind,
                can_show,
            } => Column::new().child(file_card(
                tokens,
                model,
                *id,
                (name, size),
                *download,
                (*kind, *can_show),
                (can_show.then(&mut next), next()),
            )),
        }));
    }
    if !entry.reactions.is_empty() {
        let mut reactions = Row::new().padding_top(5.0).spacing(6.0);
        for (index, reaction) in entry.reactions.iter().enumerate() {
            let (row, column) = next();
            reactions = reactions.child(
                reaction_chip(tokens, reaction)
                    .id(format!("message-{}-reaction-{index}", entry.id.0))
                    .on_click(model.command(Command::ToggleReaction {
                        message: entry.id,
                        index,
                    }))
                    .cell(row, column),
            );
        }
        body = body.child(reactions);
    }

    match entry.delivery {
        Delivery::Sent => {}
        // On its way: nothing to say, the message is only fainter.
        Delivery::Sending => {}
        Delivery::Failed => {
            // Why, where the party said so: "Not sent. This channel is
            // in slow mode. You can write again in 4 seconds."
            let said = if entry.failure.is_empty() {
                msg::chat_not_sent().to_owned()
            } else {
                msg::chat_not_sent_why(&entry.failure)
            };
            let (row, column) = next();
            body = body.child(
                Row::new()
                    .padding_top(2.0)
                    .spacing(8.0)
                    .align_items(Alignment::Center)
                    .child(icon(Icon::Warning, 13.0, tokens.danger_icon))
                    .child(
                        text(TextRole::Caption, tokens.danger_label, &said)
                            .id(format!("message-{}-failure", entry.id.0)),
                    )
                    .child(
                        control(tokens)
                            .id(format!("message-{}-retry", entry.id.0))
                            .on_click(model.command(Command::RetryMessage(entry.id)))
                            .cell(row, column)
                            .child(text(
                                TextRole::CaptionStrong,
                                tokens.accent_text,
                                msg::common_try_again(),
                            )),
                    ),
            );
        }
    }

    let row = Row::new()
        .width(FILL)
        .spacing(GUTTER)
        .child(avatar(tokens, &entry.avatar, AvatarLook::plain(AVATAR)))
        .child(body);
    let block = Column::new()
        .id(format!("message-{}", entry.id.0))
        .class("message")
        .width(FILL)
        .spacing(5.0)
        .has_menu(model, Command::OpenMessageMenu(entry.id));
    let mut block = readable(tokens, model, block)
        .cell(line, 0)
        .focus_entry(newest);
    if came {
        block = block.entering(tokens.motion, Enter::Row);
    }
    // What is on its way is dimmed, and brightens when it has arrived. The
    // dimming is on what the message holds and not on the message: the
    // motion a message comes in with ends at its full strength.
    let mut content = Column::new().width(FILL).spacing(5.0).follows_state();
    if entry.delivery == Delivery::Sending {
        block = block.class("sending");
        content = content.opacity(SENDING);
    }
    if entry.mentions_me {
        block = block.class("mentions-me");
    }
    if lit {
        block = block
            .class("highlighted")
            .background(tokens.row_selected.fill)
            .rounded(RADIUS_CONTROL);
    } else if entry.mentions_me {
        // A message that names the user stands out of the rest, in the
        // tint the user's own marks have.
        block = block
            .background(tokens.chip_mine.fill)
            .rounded(RADIUS_CONTROL);
    }
    if let Some(anchor) = anchor {
        block = block.ref_element(anchor.clone());
    }
    if let Some(reply) = &entry.reply_to {
        content = content.child(reply_reference(tokens, reply));
    }
    // Home and End are for the ends of the chat where a message has
    // nothing in it to go to.
    let line = Row::new()
        .key(format!("message-line-{}", entry.id.0))
        .width(FILL)
        .overflow_visible();
    let line = if place > 0 { grid_row(line) } else { line };
    line.child(block.child(content.child(row)))
}

fn reply_reference(tokens: &Tokens, reply: &ReplyReference) -> Row {
    Row::new()
        .class("reply-reference")
        .width(FILL)
        .padding_left(AVATAR + GUTTER)
        .spacing(6.0)
        .align_items(Alignment::Center)
        .child(icon(Icon::Reply, 14.0, tokens.text_muted))
        .child(avatar(tokens, &reply.avatar, AvatarLook::plain(16.0)))
        .child(text(
            TextRole::CaptionStrong,
            tokens.text_secondary,
            &reply.author,
        ))
        .child(excerpt(TextRole::Caption, tokens.text_muted, &reply.excerpt).flex(1.0))
}

/// A picture of a message: the picture in its frame, and under it what
/// the file is. A press on either saves the file to this device, as the
/// button of a file card does; while it is being saved a press stops that.
fn image_attachment(
    tokens: &Tokens,
    model: &ShellModel,
    id: u64,
    (name, size): (&str, &str),
    picture: Option<&Picture>,
    download: Transfer,
    (row, column): (usize, usize),
) -> Column {
    let (width, height) = IMAGE_PREVIEW;
    let (detail, press) = match download {
        Transfer::Idle => (size.to_owned(), Some(Command::DownloadAttachment(id))),
        Transfer::Running(percent) => (
            format!("{size} \u{b7} {}", msg::common_percent(percent)),
            Some(Command::CancelDownload(id)),
        ),
        Transfer::Done => (format!("{size} \u{b7} {}", msg::chat_file_here()), None),
        Transfer::Failed => (
            format!("{size} \u{b7} {}", msg::chat_file_not_saved()),
            Some(Command::DownloadAttachment(id)),
        ),
    };
    let frame = control(tokens)
        .id(format!("attachment-{id}"))
        .class("image-attachment")
        .size(width, height)
        .rounded(RADIUS_CONTROL)
        .background(tokens.card.fill)
        .border_inside(1.0, tokens.image_border)
        .clip();
    let frame = match &press {
        Some(command) => frame
            .on_click(model.command(command.clone()))
            .cell(row, column),
        // The file is here: nothing is left to press. The menu of the
        // message still opens over it.
        None => frame.focusable(false).cursor(CursorIcon::Default),
    };
    let called = if matches!(download, Transfer::Running(_)) {
        msg::control_stop_download(name)
    } else {
        msg::control_download(name)
    };
    let frame = match download {
        Transfer::Running(_) => frame.class("running"),
        Transfer::Done => frame.class("done"),
        Transfer::Failed => frame.class("failed"),
        Transfer::Idle => frame,
    };
    let frame = match picture {
        Some(picture) => frame.child(
            pictured(picture)
                .fit(PictureFit::Cover)
                .size_px(width, height),
        ),
        None => frame,
    }
    // Its name stands under it; what a press does is not said anywhere.
    .named_if(&called, press.is_some());
    // The line is as wide as the picture: a long name is cut to what the
    // size beside it leaves.
    Column::new().spacing(6.0).child(frame).child(
        Row::new()
            .id(format!("attachment-{id}-caption"))
            .width(width)
            .spacing(6.0)
            .align_items(Alignment::Center)
            .child(icon(file_icon(FileKind::Image), 14.0, tokens.text_muted))
            .child(file_name(
                TextRole::Control,
                tokens.text_secondary,
                name,
                format!("attachment-{id}-name"),
            ))
            .child(
                fixed(TextRole::Caption, tokens.text_muted, &detail)
                    .id(format!("attachment-{id}-detail")),
            ),
    )
}

/// The sign of a file, by what the file is. The message list and the
/// composer draw the same sign for the same file: what a file is, is said
/// in one place ([`FileKind::of`]), and which sign that gets, here.
pub(crate) const fn file_icon(kind: FileKind) -> Icon {
    match kind {
        FileKind::Image => Icon::Image,
        FileKind::Audio => Icon::FileAudio,
        FileKind::Video => Icon::FileVideo,
        FileKind::Code => Icon::FileCode,
        FileKind::Archive => Icon::FileArchive,
        FileKind::Text => Icon::FileText,
        FileKind::Other => Icon::File,
    }
}

/// A file of a message: what it is, and the button that saves it to this
/// device, which shows how far that got. An image that is not shown by
/// itself (`can_show`) has "Show image" beside its size: a press fetches
/// that one picture and draws it in the place of the card.
fn file_card(
    tokens: &Tokens,
    model: &ShellModel,
    id: u64,
    (name, size): (&str, &str),
    download: Transfer,
    (kind, can_show): (FileKind, bool),
    (show, save): (Option<(usize, usize)>, (usize, usize)),
) -> Row {
    let button = |glyph: Icon, color| {
        icon_button(
            tokens,
            glyph,
            18.0,
            color,
            (32.0, 32.0),
            RADIUS_CHIP,
            tokens.tile.fill,
        )
        .id(format!("attachment-{id}-download"))
        .cell(save.0, save.1)
    };
    let (detail, action): (String, Element) = match download {
        Transfer::Idle => (
            size.to_owned(),
            button(Icon::Download, tokens.text_secondary)
                .on_click(model.command(Command::DownloadAttachment(id)))
                .named(&msg::control_download(name)),
        ),
        // A press stops it.
        Transfer::Running(percent) => (
            format!("{size} \u{b7} {}", msg::common_percent(percent)),
            button(Icon::Close, tokens.text_secondary)
                .class("running")
                .on_click(model.command(Command::CancelDownload(id)))
                .named(&msg::control_stop_download(name)),
        ),
        // Only a sign that it is here; the line says so too.
        Transfer::Done => (
            format!("{size} \u{b7} {}", msg::chat_file_here()),
            button(Icon::Check, tokens.accent)
                .class("done")
                .focusable(false)
                .cursor(CursorIcon::Default)
                .into(),
        ),
        Transfer::Failed => (
            format!("{size} \u{b7} {}", msg::chat_file_not_saved()),
            button(Icon::Retry, tokens.danger_icon)
                .class("failed")
                .on_click(model.command(Command::DownloadAttachment(id)))
                .named(&msg::control_download(name)),
        ),
    };
    let mut about = Row::new()
        .spacing(8.0)
        .align_items(Alignment::Center)
        .child(
            text(TextRole::Caption, tokens.text_muted, &detail)
                .id(format!("attachment-{id}-detail")),
        );
    if let Some((row, column)) = show.filter(|_| can_show) {
        about = about.child(
            control(tokens)
                .cell(row, column)
                .on_click(model.command(Command::ShowImage(id)))
                .child(
                    text(
                        TextRole::CaptionStrong,
                        tokens.accent_text,
                        msg::chat_show_image(),
                    )
                    .id(format!("attachment-{id}-show")),
                ),
        );
    }
    surfaced!(
        Row::new()
            .id(format!("attachment-{id}"))
            .class("file-attachment")
            .width(FILE_CARD)
            .padding(8.0)
            .spacing(10.0)
            .align_items(Alignment::Center),
        tokens.card
    )
    .child(
        Row::new()
            .id(format!("attachment-{id}-icon"))
            .class(kind.slug())
            .size(36.0, 36.0)
            .align_items(Alignment::Center)
            .justify(Justify::Center)
            .rounded(RADIUS_CHIP)
            .background(tokens.tile.fill)
            .child(icon(file_icon(kind), 18.0, tokens.text)),
    )
    .child(
        Column::new()
            .flex(1.0)
            .spacing(1.0)
            .child(Row::new().width(FILL).child(file_name(
                TextRole::Label,
                tokens.text,
                name,
                format!("attachment-{id}-name"),
            )))
            .child(about),
    )
    .child(action)
}

/// A reaction: its emoji and how many reacted with it. The user's own is
/// lit.
fn reaction_chip(tokens: &Tokens, reaction: &Reaction) -> Button {
    let (surface, count_color) = if reaction.mine {
        (tokens.chip_mine, tokens.text)
    } else {
        (tokens.chip, tokens.text_secondary)
    };
    let chip = surfaced!(
        control(tokens)
            .switched(reaction.mine)
            .class("reaction")
            .height(26.0)
            .padding_custom(Padding::new().right(8.0).left(7.0))
            .spacing(6.0)
            .align_items(Alignment::Center),
        surface
    )
    .child(text(TextRole::Label, tokens.text, &reaction.emoji))
    .child(text(
        TextRole::CaptionStrong,
        count_color,
        &reaction.count.to_string(),
    ));
    if reaction.mine {
        chip.class("mine")
    } else {
        chip
    }
}

/// "Add reaction": closes the menu and opens the emoji picker for a
/// reaction to the message, with any emoji.
fn add_reaction_row(tokens: &Tokens, model: &ShellModel, message: MessageId) -> Button {
    let picker = model.clone();
    menu_row(
        tokens,
        model,
        ("message-menu-react", Icon::Emoji, msg::message_menu_react()),
        Command::CloseMenus,
        false,
    )
    .on_click(move |_: MouseEvent| picker.open_reaction_picker(message))
}

/// The menu of a message: answer it, react, copy it, and for those who
/// may: change it, pin it, delete it.
pub(crate) fn message_menu(
    tokens: &Tokens,
    model: &ShellModel,
    chat: &Chat,
    entry: &Message,
) -> Stack {
    let id = entry.id;
    let mut rows = Column::new()
        .width(FILL)
        .padding(MENU_PADDING)
        .menu_arrows()
        .child(menu_row(
            tokens,
            model,
            ("message-menu-reply", Icon::Reply, msg::message_menu_reply()),
            Command::ReplyTo(id),
            false,
        ))
        .child(menu_row(
            tokens,
            model,
            (
                "message-menu-thumbs-up",
                Icon::ThumbsUp,
                msg::message_menu_thumbs_up(),
            ),
            Command::React {
                message: id,
                emoji: Reaction::THUMBS_UP.to_owned(),
            },
            false,
        ))
        .child(menu_row(
            tokens,
            model,
            ("message-menu-fire", Icon::Fire, msg::message_menu_fire()),
            Command::React {
                message: id,
                emoji: Reaction::FIRE.to_owned(),
            },
            false,
        ))
        .child(add_reaction_row(tokens, model, id))
        .child(menu_row(
            tokens,
            model,
            ("message-menu-copy", Icon::Copy, msg::message_menu_copy()),
            Command::CopyMessage(id),
            false,
        ));
    let mut height = MENU_PADDING * 2.0 + MENU_ROW * 5.0;
    if entry.mine {
        rows = rows.child(menu_row(
            tokens,
            model,
            ("message-menu-edit", Icon::Edit, msg::message_menu_edit()),
            Command::EditMessage(id),
            false,
        ));
        height += MENU_ROW;
    }
    if chat.can_moderate {
        let label = if entry.pinned {
            msg::message_menu_unpin()
        } else {
            msg::message_menu_pin()
        };
        rows = rows.child(menu_row(
            tokens,
            model,
            ("message-menu-pin", Icon::Pin, label),
            Command::TogglePin(id),
            false,
        ));
        height += MENU_ROW;
    }
    if entry.mine || chat.can_moderate {
        rows = rows
            .child(
                Row::new()
                    .width(FILL)
                    .height(MENU_RULE)
                    .padding_custom(Padding::new().top(4.0).right(4.0).left(4.0))
                    .child(Rect::new(FILL, 1.0).background(tokens.hairline)),
            )
            .child(menu_row(
                tokens,
                model,
                (
                    "message-menu-delete",
                    Icon::Trash,
                    msg::message_menu_delete(),
                ),
                Command::AskDeleteMessage(id),
                true,
            ));
        height += MENU_RULE + MENU_ROW;
    }
    // A popup is measured without a height limit, so the glass needs its
    // height spelled out.
    glass(&tokens.menu, rows)
        .id("message-menu")
        .width(MENU_WIDTH)
        .height(height)
}

/// Who is typing, under the messages. The line is there only while
/// someone is, so a chat nobody types in loses no height to it.
pub(crate) fn typing_line(tokens: &Tokens, line: &str) -> Row {
    Row::new()
        .width(FILL)
        .height(TYPING_LINE)
        .padding_horizontal(22.0)
        .align_items(Alignment::Center)
        .child(text(TextRole::Caption, tokens.text_muted, line).id("chat-typing"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_gets_the_sign_of_what_it_is() {
        // The chip of the composer and the card of a message both ask
        // here: an image has the picture sign, never the one of code.
        for name in ["shot.png", "photo.jpg", "dance.gif", "sticker.webp"] {
            assert_eq!(file_icon(FileKind::of(name, "")), Icon::Image, "{name}");
        }
        assert_eq!(file_icon(FileKind::of("main.rs", "")), Icon::FileCode);
        assert_eq!(file_icon(FileKind::of("pack.zip", "")), Icon::FileArchive);
        assert_eq!(file_icon(FileKind::of("notes.txt", "")), Icon::FileText);
        assert_eq!(file_icon(FileKind::of("voice.opus", "")), Icon::FileAudio);
        assert_eq!(file_icon(FileKind::of("clip.mp4", "")), Icon::FileVideo);
        assert_eq!(file_icon(FileKind::of("notes.bin", "")), Icon::File);
    }
}
