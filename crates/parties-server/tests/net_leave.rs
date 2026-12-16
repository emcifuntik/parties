//! A client that finishes its side of the control stream leaves
//! (`docs/rust-rewrite/03-protocol-v2.md` section 10): the server ends the
//! session at once, answers the requests sent before the end, then
//! finishes its own side and closes the connection. A client that stays
//! after its end gains nothing: its datagrams and streams are no longer
//! served, and the connection is closed within
//! [`LEAVE_LINGER`](parties_server::net::limits::LEAVE_LINGER).

mod wire;

use core::time::Duration;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use parties_proto::codes::CloseCode;
use parties_proto::frame::FrameCodec;
use parties_proto::ids::{SessionId, TrackId};
use parties_proto::media::datagram::{AudioFlags, AudioHeader, Datagram};
use parties_proto::stream::StreamType;
use parties_proto::v2::{self, client_frame::Body, event, server_frame::Kind};
use parties_server::net::limits::LEAVE_LINGER;
use parties_server::outcome::Outcome;
use parties_transport::{ConnectionLost, FrameReader, FrameWriter};
use wire::{Raw, TempDir, TestServer, claim, code, sign_in, soon, start, test_limits};

fn audio(track: u32, seq: u16) -> AudioHeader {
    AudioHeader {
        track: TrackId(track),
        seq,
        timestamp: u32::from(seq) * 960,
        flags: AudioFlags::default(),
        level: 30,
    }
}

/// How many audio datagrams of `track` arrive within `wait`.
async fn received_audio(raw: &Raw, track: u32, wait: Duration) -> usize {
    let mut count = 0;
    let deadline = tokio::time::Instant::now() + wait;
    while let Ok(Ok(datagram)) =
        tokio::time::timeout_at(deadline, raw.session.connection.read_datagram()).await
    {
        if let Ok(Datagram::Audio(audio)) = datagram.decode()
            && audio.header.track == TrackId(track)
        {
            count += 1;
        }
    }
    count
}

async fn on_server(server: &TestServer, session: u64) -> bool {
    let session = SessionId(session);
    server
        .server
        .with_world(move |world, _| {
            (
                world.sessions().any(|held| held == session),
                Outcome::default(),
            )
        })
        .await
        .expect("the world answers")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_leave_ends_the_session_before_it_is_answered() {
    let dir = TempDir::new("leave");
    let server = start(dir.path(), test_limits());
    let mut owner = claim(&server, 1).await;
    let text = owner.create_code().await;
    let general = owner.channel("general");
    let room = owner.channel("General");
    let mut guest = sign_in(&server, 2, Some(code(&text)))
        .await
        .expect("admitted");
    owner.join_voice(room).await;
    guest.join_voice(room).await;
    let wire_session = guest.session_id();

    // A request, and the end right behind it, without waiting.
    soon(guest.session.control_tx.send(&v2::ClientFrame {
        request_id: 77,
        reason: String::new(),
        body: Some(Body::SendMessage(v2::SendMessage {
            channel_id: general,
            text: "bye".to_owned(),
            ..v2::SendMessage::default()
        })),
    }))
    .await
    .expect("sent");
    guest
        .session
        .control_tx
        .stream_mut()
        .finish()
        .expect("finished");

    // The request is answered, and then the stream ends: the answer.
    let mut answered = false;
    loop {
        match soon(guest.session.control_rx.next()).await {
            Ok(Some(frame)) => {
                if let Some(Kind::Response(response)) = frame.kind
                    && response.request_id == 77
                {
                    assert!(response.status.is_none(), "{:?}", response.status);
                    answered = true;
                }
            }
            Ok(None) => break,
            Err(error) => panic!("the server ends the stream cleanly: {error}"),
        }
    }
    assert!(answered, "the request before the end is answered first");
    // The session was over before the end was written.
    assert!(!on_server(&server, wire_session).await);
    // The others were told as for a closed connection: the guest left the
    // room.
    owner
        .event(|event| match &event.body {
            Some(event::Body::VoiceStateUpdated(updated)) => updated
                .state
                .as_ref()
                .is_some_and(|state| state.session_id == wire_session && state.channel_id == 0),
            _ => false,
        })
        .await;
    // The server closes the connection itself.
    assert_eq!(
        soon(guest.session.connection.closed()).await,
        ConnectionLost::ClosedByPeer(CloseCode::Normal)
    );
    soon(server.server.shutdown()).await.expect("stopped");
}

/// `LeaveServer` (finding C-10 of `docs/rust-rewrite/14-conflicts-review.md`):
/// the member hears `Removed` with the kind `LEFT` and the answer, and then
/// the connection closes. The server keeps no such member, and the code
/// they came in with, spent, does not bring them back.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_member_who_leaves_is_gone_and_their_spent_code_does_not_bring_them_back() {
    let dir = TempDir::new("leave-server");
    let server = start(dir.path(), test_limits());
    let mut owner = claim(&server, 1).await;
    let text = match owner
        .ok(Body::CreateJoinCode(v2::CreateJoinCode {
            label: "one guest".to_owned(),
            max_uses: 1,
            ..v2::CreateJoinCode::default()
        }))
        .await
    {
        Some(v2::response::Payload::CreateJoinCode(result)) => result.code,
        other => panic!("a join code: {other:?}"),
    };
    let mut guest = sign_in(&server, 2, Some(code(&text)))
        .await
        .expect("admitted");
    let user = guest.me();

    let response = guest.request(Body::LeaveServer(v2::LeaveServer {})).await;
    assert!(response.status.is_none(), "{:?}", response.status);
    assert!(
        guest.events.iter().any(|event| matches!(
            &event.body,
            Some(event::Body::Removed(removed)) if removed.kind == v2::RemovalKind::Left as i32
        )),
        "the member is told before the answer"
    );
    assert_eq!(
        soon(guest.session.connection.closed()).await,
        ConnectionLost::ClosedByPeer(CloseCode::Kicked)
    );
    owner
        .event(|event| {
            matches!(&event.body, Some(event::Body::MemberLeft(left)) if left.user_id == user)
        })
        .await;
    let member = server
        .server
        .with_world(move |world, _| {
            (
                world
                    .durable()
                    .members
                    .contains_key(&parties_perm::UserId(user)),
                Outcome::default(),
            )
        })
        .await
        .expect("the world answers");
    assert!(!member, "the server keeps no such member");

    // The spent code does not let them in again, and neither does their key.
    assert_eq!(
        sign_in(&server, 2, Some(code(&text))).await.err(),
        Some(parties_transport::Refusal::JoinRequired)
    );
    assert_eq!(
        sign_in(&server, 2, None).await.err(),
        Some(parties_transport::Refusal::JoinRequired)
    );
    soon(server.server.shutdown()).await.expect("stopped");
}

