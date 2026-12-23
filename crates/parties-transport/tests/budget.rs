//! The budget of a connection that has not authenticated
//! (`docs/architecture/04-connection-security.md` section 6.1): the
//! deadline, one stream, small frames, no datagrams, the order of the
//! handshake messages. A raw client plays the stranger who ignores the
//! rules.

mod common;

use core::time::Duration;
use std::time::Instant;

use common::{
    SERVER, TestServer, USER, admit, admit_everyone, client, key, raw, served, server_config,
    snapshot, soon,
};
use parties_proto::bytes::Bytes;
use parties_proto::codes::CloseCode;
use parties_proto::frame::FrameError;
use parties_proto::limits::{AUTH_DEADLINE, MAX_CONTROL_FRAME_LEN_PRE_AUTH};
use parties_proto::v2::{ClientHandshake, ServerHandshake, server_handshake};
use parties_proto::varint::VarInt;
use parties_transport::handshake::client::ServerCheck;
use parties_transport::handshake::server::AdmissionRequest;
use parties_transport::{ConnectionLost, ProtocolViolation, ServerConfig, ServerHandshakeError};

const PROTOCOL_VIOLATION: u64 = 1;
const AUTH_TIMEOUT: u64 = 3;

/// A server whose deadline to authenticate is short enough to wait for.
fn impatient_server() -> TestServer {
    TestServer::with(
        SERVER,
        ServerConfig {
            auth_deadline: Duration::from_millis(250),
            ..server_config()
        },
    )
}

/// A length prefix alone: a frame that announces `len` bytes of message.
fn length_prefix(len: usize) -> Vec<u8> {
    let mut prefix = Vec::new();
    VarInt::try_from(len).expect("a length").encode(&mut prefix);
    prefix
}

// ---------------------------------------------------------------------------
// The deadline
// ---------------------------------------------------------------------------

#[tokio::test]
async fn an_idle_unauthenticated_connection_is_closed_at_the_deadline() {
    assert_eq!(AUTH_DEADLINE, Duration::from_secs(10));
    assert_eq!(ServerConfig::default().auth_deadline, AUTH_DEADLINE);

    let server = impatient_server();
    let task = server.serve(admit_everyone());
    let endpoint = client();
    let started = Instant::now();
    let ServerCheck::Trusted(connection) = soon(endpoint.connect(server.address, &server.trust()))
        .await
        .expect("connected")
    else {
        panic!("the pinned key is trusted");
    };
    // The client sends nothing at all.
    assert_eq!(
        soon(connection.closed()).await,
        ConnectionLost::ClosedByPeer(CloseCode::AuthTimeout)
    );
    let waited = started.elapsed();
    assert!(waited >= Duration::from_millis(250), "{waited:?}");
    assert!(waited < Duration::from_secs(2), "{waited:?}");

    let error = served(task).await.expect_err("the handshake fails");
    assert_eq!(error, ServerHandshakeError::Deadline);
    assert_eq!(error.close_code(), Some(CloseCode::AuthTimeout));
    assert!(!error.is_failed_authentication());
}

#[tokio::test]
async fn the_deadline_does_not_move_when_the_client_makes_progress() {
    // Keep-alives and half a handshake do not buy time: the deadline runs
    // from the moment the connection was accepted.
    let server = impatient_server();
    let task = server.serve(admit_everyone());
    let raw = raw::connect(server.address).await;
    let mut control = raw::Control::open(&raw.connection).await;
    raw::greet(&mut control).await;
    // `HelloAck` has arrived; the client never signs in.
    assert_eq!(raw::close_code(&raw.connection).await, AUTH_TIMEOUT);
    assert_eq!(
        served(task).await.expect_err("the handshake fails"),
        ServerHandshakeError::Deadline
    );
}

#[tokio::test]
async fn a_policy_that_does_not_answer_in_time_is_dropped_at_the_deadline() {
    let server = impatient_server();
    let (dropped_tx, dropped_rx) = tokio::sync::oneshot::channel::<()>();
    let mut dropped_tx = Some(dropped_tx);
    let task = server.serve(move |_request: AdmissionRequest| {
        // Dropped with the future, so the test sees the policy go away.
        let alive = dropped_tx.take();
        async move {
            tokio::time::sleep(Duration::from_secs(60)).await;
            drop(alive);
            admit(snapshot())
        }
    });
    let raw = raw::connect(server.address).await;
    let mut control = raw::Control::open(&raw.connection).await;
    raw::greet(&mut control).await;
    control
        .send(&raw::authenticate(&raw.connection, &key(USER), &server.key))
        .await;
    assert_eq!(raw::close_code(&raw.connection).await, AUTH_TIMEOUT);
    assert_eq!(
        served(task).await.expect_err("the handshake fails"),
        ServerHandshakeError::Deadline
    );
    // The policy's future was dropped long before its minute was over.
    assert!(soon(dropped_rx).await.is_err());
}

// ---------------------------------------------------------------------------
// One stream
// ---------------------------------------------------------------------------

