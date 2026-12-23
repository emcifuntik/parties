//! Chat (`docs/architecture/03-protocol-v2.md` sections 5.4, 5.6 and 7):
//! messages, mentions, slow mode, reactions, pins, read markers, typing,
//! uploads and their limits, history in pages, search, and retention by
//! the clock.

mod common;

use common::{Client, Harness, SECOND, code, comparable};
use parties_perm::{ChannelId, Permissions, Timestamp};
use parties_proto::bytes::Bytes;
use parties_proto::ids::{AttachmentId, MessageId, TimeSortableId};
use parties_proto::limits::MAX_BULK_FRAME_LEN;
use parties_proto::prost::Message as _;
use parties_proto::v2::{self, StatusCode, client_frame::Body, event, response::Payload};
use parties_server::audit::{AuditAction, AuditTarget};
use parties_server::world::RETENTION_FIELD;

const HOUR: u64 = 60 * 60 * SECOND;
const DAY: u64 = 24 * HOUR;
const MIB: u64 = 1024 * 1024;
const THUMBS_UP: &str = "\u{1F44D}";
const PARTY: &str = "\u{1F389}";

struct Chat {
    h: Harness,
    owner: Client,
    ada: Client,
    bob: Client,
    general: ChannelId,
}

/// A server with three members and its first text channel.
fn chat() -> Chat {
    let (mut h, owner) = Harness::open();
    let ada = h.join(2, "Ada");
    let bob = h.join(3, "Bob");
    let general = h.channel("general");
    Chat {
        h,
        owner,
        ada,
        bob,
        general,
    }
}

fn say(channel: ChannelId, text: &str) -> Body {
    Body::SendMessage(v2::SendMessage {
        channel_id: channel.0,
        text: text.to_owned(),
        ..Default::default()
    })
}

fn last_event(h: &Harness, client: Client) -> event::Body {
    h.mirror(client)
        .events
        .last()
        .expect("an event")
        .body
        .clone()
        .expect("a body")
}

fn audit_len(h: &Harness) -> u64 {
    h.world.storage().audit_len().expect("audit log")
}

fn settings(h: &mut Harness, owner: Client, change: impl FnOnce(&mut v2::UpdateServerSettings)) {
    let mut update = v2::UpdateServerSettings {
        base_revision: h.durable().settings.revision,
        ..Default::default()
    };
    change(&mut update);
    h.ok(owner, Body::UpdateServerSettings(update));
}

fn react(message: u64, emoji: &str) -> Body {
    Body::AddReaction(v2::AddReaction {
        message_id: message,
        emoji: emoji.to_owned(),
    })
}

fn unreact(message: u64, emoji: &str, of: u64) -> Body {
    Body::RemoveReaction(v2::RemoveReaction {
        message_id: message,
        emoji: emoji.to_owned(),
        user_id: of,
    })
}

/// The unread marker of a channel in the snapshot a client would get now.
fn marker(h: &Harness, client: Client, channel: ChannelId) -> Option<v2::ReadState> {
    h.world
        .snapshot(client.session)
        .expect("a snapshot")
        .read_states
        .into_iter()
        .find(|state| state.channel_id == channel.0)
}

fn begin_upload(channel: ChannelId, name: &str, size: u64) -> Body {
    Body::BeginUpload(v2::BeginUpload {
        channel_id: channel.0,
        name: name.to_owned(),
        size,
        media_type: "text/plain".to_owned(),
        sha512: Bytes::from(vec![7; 64]),
        ..Default::default()
    })
}

/// Announces an upload and returns its token.
fn announce(h: &mut Harness, client: Client, channel: ChannelId, size: u64) -> [u8; 16] {
    match h.ok(client, begin_upload(channel, "file.bin", size)) {
        Some(Payload::BeginUpload(result)) => {
            <[u8; 16]>::try_from(&result.token[..]).expect("a token of 16 bytes")
        }
        other => panic!("BeginUpload answers with a token, not {other:?}"),
    }
}

// ----------------------------------------------------------------------
// Messages
// ----------------------------------------------------------------------

#[test]
fn a_message_is_sent_edited_and_deleted() {
    let mut c = chat();
    let everyone = [c.owner, c.ada, c.bob];
    let marks = everyone.map(|client| c.h.mark(client));
    let sent = c.h.send(c.ada, c.general, "hello\n  world  ");
    assert_eq!(sent.text, "hello\n  world  ", "the text is kept as sent");
    assert_eq!(sent.author_id, c.ada.user.0);
    assert_eq!(sent.channel_id, c.general.0);
    assert_eq!(
        TimeSortableId::from_raw(sent.id).expect("an id").unix_ms(),
        c.h.now.0,
        "the id says when the message was sent"
    );
    for (client, mark) in everyone.into_iter().zip(marks) {
        assert_eq!(c.h.mirror(client).kinds_since(mark), ["MessageCreated"]);
        assert_eq!(
            last_event(&c.h, client),
            event::Body::MessageCreated(v2::MessageCreated {
                message: Some(sent.clone())
            }),
            "the event carries the message the author was answered with"
        );
    }

    // Only the author edits, whatever anyone else holds.
    let edit = |text: &str| {
        Body::EditMessage(v2::EditMessage {
            message_id: sent.id,
            text: text.to_owned(),
            mentions: None,
        })
    };
    for other in [c.bob, c.owner] {
        let status =
            c.h.refused(other, edit("mine now"), StatusCode::PermissionDenied);
        assert_eq!(status.missing_permissions, 0, "no permission would help");
    }
    c.h.advance(5 * SECOND);
    let mark = c.h.mark(c.bob);
    let edited = match c.h.ok(c.ada, edit("hello again")) {
        Some(Payload::EditMessage(result)) => result.message.expect("the message"),
        other => panic!("not a message: {other:?}"),
    };
    assert_eq!(
        (edited.id, edited.text.as_str(), edited.edited_at_ms),
        (sent.id, "hello again", c.h.now.0)
    );
    assert_eq!(c.h.mirror(c.bob).kinds_since(mark), ["MessageUpdated"]);
    assert_eq!(
        last_event(&c.h, c.bob),
        event::Body::MessageUpdated(v2::MessageUpdated {
            channel_id: c.general.0,
            message_id: sent.id,
            edit: Some(v2::MessageEdit {
                text: "hello again".to_owned(),
                mentions: Some(v2::Mentions::default()),
                edited_at_ms: c.h.now.0,
            }),
            pinned: None,
        })
    );
    // An edit that changes nothing tells nobody.
    let mark = c.h.mark(c.bob);
    c.h.ok(c.ada, edit("hello again"));
    assert!(c.h.mirror(c.bob).kinds_since(mark).is_empty());
    assert_eq!(
        comparable(c.h.history(c.bob, c.general).pop().expect("the newest")),
        comparable(edited)
    );

    // A reply shows the start of what it answers.
    let reply = c.h.send_with(
        c.bob,
        v2::SendMessage {
            channel_id: c.general.0,
            text: "a reply".to_owned(),
            reply_to_id: sent.id,
            ..Default::default()
        },
    );
    assert_eq!(
        reply.reply_to,
        Some(v2::ReplyReference {
            message_id: sent.id,
            author_id: c.ada.user.0,
            excerpt: "hello again".to_owned(),
            deleted: false,
            has_attachments: false,
        })
    );

    // Deleting: one's own, or with `ManageMessages` anyone's.
    let delete = |message: u64| {
        Body::DeleteMessage(v2::DeleteMessage {
            message_id: message,
        })
    };
    let status =
        c.h.refused(c.bob, delete(sent.id), StatusCode::PermissionDenied);
    assert_eq!(
        status.missing_permissions,
        Permissions::MANAGE_MESSAGES.bits()
    );
    let entries = audit_len(&c.h);
    let mark = c.h.mark(c.owner);
    c.h.ok(c.ada, delete(sent.id));
    assert_eq!(c.h.mirror(c.owner).kinds_since(mark), ["MessageDeleted"]);
    assert_eq!(
        audit_len(&c.h),
        entries,
        "deleting one's own message is not an audit entry"
    );
    c.h.refused(c.ada, delete(sent.id), StatusCode::NotFound);
    let history = c.h.history(c.owner, c.general);
    assert!(history.iter().all(|message| message.id != sent.id));
    assert_eq!(
        history.last().expect("the reply").reply_to,
        Some(v2::ReplyReference {
            message_id: sent.id,
            deleted: true,
            ..Default::default()
        }),
        "the only trace of a deleted message"
    );

    let response =
        c.h.request_with_reason(c.owner, delete(reply.id), "off topic");
    assert_eq!(code(&response), StatusCode::Ok);
    let entry = &c.h.world.storage().audit_log(1).expect("audit log")[0];
    assert_eq!(entry.action, AuditAction::MessageDeleted);
    assert_eq!(entry.target, AuditTarget::Message(MessageId(reply.id)));
    assert_eq!(entry.actor, Some(c.owner.user));
    assert_eq!(entry.reason, "off topic");
    assert!(
        entry
            .changes
            .iter()
            .any(|change| change.field == "author_id" && change.after == c.bob.user.0.to_string())
    );
    c.h.check();
    c.h.check_chat();
}

