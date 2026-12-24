//! The server when its peers break: a member that vanishes without a
//! word, a connection that dies in the middle of an upload, a client that
//! floods the control stream with requests, and garbage on every kind of
//! stream and in datagrams.
//!
//! Each test checks what happens to the one who broke the rules (dropped,
//! closed with its code, its stream reset), that nothing of it stays
//! behind (sessions, transfer slots, half-written files), and that the
//! others are served all along.

mod wire;

use core::net::SocketAddr;
use core::time::Duration;
use std::time::Instant;

use parties_proto::bytes::{Bytes, BytesMut};
use parties_proto::codes::CloseCode;
use parties_proto::frame::FrameCodec;
use parties_proto::ids::SessionId;
use parties_proto::stream::StreamType;
use parties_proto::transfer;
use parties_proto::v2::{self, client_frame::Body, event, response::Payload, server_frame::Kind};
use parties_server::outcome::Outcome;
use parties_testkit::relay::{ImpairedRelay, LinkImpairment};
use parties_transport::handshake::client::{Authentication, JoinCredential, Login, ServerCheck};
use parties_transport::{
    ClientConfig, ClientEndpoint, ConnectionLost, FrameReader, ServerConfig, ServerTrust,
    TransportProfile,
};
use proptest::prelude::*;
use proptest::test_runner::{Config, TestRunner};
use wire::{
    Raw, TempDir, TestServer, claim, client_info, code, file_bytes, key, sha512, sign_in, soon,
    start, start_with, test_limits,
};

/// The idle timeout of the tests where a peer vanishes: a vanished peer is
/// noticed after it.
const IDLE: Duration = Duration::from_millis(1_500);

/// A transport profile with the short idle timeout, for both ends: the
/// keep-alives of the client follow it.
fn short_idle() -> TransportProfile {
    TransportProfile {
        idle_timeout: IDLE,
        ..TransportProfile::default()
    }
}

/// Signs in with the key of `seed` at `address`, which is the server or a
/// relay in front of it, with the short idle timeout and keep-alives often
/// enough for it.
async fn sign_in_at(
    server: &TestServer,
    address: SocketAddr,
    seed: u8,
    join: Option<JoinCredential>,
) -> Raw {
    let endpoint = ClientEndpoint::bind(
        "127.0.0.1:0".parse().expect("an address"),
        ClientConfig {
            profile: short_idle(),
            keep_alive_interval: IDLE / 4,
            ..ClientConfig::default()
        },
    )
    .expect("a client socket");
    let ServerCheck::Trusted(trusted) =
        soon(endpoint.connect(address, &ServerTrust::pinned(server.key.public_key())))
            .await
            .expect("connected")
    else {
        panic!("the key is pinned");
    };
    let greeted = soon(trusted.hello(&client_info())).await.expect("greeted");
    let login = Login {
        display_name: format!("User {seed}"),
        join,
        ..Login::default()
    };
    match soon(greeted.authenticate(&key(seed), &login))
        .await
        .expect("an answer")
    {
        Authentication::Accepted(session) => Raw::new(endpoint, *session),
        Authentication::Refused(refused) => panic!("refused: {:?}", refused.refusal),
    }
}

/// Whether `raw` is answered: a request is sent and its response read.
/// `false` when the connection ends first; never a panic.
async fn answered(raw: &mut Raw) -> bool {
    const REQUEST: u32 = 1_000_000;
    let frame = v2::ClientFrame {
        request_id: REQUEST,
        reason: String::new(),
        body: Some(Body::FetchServerStats(v2::FetchServerStats {})),
    };
    if raw.session.control_tx.send(&frame).await.is_err() {
        return false;
    }
    loop {
        match raw.session.control_rx.next().await {
            Ok(Some(frame)) => {
                if let Some(Kind::Response(response)) = frame.kind
                    && response.request_id == REQUEST
                {
                    return true;
                }
            }
            Ok(None) | Err(_) => return false,
        }
    }
}

