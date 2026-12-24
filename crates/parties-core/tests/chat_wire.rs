//! The chat against a server a test scripts frame by frame: the order of
//! the answer to a send and the event that announces the message, an
//! answer that never comes, and a server that breaks the rules.
//!
//! What a hostile server gets: a message, an event or a page that breaks
//! a rule of the protocol is dropped and counted
//! ([`ChatDiagnostics`](parties_core::ChatDiagnostics)), the windows stay
//! within their bounds, and the session stays connected. The connection
//! is closed with `PROTOCOL_VIOLATION` only for what the first pass closes
//! it for: frames that do not decode and events out of order.

mod support;

use core::time::Duration;
use std::sync::Arc;

use parties_core::limits::{CHAT_PAGE_MESSAGES, MAX_TYPING_ROWS, MAX_WINDOW_MESSAGES};
use parties_core::{
    Chat, ChatError, Delivery, EngineConfig, NewMessage, RequestError, SessionHandle,
    SessionReader, SessionState,
};
use parties_proto::bulk;
use parties_proto::bytes::Bytes;
use parties_proto::v2::client_frame::Body;
use parties_proto::v2::response::Payload;
use parties_proto::v2::{self, event};
use support::chat::messages::{created, result};
use support::{Client, GENERAL, ME, Peer, TestServer, config, snapshot, soon, wait_for};

struct Wired {
    _server: TestServer,
    client: Client,
    peer: Peer,
    handle: SessionHandle,
    reader: SessionReader,
}

async fn wired(config: EngineConfig) -> Wired {
    let mut server = TestServer::start(1, snapshot("Night Shift"));
    let client = Client::with_config(9, config);
    let session = client.join(&server).await;
    let peer = server.peer().await;
    let handle = client.engine.session(session).expect("the session");
    let reader = client.reader(session);
    Wired {
        _server: server,
        client,
        peer,
        handle,
        reader,
    }
}

fn message(id: u64, author_id: u64, text: &str) -> v2::Message {
    v2::Message {
        id,
        channel_id: GENERAL,
        author_id,
        text: text.to_owned(),
        ..v2::Message::default()
    }
}

/// Answers the next bulk request, which must be `FetchHistory`, with a
/// page.
async fn answer_history(peer: &mut Peer, messages: Vec<v2::Message>) -> v2::FetchHistory {
    let stream = peer.bulk().await;
    let Some(Body::FetchHistory(fetch)) = stream.request.body else {
        panic!("the client asked for something else");
    };
    let page = v2::HistoryPage {
        messages,
        reached_start: true,
        reached_end: true,
        former_members: Vec::new(),
    };
    let frames = bulk::split(stream.request.request_id, Payload::FetchHistory(page))
        .expect("the page fits its frames");
    let mut stream = stream;
    stream.send(&frames).await;
    stream.finish();
    fetch
}

/// Opens the chat of the fixture's text channel with these messages in
/// it.
async fn open(wired: &mut Wired, messages: Vec<v2::Message>) {
    let handle = wired.handle.clone();
    let (opened, _) = tokio::join!(
        soon(handle.open_chat(GENERAL)),
        answer_history(&mut wired.peer, messages)
    );
    opened.expect("the chat opens");
}

fn chat(state: &SessionState) -> Arc<Chat> {
    Arc::clone(state.chats.get(GENERAL).expect("the chat is open"))
}

fn texts(state: &SessionState) -> Vec<(String, Delivery)> {
    chat(state)
        .messages
        .values()
        .map(|row| (row.text.clone(), row.delivery.clone()))
        .collect()
}

/// The request of a send, read from the wire.
async fn sent(peer: &mut Peer) -> (u32, v2::SendMessage) {
    peer.expect(|body| match body {
        Body::SendMessage(send) => Some(send),
        _ => None,
    })
    .await
}

