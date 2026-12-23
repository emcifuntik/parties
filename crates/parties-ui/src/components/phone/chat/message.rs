//! One line of a chat: a message with all that is in it, a day, what the
//! party wrote itself.

use std::sync::Arc;

use lurq::{
    app::{component::Component, ctx::Ctx, events::LongPressEvent, window::WindowHandle},
    components::{Button, Column, Rect, Row},
    core::ElementRef,
    layout::{Alignment, layout_kind::Justify},
    node::{Element, dimension::Dimension, padding::Padding},
};

use super::{
    attachments::{CARD, FRAME, attachment},
    messages::Shared,
};
use crate::{
    commands::Command,
    components::{
        avatar::{AvatarLook, avatar},
        control::{HasMenu, Said, control},
        icon::{Icon, icon},
        message_facts::{SENDING, is_worded, not_sent, system_words},
        phone::{
            frame::{GAP, MARGIN, TARGET},
            navigation::Navigation,
            rows::rests,
        },
        surface::{FILL, surfaced},
        tokens,
    },
    model::{Attachment, ChannelId, Delivery, Message, Reaction, ReplyReference, SystemLine},
    msg,
    theme::{
        Animated, Enter, Surface, TextRole, Tokens,
        tokens::{RADIUS_CHIP, RADIUS_CONTROL},
        typography::{excerpt, fixed, paragraph, text},
    },
};

/// The picture of who wrote a message.
const PICTURE: f32 = 36.0;
/// What a message reaches past what is in it on every side, for the tint
/// behind it. The other lines keep as much free.
const REACH: f32 = 4.0;
/// From the edge of the panel to the words of a line.
const WORDS: f32 = REACH + PICTURE + MARGIN;
/// Space between two lines.
const BETWEEN: f32 = 18.0;
/// Space over the first.
const OVER_FIRST: f32 = 12.0;
/// Height of a day, and of the line over the new messages.
const DIVIDER: f32 = 24.0;
/// Height of the line of the message that is answered.
const ANSWER: f32 = 24.0;
/// Height of a reaction.
const CHIP: f32 = 32.0;

/// What stands on a line.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Line {
    /// The space over the first line.
    Top,
    /// The button that brings the messages before the first.
    Older,
    Day(String),
    New,
    System(SystemLine),
    /// A message, and whether something led to it.
    Message(Arc<Message>, bool),
}

impl Line {
    /// About how high it is on a phone, for a list that did not build it.
    /// Each line is guessed from itself: a guess that went by the others
    /// would move every line over the view when one of them is measured.
    pub(super) fn guessed_height(&self) -> f32 {
        const TEXT: f32 = 21.0;
        const DETAIL: f32 = 20.0;
        /// The letters a line of text holds.
        const LETTERS: usize = 40;
        let lines_of = |text: &str| -> usize {
            let lines = text.lines();
            lines.map(|line| line.chars().count() / LETTERS + 1).sum()
        };
        let own = match self {
            Self::Top => return OVER_FIRST - REACH,
            Self::Older => TARGET,
            Self::Day(_) | Self::New => DIVIDER,
            Self::System(line) => DETAIL * lines_of(&system_words(line)) as f32,
            Self::Message(entry, _) => {
                let files = entry.attachments.iter().map(|file| match file {
                    Attachment::Image { .. } => FRAME.1,
                    Attachment::File { .. } => CARD,
                });
                let files: f32 = files.map(|height| height + REACH).sum();
                let rows = [
                    entry.reply_to.is_some(),
                    !entry.reactions.is_empty(),
                    entry.delivery == Delivery::Failed,
                ];
                let rows = rows.into_iter().filter(|is_there| *is_there).count();
                TEXT * (lines_of(&entry.text) + 1) as f32 + files + TARGET * rows as f32
            }
        };
        own + BETWEEN
    }
}

#[derive(Clone, PartialEq)]
pub(super) struct ChatLineProps {
    pub(super) navigation: Navigation,
    pub(super) channel: ChannelId,
    pub(super) key: String,
    pub(super) line: Line,
    /// Only [`Line::Top`] is over it.
    pub(super) is_first: bool,
    /// The party is lost: the line can be read and nothing in it pressed.
    pub(super) is_lost: bool,
    pub(super) shared: Arc<Shared>,
}