#[test]
fn the_text_of_a_message_is_bounded_and_a_message_says_something() {
    let mut c = chat();
    for text in ["", "  \n\t ", "a nul\0byte"] {
        let status =
            c.h.refused(c.ada, say(c.general, text), StatusCode::Invalid);
        assert!(status.message.starts_with("text:"), "{}", status.message);
    }
    c.h.ok(c.ada, say(c.general, &"x".repeat(4000)));
    c.h.refused(
        c.ada,
        say(c.general, &"x".repeat(4001)),
        StatusCode::Invalid,
    );
    // A character is a character, however many bytes it takes.
    c.h.ok(c.ada, say(c.general, &"\u{e9}".repeat(4000)));

    // The server's own limit, and its ceiling.
    settings(&mut c.h, c.owner, |update| {
        update.max_message_chars = Some(10);
    });
    assert_eq!(c.h.mirror(c.ada).settings.max_message_chars, 10);
    let short = c.h.send(c.ada, c.general, "ten chars!");
    c.h.refused(c.ada, say(c.general, "eleven char"), StatusCode::Invalid);
    c.h.refused(
        c.ada,
        Body::EditMessage(v2::EditMessage {
            message_id: short.id,
            text: "eleven char".to_owned(),
            mentions: None,
        }),
        StatusCode::Invalid,
    );
    let base_revision = c.h.durable().settings.revision;
    c.h.refused(
        c.owner,
        Body::UpdateServerSettings(v2::UpdateServerSettings {
            base_revision,
            max_message_chars: Some(8001),
            ..Default::default()
        }),
        StatusCode::Invalid,
    );

    // A category has no chat; a voice channel has one.
    let category =
        c.h.create_channel(c.owner, v2::ChannelKind::Category, "Area", None);
    c.h.refused(c.ada, say(category, "hello"), StatusCode::Invalid);
    let voice = c.h.channel("General");
    c.h.send(c.ada, voice, "in voice");

    // A message that is only a file says something too.
    let file = c.h.upload(c.ada, c.general, "a.txt", 5);
    let message = c.h.send_with(
        c.ada,
        v2::SendMessage {
            channel_id: c.general.0,
            attachment_ids: vec![file.id],
            ..Default::default()
        },
    );
    assert_eq!(message.text, "");
    assert_eq!(message.attachments, [file]);
    // Its text cannot be edited away either: it still has its file.
    c.h.ok(
        c.ada,
        Body::EditMessage(v2::EditMessage {
            message_id: message.id,
            text: String::new(),
            mentions: None,
        }),
    );
    c.h.check();
    c.h.check_chat();
}

#[test]
fn who_a_message_notifies_is_what_its_lists_say() {
    let mut c = chat();
    let quiet = c.h.create_role(c.owner, "Quiet", Permissions::EMPTY);
    let loud = c.h.create_role(c.owner, "Loud", Permissions::EMPTY);
    let base_revision = c.h.durable().roles[&loud].revision;
    c.h.ok(
        c.owner,
        Body::UpdateRole(v2::UpdateRole {
            role_id: loud.0,
            base_revision,
            mentionable: Some(true),
            ..Default::default()
        }),
    );
    c.h.assign(c.owner, c.bob, loud);
    let everyone_role = c.h.everyone();
    let mentions = |c: &Chat, client: Client| {
        marker(&c.h, client, c.general).map_or(0, |state| state.mention_count)
    };
    let with = |mentions: v2::Mentions| v2::SendMessage {
        channel_id: 0,
        text: "look".to_owned(),
        mentions: Some(mentions),
        ..Default::default()
    };
    let general = c.general.0;
    let at_general = move |mut message: v2::SendMessage| {
        message.channel_id = general;
        message
    };

    // The text is never parsed: writing a name notifies nobody.
    c.h.send(c.ada, c.general, "@everyone <@1> look at this");
    assert_eq!(
        [c.owner, c.ada, c.bob].map(|client| mentions(&c, client)),
        [0, 0, 0]
    );

    // Names that name nobody are dropped, and a name counts once.
    let message = c.h.send_with(
        c.ada,
        at_general(with(v2::Mentions {
            user_ids: vec![c.bob.user.0, 4242, c.bob.user.0],
            role_ids: vec![loud.0, 999],
            everyone: false,
        })),
    );
    assert_eq!(
        message.mentions,
        Some(v2::Mentions {
            user_ids: vec![c.bob.user.0],
            role_ids: vec![loud.0],
            everyone: false,
        })
    );
    assert_eq!(
        [c.owner, c.ada, c.bob].map(|client| mentions(&c, client)),
        [0, 0, 1],
        "by name and through a role: one message, one mention"
    );

    // Everyone, and a role that is not mentionable, need `MentionEveryone`.
    for wide in [
        v2::Mentions {
            everyone: true,
            ..Default::default()
        },
        v2::Mentions {
            role_ids: vec![quiet.0],
            ..Default::default()
        },
        v2::Mentions {
            role_ids: vec![everyone_role.0],
            ..Default::default()
        },
    ] {
        let status = c.h.refused(
            c.ada,
            Body::SendMessage(at_general(with(wide))),
            StatusCode::PermissionDenied,
        );
        assert_eq!(
            status.missing_permissions,
            Permissions::MENTION_EVERYONE.bits()
        );
    }
    c.h.send_with(
        c.owner,
        at_general(with(v2::Mentions {
            everyone: true,
            ..Default::default()
        })),
    );
    assert_eq!(
        [c.owner, c.ada, c.bob].map(|client| mentions(&c, client)),
        [1, 1, 2]
    );

    // More names than a message can carry.
    c.h.refused(
        c.ada,
        Body::SendMessage(at_general(with(v2::Mentions {
            user_ids: (1..=51).collect(),
            ..Default::default()
        }))),
        StatusCode::Invalid,
    );

    // A mention an edit adds is shown and does not count.
    let mark = c.h.mark(c.owner);
    c.h.ok(
        c.ada,
        Body::EditMessage(v2::EditMessage {
            message_id: message.id,
            text: "look again".to_owned(),
            mentions: Some(v2::Mentions {
                user_ids: vec![c.owner.user.0],
                ..Default::default()
            }),
        }),
    );
    let event::Body::MessageUpdated(updated) = last_event(&c.h, c.owner) else {
        panic!("a message update");
    };
    assert_eq!(c.h.mirror(c.owner).kinds_since(mark), ["MessageUpdated"]);
    assert_eq!(
        updated.edit.and_then(|edit| edit.mentions),
        Some(v2::Mentions {
            user_ids: vec![c.owner.user.0],
            ..Default::default()
        })
    );
    assert_eq!(
        [c.owner, c.ada, c.bob].map(|client| mentions(&c, client)),
        [1, 1, 2]
    );

    // Reading on clears the count.
    c.h.ok(
        c.bob,
        Body::AckRead(v2::AckRead {
            channel_id: c.general.0,
            message_id: u64::MAX,
        }),
    );
    assert_eq!(mentions(&c, c.bob), 0);
    c.h.check();
    c.h.check_chat();
}

