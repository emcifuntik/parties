//! What puts something into a chat shares one budget of requests
//! (`docs/architecture/03-protocol-v2.md`, "Rate classes"), and a message
//! takes ten files. An announcement of an upload or a message that is
//! refused for its rate waits for the time the server names and goes by
//! itself, in order and once.

mod support;

use core::time::Duration;

use parties_core::limits::{MAX_MESSAGE_REFUSALS, MAX_OPEN_CHATS};
use parties_core::{
    ChatError, Connect, Delivery, MessageKey, NewMessage, NewUpload, RequestError, ServerRef,
    SessionHandle, SessionReader, SessionState, TransferError, TransferId, TransferStatus,
};
use parties_proto::bytes::Bytes;
use parties_proto::codes::CloseCode;
use parties_proto::limits::{MAX_ATTACHMENTS_PER_MESSAGE, RateClass, RateLimit};
use parties_proto::v2::{self, ChannelKind, StatusCode};
use parties_server::net::limits::NetLimits;
use parties_server::net::rate::RateBudgets;
use support::chat::{Asked, ChatServer, RANDOM, ROOMS};
use support::real::RealServer;
use support::{Client, GENERAL, soon, wait_for};

struct Seat {
    /// Keeps the engine of the session alive.
    _client: Client,
    handle: SessionHandle,
    reader: SessionReader,
}

async fn seat(server: &ChatServer) -> Seat {
    let client = Client::new(9);
    let session = client.join_link(&server.link()).await;
    let handle = client.engine.session(session).expect("the session");
    let reader = client.reader(session);
    soon(handle.open_chat(GENERAL)).await.expect("opens");
    Seat {
        _client: client,
        handle,
        reader,
    }
}

/// A real server with the budget for the chat of 2.0.0-beta.2, which is in
/// use: five requests, and one more a second.
fn server_of_beta_2(seed: u8) -> RealServer {
    let five = RateLimit {
        count: 5,
        period: Duration::from_secs(5),
        burst: 5,
    };
    RealServer::start_with_limits(
        seed,
        NetLimits {
            rate_budgets: RateBudgets::default().with(RateClass::ChatSend, five),
            ..NetLimits::default()
        },
    )
}

/// The owner of a new real server, with the chat of a new channel open.
async fn owner(server: &RealServer) -> (Seat, u64) {
    let client = Client::new(9);
    let reference = ServerRef::link(&server.link(None))
        .expect("a link")
        .with_display_name("Mila")
        .with_join_code(server.owner_code());
    let Connect::Connected(session) = soon(client.engine.connect(reference))
        .await
        .expect("the server admits the session")
    else {
        panic!("a link vouches for the key");
    };
    let handle = client.engine.session(session).expect("the session");
    let reader = client.reader(session);
    let room = soon(handle.request(v2::CreateChannel {
        kind: ChannelKind::Text as i32,
        name: "kitchen".to_owned(),
        ..v2::CreateChannel::default()
    }))
    .await
    .expect("a channel")
    .id;
    soon(handle.open_chat(room)).await.expect("opens");
    let seat = Seat {
        _client: client,
        handle,
        reader,
    };
    (seat, room)
}

async fn upload(handle: &SessionHandle, channel_id: u64, name: String) -> TransferId {
    let bytes = Bytes::from(name.clone().into_bytes().repeat(1_000));
    soon(handle.upload(channel_id, NewUpload::bytes(name, bytes)))
        .await
        .expect("the upload starts")
}

fn status(state: &SessionState, id: TransferId) -> Option<TransferStatus> {
    state.transfers.get(id).map(|row| row.status.clone())
}

/// Whether an upload is done. A failed one ends the test.
fn is_done(state: &SessionState, id: TransferId) -> bool {
    let status = status(state, id).expect("the row of the upload");
    assert!(
        !matches!(status, TransferStatus::Failed(_)),
        "an upload ended as {status:?}"
    );
    status == TransferStatus::Done
}

async fn send(handle: &SessionHandle, channel_id: u64, text: &str) -> MessageKey {
    soon(handle.send_message(channel_id, NewMessage::text(text)))
        .await
        .expect("queued")
}

/// How a message of the user stands; `None` once the server holds it, or
/// when it is gone.
fn delivery(state: &SessionState, channel_id: u64, key: MessageKey) -> Option<Delivery> {
    let chat = state.chats.get(channel_id).expect("the chat is open");
    chat.messages.get(key).map(|row| row.delivery.clone())
}

