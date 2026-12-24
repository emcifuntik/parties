//! The chat and its files against the real server, in process: what
//! `parties-server` answers, not what a script says it answers.
//!
//! The scripted servers of the other tests make the engine's behaviour
//! visible step by step; this one shows that the engine and the server
//! agree on the protocol: the requests of the chat, the events, the bulk
//! streams, the read markers of a snapshot, and both transfer streams.

mod support;

use core::time::Duration;
use std::sync::Arc;

use parties_core::{
    Change, Chat, Connect, Delivery, NewMessage, NewUpload, Picture, PictureHash, PictureLookup,
    SearchQuery, ServerRef, SessionHandle, SessionReader, SessionState, TransferStatus, Update,
};
use parties_proto::bytes::Bytes;
use parties_proto::limits::{MAX_PENDING_UPLOADS, RateClass, RateLimit};
use parties_proto::v2::{self, ChannelKind, PictureFormat};
use parties_server::net::limits::NetLimits;
use parties_server::net::rate::RateBudgets;
use sha2::{Digest, Sha512};
use support::real::{RealServer, TempDir};
use support::{Client, soon, wait_for};

struct Seat {
    client: Client,
    handle: SessionHandle,
    reader: SessionReader,
    user_id: u64,
}

async fn seat(client: Client, reference: ServerRef) -> Seat {
    let session = match soon(client.engine.connect(reference))
        .await
        .expect("the server admits the session")
    {
        Connect::Connected(session) => session,
        Connect::TrustNeeded(_) => panic!("a link vouches for the key"),
    };
    let handle = client.engine.session(session).expect("the session");
    let reader = client.reader(session);
    let user_id = handle.state().user_id;
    Seat {
        client,
        handle,
        reader,
        user_id,
    }
}

fn chat(state: &SessionState, channel_id: u64) -> Arc<Chat> {
    Arc::clone(state.chats.get(channel_id).expect("the chat is open"))
}

