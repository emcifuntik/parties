//! The chat area (sections 5.4 to 5.6): golden bytes of its requests and
//! events, what a message can hold and how large it gets, and an evening of
//! chat as the frames of a history page and as live events.

mod common;

use bytes::BytesMut;
use common::fixtures;
use common::hex;
use parties_proto::frame::FrameCodec;
use parties_proto::limits::{
    MAX_ATTACHMENTS_PER_MESSAGE, MAX_BULK_FRAME_LEN, MAX_CONTROL_FRAME_LEN, MAX_DISPLAY_NAME_CHARS,
    MAX_FILE_NAME_CHARS, MAX_MEDIA_TYPE_LEN, MAX_MENTIONS_PER_MESSAGE, MAX_MESSAGE_CHARS_CEILING,
    MAX_REACTION_EMOJI_LEN, MAX_REACTIONS_PER_MESSAGE, MAX_REPLY_EXCERPT_CHARS,
};
use parties_proto::names::MAX_FORMER_MEMBERS_PER_EVENT;
use parties_proto::prost::Message as _;
use parties_proto::request::RequestKind;
use parties_proto::v2::{
    AckRead, AddReaction, Attachment, BeginUploadResult, ClientFrame, Event, FormerMember,
    MemberJoinedNotice, Mentions, Message, MessageCreated, MessageDeleted, MessageEdit,
    MessageResult, MessageUpdated, Reaction, ReactionChanged, ReadState, RemovalKind, Removed,
    ReplyReference, Response, SendMessage, ServerFrame, SetNickname, SystemNotice, TimeoutMember,
    Typing, TypingStarted, client_frame, event, response, server_frame, system_notice,
};

#[track_caller]
fn assert_golden<M>(message: &M, golden: &[u8])
where
    M: parties_proto::prost::Message + Default + PartialEq + std::fmt::Debug,
{
    assert_eq!(message.encode_to_vec(), golden, "encoding of {message:?}");
    assert_eq!(
        &M::decode(golden).expect("the golden bytes decode"),
        message
    );
}

fn request(request_id: u32, body: client_frame::Body) -> ClientFrame {
    ClientFrame {
        request_id,
        reason: String::new(),
        body: Some(body),
    }
}

// ---------------------------------------------------------------------------
// Golden bytes
// ---------------------------------------------------------------------------

#[test]
fn chat_requests_golden_bytes() {
    let send = request(
        5,
        client_frame::Body::SendMessage(SendMessage {
            channel_id: 9,
            text: "hi".to_owned(),
            reply_to_id: 7,
            attachment_ids: vec![3, 4],
            mentions: Some(Mentions {
                user_ids: vec![2],
                role_ids: Vec::new(),
                everyone: true,
            }),
        }),
    );
    // request_id = 1; send_message = 64 (key 82 04). SendMessage: channel_id
    // = 1, text = 2, reply_to_id = 3, attachment_ids = 4 (packed), mentions
    // = 5 with user_ids = 1 (packed) and everyone = 3.
    let golden = [
        &hex("08 05 82 04 13 08 09 12 02")[..],
        b"hi",
        &hex("18 07 22 02 03 04 2a 05 0a 01 02 18 01"),
    ]
    .concat();
    assert_golden(&send, &golden);

    let react = request(
        6,
        client_frame::Body::AddReaction(AddReaction {
            message_id: 300,
            emoji: "👍".to_owned(),
        }),
    );
    // add_reaction = 67 (9a 04); the emoji is four bytes of UTF-8.
    assert_golden(&react, &hex("08 06 9a 04 09 08 ac 02 12 04 f0 9f 91 8d"));

    let ack = request(
        7,
        client_frame::Body::AckRead(AckRead {
            channel_id: 9,
            message_id: 300,
        }),
    );
    // ack_read = 71 (ba 04).
    assert_golden(&ack, &hex("08 07 ba 04 05 08 09 10 ac 02"));

    let typing = request(8, client_frame::Body::Typing(Typing { channel_id: 9 }));
    // typing = 72 (c2 04).
    assert_golden(&typing, &hex("08 08 c2 04 02 08 09"));
}