/// The messages the members wrote, as the window of a chat has them.
fn texts(state: &SessionState, channel_id: u64) -> Vec<String> {
    let chat = state.chats.get(channel_id).expect("the chat is open");
    let written = chat.messages.values().filter(|row| row.system.is_none());
    written.map(|row| row.text.clone()).collect()
}

/// Waits until `count` messages are in the window and the server holds all
/// of them. One that fails ends the test.
async fn delivered(
    reader: &mut SessionReader,
    channel_id: u64,
    count: usize,
) -> std::sync::Arc<SessionState> {
    wait_for(reader, |state| {
        let chat = state.chats.get(channel_id).expect("the chat is open");
        for row in chat.messages.values() {
            let failed = matches!(row.delivery, Delivery::Failed(_));
            assert!(!failed, "a message is {:?}", row.delivery);
        }
        let mut rows = chat.messages.values();
        texts(state, channel_id).len() == count && rows.all(|row| row.delivery == Delivery::Sent)
    })
    .await
}

/// Waits until a message failed, and returns why.
async fn failure(reader: &mut SessionReader, channel_id: u64, key: MessageKey) -> ChatError {
    let state = wait_for(reader, |state| {
        delivery(state, channel_id, key) != Some(Delivery::Sending)
    })
    .await;
    match delivery(&state, channel_id, key) {
        Some(Delivery::Failed(error)) => error,
        other => panic!("the message is {other:?}"),
    }
}