#[tokio::test]
async fn more_streams_have_to_wait_for_authentication() {
    let server = TestServer::start();
    let task = server.serve(admit_everyone());
    let raw = raw::connect(server.address).await;
    let mut control = raw::Control::open(&raw.connection).await;
    let hello_ack = raw::greet(&mut control).await;
    assert_eq!(hello_ack.server_identity, server.key.as_bytes().as_slice());

    // The one stream of a stranger is taken: the server grants no second
    // bidirectional stream and no unidirectional one.
    let patience = Duration::from_millis(150);
    assert!(
        tokio::time::timeout(patience, raw.connection.open_bi())
            .await
            .is_err(),
        "a second bidirectional stream before authentication"
    );
    assert!(
        tokio::time::timeout(patience, raw.connection.open_uni())
            .await
            .is_err(),
        "a unidirectional stream before authentication"
    );

    // Authentication raises the limits.
    let waiting_bi = raw.connection.open_bi();
    let waiting_uni = raw.connection.open_uni();
    control
        .send(&raw::authenticate(&raw.connection, &key(USER), &server.key))
        .await;
    raw::auth_result(&mut control)
        .await
        .expect("the login is accepted");
    // The streams are kept: a stream that ended would give its place back.
    let mut held = vec![soon(waiting_bi).await.expect("a second stream opens")];
    let _uni = soon(waiting_uni)
        .await
        .expect("a unidirectional stream opens");
    // Sixteen bidirectional streams in all: the control stream, the one
    // above and fourteen more.
    for _ in 0..14 {
        held.push(
            soon(raw.connection.open_bi())
                .await
                .expect("within the limit"),
        );
    }
    assert!(
        tokio::time::timeout(patience, raw.connection.open_bi())
            .await
            .is_err(),
        "a seventeenth bidirectional stream"
    );
    served(task).await.expect("the handshake succeeds");
}

#[tokio::test]
async fn the_first_stream_must_be_the_control_stream() {
    let server = TestServer::start();
    // 0x01 is a bulk stream, known and not allowed yet; 0x3f is no type at
    // all.
    for stream_type in [0x01, 0x10, 0x3f] {
        let task = server.serve(admit_everyone());
        let raw = raw::connect(server.address).await;
        let _stream = raw::Control::open_with_type(&raw.connection, stream_type).await;
        assert_eq!(
            raw::close_code(&raw.connection).await,
            PROTOCOL_VIOLATION,
            "stream type {stream_type:#x}"
        );
        let error = served(task).await.expect_err("the handshake fails");
        assert_eq!(
            error,
            ServerHandshakeError::Violation(ProtocolViolation::NotControlStream)
        );
        assert_eq!(error.close_code(), Some(CloseCode::ProtocolViolation));
    }
}

#[tokio::test]
async fn a_control_stream_that_ends_during_the_handshake_is_a_violation() {
    let server = TestServer::start();
    let task = server.serve(admit_everyone());
    let raw = raw::connect(server.address).await;
    let mut control = raw::Control::open(&raw.connection).await;
    raw::greet(&mut control).await;
    control.send.finish().expect("finished once");
    assert_eq!(raw::close_code(&raw.connection).await, PROTOCOL_VIOLATION);
    assert_eq!(
        served(task).await.expect_err("the handshake fails"),
        ServerHandshakeError::Violation(ProtocolViolation::ControlStreamEnded)
    );
}

// ---------------------------------------------------------------------------
// Small frames
// ---------------------------------------------------------------------------

#[tokio::test]
async fn an_oversized_frame_before_authentication_closes_the_connection() {
    assert_eq!(MAX_CONTROL_FRAME_LEN_PRE_AUTH, 4096);
    let server = TestServer::start();

    // The length prefix is enough: not one byte of the message is sent, so
    // the server cannot have buffered it.
    let task = server.serve(admit_everyone());
    let raw = raw::connect(server.address).await;
    let mut control = raw::Control::open(&raw.connection).await;
    control.write(&length_prefix(4097)).await;
    assert_eq!(raw::close_code(&raw.connection).await, PROTOCOL_VIOLATION);
    assert_eq!(
        served(task).await.expect_err("the handshake fails"),
        ServerHandshakeError::Violation(ProtocolViolation::Frame(FrameError::TooLong {
            len: 4097,
            max: 4096
        }))
    );

    // The same after `Hello`: the limit holds until authentication.
    let task = server.serve(admit_everyone());
    let raw = raw::connect(server.address).await;
    let mut control = raw::Control::open(&raw.connection).await;
    raw::greet(&mut control).await;
    let mut login = raw::authenticate(&raw.connection, &key(USER), &server.key);
    if let Some(parties_proto::v2::client_handshake::Kind::Authenticate(authenticate)) =
        &mut login.kind
    {
        authenticate.display_name = "n".repeat(5000);
    }
    control.send(&login).await;
    assert_eq!(raw::close_code(&raw.connection).await, PROTOCOL_VIOLATION);
    assert!(matches!(
        served(task).await.expect_err("the handshake fails"),
        ServerHandshakeError::Violation(ProtocolViolation::Frame(FrameError::TooLong {
            max: 4096,
            ..
        }))
    ));

    // A frame of exactly the limit is not too long: it fails later, for
    // what it holds.
    let task = server.serve(admit_everyone());
    let raw = raw::connect(server.address).await;
    let mut control = raw::Control::open(&raw.connection).await;
    control.write(&length_prefix(4096)).await;
    control.write(&[0xFF; 4096]).await;
    assert_eq!(raw::close_code(&raw.connection).await, PROTOCOL_VIOLATION);
    assert!(matches!(
        served(task).await.expect_err("the handshake fails"),
        ServerHandshakeError::Violation(ProtocolViolation::Frame(FrameError::Malformed(_)))
    ));
}