pub(super) struct ChatLine {
    /// It came while the chat was looked at, and moves into its place. Said
    /// once: a line that is scrolled out and back is made anew.
    comes: bool,
    key: String,
    place: ElementRef,
    shared: Arc<Shared>,
}

impl Component for ChatLine {
    type Props = ChatLineProps;

    fn create(ctx: &mut Ctx) -> Self {
        let place = ctx.element_ref();
        // How high it is moves the others, or the view with them. That is
        // done before anybody sees the frame.
        place.observe_rect_before_paint(|_| ());
        let props = ctx.props::<ChatLineProps>();
        Self {
            comes: match &props.line {
                Line::Message(entry, _) => props.shared.came(entry.id),
                _ => false,
            },
            key: props.key.clone(),
            place,
            shared: Arc::clone(&props.shared),
        }
    }

    fn render(&self, ctx: &mut Ctx) -> impl Into<Element> {
        let tokens = tokens(ctx);
        let window = ctx.window();
        let props = ctx.props::<ChatLineProps>().clone();
        let row = Column::new().width(FILL).ref_element(self.place.clone());
        let line: Element = match &props.line {
            Line::Top => return row.height(OVER_FIRST - REACH),
            Line::Older => older(&tokens, &props.navigation).into(),
            Line::Day(day) => divider(&tokens, day, false).into(),
            Line::New => divider(&tokens, msg::chat_new_messages(), true)
                .id("phone-new-messages")
                .into(),
            Line::System(line) => system_line(&tokens, line).into(),
            Line::Message(entry, lit) => {
                let message = message(&tokens, &window, &props, entry, *lit);
                if self.comes {
                    message.entering(tokens.motion, Enter::Row).into()
                } else {
                    message.into()
                }
            }
        };
        let over = match props.line {
            Line::Older => OVER_FIRST - REACH,
            _ if props.is_first => 0.0,
            _ => BETWEEN - 2.0 * REACH,
        };
        let own = if matches!(props.line, Line::Message(..)) {
            0.0
        } else {
            REACH
        };
        row.padding_custom(
            Padding::new()
                .top(over + own)
                .right(GAP)
                .bottom(own)
                .left(GAP),
        )
        .inert(props.is_lost)
        .child(line)
    }

    fn after_layout(&self) {
        if self.place.is_attached() {
            let height = self.place.height();
            self.shared.heights.laid_out(&self.key, height);
        }
    }
}

fn older(tokens: &Tokens, navigation: &Navigation) -> Row {
    let button = control(tokens)
        .id("phone-load-older")
        .height(TARGET)
        .padding_horizontal(MARGIN)
        .align_items(Alignment::Center)
        .on_click(navigation.model().command(Command::LoadOlderMessages))
        .child(text(TextRole::Control, tokens.text, msg::chat_load_older()));
    let surface = Surface {
        radius: RADIUS_CONTROL,
        ..tokens.control
    };
    Row::new()
        .width(FILL)
        .justify(Justify::Center)
        .child(surfaced!(button, surface))
}

/// Words in the middle of a line across the chat: a day, or, on the accent,
/// where the new messages begin.
fn divider(tokens: &Tokens, words: &str, is_new: bool) -> Row {
    let (line, color) = if is_new {
        (tokens.accent_line, tokens.accent)
    } else {
        (tokens.hairline, tokens.text_muted)
    };
    let rule = || Rect::new(FILL, 1.0).background(line).flex(1.0);
    Row::new()
        .width(FILL)
        .height(DIVIDER)
        .spacing(MARGIN)
        .align_items(Alignment::Center)
        .child(rule())
        .child(text(TextRole::Caption, color, words))
        .child(rule())
}

fn system_line(tokens: &Tokens, line: &SystemLine) -> Column {
    let words = paragraph(TextRole::Detail, tokens.text_muted, &system_words(line)).width(FILL);
    Column::new()
        .class("system-line")
        .width(FILL)
        .padding_custom(Padding::new().right(REACH).left(WORDS))
        .child(words)
}