/// Waits until the scripted server counted so many.
async fn counted(server: &ChatServer, count: impl Fn(&Asked) -> usize, at_least: usize) {
    soon(async {
        while count(&server.asked()) < at_least {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await;
}

/// Waits until the server refused so many announcements of uploads.
async fn refused(server: &ChatServer, at_least: usize) {
    counted(server, |asked| asked.uploads_refused, at_least).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn ten_files_chosen_at_once_and_their_message_get_through_the_budget_of_the_real_server() {
    let server = server_of_beta_2(202);
    let (mut mila, room) = owner(&server).await;
    let connection = mila.handle.state().server_session_id;

    let mut uploads = Vec::new();
    for index in 0..MAX_ATTACHMENTS_PER_MESSAGE {
        uploads.push(upload(&mila.handle, room, format!("photo {index}.bin")).await);
    }
    for id in &uploads {
        wait_for(&mut mila.reader, |state| is_done(state, *id)).await;
    }
    // The button of the window comes alive with the last upload, and is
    // pressed in that moment.
    let message = NewMessage {
        text: "the holiday".to_owned(),
        attachments: uploads,
        ..NewMessage::default()
    };
    soon(mila.handle.send_message(room, message))
        .await
        .expect("queued");

    // The message needs a place in the same budget. Nobody sends it again,
    // and it is there once.
    let state = delivered(&mut mila.reader, room, 1).await;
    let window = state.chats.get(room).expect("the chat is open");
    let message = window
        .messages
        .values()
        .find(|row| row.text == "the holiday")
        .expect("the message");
    assert_eq!(message.attachments.len(), MAX_ATTACHMENTS_PER_MESSAGE);
    // The event that announces it may come before the answer, with which
    // the uploads go.
    wait_for(&mut mila.reader, |state| state.transfers.is_empty()).await;
    assert_eq!(state.server_session_id, connection, "one connection");

    // The budget was met, and not run against.
    let refusals = server.server.probe().rate_limited;
    let bound = 2 * MAX_ATTACHMENTS_PER_MESSAGE as u64;
    assert!((1..bound).contains(&refusals), "{refusals} refusals");
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn messages_written_faster_than_the_budget_arrive_once_and_in_order() {
    let server = server_of_beta_2(203);
    let (mut mila, room) = owner(&server).await;
    let written: Vec<String> = (0..9).map(|index| format!("line {index}")).collect();
    for text in &written {
        send(&mila.handle, room, text).await;
    }
    let state = delivered(&mut mila.reader, room, written.len()).await;
    assert_eq!(texts(&state, room), written);
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_upload_that_waits_for_the_budget_can_be_cancelled() {
    let server = ChatServer::start(1, "Night Shift");
    let mut mila = seat(&server).await;
    server.knobs(|knobs| knobs.refuse_upload = Some(StatusCode::RateLimited));

    let waits = upload(&mila.handle, GENERAL, "waits.bin".to_owned()).await;
    let next = upload(&mila.handle, GENERAL, "next.bin".to_owned()).await;
    refused(&server, 2).await;
    assert!(soon(mila.handle.cancel_transfer(waits)).await);
    let state = mila.handle.state();
    assert_eq!(status(&state, waits), None, "the row went at once");
    let chat = state.chats.get(GENERAL).expect("the chat is open");
    assert_eq!(chat.uploads.as_ref(), [next], "the draft holds the other");

    // The other one is announced again by itself, and the one that was
    // cancelled is not.
    server.knobs(|knobs| knobs.refuse_upload = None);
    wait_for(&mut mila.reader, |state| is_done(state, next)).await;
    assert_eq!(status(&mila.handle.state(), waits), None);
    assert_eq!(server.uploads().len(), 1, "the server took one file");
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_upload_that_waits_for_the_budget_survives_a_lost_connection() {
    let server = ChatServer::start(1, "Night Shift");
    let mut mila = seat(&server).await;
    server.knobs(|knobs| knobs.refuse_upload = Some(StatusCode::RateLimited));
    let id = upload(&mila.handle, GENERAL, "waits.bin".to_owned()).await;
    refused(&server, 1).await;

    let connection = mila.handle.state().server_session_id;
    server.close_all(CloseCode::ServerShutdown);
    wait_for(&mut mila.reader, |state| {
        state.server_session_id != connection
    })
    .await;
    // Refused on the next connection too, until the server takes it.
    refused(&server, server.asked().uploads_refused + 1).await;
    server.knobs(|knobs| knobs.refuse_upload = None);
    wait_for(&mut mila.reader, |state| is_done(state, id)).await;
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_message_that_waits_for_the_budget_can_be_discarded() {
    let server = ChatServer::start(1, "Night Shift");
    let mut mila = seat(&server).await;
    server.knobs(|knobs| knobs.refuse_send = Some(StatusCode::RateLimited));
    let first = send(&mila.handle, GENERAL, "first").await;
    send(&mila.handle, GENERAL, "second").await;

    // It cannot be taken back while its request is under way, only while it
    // waits.
    soon(async {
        while mila.handle.discard_message(GENERAL, first).await.is_err() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await;
    let state = mila.handle.state();
    assert_eq!(delivery(&state, GENERAL, first), None);
    assert_eq!(texts(&state, GENERAL), ["second"], "the other one waits on");

    server.knobs(|knobs| knobs.refuse_send = None);
    let state = delivered(&mut mila.reader, GENERAL, 1).await;
    assert_eq!(texts(&state, GENERAL), ["second"]);
    assert_eq!(server.messages(GENERAL).len(), 1);
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_message_the_server_goes_on_refusing_fails_and_can_be_sent_again() {
    let server = ChatServer::start(1, "Night Shift");
    let mut mila = seat(&server).await;
    server.knobs(|knobs| knobs.refuse_send = Some(StatusCode::RateLimited));
    let key = send(&mila.handle, GENERAL, "hello?").await;
    let behind = send(&mila.handle, GENERAL, "anybody?").await;
    counted(&server, |asked| asked.sends_refused, 3).await;
    let error = failure(&mut mila.reader, GENERAL, key).await;
    assert!(matches!(error, ChatError::SlowMode { .. }), "{error:?}");
    // The one behind it fails with it, and does not wait as long again.
    let error = failure(&mut mila.reader, GENERAL, behind).await;
    assert!(matches!(error, ChatError::SlowMode { .. }), "{error:?}");
    let refusals = server.asked().sends_refused;
    assert_eq!(refusals, usize::from(MAX_MESSAGE_REFUSALS), "all of one");
    assert!(server.messages(GENERAL).is_empty());

    server.knobs(|knobs| knobs.refuse_send = None);
    // The channel takes nothing until the time the server named is over.
    soon(async {
        while mila.handle.retry_message(GENERAL, key).await.is_err() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await;
    soon(mila.handle.discard_message(GENERAL, behind))
        .await
        .expect("discarded");
    let state = delivered(&mut mila.reader, GENERAL, 1).await;
    assert_eq!(texts(&state, GENERAL), ["hello?"]);
    server.shutdown().await;
}

/// The slow mode of a channel binds the member, and what the server names is
/// no longer than the rate can ask for: the message waits as in any channel.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_short_wait_is_the_rate_in_a_channel_with_slow_mode_too() {
    let server = ChatServer::start(1, "Night Shift");
    server.set_slow_mode(GENERAL, Duration::from_secs(3));
    let mut mila = seat(&server).await;
    let state = mila.handle.state();
    let channel = state.channels.get(GENERAL).expect("the channel");
    assert_eq!(channel.slow_mode_seconds, 3, "the client knows of it");

    server.knobs(|knobs| knobs.refuse_send = Some(StatusCode::RateLimited));
    let message = NewMessage::text("in a moment");
    let key = send_refused(&server, &mila, GENERAL, message).await;
    let state = mila.handle.state();
    assert_eq!(delivery(&state, GENERAL, key), Some(Delivery::Sending));

    server.knobs(|knobs| knobs.refuse_send = None);
    let state = delivered(&mut mila.reader, GENERAL, 1).await;
    assert_eq!(texts(&state, GENERAL), ["in a moment"]);
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_message_that_waits_for_the_budget_fails_with_the_connection() {
    let server = ChatServer::start(1, "Night Shift");
    let mut mila = seat(&server).await;
    server.knobs(|knobs| knobs.refuse_send = Some(StatusCode::RateLimited));
    let message = NewMessage::text("are you there?");
    let key = send_refused(&server, &mila, GENERAL, message).await;
    server.close_all(CloseCode::ServerShutdown);
    assert_eq!(
        failure(&mut mila.reader, GENERAL, key).await,
        ChatError::Request(RequestError::Disconnected)
    );
    assert_eq!(texts(&mila.handle.state(), GENERAL), ["are you there?"]);
    server.shutdown().await;
}

/// Sends a message to a server that refuses them, and waits until it
/// counted two refusals. A message that is alone is sent the second time
/// only after the client read the first refusal, so it knows from here on
/// that the budget is empty.
async fn send_refused(
    server: &ChatServer,
    mila: &Seat,
    to: u64,
    message: NewMessage,
) -> MessageKey {
    let before = server.asked().sends_refused;
    let key = soon(mila.handle.send_message(to, message))
        .await
        .expect("queued");
    counted(server, |asked| asked.sends_refused, before + 2).await;
    key
}

/// A message with one file, which is at the server.
async fn with_a_file(mila: &mut Seat, channel_id: u64, text: &str) -> NewMessage {
    let file = upload(&mila.handle, channel_id, "photo.bin".to_owned()).await;
    wait_for(&mut mila.reader, |state| is_done(state, file)).await;
    NewMessage {
        text: text.to_owned(),
        attachments: vec![file],
        ..NewMessage::default()
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn uploads_are_announced_after_a_message_that_waits() {
    let server = ChatServer::start(1, "Night Shift");
    let mut mila = seat(&server).await;
    server.knobs(|knobs| knobs.refuse_send = Some(StatusCode::RateLimited));
    send_refused(&server, &mila, GENERAL, NewMessage::text("first")).await;

    // The server would take it. Its size is known once the file was read,
    // and it is announced in the same step.
    let file = upload(&mila.handle, GENERAL, "later.bin".to_owned()).await;
    wait_for(&mut mila.reader, |state| {
        state.transfers.get(file).is_some_and(|row| row.size != 0)
    })
    .await;
    let refusals = server.asked().sends_refused;
    counted(&server, |asked| asked.sends_refused, refusals + 1).await;
    assert!(server.uploads().is_empty(), "nothing was announced");

    server.knobs(|knobs| knobs.refuse_send = None);
    delivered(&mut mila.reader, GENERAL, 1).await;
    wait_for(&mut mila.reader, |state| is_done(state, file)).await;
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_oldest_message_goes_first_whatever_its_channel() {
    let server = ChatServer::start(1, "Night Shift");
    let mut mila = seat(&server).await;
    soon(mila.handle.open_chat(RANDOM)).await.expect("opens");
    server.knobs(|knobs| knobs.refuse_send = Some(StatusCode::RateLimited));
    // The channels are gone through by their number.
    const { assert!(GENERAL < RANDOM) };
    send(&mila.handle, RANDOM, "older").await;
    send_refused(&server, &mila, GENERAL, NewMessage::text("newer")).await;

    server.knobs(|knobs| knobs.refuse_send = None);
    delivered(&mut mila.reader, RANDOM, 1).await;
    delivered(&mut mila.reader, GENERAL, 1).await;
    // The server numbers the messages in the order they come.
    assert!(server.messages(RANDOM)[0] < server.messages(GENERAL)[0]);
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_message_goes_on_when_the_older_one_before_it_fails() {
    let server = ChatServer::start(1, "Night Shift");
    let mut mila = seat(&server).await;
    soon(mila.handle.open_chat(RANDOM)).await.expect("opens");
    let older = with_a_file(&mut mila, RANDOM, "older").await;
    let file = older.attachments[0];
    server.knobs(|knobs| knobs.refuse_send = Some(StatusCode::RateLimited));
    let older = send_refused(&server, &mila, RANDOM, older).await;
    send(&mila.handle, GENERAL, "newer").await;

    // Its file is taken away, so it fails in a round in which the channel
    // with the lower number was passed over already.
    assert!(soon(mila.handle.cancel_transfer(file)).await);
    let error = failure(&mut mila.reader, RANDOM, older).await;
    assert!(matches!(error, ChatError::Upload(_)), "{error:?}");
    server.knobs(|knobs| knobs.refuse_send = None);
    delivered(&mut mila.reader, GENERAL, 1).await;
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_chat_that_is_closed_goes_when_its_message_is_delivered() {
    let server = ChatServer::start(1, "Night Shift");
    let mut mila = seat(&server).await;
    let message = with_a_file(&mut mila, GENERAL, "the holiday").await;
    server.knobs(|knobs| knobs.refuse_send = Some(StatusCode::RateLimited));
    send_refused(&server, &mila, GENERAL, message).await;

    soon(mila.handle.close_chat(GENERAL)).await;
    soon(mila.handle.open_chat(RANDOM)).await.expect("opens");
    assert!(mila.handle.state().chats.contains(GENERAL));
    // It is there for its message only. A file that is picked now would go
    // with the chat, and is refused instead.
    let late = NewUpload::bytes("late.bin", Bytes::from_static(b"late"));
    assert_eq!(
        soon(mila.handle.upload(GENERAL, late)).await,
        Err(TransferError::NotOpen)
    );

    server.knobs(|knobs| knobs.refuse_send = None);
    wait_for(&mut mila.reader, |state| !state.chats.contains(GENERAL)).await;
    assert_eq!(server.messages(GENERAL).len(), 1);
    soon(mila.handle.open_chat(GENERAL)).await.expect("opens");
    let state = delivered(&mut mila.reader, GENERAL, 1).await;
    let chat = state.chats.get(GENERAL).expect("the chat is open");
    let message = chat.messages.values().next().expect("the message");
    assert_eq!(message.text, "the holiday");
    assert_eq!(message.attachments.len(), 1);
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_chat_that_is_closed_keeps_the_message_that_failed() {
    let server = ChatServer::start(1, "Night Shift");
    let mut mila = seat(&server).await;
    let message = with_a_file(&mut mila, GENERAL, "the holiday").await;
    server.knobs(|knobs| knobs.refuse_send = Some(StatusCode::RateLimited));
    let key = send_refused(&server, &mila, GENERAL, message).await;
    soon(mila.handle.close_chat(GENERAL)).await;

    // As many chats as may be open, and the one with the message was used
    // before all of them.
    for room in ROOMS.take(MAX_OPEN_CHATS) {
        soon(mila.handle.open_chat(room)).await.expect("opens");
    }
    server.knobs(|knobs| knobs.refuse_send = Some(StatusCode::PermissionDenied));
    failure(&mut mila.reader, GENERAL, key).await;
    let state = mila.handle.state();
    assert_eq!(state.chats.len(), MAX_OPEN_CHATS);
    assert_eq!(texts(&state, GENERAL), ["the holiday"]);

    // The user comes back and sends it again, with its file.
    server.knobs(|knobs| knobs.refuse_send = None);
    soon(mila.handle.open_chat(GENERAL)).await.expect("opens");
    soon(mila.handle.retry_message(GENERAL, key))
        .await
        .expect("sent again");
    let state = delivered(&mut mila.reader, GENERAL, 1).await;
    let chat = state.chats.get(GENERAL).expect("the chat stays open");
    let message = chat.messages.values().next().expect("the message");
    assert_eq!(message.attachments.len(), 1);
    // A chat the user came back to takes files as any other.
    with_a_file(&mut mila, GENERAL, "more").await;
    server.shutdown().await;
}