#[test]
fn moderation_requests_golden_bytes() {
    let timeout = ClientFrame {
        request_id: 9,
        reason: "spam".to_owned(),
        body: Some(client_frame::Body::TimeoutMember(TimeoutMember {
            user_id: 4,
            duration_seconds: 600,
        })),
    };
    // reason = 2; timeout_member = 99 (9a 06).
    let golden = [
        &hex("08 09 12 04")[..],
        b"spam",
        &hex("9a 06 05 08 04 10 d8 04"),
    ]
    .concat();
    assert_golden(&timeout, &golden);

    // Renaming oneself: no user id, and an empty nickname restores the
    // default name. The request is then an empty message.
    let rename = request(
        10,
        client_frame::Body::SetNickname(SetNickname {
            user_id: 0,
            nickname: String::new(),
        }),
    );
    // set_nickname = 100 (a2 06).
    assert_golden(&rename, &hex("08 0a a2 06 00"));
}

#[test]
fn chat_events_golden_bytes() {
    let deleted = ServerFrame::from(Event {
        seq: 42,
        body: Some(event::Body::MessageDeleted(MessageDeleted {
            channel_id: 9,
            message_id: 300,
        })),
    });
    // ServerFrame.event = 2; message_deleted = 66 (92 04).
    assert_golden(&deleted, &hex("12 0a 08 2a 92 04 05 08 09 10 ac 02"));

    // An edit and an unpin are told apart from "nothing changed": the edit
    // is a message, `pinned` is optional.
    let unpinned = MessageUpdated {
        channel_id: 9,
        message_id: 300,
        edit: None,
        pinned: Some(false),
    };
    assert_golden(&unpinned, &hex("08 09 10 ac 02 20 00"));
    let edited = MessageUpdated {
        channel_id: 9,
        message_id: 300,
        edit: Some(MessageEdit {
            text: "ok".to_owned(),
            mentions: None,
            edited_at_ms: 1000,
            former_members: Vec::new(),
        }),
        pinned: None,
    };
    let golden = [
        &hex("08 09 10 ac 02 1a 07 0a 02")[..],
        b"ok",
        &hex("18 e8 07"),
    ]
    .concat();
    assert_golden(&edited, &golden);

    let reaction = ReactionChanged {
        channel_id: 9,
        message_id: 300,
        emoji: "🔥".to_owned(),
        user_id: 2,
        added: true,
        count: 3,
    };
    assert_golden(
        &reaction,
        &hex("08 09 10 ac 02 1a 04 f0 9f 94 a5 20 02 28 01 30 03"),
    );

    let typing = Event {
        seq: 43,
        body: Some(event::Body::TypingStarted(TypingStarted {
            channel_id: 9,
            user_id: 2,
        })),
    };
    // typing_started = 68 (a2 04).
    assert_golden(&typing, &hex("08 2b a2 04 04 08 09 10 02"));

    let removed = Event {
        seq: 44,
        body: Some(event::Body::Removed(Removed {
            kind: RemovalKind::Banned.into(),
            reason: "spam".to_owned(),
            ban_expires_at_ms: 0,
        })),
    };
    // removed = 96 (82 06).
    let golden = [&hex("08 2c 82 06 08 08 02 12 04")[..], b"spam"].concat();
    assert_golden(&removed, &golden);
}