fn message(
    tokens: &Tokens,
    window: &WindowHandle,
    props: &ChatLineProps,
    entry: &Message,
    lit: bool,
) -> Column {
    let (navigation, model) = (&props.navigation, props.navigation.model());
    let id = entry.id.0;
    let card = Command::ToggleProfileCard(entry.author_id);
    let picture = control(tokens)
        .id(format!("message-{id}-picture"))
        .size(TARGET, TARGET)
        .align_items(Alignment::Center)
        .justify(Justify::Center)
        .rounded(TARGET / 2.0)
        .called(&entry.author)
        .on_click(model.command(card))
        .child(avatar(tokens, &entry.avatar, AvatarLook::plain(PICTURE)));
    let content = Row::new()
        .width(FILL)
        // The button is wider than the picture in the middle of it.
        .spacing(MARGIN - REACH)
        .padding_right(REACH)
        .follows_state()
        .child(picture)
        .child(words(tokens, props, entry));

    let rest = rests(model, window, Command::OpenMessageMenu(entry.id));
    let away = navigation.clone();
    let mut block = Column::new()
        .id(format!("message-{id}"))
        .class("message")
        .width(FILL)
        .rounded(RADIUS_CONTROL)
        .press_fill(tokens.row_hover.fill)
        .has_menu(model, Command::OpenMessageMenu(entry.id))
        .on_long_press(move |event: LongPressEvent| {
            away.put_keyboard_away();
            rest(event);
        })
        .tab_index(0)
        .focusable(true)
        .focus_on_press(false)
        .ringed(tokens.focus_ring);
    if lit {
        block = block
            .class("highlighted")
            .background(tokens.row_selected.fill);
    } else if entry.mentions_me {
        block = block.class("mentions-me").background(tokens.chip_mine.fill);
    }
    // What is on its way is fainter. That is on what the message holds: the
    // motion it comes in with ends at its full strength.
    if entry.delivery == Delivery::Sending {
        block.class("sending").child(content.opacity(SENDING))
    } else {
        block.child(content.opacity(1.0))
    }
}

/// All of a message beside the picture.
fn words(tokens: &Tokens, props: &ChatLineProps, entry: &Message) -> Column {
    let (navigation, model) = (&props.navigation, props.navigation.model());
    let id = entry.id.0;
    let mut words = Column::new()
        .flex(1.0)
        .spacing(2.0)
        .padding_vertical(REACH)
        .child(heading(tokens, navigation, entry));
    if let Some(reply) = &entry.reply_to {
        words = words.child(answered(tokens, props, id, reply));
    }
    if is_worded(entry) {
        words = words.child(
            paragraph(TextRole::Body, tokens.text_body, &entry.text)
                .id(format!("message-{id}-text"))
                .width(FILL),
        );
    }
    for file in &entry.attachments {
        let file = attachment(tokens, navigation, (props.channel, entry.id), file);
        words = words.child(Column::new().width(FILL).padding_top(REACH).child(file));
    }
    if !entry.reactions.is_empty() {
        let mut chips = Row::new().width(FILL).wrap().spacing(6.0);
        for (index, reaction) in entry.reactions.iter().enumerate() {
            let toggle = Command::ToggleReaction {
                message: entry.id,
                index,
            };
            chips = chips.child(
                chip(tokens, reaction)
                    .id(format!("message-{id}-reaction-{index}"))
                    .on_click(model.command(toggle)),
            );
        }
        words = words.child(chips);
    }
    match not_sent(entry) {
        Some(why) => words.child(failure(tokens, navigation, entry, &why)),
        None => words,
    }
}

