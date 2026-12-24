//! The chat, end to end, against a server that answers by itself
//! (`docs/architecture/03-protocol-v2.md` section 5.6): several engines in
//! one channel, history, a reconnect in the middle, refused sends, unread
//! markers, typing, search and pins.

mod support;

use core::time::Duration;
use std::sync::Arc;

use parties_core::limits::{CHAT_RESYNC_MESSAGES, MAX_OPEN_CHATS, MAX_WINDOW_MESSAGES};
use parties_core::{
    Chat, ChatError, Delivery, NewMessage, RequestError, SearchQuery, SessionHandle, SessionId,
    SessionReader, SessionState,
};
use parties_proto::codes::CloseCode;
use parties_proto::text::TextError;
use parties_proto::v2::{self, StatusCode};
use support::chat::{ChatServer, FIRST_USER, RANDOM, ROOMS};
use support::{Client, GENERAL, soon, wait_for};

/// One engine connected to a chat server.
struct Seat {
    client: Client,
    session: SessionId,
    handle: SessionHandle,
    reader: SessionReader,
    user_id: u64,
}

async fn seat(server: &ChatServer, seed: u8) -> Seat {
    let client = Client::new(seed);
    let session = client.join_link(&server.link()).await;
    let handle = client.engine.session(session).expect("the session");
    let reader = client.reader(session);
    let user_id = handle.state().user_id;
    Seat {
        client,
        session,
        handle,
        reader,
        user_id,
    }
}

fn chat(state: &SessionState, channel_id: u64) -> Arc<Chat> {
    Arc::clone(state.chats.get(channel_id).expect("the chat is open"))
}

/// The texts of a chat window, in order, when every row is delivered.
fn delivered(state: &SessionState, channel_id: u64) -> Option<Vec<String>> {
    let chat = state.chats.get(channel_id)?;
    chat.messages
        .values()
        .map(|row| (row.delivery == Delivery::Sent).then(|| row.text.clone()))
        .collect()
}