#[test]
fn slow_mode_makes_a_member_wait_and_says_how_long() {
    let mut c = chat();
    let base_revision = c.h.revision(c.general);
    c.h.ok(
        c.owner,
        Body::UpdateChannel(v2::UpdateChannel {
            channel_id: c.general.0,
            base_revision,
            slow_mode_seconds: Some(10),
            ..Default::default()
        }),
    );
    c.h.send(c.ada, c.general, "one");
    c.h.advance(3 * SECOND);
    let status =
        c.h.refused(c.ada, say(c.general, "two"), StatusCode::RateLimited);
    assert_eq!(status.retry_after_ms, 7000);
    // It counts per member, and per channel.
    c.h.send(c.bob, c.general, "Bob is not Ada");
    let voice = c.h.channel("General");
    c.h.send(c.ada, voice, "another channel");
    c.h.advance(7 * SECOND - 1);
    let status =
        c.h.refused(c.ada, say(c.general, "two"), StatusCode::RateLimited);
    assert_eq!(status.retry_after_ms, 1);
    c.h.advance(1);
    c.h.send(c.ada, c.general, "two");

    // `BypassSlowMode`: the owner holds everything, a role can grant it.
    c.h.send(c.owner, c.general, "a");
    c.h.send(c.owner, c.general, "b");
    let fast =
        c.h.create_role(c.owner, "Fast", Permissions::BYPASS_SLOW_MODE);
    c.h.assign(c.owner, c.ada, fast);
    c.h.send(c.ada, c.general, "three");
    c.h.send(c.ada, c.general, "four");

    // A new text channel starts with the server's default; a voice channel
    // does not, and a value that is asked for wins.
    settings(&mut c.h, c.owner, |update| {
        update.default_slow_mode_seconds = Some(30);
    });
    let slow =
        c.h.create_channel(c.owner, v2::ChannelKind::Text, "slow", None);
    let voice =
        c.h.create_channel(c.owner, v2::ChannelKind::Voice, "talk", None);
    c.h.ok(
        c.owner,
        Body::CreateChannel(v2::CreateChannel {
            kind: v2::ChannelKind::Text as i32,
            name: "brisk".to_owned(),
            slow_mode_seconds: 5,
            ..Default::default()
        }),
    );
    let brisk = c.h.channel("brisk");
    let seconds = |c: &Chat, channel: ChannelId| c.h.durable().channels[&channel].slow_mode_seconds;
    assert_eq!(
        (seconds(&c, slow), seconds(&c, voice), seconds(&c, brisk)),
        (30, 0, 5)
    );
    let base_revision = c.h.durable().settings.revision;
    c.h.refused(
        c.owner,
        Body::UpdateServerSettings(v2::UpdateServerSettings {
            base_revision,
            default_slow_mode_seconds: Some(6 * 60 * 60 + 1),
            ..Default::default()
        }),
        StatusCode::Invalid,
    );
    c.h.check();
    c.h.check_chat();
}

// ----------------------------------------------------------------------
// Reactions and pins
// ----------------------------------------------------------------------

#[test]
fn reactions_are_one_per_member_and_emoji() {
    let mut c = chat();
    let message = c.h.send(c.ada, c.general, "react to this");
    let reaction = |user: Client, emoji: &str, added: bool, count: u32| {
        event::Body::ReactionChanged(v2::ReactionChanged {
            channel_id: message.channel_id,
            message_id: message.id,
            emoji: emoji.to_owned(),
            user_id: user.user.0,
            added,
            count,
        })
    };

    let mark = c.h.mark(c.ada);
    c.h.ok(c.owner, react(message.id, THUMBS_UP));
    assert_eq!(
        last_event(&c.h, c.ada),
        reaction(c.owner, THUMBS_UP, true, 1)
    );
    // Reacting twice changes nothing.
    c.h.ok(c.owner, react(message.id, THUMBS_UP));
    assert_eq!(c.h.mirror(c.ada).kinds_since(mark), ["ReactionChanged"]);
    c.h.ok(c.bob, react(message.id, THUMBS_UP));
    assert_eq!(last_event(&c.h, c.ada), reaction(c.bob, THUMBS_UP, true, 2));
    c.h.ok(c.bob, react(message.id, PARTY));

    // Text is not an emoji.
    for text in ["abc", "", "\u{1F44D} yes"] {
        c.h.refused(c.ada, react(message.id, text), StatusCode::Invalid);
    }

    // Everyone reads the same reactions, with their own mark.
    let (owner, ada, bob) = (c.owner, c.ada, c.bob);
    let read = |c: &mut Chat, client: Client| {
        c.h.history(client, c.general)
            .pop()
            .expect("the message")
            .reactions
            .into_iter()
            .map(|reaction| (reaction.emoji, reaction.count, reaction.me))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        read(&mut c, owner),
        [
            (THUMBS_UP.to_owned(), 2, true),
            (PARTY.to_owned(), 1, false)
        ]
    );
    assert_eq!(
        read(&mut c, ada),
        [
            (THUMBS_UP.to_owned(), 2, false),
            (PARTY.to_owned(), 1, false)
        ]
    );

    // Taking back: one's own, or with `ManageMessages` someone else's.
    let status = c.h.refused(
        c.bob,
        unreact(message.id, THUMBS_UP, c.owner.user.0),
        StatusCode::PermissionDenied,
    );
    assert_eq!(
        status.missing_permissions,
        Permissions::MANAGE_MESSAGES.bits()
    );
    c.h.ok(c.bob, unreact(message.id, THUMBS_UP, 0));
    assert_eq!(
        last_event(&c.h, c.ada),
        reaction(c.bob, THUMBS_UP, false, 1)
    );
    let mark = c.h.mark(c.ada);
    c.h.ok(c.bob, unreact(message.id, THUMBS_UP, 0));
    assert!(
        c.h.mirror(c.ada).kinds_since(mark).is_empty(),
        "nothing to take back"
    );
    c.h.ok(c.owner, unreact(message.id, PARTY, c.bob.user.0));
    assert_eq!(last_event(&c.h, c.ada), reaction(c.bob, PARTY, false, 0));
    assert_eq!(read(&mut c, bob), [(THUMBS_UP.to_owned(), 1, false)]);

    // An emoji the message does not have yet needs `AddReactions`; one it
    // has can be joined by whoever may write.
    let everyone = c.h.everyone();
    c.h.overwrite_role(
        c.owner,
        c.general,
        everyone,
        Permissions::EMPTY,
        Permissions::ADD_REACTIONS,
    );
    let status = c.h.refused(
        c.ada,
        react(message.id, PARTY),
        StatusCode::PermissionDenied,
    );
    assert_eq!(
        status.missing_permissions,
        Permissions::ADD_REACTIONS.bits()
    );
    c.h.ok(c.ada, react(message.id, THUMBS_UP));
    // A member who can only read cannot react at all.
    let until = Timestamp(c.h.now.0 + 60 * SECOND);
    let (result, outcome) = c.h.world.set_timeout(c.bob.user, Some(until), "", c.h.now);
    result.expect("timed out");
    c.h.absorb(outcome);
    c.h.refused(
        c.bob,
        react(message.id, THUMBS_UP),
        StatusCode::PermissionDenied,
    );
    c.h.check();
    c.h.check_chat();
}

#[test]
fn a_message_holds_twenty_different_emoji() {
    let mut c = chat();
    let message = c.h.send(c.ada, c.general, "popular");
    let emoji = |index: u32| {
        char::from_u32(0x1F600 + index)
            .expect("an emoji")
            .to_string()
    };
    for index in 0..20 {
        c.h.ok(c.owner, react(message.id, &emoji(index)));
    }
    c.h.refused(
        c.owner,
        react(message.id, &emoji(20)),
        StatusCode::LimitExceeded,
    );
    // One that is there can still be joined.
    c.h.ok(c.ada, react(message.id, &emoji(7)));
    let read = c.h.history(c.bob, c.general).pop().expect("the message");
    assert_eq!(read.reactions.len(), 20);
    assert_eq!(
        read.reactions
            .iter()
            .map(|reaction| reaction.emoji.clone())
            .collect::<Vec<_>>(),
        (0..20).map(emoji).collect::<Vec<_>>(),
        "in the order they were first used"
    );
    c.h.check_chat();
}

