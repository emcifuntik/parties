//! The chat on the phone: states of it, and what of it is in view.

use lurq::{app::window::SafeAreaInsets, layout::quad::QuadContent};
use parties_ui::{
    fixtures::{self, CHANNEL_CLIPS, Pictures},
    model::{
        Attachment, Avatar, Chat, ChatItem, Delivery, FileKind, Message, MessageId, Reaction,
        ReplyReference, ShellState, SystemLine, SystemPart, Transfer, UserId,
    },
};

use super::{
    looks::{ids, safe_area},
    phone::Phone,
};

/// A message that says its number. Every third is of several lines.
pub fn message(id: u64) -> Message {
    let more = if id.is_multiple_of(3) {
        " It goes on for a while, so that it is higher than the ones around it are.".repeat(2)
    } else {
        String::new()
    };
    Message {
        id: MessageId(id),
        author_id: UserId(2),
        author: "IceTroll".to_owned(),
        avatar: Avatar::monogram("I"),
        time: "18:41".to_owned(),
        text: format!("This is message {id}.{more}"),
        reply_to: None,
        attachments: Vec::new(),
        reactions: Vec::new(),
        mine: false,
        edited: false,
        pinned: false,
        delivery: Delivery::Sent,
        failure: String::new(),
        mentions_me: false,
    }
}

/// The line the party writes when somebody joins.
pub fn join(id: u64) -> ChatItem {
    ChatItem::System(SystemLine {
        id: MessageId(id),
        parts: vec![
            SystemPart::Name(format!("Guest{id}")),
            SystemPart::Text(" joined".to_owned()),
        ],
        time: "18:41".to_owned(),
    })
}

/// An image that did not come yet.
pub fn image(id: u64) -> Attachment {
    Attachment::Image {
        id,
        name: format!("shot-{id}.png"),
        size: "1.4 MB".to_owned(),
        picture: None,
        download: Transfer::Idle,
    }
}

/// The party of the fixture with these items in its chat.
pub fn chat_of(items: Vec<ChatItem>) -> ShellState {
    let mut state = fixtures::glass_shell(&Pictures::none());
    state.draft.clear();
    state.chat = Chat {
        can_moderate: true,
        ..Chat::new(CHANNEL_CLIPS, "clips-and-links", "", items)
    };
    state
}

/// The same with the messages from the one with the first number to the last.
pub fn messages(first: u64, last: u64) -> ShellState {
    chat_of(items(first, last))
}

pub fn items(first: u64, last: u64) -> Vec<ChatItem> {
    (first..=last).map(|id| message(id).into()).collect()
}

/// The page of the channel of `state`, opened from the list of the channels.
pub fn open_at(state: ShellState, size: (u32, u32)) -> Phone {
    let mut phone = Phone::sized(state, size, safe_area(size));
    enter(&mut phone);
    phone
}

pub fn open(state: ShellState) -> Phone {
    open_at(state, super::phone::SIZE)
}

/// Goes from any tab to the channel that is selected.
pub fn enter(phone: &mut Phone) {
    phone.press("phone-tab-chat");
    let channel = phone.window.model.selected_channel();
    phone.press(&format!("phone-chat-{}", channel.0));
    assert!(phone.exists("phone-chat-panel"), "no page of the channel");
    phone.sent();
}

/// The keyboard of a window of `size`, as high as such a phone has it.
pub fn keyboard(size: (u32, u32)) -> SafeAreaInsets {
    let safe = safe_area(size);
    let height = if size.0 < size.1 { 257.0 } else { 160.0 };
    SafeAreaInsets {
        bottom: safe.bottom + height,
        keyboard: height,
        ..safe
    }
}

/// The messages in view, whole or not, from the first to the last.
pub fn in_view(phone: &mut Phone) -> Vec<u64> {
    let (_, top, _, height) = phone.bounds("phone-messages");
    let mut found = built(phone);
    found.retain(|id| {
        let (_, y, _, row) = phone.bounds(&format!("message-{id}"));
        y < top + height && y + row > top
    });
    found
}

/// The messages that are built.
pub fn built(phone: &Phone) -> Vec<u64> {
    let number = |id: String| id["message-".len()..].parse().ok();
    ids(phone, "message-")
        .into_iter()
        .filter_map(number)
        .collect()
}

/// The number of each line that is painted in the place of the messages,
/// with the upper edge of its text.
pub fn painted(phone: &mut Phone) -> Vec<(u64, f32)> {
    // Before anything is asked for: that builds what changed since.
    let quads = phone.window.tree.painted_quads();
    let (_, top, _, height) = phone.bounds("phone-messages");
    let lines = quads.iter().filter_map(|quad| {
        let QuadContent::Text { text, .. } = &quad.content else {
            return None;
        };
        let is_in_view = quad.y + quad.height > top && quad.y < top + height;
        let number = text
            .strip_prefix("Guest")
            .or_else(|| text.strip_prefix("This is message "))?;
        let digits = number.split(|letter: char| !letter.is_ascii_digit()).next();
        let number = digits?.parse().ok()?;
        is_in_view.then_some((number, quad.y))
    });
    lines.collect()
}

