//! Fixture data of the chats: the one the design draws, the short ones of
//! the other channels, and one whose messages hold links.

use super::{
    ATTACHMENT_CAPTURE, ATTACHMENT_SCOREBOARD, CHANNEL_CLIPS, CHANNEL_GENERAL, CHANNEL_OFF_TOPIC,
    MESSAGE_SARA, Pictures, glass_shell,
};
use crate::{
    model::{
        Attachment, Avatar, Chat, ChatItem, Delivery, FileKind, Message, MessageId, Reaction,
        ReplyReference, ShellState, SystemLine, SystemPart, TextChannel, Transfer, UserId,
    },
    msg,
};

/// The party with a chat of links: an address and nothing else, one within
/// a text, one that is longer than the panel is wide, two in one message,
/// letters of other scripts, and messages that are not in the party yet.
pub fn glass_links(pictures: &Pictures) -> ShellState {
    /// The authors in turn, and what they say.
    const SAID: [(&str, &str); 7] = [
        (
            "ivan",
            "https://example.org/?id=1&host=https%3A%2F%2Fexample.org%2Fserver",
        ),
        (
            "Maks",
            "The rules of the evening are at https://example.org/rules, read them before you join.",
        ),
        (
            "Sara",
            "The whole recording: https://media.example.org/recordings/night-shift/evening/\
             capture-1440p60-av1-with-the-sound-of-the-room.mkv?token=0123456789abcdef0123456789abcdef&\
             start=01h12m44s&end=01h58m03s&title=The%20last%20round%20of%20the%20evening#comments \
             (it takes a while to load)",
        ),
        (
            "Maya",
            "Either (https://example.org/a_(b)) or http://example.net:8080/maps?floor=2, not *both* of them.",
        ),
        (
            "Nadia",
            "\u{1f44d} https://ru.example.org/wiki/\u{413}\u{43e}\u{43b}\u{43e}\u{441} \
             \u{2013} \u{441}\u{43c}. \u{440}\u{430}\u{437}\u{434}\u{435}\u{43b} 2",
        ),
        ("tuxick", "On its way: https://example.org/sending"),
        ("tuxick", "Not taken: https://example.org/failed"),
    ];
    let mut state = glass_shell(pictures);
    let mut messages: Vec<Message> = (1..)
        .zip(SAID)
        .map(|(id, (author, text))| message(id, author, &Avatar::monogram(author), "21:20", text))
        .collect();
    if let [.., sending, failed] = messages.as_mut_slice() {
        sending.delivery = Delivery::Sending;
        failed.delivery = Delivery::Failed;
    }
    state.chat.items = messages.into_iter().map(ChatItem::from).collect();
    state
}

/// Who writes in the chats of the fixture, by the number the member has in
/// the party.
fn author_of(name: &str) -> UserId {
    let known = ["tuxick", "IceTroll", "Sara", "ivan", "Maks", "Maya"];
    let place = known.iter().position(|member| *member == name);
    UserId(place.map_or(0, |place| place as u64 + 1))
}

fn message(id: u64, author: &str, avatar: &Avatar, time: &str, text: &str) -> Message {
    Message {
        id: MessageId(id),
        author_id: author_of(author),
        author: author.to_owned(),
        avatar: avatar.clone(),
        time: time.to_owned(),
        text: text.to_owned(),
        reply_to: None,
        attachments: Vec::new(),
        reactions: Vec::new(),
        // The user of the fixture is tuxick.
        mine: author == "tuxick",
        edited: false,
        pinned: false,
        delivery: Delivery::Sent,
        failure: String::new(),
        mentions_me: false,
    }
}

pub(super) fn clips_chat(
    pictures: &Pictures,
    ice_troll: &Avatar,
    ivan: &Avatar,
    sara: &Avatar,
    maks: &Avatar,
    maya: &Avatar,
) -> Chat {
    let scoreboard = "Final scoreboard from last night. The 1v3 at the end still makes no sense.";
    let items = vec![
        ChatItem::DayDivider(msg::day_today().to_owned()),
        ChatItem::from(Message {
            pinned: true,
            attachments: vec![Attachment::Image {
                id: ATTACHMENT_SCOREBOARD,
                name: "scoreboard-final.png".to_owned(),
                size: "1.4 MB".to_owned(),
                picture: pictures.load("graphite-scoreboard.png"),
                download: Transfer::Idle,
            }],
            ..message(1, "IceTroll", ice_troll, "18:41", scoreboard)
        }),
        ChatItem::from(Message {
            reply_to: Some(ReplyReference {
                message: Some(MessageId(1)),
                author: "IceTroll".to_owned(),
                avatar: ice_troll.clone(),
                excerpt: scoreboard.to_owned(),
            }),
            pinned: true,
            attachments: vec![Attachment::File {
                id: ATTACHMENT_CAPTURE,
                name: "capture-1440p60-av1.json".to_owned(),
                size: "4.2 KB".to_owned(),
                download: Transfer::Idle,
                kind: FileKind::Code,
                can_show: false,
            }],
            ..message(
                2,
                "ivan",
                ivan,
                "18:43",
                "Recorded the whole thing. These are the capture settings I used for 1440p at 60 fps.",
            )
        }),
        ChatItem::from(Message {
            reactions: vec![
                Reaction {
                    emoji: Reaction::THUMBS_UP.to_owned(),
                    count: 4,
                    mine: true,
                },
                Reaction {
                    emoji: Reaction::FIRE.to_owned(),
                    count: 2,
                    mine: false,
                },
            ],
            ..message(
                MESSAGE_SARA.0,
                "Sara",
                sara,
                "18:44",
                "Pinned both so they do not get buried. Keep them coming.",
            )
        }),
        ChatItem::System(SystemLine {
            // The messages took the numbers around it.
            id: MessageId(900),
            parts: vec![
                SystemPart::Name("Nadia".to_owned()),
                SystemPart::Text(" joined with a join code from ".to_owned()),
                SystemPart::Name("Sara".to_owned()),
            ],
            time: "19:02".to_owned(),
        }),
        ChatItem::NewMessages,
        ChatItem::from(message(
            4,
            "Maks",
            maks,
            "21:14",
            "Welcome, Nadia. Voice is in General whenever you want to drop in.",
        )),
        ChatItem::from(message(
            5,
            "Maya",
            maya,
            "21:16",
            "Adding the map callouts here too, so everything lives in one place.",
        )),
    ];
    Chat {
        // The user owns the party: every message is theirs to pin or
        // delete.
        can_moderate: true,
        has_older: true,
        ..Chat::new(
            CHANNEL_CLIPS,
            "clips-and-links",
            "Clips, screenshots and links worth keeping.",
            items,
        )
    }
}

/// The chats of the channels the design does not draw: short, so that
/// selecting a channel visibly changes the chat panel.
pub(super) fn other_chat(channel: &TextChannel) -> Chat {
    let (topic, line) = match channel.id {
        CHANNEL_GENERAL => (
            "Everything that has no better place.",
            "Server restart went fine, everyone is back.",
        ),
        CHANNEL_OFF_TOPIC => (
            "Anything goes, within reason.",
            "Who left the kettle on again?",
        ),
        _ => ("", "Nothing here yet."),
    };
    Chat {
        can_moderate: true,
        ..Chat::new(
            channel.id,
            &channel.name,
            topic,
            vec![
                ChatItem::DayDivider(msg::day_today().to_owned()),
                ChatItem::from(message(
                    100 + channel.id.0,
                    "Sara",
                    &Avatar::monogram("Sara"),
                    "17:20",
                    line,
                )),
            ],
        )
    }
}
