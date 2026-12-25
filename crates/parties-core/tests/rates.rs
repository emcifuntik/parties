//! What a session does with a request the server refuses for its rate
//! (`docs/architecture/08-client-design.md` section 2, "Requests the server
//! puts off"): it is made again when the server said, once, for as long as
//! it is wanted.

#[path = "rates/rooms.rs"]
mod rooms;
mod support;

use core::time::Duration;
use std::time::Instant;

use parties_core::{
    Change, Delivery, NewMessage, PictureHash, PictureLookup, RequestError, SessionHandle,
};
use parties_proto::bulk::{self, picture_parts};
use parties_proto::bytes::Bytes;
use parties_proto::limits::RateClass;
use parties_proto::v2::client_frame::Body;
use parties_proto::v2::response::Payload;
use parties_proto::v2::{
    self, ChannelKind, PictureFormat, Ready, Response, Status, StatusCode, TrackKind, VoiceState,
    event,
};
use support::{
    Client, GENERAL, LOBBY, ME, Peer, TestServer, channel, config, next_changes, snapshot, soon,
    wait_for,
};

/// The second voice room of these tests.
const STAGE: u64 = 60;

/// What the server of these tests says to wait.
const WAIT: Duration = Duration::from_millis(300);

struct Party {
    _server: TestServer,
    client: Client,
    handle: SessionHandle,
    peer: Peer,
}

async fn party_of(ready: Ready, client: Client) -> Party {
    let mut server = TestServer::start(1, ready);
    let session = client.join(&server).await;
    let peer = server.peer().await;
    let handle = client.engine.session(session).expect("the session");
    Party {
        _server: server,
        client,
        handle,
        peer,
    }
}

async fn party() -> Party {
    let mut ready = snapshot("Night Shift");
    ready
        .channels
        .push(channel(STAGE, ChannelKind::Voice, "stage"));
    party_of(ready, Client::new(9)).await
}

fn put_off() -> Status {
    Status {
        code: StatusCode::RateLimited as i32,
        retry_after_ms: u32::try_from(WAIT.as_millis()).expect("short"),
        ..Status::default()
    }
}

impl Party {
    /// Refuses the next request for its rate, and returns it when it comes
    /// again, not before the wait is over.
    async fn put_off_once(&mut self) -> (u32, Body) {
        let first = self.peer.request().await;
        let refused = Instant::now();
        self.peer.status(first.request_id, put_off()).await;
        let again = self.peer.request().await;
        assert!(refused.elapsed() >= WAIT, "{:?}", refused.elapsed());
        assert_eq!(again.reason, first.reason);
        assert_eq!(again.body, first.body);
        (again.request_id, again.body.expect("a request has a body"))
    }

    /// The id of the next request for the microphone's track, which nothing
    /// else comes before.
    async fn microphone_request(&mut self) -> u32 {
        loop {
            if let Some(id) = self.peer.microphone_requests.pop() {
                return id;
            }
            // Reads such a request too, and puts it aside.
            let other = tokio::time::timeout(Duration::from_millis(20), self.peer.request());
            assert!(other.await.is_err(), "the session asked for something else");
        }
    }

    /// The server says which voice room the session is in.
    async fn moved_to(&mut self, channel_id: u64) {
        let session_id = self.peer.session_id;
        let state = VoiceState {
            session_id,
            user_id: ME,
            channel_id,
            ..VoiceState::default()
        };
        let body = event::Body::VoiceStateUpdated(v2::VoiceStateUpdated { state: Some(state) });
        self.peer.event(body).await;
    }
}

/// The next bulk stream is answered with `status`.
async fn refuse_bulk(peer: &mut Peer, status: Status) {
    let mut stream = peer.bulk().await;
    let id = stream.request.request_id;
    stream.send(&[bulk::failure(id, status)]).await;
    stream.finish();
}

/// The next bulk stream is answered with `payload`.
async fn answer_bulk(peer: &mut Peer, payload: Payload) {
    let mut stream = peer.bulk().await;
    let response = Response {
        request_id: stream.request.request_id,
        payload: Some(payload),
        ..Response::default()
    };
    stream.send(&[response]).await;
    stream.finish();
}

/// Asks for a voice room. The press is made before this returns; the task
/// waits for its answer.
async fn press(handle: &SessionHandle, room: u64) -> tokio::task::JoinHandle<Answer> {
    let handle = handle.clone();
    let join = tokio::spawn(async move { handle.join_voice(room, &[]).await });
    tokio::time::sleep(Duration::from_millis(30)).await;
    join
}