/// Who wrote a message and when, and the marks it has. The name is another
/// place to tap for the sheet of its author, beside the picture, which is as
/// large as a finger needs it.
fn heading(tokens: &Tokens, navigation: &Navigation, entry: &Message) -> Row {
    let id = entry.id.0;
    let card = Command::ToggleProfileCard(entry.author_id);
    let mut heading = Row::new()
        .width(FILL)
        .spacing(GAP)
        .align_items(Alignment::Center)
        .child(
            Row::new()
                .id(format!("message-{id}-author"))
                .flex_shrink(1.0)
                .on_click(navigation.model().command(card))
                .child(text(TextRole::BodyStrong, tokens.text, &entry.author)),
        )
        .child(fixed(TextRole::Micro, tokens.text_muted, &entry.time));
    if entry.edited {
        let edited = fixed(TextRole::Micro, tokens.text_muted, msg::chat_edited());
        heading = heading.child(edited.id(format!("message-{id}-edited")));
    }
    if entry.pinned {
        let pin = Row::new().id(format!("message-{id}-pinned"));
        heading = heading.child(pin.child(icon(Icon::Pin, 14.0, tokens.text_muted)));
    }
    heading
}

/// The message that is answered, which a tap leads to while it is there.
fn answered(tokens: &Tokens, props: &ChatLineProps, id: u64, reply: &ReplyReference) -> Element {
    let line = Row::new()
        .width(FILL)
        .height(ANSWER)
        .spacing(GAP)
        .align_items(Alignment::Center)
        .child(Rect::new(2.0, FILL).background(tokens.accent_line))
        .child(
            // However long the name is, some of what was said is there.
            text(
                TextRole::CaptionStrong,
                tokens.text_secondary,
                &reply.author,
            )
            .max_width(Dimension::Pct(50.0)),
        )
        .child(excerpt(TextRole::Caption, tokens.text_muted, &reply.excerpt).flex(1.0));
    let id = format!("message-{id}-answers");
    let Some(message) = reply.message else {
        return line.id(id).into();
    };
    let shared = Arc::clone(&props.shared);
    control(tokens)
        .id(id)
        .width(FILL)
        .height(TARGET)
        .align_items(Alignment::Center)
        .on_click(props.navigation.on_press(move |navigation| {
            shared.leads();
            let there = Command::JumpToMessage(message);
            navigation.model().dispatch(there);
        }))
        .child(line)
        .into()
}

/// A reaction: its emoji and how many reacted with it. The user's own is
/// lit.
fn chip(tokens: &Tokens, reaction: &Reaction) -> Button {
    let (surface, color) = if reaction.mine {
        (tokens.chip_mine, tokens.text)
    } else {
        (tokens.chip, tokens.text_secondary)
    };
    let chip = Row::new()
        .height(CHIP)
        .min_width(TARGET)
        .padding_horizontal(10.0)
        .spacing(6.0)
        .align_items(Alignment::Center)
        .justify(Justify::Center);
    let surface = Surface {
        radius: RADIUS_CHIP,
        ..surface
    };
    let count = reaction.count.to_string();
    let chip = surfaced!(chip, surface)
        .child(fixed(TextRole::Control, tokens.text, &reaction.emoji))
        .child(fixed(TextRole::Caption, color, &count));
    control(tokens)
        .switched(reaction.mine)
        .class("reaction")
        .height(TARGET)
        .align_items(Alignment::Center)
        .child(chip)
}

/// Why the message was not sent, and the way to send it again.
fn failure(tokens: &Tokens, navigation: &Navigation, entry: &Message, why: &str) -> Row {
    let id = entry.id.0;
    let retry = control(tokens)
        .id(format!("message-{id}-retry"))
        .height(TARGET)
        .min_width(TARGET)
        .align_items(Alignment::Center)
        .on_click(navigation.model().command(Command::RetryMessage(entry.id)))
        .child(fixed(
            TextRole::CaptionStrong,
            tokens.accent_text,
            msg::common_try_again(),
        ));
    Row::new()
        .width(FILL)
        .spacing(GAP)
        .align_items(Alignment::Center)
        .child(icon(Icon::Warning, 16.0, tokens.danger_icon))
        .child(
            paragraph(TextRole::Caption, tokens.danger_label, why)
                .id(format!("message-{id}-failure"))
                .flex(1.0),
        )
        .child(retry)
}