/// Whether the world still holds `session`.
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

/// Waits until the world has let go of `session`: it does so only after the
/// connection has ended, which the other side may learn of first.
async fn until_gone(server: &TestServer, session: u64) {
    soon(async {
        while on_server(server, session).await {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
}

/// Waits until `check` holds, polling.
async fn until(mut check: impl FnMut() -> bool) {
    soon(async {
        while !check() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
}

/// A server whose connections time out after [`IDLE`].
fn start_short_idle(dir: &std::path::Path) -> TestServer {
    start_with(
        dir,
        test_limits(),
        ServerConfig {
            profile: short_idle(),
            ..wire::transport()
        },
    )
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_member_who_vanishes_without_a_word_is_dropped_and_the_room_is_told() {
    let dir = TempDir::new("vanishes");
    let server = start_short_idle(dir.path());
    let mut owner = sign_in_at(
        &server,
        server.address,
        1,
        Some(JoinCredential::Code(server.claim.clone().expect("a claim"))),
    )
    .await;
    let text = owner.create_code().await;
    let room = owner.channel("General");
    owner.join_voice(room).await;

    // The member reaches the server through a relay, joins the room and
    // publishes its voice.
    let relay = ImpairedRelay::start(server.address, 3).expect("a relay on loopback");
    let mut member = sign_in_at(&server, relay.front_addr(), 2, Some(code(&text))).await;
    member.join_voice(room).await;
    member.publish(v2::TrackKind::Voice).await;
    let session = member.session_id();
    let peers = server.server.probe().peers;
    assert!(on_server(&server, session).await);

    // The member's machine goes away: not a packet more, either way.
    relay.set_both(LinkImpairment::impair(1.0, 0, 0, 0.0));
    let vanished = Instant::now();

    // The room is told that the member left it, as for a closed
    // connection, once the connection timed out.
    owner
        .event(|event| match &event.body {
            Some(event::Body::VoiceStateUpdated(updated)) => updated
                .state
                .as_ref()
                .is_some_and(|state| state.session_id == session && state.channel_id == 0),
            _ => false,
        })
        .await;
    let after = vanished.elapsed();
    println!("the vanished member was dropped after {after:?}");
    // Not before the connection could have timed out: a member whose
    // packets are only late is not dropped.
    assert!(after >= IDLE / 2, "dropped after {after:?}");
    assert!(!on_server(&server, session).await, "the session is over");
    until(|| server.server.probe().peers < peers).await;
    // The owner is served as before.
    owner.create_code().await;
    drop(member);
    soon(server.server.shutdown()).await.expect("stopped");
}

/// Begins an upload of `data` in the channel; its token.
async fn begin_upload(raw: &mut Raw, channel: u64, data: &[u8]) -> Vec<u8> {
    match raw
        .ok(Body::BeginUpload(v2::BeginUpload {
            channel_id: channel,
            name: "film.bin".to_owned(),
            size: data.len() as u64,
            media_type: "application/octet-stream".to_owned(),
            sha512: sha512(data),
            ..v2::BeginUpload::default()
        }))
        .await
    {
        Some(Payload::BeginUpload(result)) => result.token.to_vec(),
        other => panic!("an upload token: {other:?}"),
    }
}

/// Opens an upload stream of `token`; the server's offset and the halves.
async fn open_upload(
    raw: &Raw,
    token: &[u8],
    resume: bool,
) -> (
    FrameReader<v2::UploadReply>,
    parties_transport::SendStream,
    u64,
) {
    let (mut send, recv) = soon(raw.session.connection.open_stream(StreamType::Upload))
        .await
        .expect("an upload stream");
    let mut header = BytesMut::new();
    transfer::open(
        &v2::UploadHeader {
            token: Bytes::copy_from_slice(token),
            resume,
        },
        &mut header,
    )
    .expect("a header");
    soon(send.write_all(&header.split_off(1)))
        .await
        .expect("written");
    let mut reader = FrameReader::<v2::UploadReply>::new(recv, FrameCodec::TRANSFER);
    let offset = match soon(reader.next())
        .await
        .expect("a reply")
        .expect("a frame")
        .kind
    {
        Some(v2::upload_reply::Kind::Accepted(accepted)) => accepted.offset,
        other => panic!("accepted: {other:?}"),
    };
    (reader, send, offset)
}

/// Every file under `dir`, recursively.
fn files_under(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut found = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return found;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            found.extend(files_under(&path));
        } else {
            found.push(path);
        }
    }
    found
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_connection_that_dies_in_the_middle_of_an_upload_leaves_no_file_and_no_slot() {
    let dir = TempDir::new("dies-uploading");
    let server = start_short_idle(dir.path());
    let mut owner = sign_in_at(
        &server,
        server.address,
        1,
        Some(JoinCredential::Code(server.claim.clone().expect("a claim"))),
    )
    .await;
    let text = owner.create_code().await;
    let general = owner.channel("general");

    let relay = ImpairedRelay::start(server.address, 5).expect("a relay on loopback");
    let mut member = sign_in_at(&server, relay.front_addr(), 2, Some(code(&text))).await;
    let data = file_bytes(600_000, 7);
    let token = begin_upload(&mut member, general, &data).await;
    let (_reader, mut send, offset) = open_upload(&member, &token, false).await;
    assert_eq!(offset, 0);
    soon(send.write_all(&data[..250_000]))
        .await
        .expect("written");
    until(|| server.server.probe().transfers == 1).await;

    // The machine of the member goes away in the middle of the file.
    relay.set_both(LinkImpairment::impair(1.0, 0, 0, 0.0));
    let session = member.session_id();
    until_gone(&server, session).await;
    // Its transfer slot is free, and no file was completed: what arrived
    // is at most kept aside to resume, never a file of the party.
    until(|| server.server.probe().transfers == 0).await;
    let completed = files_under(&dir.path().join("files"));
    assert!(completed.is_empty(), "a file was kept: {completed:?}");
    drop((send, member));

    // The member comes back and resumes: the file arrives whole.
    let member = sign_in_at(&server, server.address, 2, None).await;
    let (mut reader, mut send, offset) = open_upload(&member, &token, true).await;
    assert!(offset <= 250_000, "resumed at {offset}");
    let from = usize::try_from(offset).expect("an offset");
    soon(send.write_all(&data[from..])).await.expect("written");
    send.finish().expect("finished");
    let completed = match soon(reader.next())
        .await
        .expect("a reply")
        .expect("a frame")
        .kind
    {
        Some(v2::upload_reply::Kind::Completed(completed)) => completed,
        other => panic!("completed: {other:?}"),
    };
    let attachment = completed.attachment.expect("an attachment");
    assert_eq!(attachment.size, data.len() as u64);
    assert_eq!(files_under(&dir.path().join("files")).len(), 1);
    owner.create_code().await;
    soon(server.server.shutdown()).await.expect("stopped");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_flood_of_requests_is_refused_then_closed_and_the_others_are_served() {
    let dir = TempDir::new("request-flood");
    let server = start(dir.path(), test_limits());
    let mut owner = claim(&server, 1).await;
    let text = owner.create_code().await;
    let general = owner.channel("general");
    let flooder = sign_in(&server, 2, Some(code(&text)))
        .await
        .expect("admitted");
    let flooder_session = flooder.session_id();
    // The endpoint stays, so that the connection is only closed by the
    // server.
    let Raw {
        endpoint: _endpoint,
        session,
        ..
    } = flooder;
    let parties_transport::handshake::client::ClientSession {
        connection,
        mut control_tx,
        mut control_rx,
        ..
    } = session;

    // Messages as fast as the stream takes them, read on the side.
    const FLOOD: u32 = 2_000;
    let writer = tokio::spawn(async move {
        for request_id in 1..=FLOOD {
            let frame = v2::ClientFrame {
                request_id,
                reason: String::new(),
                body: Some(Body::SendMessage(v2::SendMessage {
                    channel_id: general,
                    text: format!("spam {request_id}"),
                    ..v2::SendMessage::default()
                })),
            };
            if control_tx.send(&frame).await.is_err() {
                break;
            }
        }
        control_tx
    });
    let mut passed = 0_u32;
    let mut limited = 0_u32;
    loop {
        match soon(control_rx.next()).await {
            Ok(Some(frame)) => {
                if let Some(Kind::Response(response)) = frame.kind {
                    match response.status.map(|status| status.code) {
                        None => passed += 1,
                        Some(code) if code == v2::StatusCode::RateLimited as i32 => limited += 1,
                        Some(other) => panic!("an answer of {other}"),
                    }
                }
            }
            Ok(None) => break,
            Err(error) => {
                println!("the control stream ended: {error:?}");
                break;
            }
        }
    }
    let _ = writer.await;
    println!("flood: {passed} passed, {limited} rate limited");
    // Sustained abuse closes the connection with its code. The answers
    // queued for it may be lost with the close: the reader of the control
    // stream is faster than its writer, so the close can come before any
    // of them left.
    assert_eq!(
        soon(connection.closed()).await,
        ConnectionLost::ClosedByPeer(CloseCode::RateLimited)
    );
    let refused = server.server.probe().rate_limited;
    assert!(refused >= 1, "requests over the budget are refused");
    assert!(u64::from(limited) <= refused);
    until_gone(&server, flooder_session).await;
    // The world was spared the flood: only the burst of the budget became
    // messages of the channel.
    let stored: usize = owner
        .bulk(Body::FetchHistory(v2::FetchHistory {
            channel_id: general,
            anchor: None,
            limit: 100,
        }))
        .await
        .into_iter()
        .map(|response| match response.payload {
            Some(Payload::FetchHistory(page)) => page.messages.len(),
            other => panic!("a history page: {other:?}"),
        })
        .sum();
    println!("flood: {refused} refused, {stored} stored");
    assert!(
        u32::try_from(stored).expect("a count") < FLOOD / 100,
        "{stored} of the flood became messages"
    );
    // The owner was served all along, and still is.
    owner.create_code().await;
    soon(server.server.shutdown()).await.expect("stopped");
}

/// What a broken client sends.
#[derive(Clone, Debug)]
enum Garbage {
    /// A bidirectional stream of this type, then these bytes, then its end.
    Stream(StreamType, Vec<u8>),
    /// A unidirectional stream of these bytes, its type byte included.
    Unidirectional(Vec<u8>),
    /// A datagram of these bytes.
    Datagram(Vec<u8>),
    /// These bytes on the control stream.
    Control(Vec<u8>),
}

fn garbage() -> impl Strategy<Value = Garbage> {
    let bytes = prop_oneof![
        prop::collection::vec(any::<u8>(), 0..64),
        prop::collection::vec(any::<u8>(), 0..4_000),
    ];
    let kind = prop_oneof![
        Just(StreamType::Bulk),
        Just(StreamType::Upload),
        Just(StreamType::Download),
        Just(StreamType::PictureUpload),
    ];
    prop_oneof![
        4 => (kind, bytes.clone()).prop_map(|(kind, bytes)| Garbage::Stream(kind, bytes)),
        2 => bytes.clone().prop_map(|bytes| {
            // Mostly a video frame stream, its type byte kept: what follows
            // it is a header and a payload of garbage.
            let mut stream = vec![0x10];
            stream.extend(bytes);
            Garbage::Unidirectional(stream)
        }),
        1 => bytes.clone().prop_map(Garbage::Unidirectional),
        2 => prop::collection::vec(any::<u8>(), 0..1_200).prop_map(Garbage::Datagram),
        1 => bytes.prop_map(Garbage::Control),
    ]
}

/// Garbage of every kind, on fresh connections of a member, against one
/// server: it never stops serving (every case signs in anew), the member is
/// either still answered or closed with the code of what it did, and the
/// owner, connected all along, is answered at the end.
///
/// About 10 s in a debug build: each case signs in anew.
#[test]
fn garbage_on_every_stream_and_in_datagrams_never_takes_the_server_down() {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .enable_all()
        .build()
        .expect("a runtime");
    let dir = TempDir::new("garbage");
    let (server, mut owner, text) = runtime.block_on(async {
        let server = start(dir.path(), test_limits());
        let mut owner = claim(&server, 1).await;
        let text = owner.create_code().await;
        (server, owner, text)
    });
    // The member's first sign-in uses the code; later ones need none.
    let joined = core::cell::Cell::new(false);
    let mut runner = TestRunner::new(Config {
        cases: 48,
        failure_persistence: None,
        ..Config::default()
    });
    let result = runner.run(&garbage(), |garbage| {
        let join = (!joined.replace(true)).then(|| code(&text));
        runtime.block_on(async {
            let mut member = sign_in(&server, 2, join).await.expect("admitted");
            let connection = member.session.connection.clone();
            match &garbage {
                Garbage::Stream(kind, bytes) => {
                    let (mut send, mut recv) =
                        soon(connection.open_stream(*kind)).await.expect("a stream");
                    let _ = soon(send.write_all(bytes)).await;
                    let _ = send.finish();
                    // The server answers, resets or stops the stream: it
                    // ends, one way or another, within its bounds.
                    let _ = soon(recv.read_to_end(1 << 20)).await;
                }
                Garbage::Unidirectional(bytes) => {
                    let keyframe = bytes.len() % 2 == 0;
                    if let Ok(mut writer) = soon(
                        connection.forward_video_frame(Bytes::copy_from_slice(bytes), keyframe),
                    )
                    .await
                    {
                        let _ = writer.finish();
                    }
                }
                Garbage::Datagram(bytes) => {
                    let _ = connection.send_datagram(Bytes::copy_from_slice(bytes));
                }
                Garbage::Control(bytes) => {
                    // Garbage and the end of the control stream: a frame
                    // that does not decode or is cut short is a violation,
                    // whole frames that do are answered and the end is a
                    // leave. Either way the connection is closed.
                    let stream = member.session.control_tx.stream_mut();
                    let _ = soon(stream.write_all(bytes)).await;
                    let _ = stream.finish();
                    let closed = soon(connection.closed()).await;
                    prop_assert!(
                        matches!(
                            closed,
                            ConnectionLost::ClosedByPeer(
                                CloseCode::ProtocolViolation | CloseCode::Normal
                            )
                        ),
                        "garbage on the control stream: {:?}",
                        closed
                    );
                    return Ok(());
                }
            }
            // The member is either still served or closed for what it did:
            // never left hanging.
            let served = tokio::time::timeout(Duration::from_secs(5), answered(&mut member))
                .await
                .unwrap_or(false);
            if !served {
                let reason = connection.close_reason();
                prop_assert!(
                    matches!(
                        reason,
                        Some(ConnectionLost::ClosedByPeer(CloseCode::ProtocolViolation))
                    ),
                    "the member is neither served nor closed for a reason: {:?}",
                    reason
                );
            }
            Ok(())
        })
    });
    if let Err(error) = result {
        panic!("{error}");
    }
    runtime.block_on(async {
        // The owner was never touched by any of it.
        assert_eq!(owner.session.connection.close_reason(), None);
        owner
            .ok(Body::FetchServerStats(v2::FetchServerStats {}))
            .await;
        soon(server.server.shutdown()).await.expect("stopped");
    });
}
