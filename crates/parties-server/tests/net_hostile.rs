//! Clients that do not play by the rules: every bound of the network part
//! holds, and the server keeps serving everybody else.

mod wire;

use core::time::Duration;

use parties_proto::codes::CloseCode;
use parties_proto::frame::FrameCodec;
use parties_proto::ids::{SessionId, TrackId};
use parties_proto::media::datagram::{AudioFlags, AudioHeader, Datagram};
use parties_proto::stream::StreamType;
use parties_proto::v2::{self, client_frame::Body};
use parties_server::net::limits::{
    MAX_BIDI_STREAMS_PER_CONNECTION, MAX_TRANSFERS_PER_CONNECTION, NetLimits, UNAUTHENTICATED_GRACE,
};
use parties_server::outcome::Outcome;
use parties_transport::handshake::client::{JoinCredential, ServerCheck};
use parties_transport::{
    ClientConfig, ClientEndpoint, ConnectionLost, FrameReader, FrameWriter, Refusal, ServerConfig,
    ServerTrust, TransportProfile,
};
use wire::{TempDir, claim, client_endpoint, code, sign_in, soon, start, start_with, test_limits};

/// Waits until `check` holds, polling.
async fn until(mut check: impl FnMut() -> bool) {
    soon(async {
        while !check() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_client_that_never_reads_is_closed_as_a_slow_consumer() {
    let dir = TempDir::new("never-reads");
    let limits = NetLimits {
        outbox_bytes: 64 * 1024,
        ..test_limits()
    };
    let server = start(dir.path(), limits);
    let mut owner = claim(&server, 1).await;
    let text = owner.create_code().await;
    let general = owner.channel("general");

    // A client whose receive window is small, and which never reads.
    let endpoint = ClientEndpoint::bind(
        "127.0.0.1:0".parse().expect("an address"),
        ClientConfig {
            profile: TransportProfile {
                stream_receive_window: 16 * 1024,
                ..TransportProfile::default()
            },
            ..ClientConfig::default()
        },
    )
    .expect("a client socket");
    let check = soon(endpoint.connect(
        server.address,
        &ServerTrust::pinned(server.key.public_key()),
    ))
    .await
    .expect("connected");
    let ServerCheck::Trusted(trusted) = check else {
        panic!("pinned");
    };
    let greeted = soon(trusted.hello(&wire::client_info()))
        .await
        .expect("greeted");
    let login = parties_transport::handshake::client::Login {
        display_name: "Sleeper".to_owned(),
        join: Some(code(&text)),
        ..Default::default()
    };
    let parties_transport::handshake::client::Authentication::Accepted(sleeper) =
        soon(greeted.authenticate(&wire::key(2), &login))
            .await
            .expect("an answer")
    else {
        panic!("admitted");
    };

    // The owner talks a lot; the events pile up for the sleeper.
    let session = SessionId(owner.session_id());
    let long = "x".repeat(3000);
    for round in 0..10 {
        let long = long.clone();
        server
            .server
            .with_world(move |world, now| {
                let mut outcome = Outcome::default();
                for n in 0..20 {
                    let handled = world.handle(
                        session,
                        v2::ClientFrame {
                            request_id: 10_000 + round * 100 + n,
                            reason: String::new(),
                            body: Some(Body::SendMessage(v2::SendMessage {
                                channel_id: general,
                                text: long.clone(),
                                ..v2::SendMessage::default()
                            })),
                        },
                        now,
                    );
                    outcome.events.extend(handled.outcome.events);
                }
                ((), outcome)
            })
            .await
            .expect("the world answers");
        if server.server.probe().outbox_overflows > 0 {
            break;
        }
    }
    assert_eq!(
        soon(sleeper.connection.closed()).await,
        ConnectionLost::ClosedByPeer(CloseCode::SlowConsumer)
    );
    assert!(server.server.probe().outbox_overflows >= 1);
    // The owner, who reads, is still served.
    owner.create_code().await;
    soon(server.server.shutdown()).await.expect("stopped");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn streams_that_never_send_cannot_take_more_than_their_share() {
    let dir = TempDir::new("silent-streams");
    let server = start(dir.path(), test_limits());
    let mut owner = claim(&server, 1).await;
    let connection = owner.session.connection.clone();

    // Four silent bulk streams take every bulk slot of the connection.
    let mut silent = Vec::new();
    for _ in 0..parties_proto::limits::MAX_BULK_STREAMS {
        silent.push(
            soon(connection.open_stream(StreamType::Bulk))
                .await
                .expect("a stream"),
        );
    }
    tokio::time::sleep(Duration::from_millis(200)).await;
    // The fifth is reset.
    let (send, recv) = soon(connection.open_stream(StreamType::Bulk))
        .await
        .expect("a stream");
    let mut writer = FrameWriter::<v2::ClientFrame>::new(send, FrameCodec::BULK);
    let _ = soon(writer.send(&v2::ClientFrame {
        request_id: 1,
        reason: String::new(),
        body: Some(Body::FetchHistory(v2::FetchHistory {
            channel_id: owner.channel("general"),
            ..v2::FetchHistory::default()
        })),
    }))
    .await;
    let mut reader = FrameReader::<v2::Response>::new(recv, FrameCodec::BULK);
    assert!(
        soon(reader.next()).await.is_err(),
        "the fifth bulk stream is reset"
    );
    drop(reader);
    drop(writer);
    drop(silent);

    // Each part on a connection of its own, so that no stream credit of the
    // part before is still being returned.
    let text = owner.create_code().await;
    let second = sign_in(&server, 2, Some(code(&text)))
        .await
        .expect("admitted");
    let connection = second.session.connection.clone();

    // Silent transfer streams: never more than the connection's share.
    let mut transfers = Vec::new();
    for _ in 0..MAX_TRANSFERS_PER_CONNECTION + 2 {
        transfers.push(
            soon(connection.open_stream(StreamType::Download))
                .await
                .expect("a stream"),
        );
    }
    until(|| server.server.probe().transfers_refused >= 2).await;
    assert!(server.server.probe().transfers <= MAX_TRANSFERS_PER_CONNECTION);
    drop(transfers);
    let third = sign_in(&server, 3, Some(code(&text)))
        .await
        .expect("admitted");
    let connection = third.session.connection.clone();

    // The transport grants no more bidirectional streams than the
    // connection task serves: the control stream, four bulk and four
    // transfer streams, all of them held open in silence here.
    let mut held = Vec::new();
    for kind in [StreamType::Bulk, StreamType::Download] {
        for _ in 0..(MAX_BIDI_STREAMS_PER_CONNECTION - 1) / 2 {
            held.push(
                soon(connection.open_stream(kind))
                    .await
                    .expect("a stream within the limit"),
            );
        }
    }
    let over = tokio::time::timeout(
        Duration::from_millis(300),
        connection.open_stream(StreamType::Bulk),
    )
    .await;
    assert!(over.is_err(), "one stream more waits for credit");

    // Control still works.
    owner.create_code().await;
    drop(held);
    drop((second, third));
    soon(server.server.shutdown()).await.expect("stopped");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_connections_of_one_address_cannot_take_the_whole_transfer_pool() {
    let dir = TempDir::new("transfer-share");
    let limits = NetLimits {
        max_transfers_per_address: 3,
        ..test_limits()
    };
    let server = start(dir.path(), limits);
    let mut owner = claim(&server, 1).await;
    let text = owner.create_code().await;
    let second = sign_in(&server, 2, Some(code(&text)))
        .await
        .expect("admitted");

    // Two connections from 127.0.0.1, two silent downloads each: the
    // fourth is over the address's share.
    let mut held = Vec::new();
    for connection in [
        owner.session.connection.clone(),
        second.session.connection.clone(),
    ] {
        for _ in 0..2 {
            held.push(
                soon(connection.open_stream(StreamType::Download))
                    .await
                    .expect("a stream"),
            );
        }
    }
    until(|| server.server.probe().transfers_refused >= 1).await;
    assert_eq!(server.server.probe().transfers, 3);

    // Another address still gets a slot.
    let endpoint = ClientEndpoint::bind(
        "127.0.0.2:0".parse().expect("an address"),
        ClientConfig::default(),
    )
    .expect("a client socket on another loopback address");
    let ServerCheck::Trusted(trusted) = soon(endpoint.connect(
        server.address,
        &ServerTrust::pinned(server.key.public_key()),
    ))
    .await
    .expect("connected") else {
        panic!("pinned");
    };
    let greeted = soon(trusted.hello(&wire::client_info()))
        .await
        .expect("greeted");
    let login = parties_transport::handshake::client::Login {
        display_name: "Elsewhere".to_owned(),
        join: Some(code(&text)),
        ..Default::default()
    };
    let parties_transport::handshake::client::Authentication::Accepted(elsewhere) =
        soon(greeted.authenticate(&wire::key(3), &login))
            .await
            .expect("an answer")
    else {
        panic!("admitted");
    };
    held.push(
        soon(elsewhere.connection.open_stream(StreamType::Download))
            .await
            .expect("a stream"),
    );
    until(|| server.server.probe().transfers == 4).await;
    assert_eq!(server.server.probe().transfers_refused, 1);

    // The share comes back when the streams end.
    drop(held);
    until(|| server.server.probe().transfers == 0).await;
    drop((second, elsewhere, endpoint));
    soon(server.server.shutdown()).await.expect("stopped");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_datagram_flood_is_held_to_the_rate_of_a_voice_track() {
    let dir = TempDir::new("flood");
    let server = start(dir.path(), test_limits());
    let mut owner = claim(&server, 1).await;
    let text = owner.create_code().await;
    let mut flooder = sign_in(&server, 2, Some(code(&text)))
        .await
        .expect("admitted");
    let room = owner.channel("General");
    owner.join_voice(room).await;
    flooder.join_voice(room).await;
    let track = flooder.publish(v2::TrackKind::Voice).await;

    let started = tokio::time::Instant::now();
    let mut sent = 0_u32;
    for seq in 0..3000_u16 {
        let header = AudioHeader {
            track: TrackId(track),
            seq,
            timestamp: u32::from(seq) * 960,
            flags: AudioFlags::default(),
            level: 30,
        };
        if flooder
            .session
            .connection
            .send_audio(&header, &[0; 160])
            .is_ok()
        {
            sent += 1;
        }
        // And datagrams for tracks that do not exist.
        let bogus = AudioHeader {
            track: TrackId(track + 1000),
            ..header
        };
        let _ = flooder.session.connection.send_audio(&bogus, &[0; 160]);
        if seq % 100 == 0 {
            tokio::task::yield_now().await;
        }
    }
    let mut received = 0_u32;
    let deadline = tokio::time::Instant::now() + Duration::from_millis(700);
    while let Ok(Ok(datagram)) =
        tokio::time::timeout_at(deadline, owner.session.connection.read_datagram()).await
    {
        if matches!(datagram.decode(), Ok(Datagram::Audio(_))) {
            received += 1;
        }
    }
    let elapsed = started.elapsed().as_secs_f64();
    let (rate, burst) = parties_server::net::limits::AUDIO_TRACK_RATE;
    let allowed = burst + rate * elapsed + 5.0;
    assert!(sent > 100, "the flood was sent: {sent}");
    assert!(
        f64::from(received) <= allowed,
        "{received} forwarded, at most {allowed} allowed"
    );
    assert!(server.server.probe().audio_dropped > 0);
    // The flooder is still connected and served: the rate costs it nothing
    // else.
    flooder.create_code_refused().await;
    soon(server.server.shutdown()).await.expect("stopped");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_oversized_control_frame_is_a_protocol_violation() {
    let dir = TempDir::new("oversized");
    let server = start(dir.path(), test_limits());
    let mut owner = claim(&server, 1).await;
    let text = owner.create_code().await;
    let mut client = sign_in(&server, 2, Some(code(&text)))
        .await
        .expect("admitted");

    // A length prefix of 1 MiB: far over the control frame limit.
    let mut prefix = parties_proto::bytes::BytesMut::new();
    parties_proto::varint::VarInt::from_u32(1 << 20).encode(&mut prefix);
    let stream = client.session.control_tx.stream_mut();
    let _ = soon(stream.write_all(&prefix)).await;
    let _ = soon(stream.write_all(&[0; 1024])).await;
    assert_eq!(
        soon(client.session.connection.closed()).await,
        ConnectionLost::ClosedByPeer(CloseCode::ProtocolViolation)
    );
    owner.create_code().await;
    soon(server.server.shutdown()).await.expect("stopped");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_truncated_control_frame_is_a_protocol_violation() {
    let dir = TempDir::new("truncated");
    let server = start(dir.path(), test_limits());
    let mut owner = claim(&server, 1).await;
    let text = owner.create_code().await;
    let mut client = sign_in(&server, 2, Some(code(&text)))
        .await
        .expect("admitted");

    // Announces 100 bytes, sends 10 and ends the stream.
    let stream = client.session.control_tx.stream_mut();
    let _ = soon(stream.write_all(&[100, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0])).await;
    let _ = stream.finish();
    assert_eq!(
        soon(client.session.connection.closed()).await,
        ConnectionLost::ClosedByPeer(CloseCode::ProtocolViolation)
    );
    owner.create_code().await;
    soon(server.server.shutdown()).await.expect("stopped");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stalled_handshake_times_out_and_leaves_nothing_behind() {
    let dir = TempDir::new("stalled");
    let server = start_with(
        dir.path(),
        test_limits(),
        ServerConfig {
            auth_deadline: Duration::from_millis(400),
            ..wire::transport()
        },
    );
    let endpoint = client_endpoint();
    let check = soon(endpoint.connect(
        server.address,
        &ServerTrust::pinned(server.key.public_key()),
    ))
    .await
    .expect("connected");
    let ServerCheck::Trusted(trusted) = check else {
        panic!("pinned");
    };
    until(|| server.server.probe().unauthenticated == 1).await;
    // No Hello: the deadline closes the connection.
    assert_eq!(
        soon(trusted.closed()).await,
        ConnectionLost::ClosedByPeer(CloseCode::AuthTimeout)
    );
    until(|| server.server.probe().unauthenticated == 0).await;
    soon(server.server.shutdown()).await.expect("stopped");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn too_many_unauthenticated_connections_from_one_address_are_refused() {
    let dir = TempDir::new("unauthenticated");
    let limits = NetLimits {
        max_unauthenticated_per_address: 3,
        ..test_limits()
    };
    let server = start(dir.path(), limits);
    let mut held = Vec::new();
    // The first attempt has not proved its address, so it does not count as
    // one of the address; the three after it are asked to, and do.
    for _ in 0..4 {
        let endpoint = client_endpoint();
        let check = soon(endpoint.connect(
            server.address,
            &ServerTrust::pinned(server.key.public_key()),
        ))
        .await
        .expect("connected");
        held.push((endpoint, check));
    }
    until(|| server.server.probe().unauthenticated == 4).await;
    assert_eq!(server.server.probe().retried, 3);
    let endpoint = client_endpoint();
    let next = soon(endpoint.connect(
        server.address,
        &ServerTrust::pinned(server.key.public_key()),
    ))
    .await;
    assert!(next.is_err(), "the next one is refused");
    assert_eq!(server.server.probe().unauthenticated, 4);

    // Once they are gone, the address may try again.
    drop(held);
    until(|| server.server.probe().unauthenticated == 0).await;
    let owner = claim(&server, 1).await;
    drop(owner);
    soon(server.server.shutdown()).await.expect("stopped");
}

/// All places of those who have not signed in are held by connections that
/// say nothing. A member gets in long before their deadline, and it costs
/// one of them its place.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn silent_connections_make_room_for_a_member() {
    let dir = TempDir::new("silent-places");
    let limits = NetLimits {
        max_unauthenticated: 4,
        ..test_limits()
    };
    let server = start_with(
        dir.path(),
        limits,
        ServerConfig {
            auth_deadline: Duration::from_secs(60),
            ..wire::transport()
        },
    );
    let mut held = Vec::new();
    for _ in 0..4 {
        let endpoint = client_endpoint();
        let check = soon(endpoint.connect(
            server.address,
            &ServerTrust::pinned(server.key.public_key()),
        ))
        .await
        .expect("connected");
        let ServerCheck::Trusted(trusted) = check else {
            panic!("pinned");
        };
        held.push((endpoint, trusted));
    }
    until(|| server.server.probe().unauthenticated == 4).await;
    // At once nobody has had time to sign in yet.
    let endpoint = client_endpoint();
    let next = soon(endpoint.connect(
        server.address,
        &ServerTrust::pinned(server.key.public_key()),
    ))
    .await;
    assert!(next.is_err(), "refused");

    tokio::time::sleep(UNAUTHENTICATED_GRACE + Duration::from_millis(100)).await;
    let owner = claim(&server, 1).await;
    // The oldest went, told that its time was over.
    let (_, oldest) = held.remove(0);
    assert_eq!(
        soon(oldest.closed()).await,
        ConnectionLost::ClosedByPeer(CloseCode::AuthTimeout)
    );
    until(|| server.server.probe().unauthenticated == 3).await;
    drop(held);
    until(|| server.server.probe().unauthenticated == 0).await;
    drop(owner);
    soon(server.server.shutdown()).await.expect("stopped");
}

/// An ordinary sign-in is let through as it is. While an attempt from the
/// address is under way that proved nothing (a forged packet looks like
/// that), the next one answers a Retry and is let in all the same.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_attempt_that_proves_nothing_costs_the_address_one_round_trip() {
    let dir = TempDir::new("forged");
    let limits = NetLimits {
        max_unauthenticated_per_address: 1,
        ..test_limits()
    };
    let server = start(dir.path(), limits);
    drop(claim(&server, 1).await);
    drop(sign_in(&server, 1, None).await.expect("a member"));
    assert_eq!(server.server.probe().retried, 0, "no Retry was asked");

    until(|| server.server.probe().unauthenticated == 0).await;
    let endpoint = client_endpoint();
    let _pending = soon(endpoint.connect(
        server.address,
        &ServerTrust::pinned(server.key.public_key()),
    ))
    .await
    .expect("connected");
    drop(sign_in(&server, 1, None).await.expect("the member again"));
    assert_eq!(server.server.probe().retried, 1);
    soon(server.server.shutdown()).await.expect("stopped");
}

/// A request this version does not know is charged like any other: a flood
/// of them is answered with "rate limited", on the control stream and on
/// bulk streams.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn requests_nobody_knows_are_rate_limited() {
    let dir = TempDir::new("unknown");
    let server = start(dir.path(), test_limits());
    let mut owner = claim(&server, 1).await;
    let unknown = v2::ClientFrame {
        request_id: 9,
        ..v2::ClientFrame::default()
    };
    let limited = |response: &v2::Response| {
        let code = response.status.as_ref().expect("a refusal").code;
        assert!(
            code == v2::StatusCode::RateLimited as i32
                || code == v2::StatusCode::Unsupported as i32,
            "{code}"
        );
        code == v2::StatusCode::RateLimited as i32
    };

    let mut answers = Vec::new();
    for _ in 0..10 {
        answers.push(limited(&owner.request_frame(unknown.clone()).await));
    }
    assert!(!answers[0], "the first is answered: {answers:?}");
    assert!(
        answers.iter().filter(|limited| **limited).count() >= 5,
        "{answers:?}"
    );

    // The budget is full again, for the bulk streams.
    tokio::time::sleep(Duration::from_millis(2100)).await;
    let mut answers = Vec::new();
    for _ in 0..10 {
        answers.push(limited(&owner.bulk_frame(unknown.clone()).await[0]));
    }
    assert!(!answers[0], "the first is answered: {answers:?}");
    assert!(
        answers.iter().filter(|limited| **limited).count() >= 5,
        "{answers:?}"
    );
    soon(server.server.shutdown()).await.expect("stopped");
}

/// One address makes so many members a day where the server is open to
/// everybody. A member, and a newcomer with a join code, get in after that
/// as before, and nobody behind the address is made to wait.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn one_address_cannot_fill_an_open_server() {
    let dir = TempDir::new("newcomers");
    let limits = NetLimits {
        max_new_identities_per_address: 2,
        // A delay of the address would show.
        auth_backoff_base: Duration::from_secs(60),
        auth_backoff_max: Duration::from_secs(60),
        ..test_limits()
    };
    let server = start(dir.path(), limits);
    let mut owner = claim(&server, 1).await;
    let text = owner.create_code().await;
    let base_revision = owner
        .session
        .ready
        .settings
        .as_ref()
        .expect("the settings")
        .revision;
    owner
        .ok(Body::UpdateServerSettings(v2::UpdateServerSettings {
            base_revision,
            join_policy: Some(v2::JoinPolicy::Open.into()),
            ..v2::UpdateServerSettings::default()
        }))
        .await;

    for seed in 2..4 {
        drop(
            sign_in(&server, seed, None)
                .await
                .expect("open to everybody"),
        );
    }
    for seed in 4..7 {
        assert_eq!(
            sign_in(&server, seed, None).await.err(),
            Some(Refusal::JoinRequired)
        );
    }
    drop(sign_in(&server, 2, None).await.expect("a member"));
    drop(
        sign_in(&server, 4, Some(code(&text)))
            .await
            .expect("somebody vouches"),
    );
    soon(server.server.shutdown()).await.expect("stopped");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn wrong_join_codes_lock_joining_out_but_not_members() {
    let dir = TempDir::new("lockout");
    let limits = NetLimits {
        max_join_failures_per_address: 3,
        ..test_limits()
    };
    let server = start(dir.path(), limits);
    let mut owner = claim(&server, 1).await;
    let text = owner.create_code().await;
    drop(owner);

    for seed in 10..13 {
        let wrong = JoinCredential::Code("7KQ2M-9X01T".parse().expect("a secret"));
        let refused = sign_in(&server, seed, Some(wrong)).await;
        assert_eq!(refused.err(), Some(Refusal::JoinRequired));
    }
    // Locked: even the right code gets the same answer as a wrong one.
    let refused = sign_in(&server, 20, Some(code(&text))).await;
    assert_eq!(refused.err(), Some(Refusal::JoinRequired));
    // A member needs no code and is admitted.
    let owner = sign_in(&server, 1, None).await.expect("a member gets in");
    drop(owner);
    soon(server.server.shutdown()).await.expect("stopped");
}

trait Refusing {
    async fn create_code_refused(&mut self);
}

impl Refusing for wire::Raw {
    /// Makes one ordinary request, which a member without the permission is
    /// refused: the connection still answers.
    async fn create_code_refused(&mut self) {
        let response = self
            .request(Body::CreateJoinCode(v2::CreateJoinCode {
                label: "no".to_owned(),
                ..v2::CreateJoinCode::default()
            }))
            .await;
        assert!(response.request_id > 0);
    }
}