#[tokio::test]
async fn a_frame_cut_short_by_the_end_of_the_stream_is_a_violation() {
    let server = TestServer::start();
    let task = server.serve(admit_everyone());
    let raw = raw::connect(server.address).await;
    let mut control = raw::Control::open(&raw.connection).await;
    control.write(&length_prefix(100)).await;
    control.write(&[0; 10]).await;
    control.send.finish().expect("finished once");
    assert_eq!(raw::close_code(&raw.connection).await, PROTOCOL_VIOLATION);
    assert_eq!(
        served(task).await.expect_err("the handshake fails"),
        ServerHandshakeError::Violation(ProtocolViolation::TruncatedFrame)
    );
}

// ---------------------------------------------------------------------------
// The order of the messages
// ---------------------------------------------------------------------------

#[tokio::test]
async fn handshake_messages_out_of_place_close_the_connection() {
    let server = TestServer::start();
    let unexpected = ServerHandshakeError::Violation(ProtocolViolation::UnexpectedMessage);

    // `Authenticate` before `Hello`.
    let task = server.serve(admit_everyone());
    let raw = raw::connect(server.address).await;
    let mut control = raw::Control::open(&raw.connection).await;
    control
        .send(&raw::authenticate(&raw.connection, &key(USER), &server.key))
        .await;
    assert_eq!(raw::close_code(&raw.connection).await, PROTOCOL_VIOLATION);
    assert_eq!(served(task).await.expect_err("fails"), unexpected);

    // A second `Hello`.
    let task = server.serve(admit_everyone());
    let raw = raw::connect(server.address).await;
    let mut control = raw::Control::open(&raw.connection).await;
    raw::greet(&mut control).await;
    control.send(&raw::hello()).await;
    assert_eq!(raw::close_code(&raw.connection).await, PROTOCOL_VIOLATION);
    assert_eq!(served(task).await.expect_err("fails"), unexpected);

    // A frame that holds no message this version knows: an empty one.
    let task = server.serve(admit_everyone());
    let raw = raw::connect(server.address).await;
    let mut control = raw::Control::open(&raw.connection).await;
    control.send(&ClientHandshake { kind: None }).await;
    assert_eq!(raw::close_code(&raw.connection).await, PROTOCOL_VIOLATION);
    assert_eq!(served(task).await.expect_err("fails"), unexpected);
}

#[tokio::test]
async fn a_login_sent_right_behind_hello_is_read_in_order() {
    // A client that already trusts the server's key may send `Authenticate`
    // without waiting for `HelloAck`
    // (docs/architecture/03-protocol-v2.md section 4.2).
    let server = TestServer::start();
    let task = server.serve(admit_everyone());
    let raw = raw::connect(server.address).await;
    let mut control = raw::Control::open(&raw.connection).await;
    control.send(&raw::hello()).await;
    control
        .send(&raw::authenticate(&raw.connection, &key(USER), &server.key))
        .await;

    let first: ServerHandshake = control.receive().await.expect("HelloAck");
    assert!(matches!(
        first.kind,
        Some(server_handshake::Kind::HelloAck(_))
    ));
    raw::auth_result(&mut control)
        .await
        .expect("the login is accepted");
    let session = served(task).await.expect("the handshake succeeds");
    assert_eq!(session.attempts, 1);
}

// ---------------------------------------------------------------------------
// No datagrams
// ---------------------------------------------------------------------------

#[tokio::test]
async fn datagrams_before_authentication_are_dropped_unread() {
    let server = TestServer::start();
    let task = server.serve(admit_everyone());
    let raw = raw::connect(server.address).await;

    // Three datagrams from a stranger, the last one well formed.
    for early in [&b"early 1"[..], b"early 2", &[0x02, 0x05, 0x01]] {
        raw.connection
            .send_datagram(Bytes::copy_from_slice(early))
            .expect("the transport takes datagrams from the start");
    }
    // Let them arrive before the handshake goes on.
    tokio::time::sleep(Duration::from_millis(50)).await;
    let _control = raw::sign_in(&raw.connection, &key(USER)).await;
    let session = served(task).await.expect("the handshake succeeds");
    assert_eq!(session.discarded_datagrams, 3);

    // The first datagram the server reads is one sent after authentication.
    raw.connection
        .send_datagram(Bytes::from_static(b"after"))
        .expect("sent");
    let datagram = soon(session.connection.read_datagram())
        .await
        .expect("a datagram");
    assert_eq!(datagram.bytes().as_ref(), b"after");
}