/// Nothing in view moves by a pixel in the frames after `change`, and none of
/// them is empty.
pub fn holds_still(phone: &mut Phone, change: impl FnOnce(&mut ShellState)) {
    let before = painted(phone);
    // One that is whole, and was not the first: that may be cut.
    let (line, place) = before[1];
    phone.begin(change);
    for frame in 0..8 {
        let now = painted(phone);
        let found = now.iter().find(|(number, _)| *number == line);
        let Some((_, y)) = found else {
            panic!("frame {frame}: no {line} in {now:?}");
        };
        assert!((y - place).abs() < 1.0, "frame {frame}: {}", y - place);
        phone.window.pass();
    }
    phone.settle();
    let now = painted(phone);
    assert!(
        now.iter()
            .any(|(number, y)| *number == line && (y - place).abs() < 1.0),
        "in the end: {now:?}"
    );
}

/// How far the end of the message is over the lower edge of the messages.
pub fn over_the_end(phone: &mut Phone, id: u64) -> f32 {
    let (_, top, _, height) = phone.bounds("phone-messages");
    let (_, y, _, row) = phone.bounds(&format!("message-{id}"));
    top + height - (y + row)
}

/// One message of each kind there is, and the lines between them. The numbers
/// say which: see the constants.
pub fn kinds() -> ShellState {
    let answer = |message| ReplyReference {
        message,
        author: "Sara".to_owned(),
        avatar: Avatar::monogram("S"),
        excerpt: "Pinned both so they do not get buried.".to_owned(),
    };
    let file = |id, name: &str, download, can_show| Attachment::File {
        id,
        name: name.to_owned(),
        size: "4.2 KB".to_owned(),
        download,
        kind: FileKind::of(name, ""),
        can_show,
    };
    let reaction = |emoji: &str, count, mine| Reaction {
        emoji: emoji.to_owned(),
        count,
        mine,
    };
    let mut state = chat_of(vec![
        ChatItem::DayDivider("Today".to_owned()),
        ChatItem::from(Message {
            edited: true,
            pinned: true,
            ..message(MARKED)
        }),
        ChatItem::from(Message {
            reply_to: Some(answer(Some(MessageId(MARKED)))),
            ..message(ANSWER)
        }),
        ChatItem::from(Message {
            reply_to: Some(answer(None)),
            ..message(ANSWER_TO_NONE)
        }),
        ChatItem::System(SystemLine {
            id: MessageId(JOINED),
            parts: vec![
                SystemPart::Name("Nadia".to_owned()),
                SystemPart::Text(" joined with a join code from ".to_owned()),
                SystemPart::Name("Sara".to_owned()),
            ],
            time: "19:02".to_owned(),
        }),
        ChatItem::NewMessages,
        ChatItem::from(Message {
            text: String::new(),
            attachments: vec![image(71), image(72)],
            ..message(IMAGES)
        }),
        ChatItem::from(Message {
            attachments: vec![
                file(81, "capture-1440p60-av1.json", Transfer::Idle, false),
                file(82, "clip.mp4", Transfer::Running(40), false),
                file(83, "notes.txt", Transfer::Done, false),
                file(84, "pack.zip", Transfer::Failed, false),
                file(85, "map.png", Transfer::Idle, true),
            ],
            ..message(FILES)
        }),
        ChatItem::from(Message {
            reactions: vec![
                reaction(Reaction::THUMBS_UP, 4, true),
                reaction(Reaction::FIRE, 2, false),
            ],
            ..message(REACTED)
        }),
        ChatItem::from(Message {
            mentions_me: true,
            ..message(NAMES_ME)
        }),
        ChatItem::from(Message {
            mine: true,
            delivery: Delivery::Sending,
            ..message(SENDING)
        }),
        ChatItem::from(Message {
            mine: true,
            delivery: Delivery::Failed,
            failure: "This channel is in slow mode.".to_owned(),
            ..message(FAILED)
        }),
    ]);
    state.chat.has_older = true;
    state
}

pub const MARKED: u64 = 1;
pub const ANSWER: u64 = 2;
pub const ANSWER_TO_NONE: u64 = 4;
pub const JOINED: u64 = 5;
pub const IMAGES: u64 = 7;
pub const FILES: u64 = 8;
pub const REACTED: u64 = 10;
pub const NAMES_ME: u64 = 11;
pub const SENDING: u64 = 13;
pub const FAILED: u64 = 14;