#[test]
fn message_state_golden_bytes() {
    let read_state = ReadState {
        channel_id: 9,
        last_read_id: 300,
        last_message_id: 301,
        mention_count: 2,
    };
    assert_golden(&read_state, &hex("08 09 10 ac 02 18 ad 02 20 02"));

    let joined = Message {
        id: 301,
        channel_id: 9,
        system: Some(SystemNotice {
            kind: Some(system_notice::Kind::MemberJoined(MemberJoinedNotice {
                user_id: 6,
                join_code_creator_id: 3,
            })),
        }),
        ..Message::default()
    };
    // Message.system = 11; SystemNotice.member_joined = 1.
    assert_golden(&joined, &hex("08 ad 02 10 09 5a 06 0a 04 08 06 10 03"));

    let reply = ReplyReference {
        message_id: 300,
        deleted: true,
        ..ReplyReference::default()
    };
    assert_golden(&reply, &hex("08 ac 02 20 01"));

    let token = Response {
        request_id: 4,
        status: None,
        payload: Some(response::Payload::BeginUpload(BeginUploadResult {
            token: (0..16).collect(),
        })),
    };
    // begin_upload = 73 (ca 04).
    assert_golden(
        &token,
        &hex("08 04 ca 04 12 0a 10 00 01 02 03 04 05 06 07 08 09 0a 0b 0c 0d 0e 0f"),
    );
}

#[test]
fn a_system_notice_of_a_newer_version_reads_as_no_kind() {
    // A notice whose kind is field 9: this version knows only field 1.
    let notice = SystemNotice::decode(&hex("4a 02 08 01")[..]).expect("decodes");
    assert_eq!(notice, SystemNotice { kind: None });
    // The message is still a system message: `system` is set.
    let message = Message::decode(&hex("08 01 5a 04 4a 02 08 01")[..]).expect("decodes");
    assert_eq!(message.system, Some(SystemNotice { kind: None }));
    assert_eq!(message.author_id, 0);
}

// ---------------------------------------------------------------------------
// The size of a message
// ---------------------------------------------------------------------------

/// The largest message the rules allow: every text at its longest, in
/// characters of four bytes, and every list full.
fn largest_message() -> Message {
    let widest = |chars: usize| "\u{1F600}".repeat(chars);
    let id = u64::MAX >> 1;
    Message {
        id,
        channel_id: id,
        author_id: id,
        text: widest(usize::try_from(MAX_MESSAGE_CHARS_CEILING).expect("a length")),
        reply_to: Some(ReplyReference {
            message_id: id,
            author_id: id,
            excerpt: widest(MAX_REPLY_EXCERPT_CHARS),
            deleted: false,
            has_attachments: true,
        }),
        attachments: vec![
            Attachment {
                id,
                name: widest(MAX_FILE_NAME_CHARS),
                size: u64::MAX,
                media_type: "a".repeat(MAX_MEDIA_TYPE_LEN),
                sha512: vec![0xFF; 64].into(),
                width: u32::MAX,
                height: u32::MAX,
            };
            MAX_ATTACHMENTS_PER_MESSAGE
        ],
        reactions: vec![
            Reaction {
                emoji: "x".repeat(MAX_REACTION_EMOJI_LEN),
                count: u32::MAX,
                me: true,
            };
            MAX_REACTIONS_PER_MESSAGE
        ],
        mentions: Some(Mentions {
            user_ids: vec![id; MAX_MENTIONS_PER_MESSAGE],
            role_ids: Vec::new(),
            everyone: true,
        }),
        edited_at_ms: u64::MAX,
        pinned: true,
        system: None,
    }
}