#[test]
fn a_channel_holds_fifty_pins() {
    let mut c = chat();
    let pin = |message: u64| {
        Body::PinMessage(v2::PinMessage {
            message_id: message,
        })
    };
    let unpin = |message: u64| {
        Body::UnpinMessage(v2::UnpinMessage {
            message_id: message,
        })
    };
    let messages: Vec<u64> = (0..51)
        .map(|index| c.h.send(c.ada, c.general, &format!("message {index}")).id)
        .collect();

    let status =
        c.h.refused(c.ada, pin(messages[0]), StatusCode::PermissionDenied);
    assert_eq!(status.missing_permissions, Permissions::PIN_MESSAGES.bits());

    let mark = c.h.mark(c.ada);
    let response =
        c.h.request_with_reason(c.owner, pin(messages[0]), "worth keeping");
    assert_eq!(code(&response), StatusCode::Ok);
    assert_eq!(
        last_event(&c.h, c.ada),
        event::Body::MessageUpdated(v2::MessageUpdated {
            channel_id: c.general.0,
            message_id: messages[0],
            edit: None,
            pinned: Some(true),
        })
    );
    let entry = &c.h.world.storage().audit_log(1).expect("audit log")[0];
    assert_eq!(
        (entry.action, entry.reason.as_str()),
        (AuditAction::MessagePinned, "worth keeping")
    );
    // Pinning what is pinned changes nothing and logs nothing.
    let entries = audit_len(&c.h);
    c.h.ok(c.owner, pin(messages[0]));
    assert_eq!(c.h.mirror(c.ada).kinds_since(mark), ["MessageUpdated"]);
    assert_eq!(audit_len(&c.h), entries);

    for message in &messages[1..50] {
        c.h.ok(c.owner, pin(*message));
    }
    c.h.refused(c.owner, pin(messages[50]), StatusCode::LimitExceeded);
    let Payload::FetchPins(pins) = c.h.page(
        c.bob,
        Body::FetchPins(v2::FetchPins {
            channel_id: c.general.0,
        }),
    ) else {
        panic!("a page of pins");
    };
    assert_eq!(
        pins.messages
            .iter()
            .map(|message| message.id)
            .collect::<Vec<_>>(),
        messages[..50].iter().rev().copied().collect::<Vec<_>>(),
        "all of them, newest first"
    );
    assert!(pins.messages.iter().all(|message| message.pinned));

    // A pin that is removed makes room; pins count per channel.
    c.h.ok(c.owner, unpin(messages[3]));
    c.h.ok(c.owner, pin(messages[50]));
    let voice = c.h.channel("General");
    let elsewhere = c.h.send(c.ada, voice, "in another channel");
    c.h.ok(c.owner, pin(elsewhere.id));
    // A deleted message is no pin.
    c.h.ok(
        c.owner,
        Body::DeleteMessage(v2::DeleteMessage {
            message_id: messages[0],
        }),
    );
    c.h.ok(c.owner, pin(messages[3]));
    c.h.check();
    c.h.check_chat();
}

// ----------------------------------------------------------------------
// Read markers and typing
// ----------------------------------------------------------------------

#[test]
fn a_read_marker_moves_forward_and_stops_at_the_newest_message() {
    let mut c = chat();
    let ack = |channel: ChannelId, message: u64| {
        Body::AckRead(v2::AckRead {
            channel_id: channel.0,
            message_id: message,
        })
    };
    let voice = c.h.channel("General");
    assert_eq!(
        marker(&c.h, c.ada, voice),
        None,
        "no message and no marker: nothing to say about the channel"
    );
    let joined = marker(&c.h, c.ada, c.general).expect("the join messages are there");
    assert_eq!(joined.last_read_id, 0);

    let first = c.h.send(c.owner, c.general, "one");
    let second = c.h.send(c.owner, c.general, "two");
    let third = c.h.send(c.owner, c.general, "three");
    let read = |c: &Chat| {
        let state = marker(&c.h, c.ada, c.general).expect("a marker");
        (state.last_read_id, state.last_message_id)
    };
    assert_eq!(read(&c), (0, third.id));

    let mark = c.h.mark(c.owner);
    c.h.ok(c.ada, ack(c.general, second.id));
    assert_eq!(read(&c), (second.id, third.id));
    c.h.ok(c.ada, ack(c.general, first.id));
    assert_eq!(read(&c), (second.id, third.id), "a marker never moves back");
    c.h.ok(c.ada, ack(c.general, u64::MAX));
    assert_eq!(read(&c), (third.id, third.id), "and not past the newest");
    assert!(
        c.h.mirror(c.owner).kinds_since(mark).is_empty(),
        "a marker is the member's own business"
    );
    // The marker belongs to the member, not to the session.
    let again = c.h.join(2, "Ada");
    assert_eq!(
        marker(&c.h, again, c.general).map(|state| state.last_read_id),
        Some(third.id)
    );
    assert_eq!(
        marker(&c.h, c.bob, c.general).map(|s| s.last_read_id),
        Some(0)
    );

    // An empty chat has nothing to acknowledge.
    c.h.ok(c.ada, ack(voice, 12345));
    assert_eq!(marker(&c.h, c.ada, voice), None);
    c.h.send(c.bob, voice, "now it has");
    assert!(marker(&c.h, c.ada, voice).is_some());

    // The newest message of a channel is the newest one that is there.
    c.h.ok(
        c.owner,
        Body::DeleteMessage(v2::DeleteMessage {
            message_id: third.id,
        }),
    );
    assert_eq!(read(&c), (third.id, second.id));

    // Markers survive a restart.
    let mut h = c.h.restart();
    let ada = h.join(2, "Ada");
    assert_eq!(
        marker(&h, ada, c.general).map(|state| (state.last_read_id, state.last_message_id)),
        Some((third.id, second.id))
    );
    h.check();
}

#[test]
fn typing_is_told_to_the_others_who_see_the_channel() {
    let mut c = chat();
    let second_session = c.h.join(2, "Ada");
    let marks = [c.owner, c.ada, c.bob, second_session].map(|client| c.h.mark(client));
    c.h.ok(
        c.ada,
        Body::Typing(v2::Typing {
            channel_id: c.general.0,
        }),
    );
    let told: Vec<Vec<&str>> = [c.owner, c.ada, c.bob, second_session]
        .into_iter()
        .zip(marks)
        .map(|(client, mark)| c.h.mirror(client).kinds_since(mark))
        .collect();
    assert_eq!(
        told,
        [
            vec!["TypingStarted"],
            vec![],
            vec!["TypingStarted"],
            vec!["TypingStarted"]
        ],
        "everyone but the session that types"
    );
    assert_eq!(
        last_event(&c.h, c.bob),
        event::Body::TypingStarted(v2::TypingStarted {
            channel_id: c.general.0,
            user_id: c.ada.user.0,
        })
    );
    // Whoever may not write does not type.
    let everyone = c.h.everyone();
    c.h.overwrite_role(
        c.owner,
        c.general,
        everyone,
        Permissions::EMPTY,
        Permissions::SEND_MESSAGES,
    );
    c.h.refused(
        c.ada,
        Body::Typing(v2::Typing {
            channel_id: c.general.0,
        }),
        StatusCode::PermissionDenied,
    );
    c.h.check();
}

// ----------------------------------------------------------------------
// Uploads
// ----------------------------------------------------------------------

#[test]
fn a_file_is_announced_carried_and_attached() {
    let mut c = chat();
    let token = announce(&mut c.h, c.ada, c.general, 1000);
    let upload =
        c.h.durable()
            .uploads
            .values()
            .next()
            .expect("the upload")
            .clone();
    assert_eq!(upload.name, "file.bin");
    assert!(!upload.complete);
    let attachment = upload.id;
    let attach = |ids: Vec<u64>| {
        Body::SendMessage(v2::SendMessage {
            channel_id: c.general.0,
            attachment_ids: ids,
            ..Default::default()
        })
    };

    // Not before every byte has arrived.
    c.h.refused(
        c.ada,
        attach(vec![attachment.0]),
        StatusCode::FailedPrecondition,
    );
    // The token opens an upload stream of the member who got it.
    let (ticket, _) = c.h.world.upload_ticket(c.bob.session, &token, c.h.now);
    assert_eq!(
        ticket.expect_err("not Bob's token").code,
        StatusCode::NotFound as i32
    );
    let (ticket, _) = c.h.world.upload_ticket(c.ada.session, &[0; 16], c.h.now);
    assert_eq!(
        ticket.expect_err("no such token").code,
        StatusCode::NotFound as i32
    );
    let (ticket, outcome) = c.h.world.upload_ticket(c.ada.session, &token, c.h.now);
    c.h.absorb(outcome);
    let ticket = ticket.expect("the upload may proceed");
    assert_eq!(
        (ticket.attachment, ticket.size, ticket.sha512),
        (attachment, 1000, [7; 64])
    );

    // The network part has every byte and found what the file is.
    let (file, outcome) = c.h.world.upload_completed(attachment, "image/png", c.h.now);
    c.h.absorb(outcome);
    let file = file.expect("completed");
    assert_eq!(
        file,
        v2::Attachment {
            id: attachment.0,
            name: "file.bin".to_owned(),
            size: 1000,
            media_type: "image/png".to_owned(),
            sha512: Bytes::from(vec![7; 64]),
            width: 0,
            height: 0,
        },
        "the media type is the one found in the content, not the one claimed"
    );
    let (ticket, _) = c.h.world.upload_ticket(c.ada.session, &token, c.h.now);
    assert!(
        ticket.is_err(),
        "a token is spent when its upload is complete"
    );

    // A finished upload belongs to its member and its channel until a
    // message names it; nobody can download it before.
    let voice = c.h.channel("General");
    c.h.refused(c.bob, attach(vec![attachment.0]), StatusCode::NotFound);
    c.h.refused(
        c.ada,
        Body::SendMessage(v2::SendMessage {
            channel_id: voice.0,
            attachment_ids: vec![attachment.0],
            ..Default::default()
        }),
        StatusCode::NotFound,
    );
    c.h.refused(
        c.ada,
        attach(vec![attachment.0, attachment.0]),
        StatusCode::Invalid,
    );
    c.h.refused(c.ada, attach((1..=11).collect()), StatusCode::Invalid);
    let (ticket, _) =
        c.h.world
            .download_ticket(c.ada.session, attachment, c.h.now);
    assert_eq!(
        ticket.expect_err("not sent yet").code,
        StatusCode::NotFound as i32
    );

    let message = match c.h.ok(c.ada, attach(vec![attachment.0])) {
        Some(Payload::SendMessage(result)) => result.message.expect("the message"),
        other => panic!("not a message: {other:?}"),
    };
    assert_eq!(message.attachments, [file]);
    assert!(c.h.durable().uploads.is_empty());
    c.h.refused(c.ada, attach(vec![attachment.0]), StatusCode::NotFound);
    let (ticket, outcome) =
        c.h.world
            .download_ticket(c.bob.session, attachment, c.h.now);
    c.h.absorb(outcome);
    let ticket = ticket.expect("whoever reads the channel reads the file");
    assert_eq!((ticket.size, ticket.sha512), (1000, [7; 64]));

    // The file goes with its message.
    assert!(c.h.removed_attachments.is_empty());
    c.h.ok(
        c.ada,
        Body::DeleteMessage(v2::DeleteMessage {
            message_id: message.id,
        }),
    );
    assert_eq!(c.h.removed_attachments, [attachment]);
    let (ticket, _) =
        c.h.world
            .download_ticket(c.bob.session, attachment, c.h.now);
    assert!(ticket.is_err());
    c.h.check();
    c.h.check_chat();
}