/// A client that finishes its control stream and then keeps sending voice
/// and opening streams: nothing of it is served, and it is cut off.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_client_that_finishes_its_stream_and_stays_gains_nothing() {
    let dir = TempDir::new("leave-stay");
    let server = start(dir.path(), test_limits());
    let mut owner = claim(&server, 1).await;
    let text = owner.create_code().await;
    let room = owner.channel("General");
    let mut speaker = sign_in(&server, 2, Some(code(&text)))
        .await
        .expect("admitted");
    owner.join_voice(room).await;
    speaker.join_voice(room).await;
    let track = speaker.publish(v2::TrackKind::Voice).await;
    let wire_session = speaker.session_id();

    // The control: the speaker is heard.
    for seq in 0..20 {
        speaker
            .session
            .connection
            .send_audio(&audio(track, seq), &[1, 2, 3, 4])
            .expect("sent");
    }
    assert!(received_audio(&owner, track, Duration::from_millis(500)).await >= 15);

    // The speaker keeps talking from here on, as fast as the rate allows.
    let connection = speaker.session.connection.clone();
    let talking = Arc::new(AtomicBool::new(true));
    let talker = {
        let talking = Arc::clone(&talking);
        tokio::spawn(async move {
            let mut seq = 100u16;
            while talking.load(Ordering::Relaxed) {
                if connection
                    .send_audio(&audio(track, seq), &[1, 2, 3, 4])
                    .is_err()
                {
                    break;
                }
                seq = seq.wrapping_add(1);
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
    };

    let started = Instant::now();
    speaker
        .session
        .control_tx
        .stream_mut()
        .finish()
        .expect("finished");
    // The answer comes, though the client reads nothing else and closes
    // nothing.
    loop {
        match soon(speaker.session.control_rx.next()).await {
            Ok(Some(_)) => {}
            Ok(None) => break,
            Err(error) => panic!("the server ends the stream cleanly: {error}"),
        }
    }
    assert!(!on_server(&server, wire_session).await);
    // Whatever was in flight before the answer has arrived by now; from
    // here on nothing of the speaker reaches the room.
    let _ = received_audio(&owner, track, Duration::from_millis(150)).await;
    assert_eq!(
        received_audio(&owner, track, Duration::from_millis(400)).await,
        0,
        "a session that left is not forwarded"
    );

    // A bulk stream is not served.
    if let Ok((send, recv)) = speaker
        .session
        .connection
        .open_stream(StreamType::Bulk)
        .await
    {
        let mut writer = FrameWriter::<v2::ClientFrame>::new(send, FrameCodec::BULK);
        let _ = writer
            .send(&v2::ClientFrame {
                request_id: 1,
                reason: String::new(),
                body: Some(Body::FetchHistory(v2::FetchHistory {
                    channel_id: owner.channel("general"),
                    limit: 5,
                    ..v2::FetchHistory::default()
                })),
            })
            .await;
        let _ = writer.stream_mut().finish();
        let mut reader = FrameReader::<v2::Response>::new(recv, FrameCodec::BULK);
        assert!(
            !matches!(soon(reader.next()).await, Ok(Some(_))),
            "no page for a session that left"
        );
    }

    // The server closes the connection, within its bound.
    assert_eq!(
        soon(speaker.session.connection.closed()).await,
        ConnectionLost::ClosedByPeer(CloseCode::Normal)
    );
    assert!(
        started.elapsed() < LEAVE_LINGER + Duration::from_millis(500),
        "{:?}",
        started.elapsed()
    );
    talking.store(false, Ordering::Relaxed);
    let _ = talker.await;
    soon(server.server.shutdown()).await.expect("stopped");
}