#[test]
fn the_largest_message_fits_a_frame_of_either_stream() {
    let message = largest_message();
    let len = message.encoded_len();
    // About 47 KiB: the text is 32 KiB of it, the file names 10 KiB.
    assert!(len > 40 * 1024, "{len} bytes");
    assert!(len < 50 * 1024, "{len} bytes");

    // As an event and as a response on the control stream, with the names of
    // everyone it can name: all of them are gone.
    let gone = FormerMember {
        user_id: message.author_id,
        name: "\u{1F600}".repeat(MAX_DISPLAY_NAME_CHARS),
    };
    // The excerpt of a reply has room for a mention in every four characters.
    let quoted = MAX_REPLY_EXCERPT_CHARS / 4;
    let former_members = vec![gone; MAX_MENTIONS_PER_MESSAGE + 2 + quoted];
    assert!(former_members.len() <= MAX_FORMER_MEMBERS_PER_EVENT);
    let event = ServerFrame::from(Event {
        seq: u64::MAX,
        body: Some(event::Body::MessageCreated(MessageCreated {
            message: Some(message.clone()),
            former_members: former_members.clone(),
        })),
    });
    assert!(event.encoded_len() <= MAX_CONTROL_FRAME_LEN);
    let response = ServerFrame::from(Response {
        request_id: u32::MAX,
        status: None,
        payload: Some(response::Payload::SendMessage(MessageResult {
            message: Some(message.clone()),
            former_members,
        })),
    });
    assert!(response.encoded_len() <= MAX_CONTROL_FRAME_LEN);

    // And alone in the frame of a history page.
    let page = parties_proto::v2::HistoryPage {
        messages: vec![message; 3],
        reached_start: true,
        reached_end: true,
        former_members: Vec::new(),
    };
    let frames = parties_proto::bulk::split(u32::MAX, response::Payload::FetchHistory(page))
        .expect("every message fits a frame");
    assert_eq!(frames.len(), 3, "one such message per frame");
    for frame in &frames {
        assert!(frame.encoded_len() <= MAX_BULK_FRAME_LEN);
    }
}

// ---------------------------------------------------------------------------
// An evening of chat
// ---------------------------------------------------------------------------

#[test]
fn the_fixture_reads_back_as_it_was_meant() {
    let page = fixtures::history_page();
    let decoded =
        parties_proto::v2::HistoryPage::decode(page.encode_to_vec().as_slice()).expect("decodes");
    assert_eq!(decoded, page);
    let messages = decoded.messages;

    // Oldest first, and the ids say so.
    assert!(messages.windows(2).all(|pair| pair[0].id < pair[1].id));
    for message in &messages {
        assert_eq!(message.channel_id, fixtures::general_channel());
    }

    let pinned: Vec<_> = messages.iter().filter(|message| message.pinned).collect();
    assert_eq!(pinned.len(), 1);
    assert!(pinned[0].text.contains('\n'), "a message keeps its lines");
    assert_eq!(pinned[0].reactions.len(), 2);
    assert!(pinned[0].reactions[0].me);

    let reply = messages
        .iter()
        .find(|message| message.edited_at_ms != 0)
        .expect("the edited reply");
    let original = reply.reply_to.as_ref().expect("a reply reference");
    let answered = messages
        .iter()
        .find(|message| message.id == original.message_id)
        .expect("the original is on the page");
    assert_eq!(answered.author_id, original.author_id);
    assert_eq!(answered.text, original.excerpt);
    // The original mentions the reader: by id, and with a token in the
    // text that a client replaces by the current name.
    let me = fixtures::member_id(fixtures::ME);
    assert_eq!(answered.mentions.as_ref().expect("mentions").user_ids, [me]);
    assert!(answered.text.starts_with(&format!("<@{me}>")));

    let with_image = messages
        .iter()
        .find(|message| message.text.starts_with('昨'))
        .expect("the message with the screenshot");
    let image = &with_image.attachments[0];
    assert_eq!(image.media_type, "image/png");
    assert_eq!(image.sha512.len(), 64);
    assert_eq!((image.width, image.height), (2560, 1440));

    let only_a_file = messages
        .iter()
        .find(|message| message.text.is_empty() && message.system.is_none())
        .expect("a message without text");
    assert_eq!(only_a_file.attachments.len(), 1);
    assert_eq!(only_a_file.attachments[0].size, 48 * 1024 * 1024);

    let orphan = messages
        .iter()
        .filter_map(|message| message.reply_to.as_ref())
        .find(|reference| reference.deleted)
        .expect("a reply to a deleted message");
    assert!(orphan.excerpt.is_empty() && orphan.author_id == 0);
    assert!(
        messages
            .iter()
            .all(|message| message.id != orphan.message_id),
        "a deleted message is not sent"
    );

    let system = messages
        .iter()
        .find(|message| message.system.is_some())
        .expect("the line the server wrote");
    assert_eq!(system.author_id, 0);
    assert!(system.text.is_empty());
    let Some(system_notice::Kind::MemberJoined(joined)) =
        system.system.as_ref().and_then(|notice| notice.kind)
    else {
        panic!("someone joined");
    };
    // "loud_guest joined with a join code from Jonas."
    assert_eq!(joined.user_id, fixtures::member_id(6));
    assert_eq!(joined.join_code_creator_id, fixtures::member_id(3));
}