type Answer = Result<(), RequestError>;

fn joined_room(body: Option<&Body>) -> Option<u64> {
    match body {
        Some(Body::JoinVoice(join)) => Some(join.channel_id),
        _ => None,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_request_that_is_put_off_is_made_again_when_the_server_said() {
    let mut party = party().await;
    let handle = party.handle.clone();
    let (answer, ()) = tokio::join!(
        handle.request_with_reason(v2::KickMember { user_id: 8 }, "spam"),
        async {
            let (id, _) = party.put_off_once().await;
            party.peer.ok(id, None).await;
        }
    );
    assert_eq!(answer, Ok(()), "the caller hears of what came of it");

    // A page, on streams of its own.
    let (answer, ()) = tokio::join!(handle.fetch(v2::ListJoinCodes::default()), async {
        refuse_bulk(&mut party.peer, put_off()).await;
        let page = v2::JoinCodePage::default();
        answer_bulk(&mut party.peer, Payload::ListJoinCodes(page)).await;
    });
    assert_eq!(answer, Ok(v2::JoinCodePage::default()));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_caller_whose_time_ends_before_the_wait_hears_of_the_rate() {
    let mut config = config();
    config.request_timeout = Duration::from_millis(200);
    let mut party = party_of(snapshot("Night Shift"), Client::with_config(9, config)).await;
    let handle = party.handle.clone();
    let (answer, ()) = tokio::join!(handle.request(v2::KickMember { user_id: 8 }), async {
        let first = party.peer.request().await;
        party.peer.status(first.request_id, put_off()).await;
    });
    let class = RateClass::Admin;
    assert_eq!(
        answer,
        Err(RequestError::RateLimited {
            retry_after: WAIT,
            class
        })
    );
    // It is not made again: the next request is another one.
    tokio::time::sleep(2 * WAIT).await;
    let (answer, ()) = tokio::join!(handle.request(v2::LeaveVoice {}), async {
        let next = party.peer.request().await;
        assert!(matches!(next.body, Some(Body::LeaveVoice(_))), "{next:?}");
        party.peer.ok(next.request_id, None).await;
    });
    assert_eq!(answer, Ok(()));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_message_that_is_put_off_is_sent_once_and_never_fails() {
    let mut party = party().await;
    let handle = party.handle.clone();
    let opened = tokio::spawn({
        let handle = handle.clone();
        async move { handle.open_chat(GENERAL).await }
    });
    let history = Payload::FetchHistory(v2::HistoryPage {
        reached_start: true,
        reached_end: true,
        ..v2::HistoryPage::default()
    });
    answer_bulk(&mut party.peer, history).await;
    soon(opened).await.expect("runs").expect("opens");

    let mut failed = party.client.reader(handle.id());
    let watch = tokio::spawn(async move {
        let failure = failed.wait_for(|state| {
            let chat = state.chats.get(GENERAL).expect("open");
            let row = chat.messages.values().next();
            row.is_some_and(|row| matches!(row.delivery, Delivery::Failed(_)))
        });
        failure.await.is_some()
    });
    soon(handle.send_message(GENERAL, NewMessage::text("one")))
        .await
        .expect("queued");
    // The second one waits for the first: they keep their order.
    soon(handle.send_message(GENERAL, NewMessage::text("two")))
        .await
        .expect("queued");
    let (mut id, mut body) = party.put_off_once().await;
    for (number, expected) in [(500, "one"), (501, "two")] {
        let Body::SendMessage(send) = &body else {
            panic!("a message was expected: {body:?}");
        };
        assert_eq!(send.text, expected);
        let message = v2::Message {
            id: number,
            channel_id: GENERAL,
            author_id: ME,
            text: send.text.clone(),
            ..v2::Message::default()
        };
        let sent = Payload::SendMessage(v2::MessageResult {
            message: Some(message),
            former_members: Vec::new(),
        });
        party.peer.ok(id, Some(sent)).await;
        if expected == "one" {
            let next = party.peer.request().await;
            (id, body) = (next.request_id, next.body.expect("a body"));
        }
    }
    let mut reader = party.client.reader(handle.id());
    let state = wait_for(&mut reader, |state| {
        let chat = state.chats.get(GENERAL).expect("open");
        let sent = |id: &u64| {
            chat.messages
                .values()
                .any(|row| row.key.server_id() == Some(*id))
        };
        [500, 501].iter().all(sent)
    })
    .await;
    assert_eq!(state.chats.get(GENERAL).expect("open").messages.len(), 2);
    assert!(!watch.is_finished(), "no message was shown as failed");
    watch.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_read_marker_that_is_put_off_arrives() {
    let mut party = party().await;
    party
        .peer
        .event(event::Body::MessageCreated(v2::MessageCreated {
            message: Some(v2::Message {
                id: 700,
                channel_id: GENERAL,
                author_id: 8,
                text: "hello".to_owned(),
                ..v2::Message::default()
            }),
            former_members: Vec::new(),
        }))
        .await;
    let mut reader = party.client.reader(party.handle.id());
    wait_for(&mut reader, |state| state.is_unread(GENERAL)).await;
    party.handle.mark_read(GENERAL, 700).await;
    let (id, body) = party.put_off_once().await;
    assert!(matches!(body, Body::AckRead(ack) if ack.message_id == 700));
    party.peer.ok(id, None).await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(!party.handle.state().is_unread(GENERAL));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn of_the_rooms_asked_for_meanwhile_only_the_last_is_joined() {
    let mut party = party().await;
    let handle = party.handle.clone();
    let first = press(&handle, LOBBY).await;
    let under_way = party.peer.request().await;
    assert_eq!(joined_room(under_way.body.as_ref()), Some(LOBBY));

    // Three more presses while the first is under way: the last is the
    // stage, and the user mutes themselves on the way.
    let second = press(&handle, STAGE).await;
    let third = press(&handle, LOBBY).await;
    let last = press(&handle, STAGE).await;
    assert_eq!(soon(handle.set_muted(true)).await, Ok(()));

    // The first is refused for the rate: it is not made again, the last
    // room is asked for in its place.
    party.peer.status(under_way.request_id, put_off()).await;
    let next = party.peer.request().await;
    assert_eq!(joined_room(next.body.as_ref()), Some(STAGE));
    assert!(
        matches!(next.body, Some(Body::JoinVoice(join)) if join.self_muted),
        "it says what the user set last"
    );
    party.moved_to(STAGE).await;
    party.peer.ok(next.request_id, None).await;
    for press in [first, second, third, last] {
        assert_eq!(soon(press).await.expect("runs"), Ok(()));
    }
    assert_eq!(party.handle.state().voice.channel_id, Some(STAGE));
    assert!(party.handle.state().voice.muted);
    // Nothing else is asked for but the microphone's track.
    let track = soon(party.microphone_request()).await;
    party.peer.ok(track, None).await;
    let leave = tokio::spawn(async move { handle.leave_voice().await });
    let next = party.peer.request().await;
    assert!(matches!(next.body, Some(Body::LeaveVoice(_))), "{next:?}");
    party.peer.ok(next.request_id, None).await;
    assert_eq!(soon(leave).await.expect("runs"), Ok(()));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_mute_on_the_way_into_a_room_is_told_there() {
    let mut party = party().await;
    let handle = party.handle.clone();
    let join = press(&handle, LOBBY).await;
    let under_way = party.peer.request().await;
    // The join that is under way says that the user is not muted.
    assert_eq!(soon(handle.set_muted(true)).await, Ok(()));
    party.moved_to(LOBBY).await;
    party.peer.ok(under_way.request_id, None).await;
    assert_eq!(soon(join).await.expect("runs"), Ok(()));
    assert!(party.handle.state().voice.muted, "the user's word stands");

    // Put off, and changed once more meanwhile: what is told is the last.
    let first = party.peer.request().await;
    assert!(
        matches!(first.body, Some(Body::SetVoiceState(flags)) if flags.self_muted == Some(true))
    );
    party.peer.status(first.request_id, put_off()).await;
    let undone = tokio::spawn(async move { handle.set_muted(false).await });
    for _ in 0..2 {
        let again = party.peer.request().await;
        let Some(Body::SetVoiceState(flags)) = again.body else {
            panic!("the flags were expected: {again:?}");
        };
        assert_eq!(flags.self_muted, Some(false));
        party.peer.ok(again.request_id, None).await;
    }
    assert_eq!(soon(undone).await.expect("runs"), Ok(()));
    assert!(!party.handle.state().voice.muted);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_picture_whose_request_failed_is_asked_for_again_soon() {
    // The head of a PNG of 256 by 256 pixels: the engine reads no further.
    let mut data = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13];
    data.extend_from_slice(b"IHDR");
    data.extend_from_slice(&[0, 0, 1, 0, 0, 0, 1, 0, 8, 6, 0, 0, 0]);
    let data = Bytes::from(data);
    let hash = PictureHash::of(&data);
    let mut ready = snapshot("Night Shift");
    ready.members[1].picture_sha512 = hash.as_bytes().to_vec().into();
    let mut party = party_of(ready, Client::new(9)).await;
    let mut changes = party.client.reader(party.handle.id()).changes();

    // Put off for the rate: nobody hears of it, and it is asked for again.
    assert_eq!(party.handle.picture_of(8), PictureLookup::Pending);
    refuse_bulk(&mut party.peer, put_off()).await;
    // Failed on the server: whether there is a picture is not known.
    let failure = Status {
        code: StatusCode::Internal as i32,
        ..Status::default()
    };
    refuse_bulk(&mut party.peer, failure).await;
    assert_eq!(next_changes(&mut changes).await, [Change::Picture(hash)]);
    assert_eq!(party.handle.picture_of(8), PictureLookup::Unavailable);
    let failed = Instant::now();
    let asked = tokio::spawn({
        let handle = party.handle.clone();
        async move {
            while handle.picture_of(8) == PictureLookup::Unavailable {
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        }
    });
    let page = v2::PicturePage {
        parts: picture_parts(0, PictureFormat::Png, &data),
    };
    answer_bulk(&mut party.peer, Payload::FetchPicture(page)).await;
    assert!(failed.elapsed() < Duration::from_secs(8), "not in a minute");
    soon(asked).await.expect("runs");
    assert_eq!(next_changes(&mut changes).await, [Change::Picture(hash)]);
    assert!(matches!(
        party.handle.picture_of(8),
        PictureLookup::Ready(_)
    ));
}

/// The track of the microphone is asked for by the session itself, and
/// nobody would hear of its failure.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_member_nobody_hears_is_told_and_the_track_is_asked_for_again() {
    let mut party = party().await;
    let join = press(&party.handle, LOBBY).await;
    let under_way = party.peer.request().await;
    party.moved_to(LOBBY).await;
    party.peer.ok(under_way.request_id, None).await;
    assert_eq!(soon(join).await.expect("runs"), Ok(()));
    let in_room = Instant::now();

    // Refused for a reason that may pass, again and again.
    let mut reader = party.client.reader(party.handle.id());
    let mut refusals = 0;
    while !party.handle.state().voice.unheard {
        let request = soon(party.microphone_request()).await;
        party.peer.refuse(request, StatusCode::Internal).await;
        refusals += 1;
        let _ = tokio::time::timeout(
            Duration::from_millis(400),
            reader.wait_for(|state| state.voice.unheard),
        )
        .await;
    }
    assert!(in_room.elapsed() >= Duration::from_millis(1_900));
    assert!(refusals >= 2, "{refusals}");

    // The server gives it after all.
    let request = soon(party.microphone_request()).await;
    let track = v2::Track {
        id: 31,
        kind: TrackKind::Voice as i32,
        session_id: party.peer.session_id,
        user_id: ME,
        channel_id: LOBBY,
        ..v2::Track::default()
    };
    let published = v2::PublishTrackResult { track: Some(track) };
    party
        .peer
        .ok(request, Some(Payload::PublishTrack(published)))
        .await;
    wait_for(&mut reader, |state| !state.voice.unheard).await;
}

/// A member who may not speak in the room knows.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_member_who_may_not_speak_is_not_told_that_nobody_hears_them() {
    let mut party = party().await;
    let join = press(&party.handle, LOBBY).await;
    let under_way = party.peer.request().await;
    party.moved_to(LOBBY).await;
    party.peer.ok(under_way.request_id, None).await;
    assert_eq!(soon(join).await.expect("runs"), Ok(()));
    let request = soon(party.microphone_request()).await;
    party
        .peer
        .refuse(request, StatusCode::PermissionDenied)
        .await;
    tokio::time::sleep(Duration::from_millis(2_500)).await;
    assert!(!party.handle.state().voice.unheard);
    let asked_again = tokio::time::timeout(Duration::from_millis(10), party.microphone_request());
    assert!(asked_again.await.is_err(), "once is enough");
}