#[test]
fn what_an_upload_announces_is_checked_and_counted() {
    let mut c = chat();
    // The name is cleaned and never a path.
    c.h.ok(c.ada, begin_upload(c.general, "../a/b\\c\u{202e}.txt", 1));
    assert_eq!(
        c.h.durable()
            .uploads
            .values()
            .next()
            .expect("the upload")
            .name,
        "..abc.txt"
    );
    c.h.refused(
        c.ada,
        begin_upload(c.general, "///", 1),
        StatusCode::Invalid,
    );
    let mut bad_hash = v2::BeginUpload {
        channel_id: c.general.0,
        name: "a".to_owned(),
        size: 1,
        sha512: Bytes::from(vec![1; 32]),
        ..Default::default()
    };
    c.h.refused(
        c.ada,
        Body::BeginUpload(bad_hash.clone()),
        StatusCode::Invalid,
    );
    bad_hash.sha512 = Bytes::from(vec![1; 64]);
    bad_hash.media_type = "not a type".to_owned();
    c.h.refused(c.ada, Body::BeginUpload(bad_hash), StatusCode::Invalid);

    // The member's largest upload: 50 MiB on a new server.
    c.h.ok(c.ada, begin_upload(c.general, "big", 50 * MIB));
    c.h.refused(
        c.ada,
        begin_upload(c.general, "bigger", 50 * MIB + 1),
        StatusCode::LimitExceeded,
    );
    // The owner gets the server-wide cap in place of a role's limit.
    c.h.ok(c.owner, begin_upload(c.general, "huge", 5000 * MIB));

    // Ten uploads under way, not more.
    for index in 0..10 {
        c.h.ok(c.bob, begin_upload(c.general, &format!("file {index}"), 10));
    }
    c.h.refused(
        c.bob,
        begin_upload(c.general, "one more", 10),
        StatusCode::LimitExceeded,
    );

    // Needs `AttachFiles`, to announce and still when the stream opens.
    let ada_token = {
        let upload =
            c.h.durable()
                .uploads
                .values()
                .find(|upload| upload.uploader == c.ada.user && upload.name == "big")
                .expect("Ada's upload");
        upload.token
    };
    let everyone = c.h.everyone();
    c.h.overwrite_role(
        c.owner,
        c.general,
        everyone,
        Permissions::EMPTY,
        Permissions::ATTACH_FILES,
    );
    let status = c.h.refused(
        c.ada,
        begin_upload(c.general, "no more", 1),
        StatusCode::PermissionDenied,
    );
    assert_eq!(status.missing_permissions, Permissions::ATTACH_FILES.bits());
    let (ticket, outcome) = c.h.world.upload_ticket(c.ada.session, &ada_token, c.h.now);
    c.h.absorb(outcome);
    assert_eq!(
        ticket.expect_err("no longer allowed").code,
        StatusCode::PermissionDenied as i32
    );
    c.h.check();
}

#[test]
fn the_daily_quota_counts_what_a_member_announced_in_a_day() {
    let mut c = chat();
    // `@everyone` may upload one mebibyte a day, in files of that size.
    let everyone = c.h.everyone();
    let base_revision = c.h.durable().roles[&everyone].revision;
    c.h.ok(
        c.owner,
        Body::UpdateRole(v2::UpdateRole {
            role_id: everyone.0,
            base_revision,
            limits: Some(v2::RoleLimits {
                max_upload_size: 1,
                daily_upload_quota: 1,
                ..Default::default()
            }),
            ..Default::default()
        }),
    );
    c.h.upload(c.ada, c.general, "first", 700 * 1024);
    c.h.refused(
        c.ada,
        begin_upload(c.general, "second", 700 * 1024),
        StatusCode::LimitExceeded,
    );
    c.h.ok(c.ada, begin_upload(c.general, "small", 300 * 1024));
    // Each member has their own quota, and a day later it is free again.
    c.h.upload(c.bob, c.general, "Bob's", 700 * 1024);
    c.h.advance(DAY + 1);
    c.h.ok(c.ada, begin_upload(c.general, "second", 700 * 1024));
    c.h.check();
}

#[test]
fn an_upload_that_nobody_carries_or_sends_runs_out_of_time() {
    let mut c = chat();
    let minute = 60 * SECOND;
    let id = |c: &Chat, name: &str| {
        c.h.durable()
            .uploads
            .values()
            .find(|upload| upload.name == name)
            .map(|upload| upload.id)
    };

    // Announced and never carried: ten minutes.
    c.h.ok(c.ada, begin_upload(c.general, "idle", 10));
    let idle = id(&c, "idle").expect("announced");
    let runs_out = Timestamp(c.h.now.0 + 10 * minute);
    assert!(
        c.h.world
            .next_deadline()
            .is_some_and(|deadline| deadline <= runs_out),
        "the world asks to be called when the upload runs out"
    );
    c.h.advance(10 * minute - 1);
    assert!(id(&c, "idle").is_some());
    c.h.advance(1);
    assert_eq!(id(&c, "idle"), None);
    assert_eq!(c.h.removed_attachments, [idle], "the file is to be removed");

    // Carried by a stream: it does not run out, however long it takes.
    let token = announce(&mut c.h, c.ada, c.general, 10);
    let (ticket, outcome) = c.h.world.upload_ticket(c.ada.session, &token, c.h.now);
    c.h.absorb(outcome);
    let carried = ticket.expect("carried").attachment;
    c.h.advance(3 * 60 * minute);
    assert!(c.h.durable().uploads.contains_key(&carried));
    // The stream breaks: it can be resumed for ten minutes from then.
    let outcome = c.h.world.upload_interrupted(carried, c.h.now);
    c.h.absorb(outcome);
    c.h.advance(9 * minute);
    let (ticket, outcome) = c.h.world.upload_ticket(c.ada.session, &token, c.h.now);
    c.h.absorb(outcome);
    ticket.expect("resumed with the same token");
    // The session ends: its streams end with it.
    c.h.disconnect(c.ada);
    c.h.advance(10 * minute - 1);
    assert!(c.h.durable().uploads.contains_key(&carried));
    c.h.advance(1);
    assert!(!c.h.durable().uploads.contains_key(&carried));
    assert_eq!(c.h.removed_attachments, [idle, carried]);

    // Complete and not sent: an hour.
    let file = c.h.upload(c.bob, c.general, "unsent", 10);
    c.h.advance(60 * minute - 1);
    assert!(id(&c, "unsent").is_some());
    c.h.advance(1);
    assert_eq!(id(&c, "unsent"), None);
    assert_eq!(c.h.removed_attachments.last(), Some(&AttachmentId(file.id)));

    // Cancelled: gone at once, and its token with it.
    let token = announce(&mut c.h, c.bob, c.general, 10);
    let (ticket, outcome) = c.h.world.upload_ticket(c.bob.session, &token, c.h.now);
    c.h.absorb(outcome);
    let cancelled = ticket.expect("carried").attachment;
    let outcome = c.h.world.upload_cancelled(cancelled, c.h.now);
    c.h.absorb(outcome);
    assert_eq!(c.h.removed_attachments.last(), Some(&cancelled));
    let (ticket, _) = c.h.world.upload_ticket(c.bob.session, &token, c.h.now);
    assert!(ticket.is_err());
    let (file, _) = c.h.world.upload_completed(cancelled, "text/plain", c.h.now);
    assert_eq!(
        file.expect_err("the record is gone").code,
        StatusCode::NotFound as i32
    );
    assert!(c.h.durable().uploads.is_empty());
    c.h.check();
}