#[test]
fn every_request_of_the_evening_has_a_rate_class() {
    // The requests that produced the fixture, and the class each counts
    // against (section 9).
    use parties_proto::limits::RateClass;
    let bodies = [
        (
            client_frame::Body::SendMessage(SendMessage::default()),
            RateClass::ChatSend,
        ),
        (
            client_frame::Body::AddReaction(AddReaction::default()),
            RateClass::ChatSend,
        ),
        (
            client_frame::Body::Typing(Typing::default()),
            RateClass::Presence,
        ),
        (
            client_frame::Body::AckRead(AckRead::default()),
            RateClass::Presence,
        ),
        (
            client_frame::Body::TimeoutMember(TimeoutMember::default()),
            RateClass::Admin,
        ),
    ];
    for (body, class) in bodies {
        assert_eq!(RequestKind::of(&body).rate_class(), class, "{body:?}");
    }
}

#[test]
fn a_message_is_sent_answered_and_announced() {
    // The sender's request, the response with the stored message, and the
    // event every viewer of the channel gets, through the control stream's
    // codec.
    let codec = FrameCodec::CONTROL;
    let mut to_server = BytesMut::new();
    let mut to_client = BytesMut::new();

    let stored = fixtures::messages().remove(1);
    let send = request(
        11,
        client_frame::Body::SendMessage(SendMessage {
            channel_id: stored.channel_id,
            text: stored.text.clone(),
            reply_to_id: 0,
            attachment_ids: Vec::new(),
            mentions: stored.mentions.clone(),
        }),
    );
    codec.encode(&send, &mut to_server).expect("fits");
    let received: ClientFrame = codec
        .decode_message(&mut to_server)
        .expect("well-formed")
        .expect("complete");
    assert_eq!(received, send);

    // The response comes first, then the event the request caused.
    codec
        .encode(
            &ServerFrame::from(Response {
                request_id: received.request_id,
                status: None,
                payload: Some(response::Payload::SendMessage(MessageResult {
                    message: Some(stored.clone()),
                    former_members: Vec::new(),
                })),
            }),
            &mut to_client,
        )
        .expect("fits");
    codec
        .encode(
            &ServerFrame::from(Event {
                seq: 48_212,
                body: Some(event::Body::MessageCreated(MessageCreated {
                    message: Some(stored.clone()),
                    former_members: Vec::new(),
                })),
            }),
            &mut to_client,
        )
        .expect("fits");

    let Some(server_frame::Kind::Response(response)) = codec
        .decode_message::<ServerFrame>(&mut to_client)
        .expect("well-formed")
        .expect("complete")
        .kind
    else {
        panic!("the response comes first");
    };
    let Some(response::Payload::SendMessage(result)) = response.payload else {
        panic!("the result of SendMessage");
    };
    let Some(server_frame::Kind::Event(event)) = codec
        .decode_message::<ServerFrame>(&mut to_client)
        .expect("well-formed")
        .expect("complete")
        .kind
    else {
        panic!("then the event");
    };
    let Some(event::Body::MessageCreated(created)) = event.body else {
        panic!("a message was created");
    };
    // Both carry the same message: the client that sent it knows it by its
    // id when the event arrives.
    assert_eq!(result.message, created.message);
    assert_eq!(created.message, Some(stored));
    assert!(to_client.is_empty());
}