fn answer(message: v2::Message) -> Option<Payload> {
    Some(Payload::SendMessage(result(message)))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_answer_before_the_event_leaves_one_row() {
    let mut wired = wired(config()).await;
    open(&mut wired, Vec::new()).await;

    let key = soon(wired.handle.send_message(GENERAL, NewMessage::text("hi")))
        .await
        .expect("queued");
    // The row is there at once, on its way.
    assert_eq!(
        texts(&wired.handle.state()),
        [("hi".to_owned(), Delivery::Sending)]
    );
    let (id, send) = sent(&mut wired.peer).await;
    assert_eq!((send.channel_id, send.text.as_str()), (GENERAL, "hi"));

    // The answer first: the message of the server takes the row's place.
    wired.peer.ok(id, answer(message(900, ME, "hi"))).await;
    let state = wait_for(&mut wired.reader, |state| {
        texts(state) == [("hi".to_owned(), Delivery::Sent)]
    })
    .await;
    assert!(chat(&state).messages.get(key).is_none());
    assert!(chat(&state).message(900).is_some());

    // Then the event that announces it to everybody, and one more
    // message, so that the test knows the event was applied.
    wired.peer.event(created(message(900, ME, "hi"))).await;
    wired.peer.event(created(message(901, 8, "hello"))).await;
    let state = wait_for(&mut wired.reader, |state| chat(state).messages.len() == 2).await;
    assert_eq!(
        texts(&state),
        [
            ("hi".to_owned(), Delivery::Sent),
            ("hello".to_owned(), Delivery::Sent)
        ]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_event_before_the_answer_leaves_one_row() {
    let mut wired = wired(config()).await;
    open(&mut wired, Vec::new()).await;

    let key = soon(wired.handle.send_message(GENERAL, NewMessage::text("hi")))
        .await
        .expect("queued");
    let (id, _) = sent(&mut wired.peer).await;

    // The event first. The message under way is taken to be the one it
    // announces: there is one row at every moment, never two.
    let mut changes = wired.reader.changes();
    wired.peer.event(created(message(900, ME, "hi"))).await;
    let state = wait_for(&mut wired.reader, |state| {
        chat(state).message(900).is_some()
    })
    .await;
    assert_eq!(texts(&state), [("hi".to_owned(), Delivery::Sent)]);
    assert!(chat(&state).messages.get(key).is_none());
    // The pending row left in the same batch the delivered one came in.
    let batch = support::next_changes(&mut changes).await;
    let gone = batch.iter().position(
        |change| matches!(change, parties_core::Change::Message { row, .. } if row.id() == key),
    );
    let came = batch.iter().position(|change| {
        matches!(change, parties_core::Change::Message { row, .. } if row.id().server_id() == Some(900))
    });
    assert!(gone.is_some() && came.is_some());

    // Then the answer: nothing changes any more.
    wired.peer.ok(id, answer(message(900, ME, "hi"))).await;
    wired.peer.event(created(message(901, 8, "hello"))).await;
    let state = wait_for(&mut wired.reader, |state| {
        chat(state).message(901).is_some()
    })
    .await;
    assert_eq!(
        texts(&state),
        [
            ("hi".to_owned(), Delivery::Sent),
            ("hello".to_owned(), Delivery::Sent)
        ]
    );

    // A message of the user from another device, with a text nothing
    // here is sending, is a message like any other.
    wired
        .peer
        .event(created(message(902, ME, "from my phone")))
        .await;
    let state = wait_for(&mut wired.reader, |state| {
        chat(state).message(902).is_some()
    })
    .await;
    assert_eq!(chat(&state).messages.len(), 3);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_sends_under_way_are_told_apart() {
    let mut wired = wired(config()).await;
    open(&mut wired, Vec::new()).await;
    let first = soon(wired.handle.send_message(GENERAL, NewMessage::text("same")))
        .await
        .expect("queued");
    let second = soon(wired.handle.send_message(GENERAL, NewMessage::text("same")))
        .await
        .expect("queued");
    let (first_id, _) = sent(&mut wired.peer).await;

    // The same text from another device of the user, whose event is taken
    // for the first send. The refusal puts its row back, as failed, and the
    // second send, which waited for that answer, is a message of its own.
    wired.peer.event(created(message(900, ME, "same"))).await;
    wait_for(&mut wired.reader, |state| {
        chat(state).message(900).is_some()
    })
    .await;
    wired
        .peer
        .refuse(first_id, v2::StatusCode::PermissionDenied)
        .await;
    let (second_id, _) = sent(&mut wired.peer).await;
    wired
        .peer
        .ok(second_id, answer(message(901, ME, "same")))
        .await;
    let state = wait_for(&mut wired.reader, |state| {
        chat(state).messages.get(second).is_none()
            && chat(state)
                .messages
                .get(first)
                .is_some_and(|row| matches!(row.delivery, Delivery::Failed(_)))
    })
    .await;
    assert_eq!(chat(&state).messages.len(), 3);
    assert_eq!(texts(&state)[1], ("same".to_owned(), Delivery::Sent));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_send_without_an_answer_fails_in_time() {
    let mut wired = wired(EngineConfig {
        request_timeout: Duration::from_millis(300),
        ..config()
    })
    .await;
    open(&mut wired, Vec::new()).await;
    let key = soon(
        wired
            .handle
            .send_message(GENERAL, NewMessage::text("anyone?")),
    )
    .await
    .expect("queued");
    let (id, _) = sent(&mut wired.peer).await;

    let state = wait_for(&mut wired.reader, |state| {
        chat(state)
            .messages
            .get(key)
            .is_some_and(|row| matches!(row.delivery, Delivery::Failed(_)))
    })
    .await;
    assert_eq!(
        chat(&state).messages.get(key).unwrap().delivery,
        Delivery::Failed(ChatError::Request(RequestError::TimedOut))
    );

    // The answer comes after all: too late to be the answer, but the
    // event shows the message, and the failed row stays for the user to
    // discard.
    wired.peer.ok(id, answer(message(900, ME, "anyone?"))).await;
    wired.peer.event(created(message(900, ME, "anyone?"))).await;
    let state = wait_for(&mut wired.reader, |state| {
        chat(state).message(900).is_some()
    })
    .await;
    assert_eq!(chat(&state).messages.len(), 2);
    soon(wired.handle.discard_message(GENERAL, key))
        .await
        .expect("discarded");
    assert_eq!(chat(&wired.handle.state()).messages.len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_send_fails_while_the_session_is_not_connected() {
    let mut wired = wired(config()).await;
    open(&mut wired, vec![message(800, 8, "earlier")]).await;
    // A send that is under way when the connection is lost: whether the
    // server took it is not known.
    let key = soon(wired.handle.send_message(GENERAL, NewMessage::text("lost")))
        .await
        .expect("queued");
    let _ = sent(&mut wired.peer).await;
    wired.peer.close(parties_proto::codes::CloseCode::Kicked);
    let state = wait_for(&mut wired.reader, |state| !state.connection.is_connected()).await;
    assert_eq!(
        chat(&state).messages.get(key).unwrap().delivery,
        Delivery::Failed(ChatError::Request(RequestError::Disconnected))
    );
    // The window stays as it was; a message written now fails at once.
    assert!(chat(&state).message(800).is_some());
    let offline = soon(
        wired
            .handle
            .send_message(GENERAL, NewMessage::text("offline")),
    )
    .await
    .expect("queued");
    let state = wait_for(&mut wired.reader, |state| {
        chat(state)
            .messages
            .get(offline)
            .is_some_and(|row| matches!(row.delivery, Delivery::Failed(_)))
    })
    .await;
    assert_eq!(
        chat(&state).messages.get(offline).unwrap().delivery,
        Delivery::Failed(ChatError::Request(RequestError::NotConnected))
    );
    drop(wired.client);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_deletion_that_overtakes_its_page_is_not_lost() {
    let mut wired = wired(config()).await;
    // The chat is being opened: the page is on its way.
    let handle = wired.handle.clone();
    let opening = tokio::spawn(async move { handle.open_chat(GENERAL).await });
    let stream = wired.peer.bulk().await;

    // Meanwhile a message of the page is deleted, another is edited and a
    // third is posted. The events arrive before the page does.
    wired
        .peer
        .event(event::Body::MessageDeleted(v2::MessageDeleted {
            channel_id: GENERAL,
            message_id: 801,
        }))
        .await;
    wired
        .peer
        .event(event::Body::MessageUpdated(v2::MessageUpdated {
            channel_id: GENERAL,
            message_id: 800,
            edit: Some(v2::MessageEdit {
                text: "edited".to_owned(),
                mentions: None,
                edited_at_ms: 5,
                former_members: Vec::new(),
            }),
            pinned: None,
        }))
        .await;
    wired.peer.event(created(message(803, 8, "new"))).await;
    wait_for(&mut wired.reader, |state| {
        chat(state).message(803).is_some()
    })
    .await;

    // The page, as the server read it before any of that.
    let page = v2::HistoryPage {
        messages: vec![
            message(800, 8, "first"),
            message(801, 8, "second"),
            message(802, 8, "third"),
        ],
        reached_start: true,
        reached_end: true,
        former_members: Vec::new(),
    };
    let frames = bulk::split(stream.request.request_id, Payload::FetchHistory(page))
        .expect("the page fits its frames");
    let mut stream = stream;
    stream.send(&frames).await;
    stream.finish();
    soon(opening)
        .await
        .expect("joined")
        .expect("the chat opens");

    let state = wired.handle.state();
    let rows: Vec<(u64, String)> = chat(&state)
        .messages
        .values()
        .map(|row| (row.key.get(), row.text.clone()))
        .collect();
    assert_eq!(
        rows,
        [
            (800, "edited".to_owned()),
            (802, "third".to_owned()),
            (803, "new".to_owned())
        ]
    );
}

/// A message that breaks one rule of the protocol.
fn broken() -> Vec<v2::Message> {
    let attachment = |id: u64| v2::Attachment {
        id,
        name: "a.txt".to_owned(),
        size: 1,
        media_type: "text/plain".to_owned(),
        sha512: Bytes::from(vec![0; 64]),
        ..v2::Attachment::default()
    };
    let reaction = |n: u32| v2::Reaction {
        emoji: char::from_u32(0x1F600 + n).unwrap().to_string(),
        count: 1,
        me: false,
    };
    vec![
        // More attachments than a message may have.
        v2::Message {
            attachments: (1..=11).map(attachment).collect(),
            ..message(700, 8, "files")
        },
        // Text that breaks the rules.
        message(701, 8, "nul\0inside"),
        message(702, 8, &"x".repeat(8_001)),
        // More reactions than a message may have, and one that is text.
        v2::Message {
            reactions: (0..21).map(reaction).collect(),
            ..message(703, 8, "reactions")
        },
        v2::Message {
            reactions: vec![v2::Reaction {
                emoji: "lol".to_owned(),
                count: 1,
                me: false,
            }],
            ..message(704, 8, "reactions")
        },
        // An id no server assigns, and a message of another channel.
        message(0, 8, "nobody"),
        v2::Message {
            channel_id: 50,
            ..message(705, 8, "elsewhere")
        },
        // A file name that is a path.
        v2::Message {
            attachments: vec![v2::Attachment {
                name: "..\\..\\autoexec.bat".to_owned(),
                ..attachment(1)
            }],
            ..message(706, 8, "path")
        },
    ]
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn messages_that_break_the_rules_are_dropped_and_counted() {
    let mut wired = wired(config()).await;

    // In a page: the good messages are kept.
    let mut page = broken();
    let bad = page.len() as u64;
    // The message of another channel in an event names its own channel;
    // in a page it is one that was not asked for.
    page.push(message(790, 8, "fine"));
    open(&mut wired, page).await;
    let state = wired.handle.state();
    assert_eq!(texts(&state), [("fine".to_owned(), Delivery::Sent)]);
    assert_eq!(wired.handle.chat_diagnostics().messages_dropped, bad);

    // In events.
    for message in broken() {
        wired.peer.event(created(message)).await;
    }
    // Events about a message that break the rules: an edit to text that
    // is not allowed, a reaction that is no emoji.
    wired
        .peer
        .event(event::Body::MessageUpdated(v2::MessageUpdated {
            channel_id: GENERAL,
            message_id: 790,
            edit: Some(v2::MessageEdit {
                text: "\0".to_owned(),
                mentions: None,
                edited_at_ms: 1,
                former_members: Vec::new(),
            }),
            pinned: None,
        }))
        .await;
    wired
        .peer
        .event(event::Body::ReactionChanged(v2::ReactionChanged {
            channel_id: GENERAL,
            message_id: 790,
            emoji: "text".to_owned(),
            user_id: 8,
            added: true,
            count: 1,
        }))
        .await;
    wired
        .peer
        .event(created(message(791, 8, "also fine")))
        .await;
    let state = wait_for(&mut wired.reader, |state| {
        chat(state).message(791).is_some()
    })
    .await;
    assert_eq!(
        texts(&state),
        [
            ("fine".to_owned(), Delivery::Sent),
            ("also fine".to_owned(), Delivery::Sent)
        ]
    );
    let counted = wired.handle.chat_diagnostics();
    // The message of another channel is not this chat's to judge: its
    // channel has no open chat.
    assert_eq!(counted.messages_dropped, bad + bad - 1);
    assert_eq!(counted.events_ignored, 2);
    assert!(chat(&state).message(790).unwrap().reactions.is_empty());

    // In the answer to a send: the message was posted, and there is
    // nothing of it to show.
    let key = soon(wired.handle.send_message(GENERAL, NewMessage::text("mine")))
        .await
        .expect("queued");
    let (id, _) = sent(&mut wired.peer).await;
    wired.peer.ok(id, answer(message(0, ME, "mine"))).await;
    let state = wait_for(&mut wired.reader, |state| {
        chat(state).messages.get(key).is_none()
    })
    .await;
    assert_eq!(chat(&state).messages.len(), 2);

    // The session is still there.
    assert!(state.connection.is_connected());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_page_with_more_messages_than_asked_for_is_refused() {
    let mut wired = wired(config()).await;
    let handle = wired.handle.clone();
    let opening = tokio::spawn(async move { handle.open_chat(GENERAL).await });
    let stream = wired.peer.bulk().await;
    let Some(Body::FetchHistory(fetch)) = &stream.request.body else {
        panic!("the client asked for something else");
    };
    assert_eq!(fetch.limit, CHAT_PAGE_MESSAGES);
    // One message more than the page may hold.
    let page = v2::HistoryPage {
        messages: (0..=u64::from(CHAT_PAGE_MESSAGES))
            .map(|n| message(1_000 + n, 8, "flood"))
            .collect(),
        reached_end: true,
        ..v2::HistoryPage::default()
    };
    let frames = bulk::split(stream.request.request_id, Payload::FetchHistory(page))
        .expect("the page fits its frames");
    let mut stream = stream;
    stream.send(&frames).await;
    stream.finish();

    assert_eq!(
        soon(opening).await.expect("joined"),
        Err(ChatError::Request(RequestError::MalformedResponse))
    );
    // The chat is open and empty; nothing of the page was kept.
    let state = wired.handle.state();
    assert!(chat(&state).messages.is_empty());
    assert!(!chat(&state).loaded);
    assert_eq!(wired.handle.chat_diagnostics().pages_refused, 1);
    assert!(state.connection.is_connected());

    // Asking again works.
    open(&mut wired, vec![message(800, 8, "fine")]).await;
    assert!(chat(&wired.handle.state()).loaded);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_flood_of_events_stays_within_the_bounds() {
    let mut wired = wired(config()).await;
    open(&mut wired, Vec::new()).await;

    // Far more messages than a window holds.
    let flood = MAX_WINDOW_MESSAGES as u64 + 300;
    for n in 0..flood {
        wired
            .peer
            .event(created(message(1_000 + n, 8, "flood")))
            .await;
    }
    // Far more typists than a chat shows.
    for user in 100..160 {
        wired
            .peer
            .event(event::Body::TypingStarted(v2::TypingStarted {
                channel_id: GENERAL,
                user_id: user,
            }))
            .await;
    }
    let state = wait_for(&mut wired.reader, |state| {
        chat(state).newest_id() == Some(1_000 + flood - 1) && chat(state).typing.contains(&159)
    })
    .await;
    let window = chat(&state);
    assert_eq!(window.messages.len(), MAX_WINDOW_MESSAGES);
    assert!(window.has_older, "the window remembers what it dropped");
    assert_eq!(window.oldest_id(), Some(1_000 + 300));
    assert_eq!(window.typing.len(), MAX_TYPING_ROWS);
    assert!(state.connection.is_connected());
    // The newest message is the unread marker's.
    assert_eq!(
        state.read_states.get(GENERAL).unwrap().last_message_id,
        1_000 + flood - 1
    );
}