#[test]
fn a_deleted_channel_takes_its_chat_and_its_files_with_it() {
    let mut c = chat();
    let room =
        c.h.create_channel(c.owner, v2::ChannelKind::Text, "room", None);
    let file = c.h.upload(c.ada, room, "sent", 10);
    c.h.send_with(
        c.ada,
        v2::SendMessage {
            channel_id: room.0,
            text: "findable words".to_owned(),
            attachment_ids: vec![file.id],
            ..Default::default()
        },
    );
    let unsent = c.h.upload(c.ada, room, "unsent", 10);
    c.h.ok(c.bob, begin_upload(room, "under way", 10));
    let elsewhere = c.h.upload(c.ada, c.general, "elsewhere", 10);
    c.h.ok(
        c.ada,
        Body::AckRead(v2::AckRead {
            channel_id: room.0,
            message_id: u64::MAX,
        }),
    );
    assert_eq!(c.h.durable().uploads.len(), 3);

    c.h.ok(
        c.owner,
        Body::DeleteChannel(v2::DeleteChannel { channel_id: room.0 }),
    );
    let mut removed = c.h.removed_attachments.clone();
    removed.sort_unstable();
    assert_eq!(removed.len(), 3, "the sent file and both uploads");
    assert!(removed.contains(&AttachmentId(file.id)) && removed.contains(&AttachmentId(unsent.id)));
    assert_eq!(
        c.h.durable().uploads.keys().copied().collect::<Vec<_>>(),
        [AttachmentId(elsewhere.id)]
    );
    assert_eq!(marker(&c.h, c.ada, room), None);
    // The search index went with the messages.
    c.h.world
        .storage()
        .check_search_index()
        .expect("the index agrees with the messages");
    let Payload::SearchMessages(found) = c.h.page(
        c.owner,
        Body::SearchMessages(v2::SearchMessages {
            query: "findable".to_owned(),
            ..Default::default()
        }),
    ) else {
        panic!("a search page");
    };
    assert!(found.messages.is_empty());
    c.h.check();
    c.h.check_chat();
}

// ----------------------------------------------------------------------
// History and search
// ----------------------------------------------------------------------

#[test]
fn history_is_read_in_pages_around_any_message() {
    let mut c = chat();
    let voice = c.h.channel("General");
    let ids: Vec<u64> = (0..120)
        .map(|index| c.h.send(c.owner, voice, &format!("message {index}")).id)
        .collect();
    let fetch =
        |c: &mut Chat, anchor: Option<v2::fetch_history::Anchor>, limit: u32| match c.h.page(
            c.ada,
            Body::FetchHistory(v2::FetchHistory {
                channel_id: voice.0,
                anchor,
                limit,
            }),
        ) {
            Payload::FetchHistory(page) => (
                page.messages
                    .iter()
                    .map(|message| message.id)
                    .collect::<Vec<_>>(),
                page.reached_start,
                page.reached_end,
            ),
            other => panic!("not a history page: {other:?}"),
        };
    use v2::fetch_history::Anchor;

    // The newest fifty by default, oldest first.
    assert_eq!(fetch(&mut c, None, 0), (ids[70..].to_vec(), false, true));
    // At most a hundred, whatever is asked.
    assert_eq!(fetch(&mut c, None, 5000), (ids[20..].to_vec(), false, true));
    // Older ones, back to the start.
    assert_eq!(
        fetch(&mut c, Some(Anchor::BeforeId(ids[20])), 15),
        (ids[5..20].to_vec(), false, false)
    );
    assert_eq!(
        fetch(&mut c, Some(Anchor::BeforeId(ids[5])), 15),
        (ids[..5].to_vec(), true, false)
    );
    assert_eq!(
        fetch(&mut c, Some(Anchor::BeforeId(ids[0])), 15),
        (Vec::new(), true, false)
    );
    // Newer ones, up to the end.
    assert_eq!(
        fetch(&mut c, Some(Anchor::AfterId(ids[110])), 5),
        (ids[111..116].to_vec(), false, false)
    );
    assert_eq!(
        fetch(&mut c, Some(Anchor::AfterId(ids[115])), 5),
        (ids[116..].to_vec(), false, true)
    );
    assert_eq!(
        fetch(&mut c, Some(Anchor::AfterId(ids[119])), 5),
        (Vec::new(), false, true)
    );
    // Around a message: as many older as newer ones.
    assert_eq!(
        fetch(&mut c, Some(Anchor::AroundId(ids[60])), 5),
        (ids[58..63].to_vec(), false, false)
    );
    assert_eq!(
        fetch(&mut c, Some(Anchor::AroundId(ids[0])), 4),
        (ids[..3].to_vec(), true, false)
    );
    // A message that is gone, or of another channel, is no anchor.
    let elsewhere = c.h.send(c.owner, c.general, "elsewhere").id;
    for gone in [4242, elsewhere] {
        c.h.bulk_refused(
            c.ada,
            Body::FetchHistory(v2::FetchHistory {
                channel_id: voice.0,
                anchor: Some(Anchor::AroundId(gone)),
                limit: 5,
            }),
            StatusCode::NotFound,
        );
    }
    c.h.check_chat();
}

#[test]
fn a_large_page_travels_in_frames_no_larger_than_a_bulk_frame() {
    let mut c = chat();
    let text = "x".repeat(3000);
    for _ in 0..100 {
        c.h.send(c.owner, c.general, &text);
    }
    let handled = c.h.world.handle_bulk(
        c.ada.session,
        v2::ClientFrame {
            request_id: 9,
            reason: String::new(),
            body: Some(Body::FetchHistory(v2::FetchHistory {
                channel_id: c.general.0,
                limit: 100,
                ..Default::default()
            })),
        },
        c.h.now,
    );
    assert!(handled.outcome.is_empty(), "reading changes nothing");
    assert!(
        handled.frames.len() >= 5,
        "300 KiB do not fit one frame of 64 KiB"
    );
    let mut messages = 0;
    let mut flags = 0;
    for frame in &handled.frames {
        assert_eq!(frame.request_id, 9);
        assert!(frame.status.is_none());
        assert!(frame.encoded_len() <= MAX_BULK_FRAME_LEN);
        let Some(Payload::FetchHistory(page)) = &frame.payload else {
            panic!("every frame carries a part of the page");
        };
        messages += page.messages.len();
        flags += usize::from(page.reached_end) + usize::from(page.reached_start);
    }
    assert_eq!(messages, 100);
    assert_eq!(flags, 1, "what is not a list is sent in one frame only");
}