fn texts(state: &SessionState, channel_id: u64) -> Vec<String> {
    chat(state, channel_id)
        .messages
        .values()
        .filter(|row| row.system.is_none())
        .map(|row| row.text.clone())
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_engines_chat_and_exchange_a_file_through_the_real_server() {
    let dir = TempDir::new("real-chat");
    let server = RealServer::start(200);

    // The owner comes in with the claim, makes a text channel and a join
    // code; a second member comes in with the code.
    let link = ServerRef::link(&server.link(None)).expect("a link");
    let mut mila = seat(
        Client::new(9),
        link.clone()
            .with_display_name("Mila")
            .with_join_code(server.owner_code()),
    )
    .await;
    let room = soon(mila.handle.request(v2::CreateChannel {
        kind: ChannelKind::Text as i32,
        name: "kitchen".to_owned(),
        ..v2::CreateChannel::default()
    }))
    .await
    .expect("a channel")
    .id;
    let code = soon(mila.handle.request(v2::CreateJoinCode::default()))
        .await
        .expect("a join code")
        .code;
    let mut jonas = seat(
        Client::new(10),
        link.with_display_name("Jonas")
            .with_join_code(support::real::secret(&code)),
    )
    .await;
    assert!(jonas.handle.state().has_chat(room));

    soon(mila.handle.open_chat(room)).await.expect("opens");
    soon(jonas.handle.open_chat(room)).await.expect("opens");
    assert!(chat(&mila.handle.state(), room).loaded);

    // A message, and a reply to it with a mention.
    soon(mila.handle.send_message(room, NewMessage::text("hello")))
        .await
        .expect("queued");
    let state = wait_for(&mut jonas.reader, |state| texts(state, room) == ["hello"]).await;
    let hello = chat(&state, room).newest_id().expect("the message");
    assert!(state.is_unread(room));
    let reply = NewMessage {
        text: format!("hi <@{}>", mila.user_id),
        reply_to: Some(hello),
        mentions: v2::Mentions {
            user_ids: vec![mila.user_id],
            ..v2::Mentions::default()
        },
        ..NewMessage::default()
    };
    soon(jonas.handle.send_message(room, reply))
        .await
        .expect("queued");
    let state = wait_for(&mut mila.reader, |state| texts(state, room).len() == 2).await;
    let window = chat(&state, room);
    assert!(
        window
            .messages
            .values()
            .all(|row| row.delivery == Delivery::Sent)
    );
    let answer = window.messages.values().last().expect("the reply").clone();
    assert!(answer.mentions_me);
    let above = answer.reply_to.as_ref().expect("a reply");
    assert_eq!((above.message_id, above.excerpt.as_str()), (hello, "hello"));
    let answer_id = answer.key.server_id().expect("delivered");

    // An edit, a reaction, a pin: each reaches the other engine.
    soon(
        mila.handle
            .edit_message(room, hello, "hello, kitchen", v2::Mentions::default()),
    )
    .await
    .expect("edited");
    soon(jonas.handle.add_reaction(hello, "👍"))
        .await
        .expect("reacted");
    soon(mila.handle.set_pinned(answer_id, true))
        .await
        .expect("pinned");
    wait_for(&mut jonas.reader, |state| {
        let window = chat(state, room);
        window
            .message(hello)
            .is_some_and(|row| row.text == "hello, kitchen" && row.edited_at_ms != 0)
            && window.message(answer_id).is_some_and(|row| row.pinned)
    })
    .await;
    wait_for(&mut mila.reader, |state| {
        chat(state, room).message(hello).is_some_and(|row| {
            row.reactions.len() == 1 && row.reactions[0].count == 1 && !row.reactions[0].me
        })
    })
    .await;
    let pins = soon(jonas.handle.pinned_messages(room))
        .await
        .expect("the pins");
    assert_eq!(pins.len(), 1);
    assert_eq!(pins[0].key.server_id(), Some(answer_id));
    let found = soon(mila.handle.search_messages(SearchQuery {
        text: "kitchen".to_owned(),
        ..SearchQuery::default()
    }))
    .await
    .expect("a page");
    assert_eq!(found.messages.len(), 1);
    assert_eq!(found.messages[0].key.server_id(), Some(hello));
    assert_eq!(found.dropped, 0);

    // Typing reaches the other engine.
    soon(jonas.handle.typing(room)).await;
    let state = wait_for(&mut mila.reader, |state| {
        !chat(state, room).typing.is_empty()
    })
    .await;
    assert_eq!(&*chat(&state, room).typing, [jonas.user_id]);

    // A file: uploaded, sent with a message, fetched by the other member.
    let mut bytes = Vec::new();
    for n in 0..300_000_u32 {
        bytes.extend_from_slice(&n.wrapping_mul(2_654_435_761).to_le_bytes());
    }
    let path = dir.file("notes.bin");
    std::fs::write(&path, &bytes).expect("the file is written");
    let upload = soon(mila.handle.upload(room, NewUpload::file(&path)))
        .await
        .expect("the upload starts");
    let message = NewMessage {
        text: "the notes".to_owned(),
        attachments: vec![upload],
        ..NewMessage::default()
    };
    soon(mila.handle.send_message(room, message))
        .await
        .expect("queued");
    let state = wait_for(&mut jonas.reader, |state| {
        chat(state, room)
            .messages
            .values()
            .any(|row| row.text == "the notes")
    })
    .await;
    let window = chat(&state, room);
    let row = window
        .messages
        .values()
        .find(|row| row.text == "the notes")
        .expect("the message");
    let attachment = row.attachments.first().expect("the file").clone();
    assert_eq!(attachment.name, "notes.bin");
    assert_eq!(attachment.size, bytes.len() as u64);
    assert_eq!(
        attachment.sha512.as_ref(),
        Sha512::digest(&bytes).as_slice()
    );
    wait_for(&mut mila.reader, |state| state.transfers.is_empty()).await;

    let target = dir.file("fetched.bin");
    let download = soon(jonas.handle.download(&attachment, &target))
        .await
        .expect("the download starts");
    let state = wait_for(&mut jonas.reader, |state| {
        state.transfers.get(download).is_some_and(|row| {
            matches!(row.status, TransferStatus::Done | TransferStatus::Failed(_))
        })
    })
    .await;
    assert_eq!(
        state.transfers.get(download).unwrap().status,
        TransferStatus::Done
    );
    assert_eq!(std::fs::read(&target).expect("the file"), bytes);

    // A delete.
    soon(jonas.handle.delete_message(answer_id))
        .await
        .expect("deleted");
    wait_for(&mut mila.reader, |state| {
        chat(state, room).message(answer_id).is_none()
    })
    .await;

    // The read marker: moved here at once, sent to the server after the
    // delay, and part of the snapshot the next connection gets.
    soon(jonas.handle.mark_read(room, u64::MAX)).await;
    wait_for(&mut jonas.reader, |state| !state.is_unread(room)).await;
    tokio::time::sleep(Duration::from_millis(900)).await;
    let before = jonas.handle.state().server_session_id;
    assert!(jonas.client.engine.disconnect(jonas.handle.id()).await);
    let jonas_again = seat(
        jonas.client,
        ServerRef::link(&server.link(None)).expect("a link"),
    )
    .await;
    let state = jonas_again.handle.state();
    assert_ne!(state.server_session_id, before);
    let marker = state.read_states.get(room).expect("a marker");
    assert_eq!(marker.last_read_id, marker.last_message_id);
    assert!(!state.is_unread(room));

    // The history the server gives a chat that opens now is what the
    // other engine holds.
    soon(jonas_again.handle.open_chat(room))
        .await
        .expect("opens");
    assert_eq!(
        texts(&jonas_again.handle.state(), room),
        texts(&mila.handle.state(), room)
    );
    assert_eq!(mila.handle.chat_diagnostics(), Default::default());
    assert_eq!(jonas_again.handle.chat_diagnostics(), Default::default());

    drop(mila);
    drop(jonas_again);
    server.shutdown().await;
}

/// Everything the budgets of a server put off arrives, once and in order:
/// ten files of one message, a run of messages, a read marker, a page. The
/// budgets are those of 2.0.0-beta.2 in size, with shorter waits.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn what_is_over_the_budgets_of_the_server_arrives_all_the_same() {
    let rate_budgets = RateBudgets::default()
        .with(RateClass::Presence, RateLimit::per_second(5, 1))
        .with(RateClass::ChatSend, RateLimit::per_second(5, 5))
        .with(RateClass::Pages, RateLimit::per_second(5, 1));
    let limits = NetLimits {
        rate_budgets,
        ..NetLimits::default()
    };
    let server = RealServer::start_with_limits(208, limits);
    let link = ServerRef::link(&server.link(None)).expect("a link");
    let owner = link.clone().with_join_code(server.owner_code());
    let mut mila = seat(Client::new(29), owner.with_display_name("Mila")).await;
    let room = soon(mila.handle.request(v2::CreateChannel {
        kind: ChannelKind::Text as i32,
        name: "kitchen".to_owned(),
        ..v2::CreateChannel::default()
    }))
    .await
    .expect("a channel")
    .id;
    let code = soon(mila.handle.request(v2::CreateJoinCode::default()));
    let code = support::real::secret(&code.await.expect("a join code").code);
    let again = link.clone();
    let guest = link.with_display_name("Jonas").with_join_code(code);
    let mut jonas = seat(Client::new(30), guest).await;
    // Three pages of each at once, of a budget of one.
    let open = |seat: &Seat| {
        let handle = seat.handle.clone();
        async move {
            let page = || handle.fetch(v2::ListBans::default());
            tokio::join!(handle.open_chat(room), page(), page())
        }
    };
    let (opened, first, second) = soon(open(&mila)).await;
    opened.expect("opens");
    assert!(first.is_ok() && second.is_ok(), "{first:?} {second:?}");
    soon(jonas.handle.open_chat(room)).await.expect("opens");

    let mut attachments = Vec::new();
    for number in 0..MAX_PENDING_UPLOADS {
        let bytes = Bytes::from(format!("file {number}"));
        let file = NewUpload::bytes(format!("{number}.txt"), bytes);
        attachments.push(soon(mila.handle.upload(room, file)).await.expect("starts"));
    }
    let files = NewMessage {
        text: "the files".to_owned(),
        attachments,
        ..NewMessage::default()
    };
    soon(mila.handle.send_message(room, files))
        .await
        .expect("queued");
    let mut expected = vec!["the files".to_owned()];
    let state = wait_for(&mut jonas.reader, |state| texts(state, room) == expected).await;
    let window = chat(&state, room);
    let message = window.messages.values().last().expect("the files");
    assert_eq!(message.attachments.len(), MAX_PENDING_UPLOADS);

    for number in 0..12 {
        let text = format!("message {number}");
        let queued = soon(
            mila.handle
                .send_message(room, NewMessage::text(text.clone())),
        );
        queued.await.expect("queued");
        expected.push(text);
    }
    let state = wait_for(&mut jonas.reader, |state| {
        texts(state, room).len() >= expected.len()
    })
    .await;
    assert_eq!(texts(&state, room), expected, "each once, in order");
    let state = wait_for(&mut mila.reader, |state| {
        let window = chat(state, room);
        window
            .messages
            .values()
            .all(|row| row.delivery == Delivery::Sent)
    })
    .await;
    assert_eq!(texts(&state, room), expected);

    // The marker of the reader, next to a run of other small requests.
    let newest = chat(&state, room).newest_id().expect("messages");
    for _ in 0..4 {
        let handle = jonas.handle.clone();
        tokio::spawn(async move { handle.request(v2::SetPresence::default()).await });
    }
    jonas.handle.mark_read(room, newest).await;
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert!(jonas.handle.state().connection.is_connected());
    // What the server says it is, to the next session of the member.
    let again = seat(Client::new(30), again).await;
    assert_eq!(again.user_id, jonas.user_id);
    assert!(!again.handle.state().is_unread(room));
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_profile_picture_travels_through_the_real_server() {
    let server = RealServer::start(201);
    let link = ServerRef::link(&server.link(None)).expect("a link");
    let mila = seat(
        Client::new(9),
        link.clone()
            .with_display_name("Mila")
            .with_join_code(server.owner_code()),
    )
    .await;

    // A file that starts as a PNG of 256 by 256 pixels does. Neither the
    // engine nor the server decodes a picture: both read its header.
    let mut picture = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    picture.extend_from_slice(&13_u32.to_be_bytes());
    picture.extend_from_slice(b"IHDR");
    picture.extend_from_slice(&256_u32.to_be_bytes());
    picture.extend_from_slice(&256_u32.to_be_bytes());
    picture.resize(50_000, 0x5A);
    let picture = Bytes::from(picture);

    // The owner sets it: the server asks for the bytes and takes them.
    let update = soon(mila.client.engine.set_picture(picture.clone()))
        .await
        .expect("a picture");
    let hash = update.hash.expect("a hash");
    assert_eq!(hash, PictureHash::of(&picture));
    assert_eq!(update.sessions.len(), 1);
    assert_eq!(update.sessions[0].1, Ok(()));

    // A second member sees the hash in the owner's record and fetches the
    // bytes by it.
    let code = soon(mila.handle.request(v2::CreateJoinCode::default()))
        .await
        .expect("a join code")
        .code;
    let jonas = seat(
        Client::new(10),
        link.with_display_name("Jonas")
            .with_join_code(support::real::secret(&code)),
    )
    .await;
    let mut reader = jonas.handle.reader();
    soon(reader.wait_for(|state| {
        state
            .member(mila.user_id)
            .is_some_and(|member| member.picture_sha512.as_ref() == hash.as_bytes())
    }))
    .await
    .expect("the session is alive");
    let mut changes = jonas.handle.reader().changes();
    assert_eq!(
        jonas.handle.picture_of(mila.user_id),
        PictureLookup::Pending
    );
    soon(async {
        loop {
            match changes.next().await {
                Some(Update::Batch(batch)) if batch.changes.contains(&Change::Picture(hash)) => {
                    return;
                }
                Some(_) => {}
                None => panic!("the session ended"),
            }
        }
    })
    .await;
    assert_eq!(
        jonas.handle.picture_of(mila.user_id),
        PictureLookup::Ready(Picture {
            format: PictureFormat::Png,
            bytes: picture,
        })
    );
    assert_eq!(jonas.handle.chat_diagnostics(), Default::default());

    drop(mila);
    drop(jonas);
    server.shutdown().await;
}

/// A file that starts as a PNG of 256 by 256 pixels and is filled with
/// `fill`. Neither the engine nor the server decodes a picture: both read
/// its header.
fn png_of(fill: u8) -> Bytes {
    let mut picture = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    picture.extend_from_slice(&13_u32.to_be_bytes());
    picture.extend_from_slice(b"IHDR");
    picture.extend_from_slice(&256_u32.to_be_bytes());
    picture.extend_from_slice(&256_u32.to_be_bytes());
    picture.resize(40_000, fill);
    Bytes::from(picture)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_picture_of_a_party_travels_through_the_real_server() {
    let server = RealServer::start(203);
    let link = ServerRef::link(&server.link(None)).expect("a link");
    let mila = seat(
        Client::new(9),
        link.clone()
            .with_display_name("Mila")
            .with_join_code(server.owner_code()),
    )
    .await;
    let code = soon(mila.handle.request(v2::CreateJoinCode::default()))
        .await
        .expect("a join code")
        .code;
    let jonas = seat(
        Client::new(10),
        link.with_display_name("Jonas")
            .with_join_code(support::real::secret(&code)),
    )
    .await;
    assert_eq!(mila.handle.server_picture(), PictureLookup::None);
    assert_eq!(jonas.handle.server_picture(), PictureLookup::None);

    // A file that is no picture of a party is refused before anything is
    // sent.
    assert!(
        soon(mila.handle.set_server_picture(Bytes::from_static(b"text")))
            .await
            .is_err()
    );

    // The owner names a picture: the server asks for the bytes and takes
    // them, and the owner has it at once, without a fetch.
    let picture = png_of(0x5A);
    let hash = PictureHash::of(&picture);
    soon(mila.handle.set_server_picture(picture.clone()))
        .await
        .expect("the server took the picture");
    let mut reader = mila.handle.reader();
    soon(reader.wait_for(|state| state.settings.picture_sha512.as_ref() == hash.as_bytes()))
        .await
        .expect("the session is alive");
    let ready = PictureLookup::Ready(Picture {
        format: PictureFormat::Png,
        bytes: picture,
    });
    assert_eq!(mila.handle.server_picture(), ready);

    // The other member is told the hash and fetches the bytes by it.
    let mut reader = jonas.handle.reader();
    soon(reader.wait_for(|state| state.settings.picture_sha512.as_ref() == hash.as_bytes()))
        .await
        .expect("the session is alive");
    soon(async {
        while jonas.handle.server_picture() != ready {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;

    // Who may not change the party is refused, and nothing changes.
    assert!(
        soon(jonas.handle.set_server_picture(png_of(0x11)))
            .await
            .is_err()
    );
    assert!(soon(jonas.handle.remove_server_picture()).await.is_err());
    assert_eq!(
        mila.handle.state().settings.picture_sha512.as_ref(),
        hash.as_bytes()
    );

    // The owner takes it away: both go back to no picture.
    soon(mila.handle.remove_server_picture())
        .await
        .expect("the server dropped the picture");
    for seat in [&mila, &jonas] {
        let mut reader = seat.handle.reader();
        soon(reader.wait_for(|state| state.settings.picture_sha512.is_empty()))
            .await
            .expect("the session is alive");
        assert_eq!(seat.handle.server_picture(), PictureLookup::None);
    }

    drop(mila);
    drop(jonas);
    server.shutdown().await;
}