fn ids(state: &SessionState, channel_id: u64) -> Vec<u64> {
    chat(state, channel_id)
        .messages
        .ids()
        .filter_map(|key| key.server_id())
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_engines_see_each_others_messages_edits_deletes_reactions_and_pins() {
    let server = ChatServer::start(1, "Night Shift");
    let mut mila = seat(&server, 9).await;
    let mut jonas = seat(&server, 10).await;
    soon(mila.handle.open_chat(GENERAL)).await.expect("opens");
    soon(jonas.handle.open_chat(GENERAL)).await.expect("opens");
    assert!(chat(&mila.handle.state(), GENERAL).loaded);

    // A message: a row at once, with a key of this client, then the
    // message of the server in its place. The other engine gets it too.
    let key = soon(mila.handle.send_message(GENERAL, NewMessage::text("hello")))
        .await
        .expect("queued");
    assert!(key.is_local());
    let seen = |state: &SessionState| delivered(state, GENERAL) == Some(vec!["hello".to_owned()]);
    let state = wait_for(&mut mila.reader, seen).await;
    wait_for(&mut jonas.reader, seen).await;
    let hello = ids(&state, GENERAL)[0];
    let row = Arc::clone(chat(&state, GENERAL).message(hello).expect("the row"));
    assert_eq!((row.author_id, row.channel_id), (mila.user_id, GENERAL));

    // A reply carries what the line above it shows.
    let reply = NewMessage {
        text: "hi Mila".to_owned(),
        reply_to: Some(hello),
        ..NewMessage::default()
    };
    soon(jonas.handle.send_message(GENERAL, reply))
        .await
        .expect("queued");
    let state = wait_for(&mut mila.reader, |state| ids(state, GENERAL).len() == 2).await;
    let answer_id = ids(&state, GENERAL)[1];
    let answer = Arc::clone(chat(&state, GENERAL).message(answer_id).expect("the row"));
    let above = answer.reply_to.as_ref().expect("a reply");
    assert_eq!(
        (above.message_id, above.author_id, above.excerpt.as_str()),
        (hello, mila.user_id, "hello")
    );

    // An edit: the author's window follows before the call returns.
    soon(
        mila.handle
            .edit_message(GENERAL, hello, "hello there", v2::Mentions::default()),
    )
    .await
    .expect("edited");
    let own = chat(&mila.handle.state(), GENERAL);
    assert_eq!(own.message(hello).expect("the row").text, "hello there");
    let state = wait_for(&mut jonas.reader, |state| {
        chat(state, GENERAL)
            .message(hello)
            .is_some_and(|row| row.text == "hello there")
    })
    .await;
    assert_ne!(
        chat(&state, GENERAL).message(hello).unwrap().edited_at_ms,
        0
    );
    // Nobody edits what someone else wrote.
    let foreign = soon(jonas.handle.edit_message(
        GENERAL,
        hello,
        "mine now",
        v2::Mentions::default(),
    ))
    .await;
    assert!(matches!(
        foreign,
        Err(ChatError::Request(RequestError::PermissionDenied { .. }))
    ));

    // Reactions: who reacted is known as far as the events say.
    soon(jonas.handle.add_reaction(hello, "👍"))
        .await
        .expect("reacted");
    let state = wait_for(&mut mila.reader, |state| {
        chat(state, GENERAL)
            .message(hello)
            .is_some_and(|row| row.reactions.len() == 1)
    })
    .await;
    let reaction = chat(&state, GENERAL).message(hello).unwrap().reactions[0].clone();
    assert_eq!(
        (reaction.emoji.as_str(), reaction.count, reaction.me),
        ("👍", 1, false)
    );
    assert_eq!(reaction.users, [jonas.user_id]);
    let own = chat(&jonas.handle.state(), GENERAL);
    assert!(own.message(hello).unwrap().reactions[0].me);

    soon(mila.handle.add_reaction(hello, "👍"))
        .await
        .expect("reacted");
    wait_for(&mut jonas.reader, |state| {
        chat(state, GENERAL)
            .message(hello)
            .is_some_and(|row| row.reactions[0].count == 2 && row.reactions[0].me)
    })
    .await;
    soon(jonas.handle.remove_reaction(hello, "👍"))
        .await
        .expect("taken back");
    wait_for(&mut mila.reader, |state| {
        chat(state, GENERAL).message(hello).is_some_and(|row| {
            row.reactions[0].count == 1
                && row.reactions[0].me
                && row.reactions[0].users == [mila.user_id]
        })
    })
    .await;
    // Text is no reaction, and the server is not asked.
    assert_eq!(
        soon(mila.handle.add_reaction(hello, "nope")).await,
        Err(ChatError::Text(TextError::NotAnEmoji))
    );

    // A pin.
    soon(mila.handle.set_pinned(hello, true))
        .await
        .expect("pinned");
    assert!(
        chat(&mila.handle.state(), GENERAL)
            .message(hello)
            .unwrap()
            .pinned
    );
    wait_for(&mut jonas.reader, |state| {
        chat(state, GENERAL)
            .message(hello)
            .is_some_and(|row| row.pinned)
    })
    .await;
    let pins = soon(jonas.handle.pinned_messages(GENERAL))
        .await
        .expect("the pins");
    assert_eq!(pins.len(), 1);
    assert_eq!(pins[0].key.server_id(), Some(hello));
    soon(jonas.handle.set_pinned(hello, false))
        .await
        .expect("unpinned");
    wait_for(&mut mila.reader, |state| {
        chat(state, GENERAL)
            .message(hello)
            .is_some_and(|row| !row.pinned)
    })
    .await;

    // A delete: gone from both windows, and the author's at once.
    soon(jonas.handle.delete_message(answer_id))
        .await
        .expect("deleted");
    assert_eq!(ids(&jonas.handle.state(), GENERAL), [hello]);
    wait_for(&mut mila.reader, |state| ids(state, GENERAL) == [hello]).await;

    // Nothing a server that keeps to the protocol sent was dropped.
    assert_eq!(mila.handle.chat_diagnostics(), Default::default());
    assert_eq!(jonas.handle.chat_diagnostics(), Default::default());
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn history_is_paged_backwards_and_the_window_is_bounded() {
    let server = ChatServer::start(1, "Night Shift");
    let seeded = server.seed(GENERAL, 2_000, 470);
    let mila = seat(&server, 9).await;

    // The newest page.
    soon(mila.handle.open_chat(GENERAL)).await.expect("opens");
    let state = mila.handle.state();
    assert_eq!(ids(&state, GENERAL), seeded[420..]);
    let window = chat(&state, GENERAL);
    assert!(window.loaded && window.has_older && !window.has_newer);
    assert_eq!(window.loading, None);

    // Seven pages back: the window is full, and still follows the chat.
    for _ in 0..7 {
        soon(mila.handle.load_older(GENERAL)).await.expect("a page");
    }
    let state = mila.handle.state();
    assert_eq!(ids(&state, GENERAL), seeded[70..]);
    assert_eq!(ids(&state, GENERAL).len(), MAX_WINDOW_MESSAGES);
    assert!(!chat(&state, GENERAL).has_newer);

    // One more page: the newest rows make room, and the window remembers
    // that there is more at that end.
    soon(mila.handle.load_older(GENERAL)).await.expect("a page");
    let state = mila.handle.state();
    assert_eq!(ids(&state, GENERAL), seeded[20..420]);
    let window = chat(&state, GENERAL);
    assert!(window.has_newer && window.has_older);
    // A message that is posted now is not part of a window that is
    // elsewhere; it moves the unread marker all the same.
    let late = server.post(GENERAL, 2_000, "while you were reading");
    let mut reader = mila.client.reader(mila.session);
    let state = wait_for(&mut reader, |state| {
        state
            .read_states
            .get(GENERAL)
            .is_some_and(|marker| marker.last_message_id == late)
    })
    .await;
    assert_eq!(ids(&state, GENERAL).len(), MAX_WINDOW_MESSAGES);
    assert_eq!(chat(&state, GENERAL).newest_id(), Some(seeded[419]));

    // The start of the channel.
    soon(mila.handle.load_older(GENERAL)).await.expect("a page");
    let state = mila.handle.state();
    assert_eq!(chat(&state, GENERAL).oldest_id(), Some(seeded[0]));
    assert!(!chat(&state, GENERAL).has_older);

    // Forward again, page by page, until the window follows the chat.
    assert_eq!(ids(&state, GENERAL), seeded[..400]);
    soon(mila.handle.load_newer(GENERAL)).await.expect("a page");
    let state = mila.handle.state();
    assert_eq!(ids(&state, GENERAL), seeded[50..450]);
    assert!(chat(&state, GENERAL).has_newer && chat(&state, GENERAL).has_older);
    soon(mila.handle.load_newer(GENERAL)).await.expect("a page");
    // Behind the newest message there is nothing to ask for.
    let asked = server.asked().history.len();
    soon(mila.handle.load_newer(GENERAL)).await.expect("a page");
    assert_eq!(server.asked().history.len(), asked);
    let state = mila.handle.state();
    assert_eq!(chat(&state, GENERAL).newest_id(), Some(late));
    assert!(!chat(&state, GENERAL).has_newer);

    // To a message far back, and back to the newest ones.
    soon(mila.handle.jump_to_message(GENERAL, seeded[100]))
        .await
        .expect("a page");
    let state = mila.handle.state();
    let around = ids(&state, GENERAL);
    assert!(around.contains(&seeded[100]) && around.len() <= 50);
    assert!(chat(&state, GENERAL).has_newer && chat(&state, GENERAL).has_older);
    soon(mila.handle.jump_to_latest(GENERAL))
        .await
        .expect("a page");
    let state = mila.handle.state();
    assert_eq!(chat(&state, GENERAL).newest_id(), Some(late));
    assert!(!chat(&state, GENERAL).has_newer);
    // A message that does not exist.
    assert!(matches!(
        soon(mila.handle.jump_to_message(GENERAL, 77)).await,
        Err(ChatError::Request(RequestError::NotFound { .. }))
    ));

    // Every page asked for what a page may hold, each behind the other.
    let asked = server.asked().history;
    assert!(
        asked
            .iter()
            .all(|fetch| fetch.limit <= CHAT_RESYNC_MESSAGES)
    );
    assert_eq!(
        asked[1].anchor,
        Some(v2::fetch_history::Anchor::BeforeId(seeded[420]))
    );
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn only_so_many_chats_are_open_and_a_chat_can_be_closed() {
    let server = ChatServer::start(1, "Night Shift");
    let mila = seat(&server, 9).await;

    // A channel the mirror does not hold has no chat.
    assert_eq!(
        soon(mila.handle.open_chat(999)).await,
        Err(ChatError::NoSuchChannel)
    );
    assert_eq!(
        soon(mila.handle.send_message(GENERAL, NewMessage::text("x"))).await,
        Err(ChatError::NotOpen)
    );
    assert_eq!(
        soon(mila.handle.load_older(GENERAL)).await,
        Err(ChatError::NotOpen)
    );

    soon(mila.handle.open_chat(GENERAL)).await.expect("opens");
    soon(mila.handle.open_chat(RANDOM)).await.expect("opens");
    // Opening a chat again is fine.
    soon(mila.handle.open_chat(GENERAL)).await.expect("opens");
    assert_eq!(mila.handle.state().chats.len(), 2);

    soon(mila.handle.close_chat(RANDOM)).await;
    let mut reader = mila.client.reader(mila.session);
    wait_for(&mut reader, |state| state.chats.len() == 1).await;
    assert!(mila.handle.state().chats.contains(GENERAL));

    // One chat more than may be open: the one used longest ago closes.
    // That is the first room: the general chat was used after it.
    for room in ROOMS.take(MAX_OPEN_CHATS - 1) {
        soon(mila.handle.open_chat(room)).await.expect("opens");
        soon(mila.handle.open_chat(GENERAL)).await.expect("opens");
    }
    assert_eq!(mila.handle.state().chats.len(), MAX_OPEN_CHATS);
    let one_more = ROOMS.start + MAX_OPEN_CHATS as u64;
    soon(mila.handle.open_chat(one_more)).await.expect("opens");
    let state = mila.handle.state();
    assert_eq!(state.chats.len(), MAX_OPEN_CHATS);
    assert!(!state.chats.contains(ROOMS.start));
    assert!(state.chats.contains(GENERAL) && state.chats.contains(one_more));
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_reconnect_closes_the_gap_or_drops_the_window() {
    let server = ChatServer::start(1, "Night Shift");
    let seeded = server.seed(GENERAL, 2_000, 30);
    let few = server.seed(RANDOM, 2_000, 5);
    let mut mila = seat(&server, 9).await;
    soon(mila.handle.open_chat(GENERAL)).await.expect("opens");
    soon(mila.handle.open_chat(RANDOM)).await.expect("opens");
    assert_eq!(ids(&mila.handle.state(), GENERAL), seeded);
    assert_eq!(ids(&mila.handle.state(), RANDOM), few);

    // While the session is away, three messages are posted and one is
    // deleted. No event says so: the session is not there to hear it.
    server.forget(GENERAL, seeded[25]);
    let missed = server.seed(GENERAL, 2_000, 3);
    // In the other channel far more happens than a page holds.
    let flood = server.seed(RANDOM, 2_000, 150);
    server.close_all(CloseCode::ServerShutdown);

    // The session comes back, and the windows are right again.
    let mut expected: Vec<u64> = seeded.clone();
    expected.remove(25);
    expected.extend(&missed);
    let state = wait_for(&mut mila.reader, |state| {
        state.connection.is_connected() && ids(state, GENERAL) == expected
    })
    .await;
    assert!(!chat(&state, GENERAL).has_newer);

    // The gap of the other window was too large to close: the newest
    // page took its place, and there are older messages to fetch.
    let state = wait_for(&mut mila.reader, |state| {
        ids(state, RANDOM) == flood[50..] && chat(state, RANDOM).loading.is_none()
    })
    .await;
    assert!(chat(&state, RANDOM).has_older);

    // Both were asked for as the largest page there is.
    let asked = server.asked().history;
    let resync: Vec<_> = asked
        .iter()
        .filter(|fetch| fetch.limit == CHAT_RESYNC_MESSAGES)
        .collect();
    assert!(resync.iter().all(|fetch| fetch.anchor.is_none()));
    assert!(resync.iter().any(|fetch| fetch.channel_id == GENERAL));

    // Events go on from the new snapshot.
    let next = server.post(GENERAL, 2_000, "after");
    wait_for(&mut mila.reader, |state| {
        chat(state, GENERAL).newest_id() == Some(next)
    })
    .await;
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_refused_send_fails_with_its_reason_and_can_be_retried_or_discarded() {
    let server = ChatServer::start(1, "Night Shift");
    let mut mila = seat(&server, 9).await;
    soon(mila.handle.open_chat(GENERAL)).await.expect("opens");

    // No permission.
    server.knobs(|knobs| knobs.refuse_send = Some(StatusCode::PermissionDenied));
    let key = soon(
        mila.handle
            .send_message(GENERAL, NewMessage::text("may I?")),
    )
    .await
    .expect("queued");
    let state = wait_for(&mut mila.reader, |state| {
        chat(state, GENERAL)
            .messages
            .get(key)
            .is_some_and(|row| matches!(row.delivery, Delivery::Failed(_)))
    })
    .await;
    let failed = Arc::clone(chat(&state, GENERAL).messages.get(key).unwrap());
    assert!(matches!(
        failed.delivery,
        Delivery::Failed(ChatError::Request(RequestError::PermissionDenied { .. }))
    ));
    assert_eq!(failed.text, "may I?");
    assert!(server.messages(GENERAL).is_empty());
    // A message that did not fail cannot be retried, nor one that is not
    // there.
    assert_eq!(
        soon(
            mila.handle
                .retry_message(GENERAL, parties_core::MessageKey::of_id(5).unwrap())
        )
        .await,
        Err(ChatError::NoSuchMessage)
    );

    // Allowed now: the same row is sent again and becomes the message of
    // the server.
    server.knobs(|knobs| knobs.refuse_send = None);
    soon(mila.handle.retry_message(GENERAL, key))
        .await
        .expect("retried");
    wait_for(&mut mila.reader, |state| {
        delivered(state, GENERAL) == Some(vec!["may I?".to_owned()])
    })
    .await;
    assert_eq!(server.messages(GENERAL).len(), 1);

    // Too long: the client checks against the limit it knows, with the
    // error the server would find.
    let long = "x".repeat(4_001);
    assert_eq!(
        soon(mila.handle.send_message(GENERAL, NewMessage::text(long))).await,
        Err(ChatError::Text(TextError::TooLong {
            chars: 4_001,
            max: 4_000
        }))
    );
    assert_eq!(
        soon(mila.handle.send_message(GENERAL, NewMessage::text("  \n"))).await,
        Err(ChatError::Text(TextError::Empty))
    );
    // The server lowered its limit and this session has not heard: the
    // server refuses, and the row fails with what it said.
    server.set_max_message_chars(5);
    let key = soon(
        mila.handle
            .send_message(GENERAL, NewMessage::text("too long now")),
    )
    .await
    .expect("queued");
    let state = wait_for(&mut mila.reader, |state| {
        chat(state, GENERAL)
            .messages
            .get(key)
            .is_some_and(|row| matches!(row.delivery, Delivery::Failed(_)))
    })
    .await;
    assert!(matches!(
        chat(&state, GENERAL).messages.get(key).unwrap().delivery,
        Delivery::Failed(ChatError::Request(RequestError::Invalid { .. }))
    ));
    // Discarded: the row is gone, and nothing was posted.
    soon(mila.handle.discard_message(GENERAL, key))
        .await
        .expect("discarded");
    assert_eq!(
        delivered(&mila.handle.state(), GENERAL),
        Some(vec!["may I?".to_owned()])
    );
    assert_eq!(
        soon(mila.handle.discard_message(GENERAL, key)).await,
        Err(ChatError::NoSuchMessage)
    );
    assert_eq!(server.messages(GENERAL).len(), 1);
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn slow_mode_holds_the_next_message_back() {
    let server = ChatServer::start(1, "Night Shift");
    let mut mila = seat(&server, 9).await;
    soon(mila.handle.open_chat(GENERAL)).await.expect("opens");
    server.set_slow_mode(GENERAL, Duration::from_millis(3_000));

    soon(mila.handle.send_message(GENERAL, NewMessage::text("one")))
        .await
        .expect("queued");
    wait_for(&mut mila.reader, |state| {
        delivered(state, GENERAL) == Some(vec!["one".to_owned()])
    })
    .await;

    // The second message comes too soon: the server says how long to
    // wait, and the chat keeps that.
    let key = soon(mila.handle.send_message(GENERAL, NewMessage::text("two")))
        .await
        .expect("queued");
    let state = wait_for(&mut mila.reader, |state| {
        chat(state, GENERAL)
            .messages
            .get(key)
            .is_some_and(|row| matches!(row.delivery, Delivery::Failed(_)))
    })
    .await;
    let window = chat(&state, GENERAL);
    let Delivery::Failed(ChatError::SlowMode { retry_after }) =
        window.messages.get(key).unwrap().delivery.clone()
    else {
        panic!("the row failed for another reason");
    };
    assert!(retry_after > Duration::ZERO && retry_after <= Duration::from_millis(3_000));
    let until = window.send_blocked_until.expect("the wait is exposed");
    assert!(until > std::time::Instant::now());

    // Nothing is sent while the wait runs: not a new message, not the
    // failed one.
    assert!(matches!(
        soon(mila.handle.send_message(GENERAL, NewMessage::text("three"))).await,
        Err(ChatError::SlowMode { .. })
    ));
    assert!(matches!(
        soon(mila.handle.retry_message(GENERAL, key)).await,
        Err(ChatError::SlowMode { .. })
    ));
    assert_eq!(server.messages(GENERAL).len(), 1);

    // After it, the failed message goes out.
    tokio::time::sleep(until.saturating_duration_since(std::time::Instant::now())).await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    soon(mila.handle.retry_message(GENERAL, key))
        .await
        .expect("retried");
    wait_for(&mut mila.reader, |state| {
        delivered(state, GENERAL) == Some(vec!["one".to_owned(), "two".to_owned()])
    })
    .await;
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn read_markers_and_mentions_follow_two_channels() {
    let server = ChatServer::start(1, "Night Shift");
    let mut mila = seat(&server, 9).await;
    let me = mila.user_id;
    assert_eq!(me, FIRST_USER);

    // Messages in two channels, none of them open: only the markers move.
    let first = server.post(GENERAL, 2_000, "one");
    let named = v2::Mentions {
        user_ids: vec![me],
        ..v2::Mentions::default()
    };
    let second = server.post_with(GENERAL, 2_000, "two <@1000>", named);
    let third = server.post(GENERAL, 2_000, "three");
    let everyone = v2::Mentions {
        everyone: true,
        ..v2::Mentions::default()
    };
    let other_first = server.post(RANDOM, 2_000, "plain");
    let other_second = server.post_with(RANDOM, 2_000, "all of you", everyone);
    let state = wait_for(&mut mila.reader, |state| {
        state
            .read_states
            .get(RANDOM)
            .is_some_and(|marker| marker.last_message_id == other_second)
    })
    .await;
    assert!(state.is_unread(GENERAL) && state.is_unread(RANDOM));
    assert_eq!(state.mention_count(GENERAL), 1);
    assert_eq!(state.mention_count(RANDOM), 1);
    assert!(state.chats.is_empty());

    // Scrolling through the first channel: the marker follows at once,
    // and the server hears of it once, with the last position.
    soon(mila.handle.mark_read(GENERAL, first)).await;
    soon(mila.handle.mark_read(GENERAL, second)).await;
    soon(mila.handle.mark_read(GENERAL, third)).await;
    let state = wait_for(&mut mila.reader, |state| !state.is_unread(GENERAL)).await;
    assert_eq!(state.mention_count(GENERAL), 0);
    assert!(state.is_unread(RANDOM), "the other channel is as it was");
    // A marker never moves back.
    soon(mila.handle.mark_read(GENERAL, first)).await;
    soon(async {
        while server.marker(me, GENERAL) != third {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert_eq!(server.asked().acks, [(me, GENERAL, third)]);
    assert_eq!(
        mila.handle
            .state()
            .read_states
            .get(GENERAL)
            .unwrap()
            .last_read_id,
        third
    );

    // With the chat open the engine knows which message mentions the
    // user: reading up to the one before it leaves the mention.
    soon(mila.handle.open_chat(RANDOM)).await.expect("opens");
    soon(mila.handle.mark_read(RANDOM, other_first)).await;
    let state = wait_for(&mut mila.reader, |state| {
        state
            .read_states
            .get(RANDOM)
            .is_some_and(|marker| marker.last_read_id == other_first)
    })
    .await;
    assert_eq!(state.mention_count(RANDOM), 1);
    soon(mila.handle.mark_read(RANDOM, u64::MAX)).await;
    let state = wait_for(&mut mila.reader, |state| !state.is_unread(RANDOM)).await;
    assert_eq!(state.mention_count(RANDOM), 0);
    assert_eq!(
        state.read_states.get(RANDOM).unwrap().last_read_id,
        other_second,
        "the marker stops at the newest message"
    );

    // What the user writes they have read.
    soon(mila.handle.send_message(RANDOM, NewMessage::text("mine")))
        .await
        .expect("queued");
    wait_for(&mut mila.reader, |state| {
        delivered(state, RANDOM).is_some_and(|texts| texts.len() == 3) && !state.is_unread(RANDOM)
    })
    .await;

    // A server that refuses the marker gets its way: the row goes back.
    soon(async {
        while Some(server.marker(me, RANDOM)) != server.messages(RANDOM).last().copied() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    server.knobs(|knobs| knobs.refuse_ack = Some(StatusCode::PermissionDenied));
    let fourth = server.post(GENERAL, 2_000, "four");
    wait_for(&mut mila.reader, |state| state.is_unread(GENERAL)).await;
    soon(mila.handle.mark_read(GENERAL, fourth)).await;
    wait_for(&mut mila.reader, |state| !state.is_unread(GENERAL)).await;
    let state = wait_for(&mut mila.reader, |state| state.is_unread(GENERAL)).await;
    assert_eq!(state.read_states.get(GENERAL).unwrap().last_read_id, third);

    // A new connection starts from what the server has.
    server.knobs(|knobs| knobs.refuse_ack = None);
    let before = mila.handle.state().server_session_id;
    server.close_all(CloseCode::ServerShutdown);
    let state = wait_for(&mut mila.reader, |state| {
        state.connection.is_connected() && state.server_session_id != before
    })
    .await;
    assert!(state.is_unread(GENERAL));
    assert_eq!(state.read_states.get(GENERAL).unwrap().last_read_id, third);
    assert!(!state.is_unread(RANDOM));
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn typing_appears_and_ends() {
    let server = ChatServer::start(1, "Night Shift");
    let mut mila = seat(&server, 9).await;
    let mut jonas = seat(&server, 10).await;
    soon(mila.handle.open_chat(GENERAL)).await.expect("opens");
    soon(jonas.handle.open_chat(GENERAL)).await.expect("opens");

    // Every key is reported; the server hears of the first.
    for _ in 0..5 {
        soon(jonas.handle.typing(GENERAL)).await;
    }
    let state = wait_for(&mut mila.reader, |state| {
        !chat(state, GENERAL).typing.is_empty()
    })
    .await;
    assert_eq!(&*chat(&state, GENERAL).typing, [jonas.user_id]);
    assert_eq!(server.asked().typing, [(jonas.user_id, GENERAL)]);
    // The user is not shown their own typing.
    assert!(chat(&jonas.handle.state(), GENERAL).typing.is_empty());

    // The message ends it, on both sides: the row goes, and the next key
    // is told at once.
    soon(jonas.handle.send_message(GENERAL, NewMessage::text("done")))
        .await
        .expect("queued");
    wait_for(&mut mila.reader, |state| {
        chat(state, GENERAL).typing.is_empty() && ids(state, GENERAL).len() == 1
    })
    .await;
    wait_for(&mut jonas.reader, |state| {
        delivered(state, GENERAL).is_some_and(|texts| texts.len() == 1)
    })
    .await;
    soon(jonas.handle.typing(GENERAL)).await;
    let started = std::time::Instant::now();
    wait_for(&mut mila.reader, |state| {
        !chat(state, GENERAL).typing.is_empty()
    })
    .await;
    assert_eq!(server.asked().typing.len(), 2);

    // Nothing more comes: the row ends by itself after ten seconds.
    let ended = tokio::time::timeout(
        Duration::from_secs(15),
        mila.reader
            .wait_for(|state| chat(state, GENERAL).typing.is_empty()),
    )
    .await
    .expect("the row ends");
    assert!(ended.is_some());
    let lasted = started.elapsed();
    assert!(
        lasted >= Duration::from_secs(9) && lasted <= Duration::from_secs(13),
        "the row lasted {lasted:?}"
    );
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn search_and_pins_come_in_pages() {
    let server = ChatServer::start(1, "Night Shift");
    let seeded = server.seed(GENERAL, 2_000, 60);
    let other = server.post(RANDOM, 2_001, "a message elsewhere");
    let mila = seat(&server, 9).await;

    // The first page, newest first.
    let query = SearchQuery {
        text: "  message ".to_owned(),
        channel_id: Some(GENERAL),
        limit: 25,
        ..SearchQuery::default()
    };
    let page = soon(mila.handle.search_messages(query.clone()))
        .await
        .expect("a page");
    assert_eq!(page.messages.len(), 25);
    assert!(!page.reached_end);
    assert_eq!(page.dropped, 0);
    let found: Vec<u64> = page
        .messages
        .iter()
        .filter_map(|row| row.key.server_id())
        .collect();
    let mut expected: Vec<u64> = seeded[35..].to_vec();
    expected.reverse();
    assert_eq!(found, expected);

    // The next pages continue behind the last message of the one before.
    let mut before = found.last().copied();
    let mut total = found.len();
    loop {
        let page = soon(mila.handle.search_messages(SearchQuery {
            before_id: before,
            ..query.clone()
        }))
        .await
        .expect("a page");
        total += page.messages.len();
        before = page.messages.last().and_then(|row| row.key.server_id());
        if page.reached_end {
            break;
        }
    }
    assert_eq!(total, 60);

    // Every channel, one author.
    let page = soon(mila.handle.search_messages(SearchQuery {
        text: "message".to_owned(),
        author_id: Some(2_001),
        ..SearchQuery::default()
    }))
    .await
    .expect("a page");
    assert_eq!(page.messages.len(), 1);
    assert_eq!(page.messages[0].key.server_id(), Some(other));
    assert!(page.reached_end);

    // A query that breaks the rules is not sent.
    assert_eq!(
        soon(mila.handle.search_messages(SearchQuery::default())).await,
        Err(ChatError::Text(TextError::Empty))
    );

    // The search is not kept: no chat was opened by it.
    assert!(mila.handle.state().chats.is_empty());
    server.shutdown().await;
}