#[test]
fn a_search_finds_the_messages_that_hold_every_word() {
    let mut c = chat();
    let random =
        c.h.create_channel(c.owner, v2::ChannelKind::Text, "random", None);
    let fox = c.h.send(c.ada, c.general, "The quick brown fox");
    let thinking = c.h.send(c.bob, c.general, "quick thinking, that");
    let paper = c.h.send(c.ada, random, "brown paper");
    let file = c.h.upload(c.bob, random, "fox.png", 10);
    let pictured = c.h.send_with(
        c.bob,
        v2::SendMessage {
            channel_id: random.0,
            text: "a quick picture".to_owned(),
            attachment_ids: vec![file.id],
            ..Default::default()
        },
    );
    let bob = c.bob;
    let search = |c: &mut Chat, request: v2::SearchMessages| match c
        .h
        .page(c.owner, Body::SearchMessages(request))
    {
        Payload::SearchMessages(page) => (
            page.messages
                .iter()
                .map(|message| message.id)
                .collect::<Vec<_>>(),
            page.reached_end,
        ),
        other => panic!("not a search page: {other:?}"),
    };
    let words = |query: &str| v2::SearchMessages {
        query: query.to_owned(),
        ..Default::default()
    };

    // Newest first, whatever the case, every word.
    assert_eq!(
        search(&mut c, words("QUICK")),
        (vec![pictured.id, thinking.id, fox.id], true)
    );
    assert_eq!(search(&mut c, words("brown quick")), (vec![fox.id], true));
    // There are no operators: these are words like any other.
    assert_eq!(search(&mut c, words("quick OR paper")), (Vec::new(), true));
    assert_eq!(
        search(&mut c, words("\"quick\" NOT fox*")),
        (Vec::new(), true)
    );
    assert_eq!(search(&mut c, words("***")), (Vec::new(), true));
    // The text is searched, not the name of a file.
    assert_eq!(search(&mut c, words("png")), (Vec::new(), true));

    // Narrowed: one channel, one author, only with a file.
    assert_eq!(
        search(
            &mut c,
            v2::SearchMessages {
                channel_id: random.0,
                ..words("brown")
            }
        ),
        (vec![paper.id], true)
    );
    assert_eq!(
        search(
            &mut c,
            v2::SearchMessages {
                author_id: bob.user.0,
                ..words("quick")
            }
        ),
        (vec![pictured.id, thinking.id], true)
    );
    assert_eq!(
        search(
            &mut c,
            v2::SearchMessages {
                has_attachment: true,
                ..words("quick")
            }
        ),
        (vec![pictured.id], true)
    );
    // In pages: only messages older than the last one found.
    assert_eq!(
        search(
            &mut c,
            v2::SearchMessages {
                limit: 2,
                ..words("quick")
            }
        ),
        (vec![pictured.id, thinking.id], false)
    );
    assert_eq!(
        search(
            &mut c,
            v2::SearchMessages {
                limit: 2,
                before_id: thinking.id,
                ..words("quick")
            }
        ),
        (vec![fox.id], true)
    );

    // The index follows edits and deletions.
    c.h.ok(
        c.ada,
        Body::EditMessage(v2::EditMessage {
            message_id: fox.id,
            text: "The slow brown fox".to_owned(),
            mentions: None,
        }),
    );
    c.h.ok(
        c.bob,
        Body::DeleteMessage(v2::DeleteMessage {
            message_id: thinking.id,
        }),
    );
    assert_eq!(search(&mut c, words("quick")), (vec![pictured.id], true));
    assert_eq!(search(&mut c, words("slow")), (vec![fox.id], true));
    c.h.world
        .storage()
        .check_search_index()
        .expect("the index agrees with the messages");

    // A query is 1 to 256 characters of ordinary text.
    for bad in ["", "   ", "a\u{202e}b"] {
        c.h.bulk_refused(
            c.owner,
            Body::SearchMessages(words(bad)),
            StatusCode::Invalid,
        );
    }
    c.h.check_chat();
}

// ----------------------------------------------------------------------
// Retention
// ----------------------------------------------------------------------

#[test]
fn old_messages_go_when_the_server_keeps_them_for_a_time() {
    let mut c = chat();
    let old = c.h.send(c.owner, c.general, "ancient history");
    let file = c.h.upload(c.ada, c.general, "old.txt", 10);
    c.h.send_with(
        c.ada,
        v2::SendMessage {
            channel_id: c.general.0,
            text: "old, with a file".to_owned(),
            attachment_ids: vec![file.id],
            ..Default::default()
        },
    );
    c.h.advance(DAY);
    let newer = c.h.send_with(
        c.owner,
        v2::SendMessage {
            channel_id: c.general.0,
            text: "newer".to_owned(),
            reply_to_id: old.id,
            ..Default::default()
        },
    );
    settings(&mut c.h, c.owner, |update| {
        update.message_retention_days = Some(2);
    });
    assert_eq!(c.h.mirror(c.ada).settings.message_retention_days, 2);
    c.h.advance(DAY - SECOND);
    assert_eq!(
        c.h.history(c.bob, c.general).len(),
        6,
        "nothing is two days old yet"
    );

    let marks = [c.owner, c.ada, c.bob].map(|client| c.h.mark(client));
    // Retention is carried out once an hour.
    c.h.advance(HOUR);
    // The join messages and the two old messages are gone, with the file.
    let history = c.h.history(c.bob, c.general);
    assert_eq!(
        history.iter().map(|message| message.id).collect::<Vec<_>>(),
        [newer.id]
    );
    assert_eq!(
        history[0].reply_to,
        Some(v2::ReplyReference {
            message_id: old.id,
            deleted: true,
            ..Default::default()
        })
    );
    assert_eq!(c.h.removed_attachments, [AttachmentId(file.id)]);
    for (client, mark) in [c.owner, c.ada, c.bob].into_iter().zip(marks) {
        assert!(
            c.h.mirror(client).kinds_since(mark).is_empty(),
            "retention sends no events"
        );
    }
    assert_eq!(
        marker(&c.h, c.bob, c.general).map(|state| state.last_message_id),
        Some(newer.id)
    );
    c.h.world
        .storage()
        .check_search_index()
        .expect("the index agrees with the messages");
    c.h.bulk_refused(
        c.bob,
        Body::FetchHistory(v2::FetchHistory {
            channel_id: c.general.0,
            anchor: Some(v2::fetch_history::Anchor::AroundId(old.id)),
            limit: 5,
        }),
        StatusCode::NotFound,
    );

    // Two days later the last message has gone too, and the channel has
    // no newest message any more.
    c.h.advance(DAY);
    assert!(c.h.history(c.bob, c.general).is_empty());
    assert_eq!(marker(&c.h, c.bob, c.general), None);
    c.h.check();
}

#[test]
fn old_files_go_and_leave_their_messages() {
    let mut c = chat();
    let file = c.h.upload(c.ada, c.general, "report.pdf", 10);
    let message = c.h.send_with(
        c.ada,
        v2::SendMessage {
            channel_id: c.general.0,
            text: "the report".to_owned(),
            attachment_ids: vec![file.id],
            ..Default::default()
        },
    );
    settings(&mut c.h, c.owner, |update| {
        update.file_retention_days = Some(1);
    });
    c.h.advance(DAY - SECOND);
    assert!(c.h.removed_attachments.is_empty());
    c.h.advance(HOUR);
    assert_eq!(c.h.removed_attachments, [AttachmentId(file.id)]);
    let read = c.h.history(c.bob, c.general).pop().expect("the message");
    assert_eq!(
        (read.id, read.text.as_str(), read.attachments.len()),
        (message.id, "the report", 0)
    );
    let (ticket, _) =
        c.h.world
            .download_ticket(c.bob.session, AttachmentId(file.id), c.h.now);
    assert!(ticket.is_err());
    c.h.check();
}

/// A message with one file of `size` bytes.
fn attach(c: &mut Chat, name: &str, size: u64) -> AttachmentId {
    let file = c.h.upload(c.ada, c.general, name, size);
    c.h.send_with(
        c.ada,
        v2::SendMessage {
            channel_id: c.general.0,
            attachment_ids: vec![file.id],
            ..Default::default()
        },
    );
    AttachmentId(file.id)
}

/// The audit entries of the retention steps, oldest first: the setting
/// each carried out and what it removed.
fn retention_log(h: &Harness) -> Vec<(String, Vec<(String, String)>)> {
    let mut entries: Vec<_> = h
        .world
        .storage()
        .audit_log(1000)
        .expect("audit log")
        .into_iter()
        .filter(|entry| {
            entry
                .changes
                .first()
                .is_some_and(|change| change.field == RETENTION_FIELD)
        })
        .map(|entry| {
            assert_eq!(
                (entry.action, entry.actor),
                (AuditAction::ServerUpdated, None),
                "the server did it"
            );
            (
                entry.changes[0].after.clone(),
                entry.changes[1..]
                    .iter()
                    .map(|change| (change.field.clone(), change.after.clone()))
                    .collect::<Vec<_>>(),
            )
        })
        .collect();
    entries.reverse();
    entries
}

