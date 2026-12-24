//! The chats of the fixture.

use super::{
    ATTACHMENT_CAPTURE, ATTACHMENT_SCOREBOARD, CHANNEL_CLIPS, CHANNEL_GENERAL, CHANNEL_OFF_TOPIC,
    MESSAGE_SARA, Pictures,
};
use crate::{
    model::{
        Attachment, Avatar, Chat, ChatItem, Delivery, FileKind, Message, MessageId, Reaction,
        ReplyReference, SystemLine, SystemPart, TextChannel, Transfer, UserId,
    },
    msg,
};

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

pub(super) fn clips(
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
pub(super) fn other(channel: &TextChannel) -> Chat {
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
