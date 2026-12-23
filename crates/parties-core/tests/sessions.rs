//! Several sessions in one engine (decision D-14): each mirrors its own
//! server, and one owns the microphone.

mod support;

use parties_core::limits::MAX_SESSIONS;
use parties_core::{Change, ConnectError, ConnectionState, RequestError, Row, ServerRef};
use parties_proto::codes::CloseCode;
use parties_proto::v2::client_frame::Body;
use parties_proto::v2::{self, event};
use parties_transport::ConnectionLost;
use support::{Client, TestServer, member, next_changes, snapshot, soon, wait_for};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_sessions_mirror_two_servers() {
    let mut night = TestServer::start(1, snapshot("Night Shift"));
    let mut day = TestServer::start(2, snapshot("Day Shift"));
    let client = Client::new(9);

    let night_session = client.join(&night).await;
    let day_session = client.join(&day).await;
    assert_ne!(night_session, day_session);
    let mut night_peer = night.peer().await;
    let mut day_peer = day.peer().await;

    // The engine lists both, in the order they were connected.
    let engine = client.engine.state().engine();
    let names: Vec<_> = engine
        .sessions
        .iter()
        .map(|summary| (summary.id, summary.name.as_str(), summary.server_key))
        .collect();
    assert_eq!(
        names,
        [
            (night_session, "Night Shift", night.key),
            (day_session, "Day Shift", day.key)
        ]
    );
    assert_eq!(client.engine.sessions(), [night_session, day_session]);
    // Two records in the client database, each with its own pin.
    let pins = client
        .store(|store| {
            store
                .parties()
                .expect("the list")
                .into_iter()
                .map(|party| party.pin.map(|pin| pin.key))
                .collect::<Vec<_>>()
        })
        .await;
    assert_eq!(pins, [Some(night.key), Some(day.key)]);

    // An event on one server changes that session and no other.
    let night_reader = client.reader(night_session);
    let day_reader = client.reader(day_session);
    let mut night_changes = night_reader.changes();
    let mut day_changes = day_reader.changes();
    night_peer
        .event(event::Body::MemberJoined(v2::MemberJoined {
            member: Some(member(9, "Ada")),
        }))
        .await;
    day_peer
        .event(event::Body::MemberLeft(v2::MemberLeft { user_id: 8 }))
        .await;
    assert!(matches!(
        next_changes(&mut night_changes).await.as_slice(),
        [Change::Server, Change::Member(Row::Upserted(9, _))]
    ));
    assert_eq!(
        next_changes(&mut day_changes).await,
        [Change::Server, Change::Member(Row::Removed(8))]
    );
    assert_eq!(night_reader.snapshot().members.len(), 3);
    assert_eq!(day_reader.snapshot().members.len(), 1);

    // Requests go to the server of their session, at the same time.
    let (night_answer, day_answer, (), ()) = tokio::join!(
        client
            .engine
            .request(night_session, v2::KickMember { user_id: 9 }),
        client
            .engine
            .request(day_session, v2::SetNickname::default()),
        async {
            let frame = night_peer.request().await;
            assert!(matches!(frame.body, Some(Body::KickMember(_))));
            night_peer.ok(frame.request_id, None).await;
        },
        async {
            let frame = day_peer.request().await;
            assert!(matches!(frame.body, Some(Body::SetNickname(_))));
            day_peer
                .refuse(frame.request_id, v2::StatusCode::Conflict)
                .await;
        }
    );
    assert_eq!(night_answer, Ok(()));
    assert!(matches!(day_answer, Err(RequestError::Conflict { .. })));

    // One server is already connected: a second session with it is
    // refused.
    let again = soon(
        client
            .engine
            .connect(ServerRef::link(&night.link(None)).expect("a link")),
    )
    .await;
    assert!(matches!(
        again,
        Err(ConnectError::AlreadyConnected(id)) if id == night_session
    ));

    // One session loses its connection for good; the other does not
    // notice.
    let mut reader = client.reader(day_session);
    day_peer.close(CloseCode::SessionReplaced);
    wait_for(&mut reader, |state| !state.connection.is_connected()).await;
    assert_eq!(
        night_reader.snapshot().connection,
        ConnectionState::Connected
    );
    let mut engine = client.engine.state();
    let listed = soon(engine.wait_for(|engine| {
        engine
            .session(day_session)
            .is_some_and(|summary| !summary.connection.is_connected())
    }))
    .await;
    assert_eq!(
        listed
            .session(night_session)
            .map(|summary| &summary.connection),
        Some(&ConnectionState::Connected)
    );

    // Disconnecting one removes it; the other stays.
    assert!(client.engine.disconnect(day_session).await);
    assert!(!client.engine.disconnect(day_session).await);
    assert_eq!(client.engine.sessions(), [night_session]);
    assert!(client.engine.state().session(day_session).is_none());

    // Dropping the engine ends what is left, with a normal close.
    drop(client);
    assert_eq!(
        night_peer.closed().await,
        ConnectionLost::ClosedByPeer(CloseCode::Normal)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_session_at_a_time_owns_the_microphone() {
    let mut night = TestServer::start(1, snapshot("Night Shift"));
    let mut day = TestServer::start(2, snapshot("Day Shift"));
    let client = Client::new(9);
    let night_session = client.join(&night).await;
    let day_session = client.join(&day).await;
    let _night_peer = night.peer().await;
    let _day_peer = day.peer().await;

    assert_eq!(client.engine.microphone_owner(), None);
    assert!(client.engine.set_microphone_owner(Some(night_session)));
    assert_eq!(client.engine.microphone_owner(), Some(night_session));
    // Giving it to another session takes it from the first.
    assert!(client.engine.set_microphone_owner(Some(day_session)));
    assert_eq!(client.engine.microphone_owner(), Some(day_session));
    assert_eq!(client.engine.state().engine().microphone, Some(day_session));

    // A session that ends gives the microphone back.
    assert!(client.engine.disconnect(day_session).await);
    assert_eq!(client.engine.microphone_owner(), None);
    // It cannot go to a session that does not exist.
    assert!(!client.engine.set_microphone_owner(Some(day_session)));
    assert_eq!(client.engine.microphone_owner(), None);
    assert!(client.engine.set_microphone_owner(Some(night_session)));
    assert!(client.engine.set_microphone_owner(None));
    assert_eq!(client.engine.microphone_owner(), None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_engine_holds_no_more_sessions_than_its_bound() {
    let client = Client::new(9);
    let mut servers = Vec::new();
    for seed in 1..=MAX_SESSIONS {
        let server = TestServer::start(u8::try_from(seed).unwrap(), snapshot("Party"));
        client.join(&server).await;
        servers.push(server);
    }
    assert_eq!(client.engine.sessions().len(), MAX_SESSIONS);

    let mut one_more = TestServer::start(200, snapshot("One too many"));
    let refused = soon(
        client
            .engine
            .connect(ServerRef::link(&one_more.link(None)).expect("a link")),
    )
    .await;
    assert!(matches!(refused, Err(ConnectError::TooManySessions)));
    // It was refused before anything went to the server.
    assert!(one_more.no_peer());

    // With one session gone there is room again.
    let first = client.engine.sessions()[0];
    assert!(client.engine.disconnect(first).await);
    client.join(&one_more).await;
    one_more.peer().await;
}