/// Finding C-19: announcing an upload never removes anything. A file that
/// does not fit under the quota is refused, and the files of others stay.
#[test]
fn a_full_file_store_refuses_the_upload_and_removes_nothing() {
    let mut c = chat();
    settings(&mut c.h, c.owner, |update| {
        update.file_storage_quota = Some(1);
    });
    let first = attach(&mut c, "first", 400 * 1024);
    let second = attach(&mut c, "second", 400 * 1024);
    // A third one does not fit: it is refused, and nothing makes room.
    let status = c.h.refused(
        c.bob,
        begin_upload(c.general, "third", 400 * 1024),
        StatusCode::LimitExceeded,
    );
    assert!(status.message.contains("full"), "{}", status.message);
    assert!(c.h.removed_attachments.is_empty());
    for kept in [first, second] {
        let (ticket, _) = c.h.world.download_ticket(c.bob.session, kept, c.h.now);
        assert!(ticket.is_ok(), "the files of others are still there");
    }
    // Asking again and again changes nothing either.
    for _ in 0..5 {
        c.h.refused(
            c.ada,
            begin_upload(c.general, "again", MIB + 1),
            StatusCode::LimitExceeded,
        );
    }
    c.h.advance(HOUR);
    assert!(
        c.h.removed_attachments.is_empty(),
        "a store that is at its quota, and not over it, loses nothing"
    );
    assert!(retention_log(&c.h).is_empty());
    // What fits is taken, to the last byte and not one beyond.
    c.h.ok(c.bob, begin_upload(c.general, "fits", 224 * 1024));
    c.h.refused(
        c.bob,
        begin_upload(c.general, "one byte", 1),
        StatusCode::LimitExceeded,
    );
    c.h.check();
}

/// Finding C-19: the setting `file_storage_quota` is the one thing that
/// removes files for the size of the store. It does so in the hourly
/// retention step, the oldest first, and each step is on record.
#[test]
fn the_quota_setting_removes_the_oldest_files_and_records_each_step() {
    let mut c = chat();
    settings(&mut c.h, c.owner, |update| {
        update.file_storage_quota = Some(2);
    });
    let first = attach(&mut c, "first", 400 * 1024);
    let second = attach(&mut c, "second", 400 * 1024);
    let third = attach(&mut c, "third", 400 * 1024);
    c.h.advance(HOUR);
    assert!(c.h.removed_attachments.is_empty(), "1.2 MiB under 2 MiB");

    // The owner lowers the setting below what the store holds.
    settings(&mut c.h, c.owner, |update| {
        update.file_storage_quota = Some(1);
    });
    assert!(
        c.h.removed_attachments.is_empty(),
        "changing the setting removes nothing by itself"
    );
    let marks = [c.owner, c.ada, c.bob].map(|client| c.h.mark(client));
    c.h.advance(HOUR);
    assert_eq!(c.h.removed_attachments, [first], "the oldest goes");
    assert_eq!(
        retention_log(&c.h),
        [(
            "file_storage_quota".to_owned(),
            vec![
                ("removed_attachments".to_owned(), "1".to_owned()),
                ("removed_bytes".to_owned(), (400 * 1024).to_string()),
            ]
        )]
    );
    for (client, mark) in [c.owner, c.ada, c.bob].into_iter().zip(marks) {
        assert!(
            c.h.mirror(client).kinds_since(mark).is_empty(),
            "retention sends no events"
        );
    }
    // Under the setting again: the next hours remove nothing and write
    // nothing.
    c.h.advance(3 * HOUR);
    assert_eq!(c.h.removed_attachments, [first]);
    assert_eq!(retention_log(&c.h).len(), 1);
    let _ = (second, third);
    c.h.check();
}

/// Finding C-19: with the setting at 0 nothing is ever removed, whatever
/// the host's ceiling is. The ceiling refuses new uploads and that is all
/// it does, also for a store that is already over it.
#[test]
fn the_ceiling_of_the_host_only_refuses_uploads_and_never_removes_a_file() {
    let mut c = chat();
    assert_eq!(c.h.durable().settings.file_storage_quota, 0);
    let first = attach(&mut c, "first", 900 * 1024);
    let second = attach(&mut c, "second", 900 * 1024);

    // The host sets a ceiling the store is already over (as after an
    // import, or after lowering it).
    let mut config = c.h.world.config().clone();
    config.max_file_storage = 1;
    let mut h = c.h.restart_with(config);
    let owner = h.join(common::OWNER_SEED, "Owner");
    let ada = h.join(2, "Ada");
    h.refused(
        ada,
        begin_upload(c.general, "no room", 1),
        StatusCode::LimitExceeded,
    );
    // Hours and days pass: every file is still there, and nothing is on
    // record because nothing happened.
    h.advance(HOUR);
    h.advance(30 * DAY);
    assert!(h.removed_attachments.is_empty());
    for kept in [first, second] {
        let (ticket, _) = h.world.download_ticket(ada.session, kept, h.now);
        assert!(ticket.is_ok(), "the ceiling removes nothing");
    }
    assert!(retention_log(&h).is_empty());

    // The ceiling bounds the setting.
    let base_revision = h.durable().settings.revision;
    h.refused(
        owner,
        Body::UpdateServerSettings(v2::UpdateServerSettings {
            base_revision,
            file_storage_quota: Some(2),
            ..Default::default()
        }),
        StatusCode::Invalid,
    );
    // Only the setting removes, to the setting.
    settings(&mut h, owner, |update| {
        update.file_storage_quota = Some(1);
    });
    h.advance(HOUR);
    assert_eq!(h.removed_attachments, [first]);
    assert_eq!(retention_log(&h).len(), 1);
    h.check();
}

/// Finding C-19: every retention step that removed something writes an
/// audit entry that names the setting and what went; a step that removed
/// nothing writes none.
#[test]
fn every_retention_step_that_removes_something_is_on_record() {
    let mut c = chat();
    let file = c.h.upload(c.ada, c.general, "old.png", 1000);
    c.h.send_with(
        c.ada,
        v2::SendMessage {
            channel_id: c.general.0,
            text: "old".to_owned(),
            attachment_ids: vec![file.id],
            ..Default::default()
        },
    );
    settings(&mut c.h, c.owner, |update| {
        update.message_retention_days = Some(2);
        update.file_retention_days = Some(1);
    });
    c.h.advance(HOUR);
    assert!(retention_log(&c.h).is_empty(), "nothing is old enough");

    // A day on, the file goes and its message stays.
    c.h.advance(DAY);
    assert_eq!(c.h.removed_attachments, [AttachmentId(file.id)]);
    assert_eq!(
        retention_log(&c.h),
        [(
            "file_retention_days".to_owned(),
            vec![("removed_attachments".to_owned(), "1".to_owned())]
        )]
    );
    // Another day on, the messages go: the one that was written and the
    // ones that say who joined.
    let written = c.h.history(c.bob, c.general).len();
    assert!(written >= 2);
    c.h.advance(DAY);
    assert!(c.h.history(c.bob, c.general).is_empty());
    let log = retention_log(&c.h);
    assert_eq!(log.len(), 2);
    assert_eq!(
        log[1],
        (
            "message_retention_days".to_owned(),
            vec![
                ("removed_messages".to_owned(), written.to_string()),
                ("removed_attachments".to_owned(), "0".to_owned()),
            ]
        )
    );
    c.h.advance(3 * DAY);
    assert_eq!(retention_log(&c.h).len(), 2, "nothing more went");
    c.h.check();
}

#[test]
fn old_audit_entries_go_after_at_least_thirty_days() {
    let mut c = chat();
    let base_revision = c.h.durable().settings.revision;
    c.h.refused(
        c.owner,
        Body::UpdateServerSettings(v2::UpdateServerSettings {
            base_revision,
            audit_retention_days: Some(29),
            ..Default::default()
        }),
        StatusCode::Invalid,
    );
    for retention in [
        v2::UpdateServerSettings {
            message_retention_days: Some(3651),
            ..Default::default()
        },
        v2::UpdateServerSettings {
            file_retention_days: Some(3651),
            ..Default::default()
        },
    ] {
        c.h.refused(
            c.owner,
            Body::UpdateServerSettings(v2::UpdateServerSettings {
                base_revision,
                ..retention
            }),
            StatusCode::Invalid,
        );
    }
    settings(&mut c.h, c.owner, |update| {
        update.audit_retention_days = Some(30);
    });
    let early = audit_len(&c.h);
    assert!(early >= 2);
    c.h.advance(20 * DAY);
    c.h.create_role(c.owner, "Later", Permissions::EMPTY);
    c.h.advance(11 * DAY);
    let entries = c.h.world.storage().audit_log(100).expect("audit log");
    // Newest first: the entry of the step that removed them, and what is
    // not thirty days old yet.
    assert_eq!(
        entries.iter().map(|entry| entry.action).collect::<Vec<_>>(),
        [AuditAction::ServerUpdated, AuditAction::RoleCreated],
        "what is older than thirty days is gone"
    );
    assert_eq!(
        retention_log(&c.h),
        [(
            "audit_retention_days".to_owned(),
            vec![("removed_audit_entries".to_owned(), early.to_string())]
        )],
        "and the step that removed it is on record itself"
    );
    c.h.check();
}
