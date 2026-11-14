//! Coming back after a lost connection: driven by close codes, with the
//! voice channel and the mute state restored
//! (`docs/rust-rewrite/08-client-design.md` section 2, "Reconnect";
//! `docs/rust-rewrite/03-protocol-v2.md` section 10).

mod support;

use core::time::Duration;

use parties_core::{
    Change, ConnectionState, DisconnectReason, ReconnectPolicy, Removal, RemovalKind, RequestError,
    SessionId, Update,
};
use parties_proto::codes::CloseCode;
use parties_proto::v2::client_frame::Body;
use parties_proto::v2::{
    self, RemovalKind as WireRemovalKind, StatusCode, VideoCodec, VoiceState, event,
};
use parties_transport::Refusal;
use support::{Client, LOBBY, ME, Peer, TestServer, config, snapshot, soon, wait_for};

async fn connected() -> (TestServer, Client, SessionId, Peer) {
    let mut server = TestServer::start(1, snapshot("Night Shift"));
    let client = Client::new(9);
    let session = client.join(&server).await;
    let peer = server.peer().await;
    (server, client, session, peer)
}

/// The session joins the lobby, as the server confirms it.
async fn join_lobby(client: &Client, session: SessionId, peer: &mut Peer) {
    let handle = client.engine.session(session).expect("the session");
    let (answer, ()) = tokio::join!(handle.join_voice(LOBBY, &[VideoCodec::H264]), async {
        let frame = peer.request().await;
        assert!(matches!(frame.body, Some(Body::JoinVoice(_))));
        peer.ok(frame.request_id, None).await;
        peer.event(event::Body::VoiceStateUpdated(v2::VoiceStateUpdated {
            state: Some(VoiceState {
                session_id: peer.session_id,
                user_id: ME,
                channel_id: LOBBY,
                ..VoiceState::default()
            }),
        }))
        .await;
    });
    assert_eq!(answer, Ok(()));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_close_code_that_allows_it_brings_the_session_back() {
    let (mut server, client, session, mut peer) = connected().await;
    let mut reader = client.reader(session);
    let mut changes = reader.changes();
    let first_session_id = peer.session_id;

    // A request is under way when the server goes down.
    let handle = client.engine.session(session).expect("the session");
    let waiting = tokio::spawn(async move { handle.request(v2::LeaveVoice {}).await });
    peer.request().await;

    // The server restarts with a new name.
    server.script(|script| {
        script.ready = snapshot("Day Shift");
        script.ready.seq = 3;
    });
    peer.close(CloseCode::ServerShutdown);

    // The request that waited learns that its answer will not come.
    assert_eq!(
        soon(waiting).await.expect("the request ran"),
        Err(RequestError::Disconnected)
    );

    // The session reconnects by itself and takes the new snapshot.
    let again = server.peer().await;
    assert_ne!(again.session_id, first_session_id);
    let state = wait_for(&mut reader, |state| {
        state.connection.is_connected() && state.server_session_id == again.session_id
    })
    .await;
    assert_eq!(state.server_name(), "Day Shift");
    assert_eq!(state.seq, 3);

    // The subscribers saw it go, wait, and come back with a reset.
    let mut seen = Vec::new();
    while !seen.contains(&Change::Reset) {
        match soon(changes.next()).await {
            Some(Update::Batch(batch)) => seen.extend(batch.changes.iter().cloned()),
            other => panic!("a batch of changes was expected, not {other:?}"),
        }
    }
    assert!(
        seen.iter()
            .filter(|change| **change == Change::Connection)
            .count()
            >= 2
    );

    // The list of sessions shows the same.
    let engine = client.engine.state().engine();
    assert_eq!(
        engine.session(session).map(|summary| summary.name.as_str()),
        Some("Day Shift")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn every_code_that_asks_to_retry_reconnects() {
    for code in [
        CloseCode::ServerShutdown,
        CloseCode::SlowConsumer,
        CloseCode::AuthTimeout,
        CloseCode::RateLimited,
    ] {
        let (mut server, client, session, peer) = connected().await;
        peer.close(code);
        let again = server.peer().await;
        let mut reader = client.reader(session);
        wait_for(&mut reader, |state| {
            state.connection.is_connected() && state.server_session_id == again.session_id
        })
        .await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_close_code_that_forbids_it_keeps_the_session_away() {
    for code in [
        CloseCode::Kicked,
        CloseCode::Banned,
        CloseCode::SessionReplaced,
        CloseCode::Normal,
        CloseCode::ProtocolViolation,
        CloseCode::AuthFailed,
    ] {
        let (mut server, client, session, peer) = connected().await;
        let mut reader = client.reader(session);
        peer.close(code);
        let state = wait_for(&mut reader, |state| !state.connection.is_connected()).await;
        assert_eq!(
            state.connection,
            ConnectionState::Disconnected(DisconnectReason::Closed(code)),
            "{}",
            code.name()
        );

        // Nothing comes back: longer than any wait of the test policy.
        tokio::time::sleep(Duration::from_millis(400)).await;
        assert!(server.no_peer(), "{}", code.name());
        assert_eq!(
            reader.snapshot().connection,
            ConnectionState::Disconnected(DisconnectReason::Closed(code))
        );
        // The session is still listed, with the reason, and answers.
        let engine = client.engine.state().engine();
        assert_eq!(
            engine
                .session(session)
                .map(|summary| summary.connection.clone()),
            Some(state.connection.clone())
        );
        assert_eq!(
            client.engine.request(session, v2::LeaveVoice {}).await,
            Err(RequestError::NotConnected)
        );
        assert_eq!(
            client.engine.fetch(session, v2::ListBans::default()).await,
            Err(RequestError::NotConnected)
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_removal_carries_its_reason_and_the_user_may_come_back() {
    let (mut server, client, session, mut peer) = connected().await;
    let mut reader = client.reader(session);
    let before = reader.snapshot().revision;

    peer.event(event::Body::Removed(v2::Removed {
        kind: WireRemovalKind::Kicked as i32,
        reason: "take a break".to_owned(),
        ban_expires_at_ms: 0,
    }))
    .await;
    // An event behind it, so that the test knows both have arrived before
    // the connection goes.
    peer.event(event::Body::MemberLeft(v2::MemberLeft { user_id: 8 }))
        .await;
    wait_for(&mut reader, |state| state.revision > before).await;
    peer.close(CloseCode::Kicked);

    let state = wait_for(&mut reader, |state| !state.connection.is_connected()).await;
    assert_eq!(
        state.connection,
        ConnectionState::Disconnected(DisconnectReason::Removed(Removal {
            kind: RemovalKind::Kicked,
            reason: "take a break".to_owned(),
            ban_expires_at_ms: 0,
        }))
    );
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(server.no_peer());

    // The user asks to connect again: a kick is not a ban.
    assert!(client.engine.reconnect(session).await);
    let again = server.peer().await;
    let state = wait_for(&mut reader, |state| state.connection.is_connected()).await;
    assert_eq!(state.server_session_id, again.session_id);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_voice_channel_and_the_mute_state_come_back() {
    let (mut server, client, session, mut peer) = connected().await;
    let handle = client.engine.session(session).expect("the session");
    let mut reader = client.reader(session);

    join_lobby(&client, session, &mut peer).await;
    let (answer, ()) = tokio::join!(handle.set_muted(true), async {
        let frame = peer.request().await;
        assert!(matches!(frame.body, Some(Body::SetVoiceState(_))));
        peer.ok(frame.request_id, None).await;
    });
    assert_eq!(answer, Ok(()));
    wait_for(&mut reader, |state| state.own_voice_state().is_some()).await;

    let mut changes = reader.changes();
    peer.close(CloseCode::ServerShutdown);

    // The first thing the session does on its new connection is to join
    // the channel again, muted as the user was.
    let mut again = server.peer().await;
    let (id, join) = again
        .expect(|body| match body {
            Body::JoinVoice(join) => Some(join),
            _ => None,
        })
        .await;
    assert_eq!(join.channel_id, LOBBY);
    assert!(join.self_muted && !join.self_deafened);
    assert_eq!(join.decode_codecs, [VideoCodec::H264 as i32]);
    again.ok(id, None).await;

    let rejoined = soon(async {
        loop {
            match changes.next().await {
                Some(Update::Batch(batch)) => {
                    let rejoin = batch
                        .changes
                        .iter()
                        .find(|change| matches!(change, Change::Rejoin { .. }))
                        .cloned();
                    if let Some(rejoin) = rejoin {
                        break rejoin;
                    }
                }
                other => panic!("a batch of changes was expected, not {other:?}"),
            }
        }
    })
    .await;
    assert_eq!(
        rejoined,
        Change::Rejoin {
            channel_id: LOBBY,
            result: Ok(())
        }
    );
    let voice = reader.snapshot().voice.clone();
    assert_eq!(voice.channel_id, Some(LOBBY));
    assert!(voice.muted);
    // The client database remembers the room as well; it is written in the
    // background.
    soon(async {
        loop {
            let list = client
                .store(|store| store.parties().expect("the list"))
                .await;
            if list[0].last_voice_room == Some(LOBBY) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_voice_channel_that_is_gone_or_refuses_is_not_joined_again() {
    // The channel is not in the new snapshot: no request is sent.
    let (mut server, client, session, mut peer) = connected().await;
    let mut reader = client.reader(session);
    join_lobby(&client, session, &mut peer).await;
    wait_for(&mut reader, |state| state.own_voice_state().is_some()).await;
    server.script(|script| script.ready.channels.retain(|channel| channel.id != LOBBY));
    let mut changes = reader.changes();
    peer.close(CloseCode::ServerShutdown);
    let mut again = server.peer().await;
    let state = wait_for(&mut reader, |state| {
        state.connection.is_connected() && state.voice.channel_id.is_none()
    })
    .await;
    assert!(!state.channels.contains(LOBBY));
    let mut seen = Vec::new();
    while !seen.contains(&Change::Reset) {
        match soon(changes.next()).await {
            Some(Update::Batch(batch)) => seen.extend(batch.changes.iter().cloned()),
            other => panic!("a batch of changes was expected, not {other:?}"),
        }
    }
    assert!(seen.contains(&Change::Rejoin {
        channel_id: LOBBY,
        result: Err(RequestError::NotFound {
            message: String::new()
        })
    }));
    // The next request on the wire is the test's own, not a join.
    let (answer, ()) = tokio::join!(
        client.engine.request(session, v2::SetPresence::default()),
        async {
            let frame = again.request().await;
            assert!(matches!(frame.body, Some(Body::SetPresence(_))));
            again.ok(frame.request_id, None).await;
        }
    );
    assert_eq!(answer, Ok(()));

    // The server refuses the join: the session is in no channel.
    let (mut server, client, session, mut peer) = connected().await;
    let mut reader = client.reader(session);
    join_lobby(&client, session, &mut peer).await;
    wait_for(&mut reader, |state| state.own_voice_state().is_some()).await;
    peer.close(CloseCode::ServerShutdown);
    let mut again = server.peer().await;
    let frame = again.request().await;
    assert!(matches!(frame.body, Some(Body::JoinVoice(_))));
    again
        .refuse(frame.request_id, StatusCode::PermissionDenied)
        .await;
    let state = wait_for(&mut reader, |state| {
        state.connection.is_connected() && state.voice.channel_id.is_none()
    })
    .await;
    assert!(state.own_voice_state().is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_server_that_is_gone_is_tried_again_and_again() {
    let mut server = TestServer::start(1, snapshot("Night Shift"));
    let mut config = config();
    // An attempt at a server that does not answer ends soon.
    config.transport.handshake_timeout = Duration::from_millis(250);
    let client = Client::with_config(9, config);
    let session = client.join(&server).await;
    let _peer = server.peer().await;
    let mut reader = client.reader(session);
    let address = server.address;
    server.shutdown().await;

    // Attempt after attempt, with the count going up.
    let state = wait_for(&mut reader, |state| {
        matches!(state.connection, ConnectionState::Reconnecting { attempt, .. } if attempt >= 4)
    })
    .await;
    assert_eq!(state.server_name(), "Night Shift");
    // A flag set meanwhile is kept.
    let handle = client.engine.session(session).expect("the session");
    assert_eq!(soon(handle.set_muted(true)).await, Ok(()));
    assert_eq!(
        soon(handle.request(v2::LeaveVoice {})).await,
        Err(RequestError::NotConnected)
    );
    assert!(reader.snapshot().voice.muted);

    // Disconnecting ends it; the last state says why.
    assert!(soon(client.engine.disconnect(session)).await);
    assert_eq!(
        reader.snapshot().connection,
        ConnectionState::Disconnected(DisconnectReason::Local)
    );
    assert!(client.engine.sessions().is_empty());
    // The readers learn that the session has ended.
    soon(async { while reader.changed().await.is_some() {} }).await;
    // Nothing listens there any more; the port is only named so that a
    // failure says which server it was.
    assert_ne!(address.port(), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_reconnect_ends_the_reconnecting() {
    let (mut server, client, session, peer) = connected().await;
    let mut reader = client.reader(session);
    let refusal = Refusal::Banned { expires_at_ms: 77 };
    server.script(|script| script.refusal = Some(refusal));
    peer.close(CloseCode::ServerShutdown);

    let state = wait_for(&mut reader, |state| {
        matches!(state.connection, ConnectionState::Disconnected(_))
    })
    .await;
    assert_eq!(
        state.connection,
        ConnectionState::Disconnected(DisconnectReason::Refused(refusal))
    );
    assert!(server.no_peer());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_session_that_keeps_dropping_stops_coming_back() {
    let mut server = TestServer::start(1, snapshot("Night Shift"));
    let mut config = config();
    config.reconnect = ReconnectPolicy {
        // Every session of this test is shorter than the window.
        flap_window: Duration::from_secs(60),
        max_flaps: 3,
        ..config.reconnect
    };
    let client = Client::with_config(9, config);
    let session = client.join(&server).await;
    let mut reader = client.reader(session);

    // Twice the session is dropped and comes back.
    for _ in 0..2 {
        let peer = server.peer().await;
        wait_for(&mut reader, |state| {
            state.connection.is_connected() && state.server_session_id == peer.session_id
        })
        .await;
        peer.close(CloseCode::ServerShutdown);
    }
    // The third time it stays away.
    let peer = server.peer().await;
    wait_for(&mut reader, |state| {
        state.connection.is_connected() && state.server_session_id == peer.session_id
    })
    .await;
    peer.close(CloseCode::ServerShutdown);
    let state = wait_for(&mut reader, |state| {
        matches!(state.connection, ConnectionState::Disconnected(_))
    })
    .await;
    assert_eq!(
        state.connection,
        ConnectionState::Disconnected(DisconnectReason::Flapping)
    );
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(server.no_peer());
}
