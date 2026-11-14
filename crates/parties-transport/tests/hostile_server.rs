//! The client against a server that does not play by the rules. A server is
//! not trusted either: a pinned key says who it is, not that it behaves. The
//! raw server completes TLS with a real certificate and then sends whatever
//! the test tells it.

mod common;

use core::net::SocketAddr;
use core::time::Duration;

use common::{USER, client, client_config, client_info, client_with, key, raw, soon};
use parties_identity::handshake::{Exporter, sign_server_proof};
use parties_proto::bytes::Bytes;
use parties_proto::codes::CloseCode;
use parties_proto::frame::FrameError;
use parties_proto::limits::MAX_READY_FRAMES;
use parties_proto::snapshot::SnapshotError;
use parties_proto::v2::{
    AuthOk, AuthResult, ClientHandshake, HelloAck, Member, Ready, ServerFrame, ServerHandshake,
    auth_result,
};
use parties_transport::handshake::client::{Greeted, Login, ServerCheck, TrustedServer};
use parties_transport::{
    ClientConfig, ClientEndpoint, ClientHandshakeError, ProtocolViolation, ServerTrust,
};

const PROTOCOL_VIOLATION: u64 = 1;

/// The seed of the raw server's identity key.
const SERVER: u8 = 0x61;

/// Connects the crate's client to the raw server at `address`, with its key
/// pinned. The raw server must be accepting already.
async fn connected(address: SocketAddr, endpoint: &ClientEndpoint) -> TrustedServer {
    let trust = ServerTrust::pinned(key(SERVER).public_key());
    match soon(endpoint.connect(address, &trust))
        .await
        .expect("TLS completes: the certificate carries the pinned key")
    {
        ServerCheck::Trusted(connection) => connection,
        ServerCheck::Unknown(_) => panic!("a pinned key is not unknown"),
    }
}

/// Runs `Hello` against a raw server that answers with `answer`. Returns
/// the client's result and the code the client closed the connection with,
/// when it closed it.
async fn hello_answered_with(
    answer: impl FnOnce(&raw::Server, &quinn::Connection) -> ServerHandshake + Send + 'static,
) -> (Result<Greeted, ClientHandshakeError>, u64) {
    let server = raw::Server::start(SERVER);
    let address = server.address;
    let serving = tokio::spawn(async move {
        let (connection, mut control) = server.accept().await;
        control.send(&answer(&server, &connection)).await;
        raw::close_code(&connection).await
    });
    let endpoint = client();
    let connection = connected(address, &endpoint).await;
    let result = soon(connection.hello(&client_info())).await;
    // Drop what is left of a successful step, so that the client closes.
    let result = result.map_err(|error| {
        assert!(error.is_server_fault(), "{error}");
        error
    });
    let code = match &result {
        Ok(_) => u64::MAX,
        Err(_) => soon(serving).await.expect("no panic"),
    };
    (result, code)
}

// ---------------------------------------------------------------------------
// The server's proof
// ---------------------------------------------------------------------------

#[tokio::test]
async fn an_honest_raw_server_passes() {
    // The control of this file: the same raw server, behaving, is accepted.
    let (result, _) =
        hello_answered_with(|server, connection| server.hello_ack(connection).into()).await;
    let greeted = result.expect("an honest HelloAck is accepted");
    assert_eq!(greeted.server().server_key, key(SERVER).public_key());
    assert_eq!(greeted.server().server_name, "Raw");
    // No join requirements were announced: none are assumed.
    assert_eq!(greeted.server().password_kdf(), Ok(None));
}

#[tokio::test]
async fn a_server_that_announces_another_key_than_its_certificates_is_refused() {
    // The server holds the pinned key in TLS, and claims to be someone else
    // in `HelloAck`, with a valid proof by that other key.
    let (result, code) = hello_answered_with(|server, connection| {
        let other = key(0x62);
        let proof = sign_server_proof(&other, &raw::exporter(connection));
        HelloAck {
            server_identity: Bytes::copy_from_slice(other.public_key().as_bytes()),
            server_proof: Bytes::copy_from_slice(proof.as_bytes()),
            ..server.hello_ack(connection)
        }
        .into()
    })
    .await;
    assert_eq!(
        result.expect_err("another key"),
        ClientHandshakeError::ServerKeyMismatch
    );
    assert_eq!(code, PROTOCOL_VIOLATION);

    // A key that is no key at all.
    let (result, code) = hello_answered_with(|server, connection| {
        HelloAck {
            server_identity: Bytes::from_static(b"short"),
            ..server.hello_ack(connection)
        }
        .into()
    })
    .await;
    assert_eq!(
        result.expect_err("no key"),
        ClientHandshakeError::ServerKeyMismatch
    );
    assert_eq!(code, PROTOCOL_VIOLATION);
}

#[tokio::test]
async fn a_proof_that_was_not_made_for_this_connection_is_refused() {
    // The right key, and a proof for another connection.
    let (result, code) = hello_answered_with(|server, connection| {
        let elsewhere = Exporter::from_bytes([0x33; 32]);
        assert_ne!(elsewhere, raw::exporter(connection));
        let proof = sign_server_proof(&server.key, &elsewhere);
        HelloAck {
            server_proof: Bytes::copy_from_slice(proof.as_bytes()),
            ..server.hello_ack(connection)
        }
        .into()
    })
    .await;
    assert_eq!(
        result.expect_err("a relayed proof"),
        ClientHandshakeError::ServerProofInvalid
    );
    assert_eq!(code, PROTOCOL_VIOLATION);

    // No proof at all.
    let (result, code) = hello_answered_with(|server, connection| {
        HelloAck {
            server_proof: Bytes::new(),
            ..server.hello_ack(connection)
        }
        .into()
    })
    .await;
    assert_eq!(
        result.expect_err("no proof"),
        ClientHandshakeError::ServerProofInvalid
    );
    assert_eq!(code, PROTOCOL_VIOLATION);
}

#[tokio::test]
async fn a_server_may_not_negotiate_more_than_the_client_offered() {
    let (result, code) = hello_answered_with(|server, connection| {
        HelloAck {
            protocol_minor: 7,
            ..server.hello_ack(connection)
        }
        .into()
    })
    .await;
    assert_eq!(
        result.expect_err("minor version 7 was not offered"),
        ClientHandshakeError::Violation(ProtocolViolation::BadNegotiation)
    );
    assert_eq!(code, PROTOCOL_VIOLATION);

    // Features the client did not offer are not negotiated either; they
    // are ignored, as a later minor version may name some.
    let (result, _) = hello_answered_with(|server, connection| {
        HelloAck {
            features: vec!["time-travel".to_owned()],
            ..server.hello_ack(connection)
        }
        .into()
    })
    .await;
    assert!(result.expect("accepted").server().features.is_empty());
}

#[tokio::test]
async fn handshake_messages_of_the_server_out_of_place_are_violations() {
    // `Ready` in answer to `Hello`.
    let (result, code) = hello_answered_with(|_, _| ServerHandshake::from(Ready::default())).await;
    assert_eq!(
        result.expect_err("Ready is not an answer to Hello"),
        ClientHandshakeError::Violation(ProtocolViolation::UnexpectedMessage)
    );
    assert_eq!(code, PROTOCOL_VIOLATION);

    // A login accepted before there was one.
    let (result, code) = hello_answered_with(|_, _| {
        AuthResult {
            outcome: Some(auth_result::Outcome::Ok(AuthOk::default())),
        }
        .into()
    })
    .await;
    assert_eq!(
        result.expect_err("nobody signed in"),
        ClientHandshakeError::Violation(ProtocolViolation::UnexpectedMessage)
    );
    assert_eq!(code, PROTOCOL_VIOLATION);

    // A frame over the limit before authentication.
    let (result, code) = hello_answered_with(|server, connection| {
        HelloAck {
            server_name: "n".repeat(5000),
            ..server.hello_ack(connection)
        }
        .into()
    })
    .await;
    assert!(matches!(
        result.expect_err("5000 bytes before authentication"),
        ClientHandshakeError::Violation(ProtocolViolation::Frame(FrameError::TooLong {
            max: 4096,
            ..
        }))
    ));
    assert_eq!(code, PROTOCOL_VIOLATION);
}

// ---------------------------------------------------------------------------
// The state snapshot
// ---------------------------------------------------------------------------

/// Signs in against a raw server that accepts the login and then sends
/// `frames`. Returns the client's result and the close code the server saw.
async fn snapshot_of(
    frames: Vec<ServerHandshake>,
) -> (Result<Ready, ClientHandshakeError>, Option<u64>) {
    let server = raw::Server::start(SERVER);
    let address = server.address;
    let serving = tokio::spawn(async move {
        let (connection, mut control) = server.accept().await;
        control
            .send(&ServerHandshake::from(server.hello_ack(&connection)))
            .await;
        let login: ClientHandshake = control.receive().await.expect("Authenticate");
        assert!(login.kind.is_some());
        control
            .send(&ServerHandshake::from(AuthResult {
                outcome: Some(auth_result::Outcome::Ok(AuthOk {
                    user_id: 7,
                    session_id: 1,
                    picture_wanted: false,
                })),
            }))
            .await;
        // A client that has seen enough closes the connection; what is
        // written after that goes nowhere.
        for frame in &frames {
            control.try_send(frame).await;
        }
        // An event right behind the snapshot: it must not be lost when the
        // stream changes from handshake messages to the envelope.
        control.try_send(&ServerFrame::default()).await;
        (connection, control)
    });
    let endpoint = client();
    let connection = connected(address, &endpoint).await;
    let greeted = soon(connection.hello(&client_info()))
        .await
        .expect("HelloAck");
    let result = soon(greeted.authenticate(&key(USER), &Login::default())).await;
    let (connection, _control) = soon(serving).await.expect("no panic");
    match result {
        Ok(authentication) => {
            let mut session = authentication.accepted().expect("accepted");
            assert_eq!(session.accepted.user_id, 7);
            assert_eq!(
                soon(session.control_rx.next()).await.expect("a frame"),
                Some(ServerFrame::default())
            );
            (Ok(session.ready), None)
        }
        Err(error) => (Err(error), Some(raw::close_code(&connection).await)),
    }
}

fn part(more: bool, member: u64) -> ServerHandshake {
    Ready {
        more,
        members: vec![Member {
            user_id: member,
            ..Member::default()
        }],
        ..Ready::default()
    }
    .into()
}

#[tokio::test]
async fn sixteen_frames_are_a_snapshot_and_seventeen_are_a_violation() {
    assert_eq!(MAX_READY_FRAMES, 16);
    let frames = |count: u64| -> Vec<ServerHandshake> {
        (1..=count)
            .map(|index| part(index < count, index))
            .collect()
    };

    let (result, _) = snapshot_of(frames(16)).await;
    let ready = result.expect("sixteen frames are allowed");
    assert_eq!(
        ready
            .members
            .iter()
            .map(|member| member.user_id)
            .collect::<Vec<_>>(),
        (1..=16).collect::<Vec<_>>()
    );

    let (result, code) = snapshot_of(frames(17)).await;
    assert_eq!(
        result.expect_err("seventeen frames"),
        ClientHandshakeError::Violation(ProtocolViolation::Snapshot(SnapshotError::TooManyFrames))
    );
    assert_eq!(code, Some(PROTOCOL_VIOLATION));
}

#[tokio::test]
async fn anything_but_ready_in_the_middle_of_a_snapshot_is_a_violation() {
    let frames = vec![
        part(true, 1),
        ServerHandshake::from(AuthResult {
            outcome: Some(auth_result::Outcome::Ok(AuthOk::default())),
        }),
        part(false, 2),
    ];
    let (result, code) = snapshot_of(frames).await;
    assert_eq!(
        result.expect_err("an AuthResult inside the snapshot"),
        ClientHandshakeError::Violation(ProtocolViolation::UnexpectedMessage)
    );
    assert_eq!(code, Some(PROTOCOL_VIOLATION));
}

// ---------------------------------------------------------------------------
// A server that does not answer
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_server_that_does_not_answer_hello_runs_into_the_handshake_timeout() {
    let server = raw::Server::start(SERVER);
    let address = server.address;
    let serving = tokio::spawn(async move {
        let (connection, _control) = server.accept().await;
        // Says nothing, and keeps the connection open.
        raw::close_code(&connection).await
    });
    let endpoint = client_with(ClientConfig {
        handshake_timeout: Duration::from_millis(200),
        ..client_config()
    });
    let connection = connected(address, &endpoint).await;
    let error = soon(connection.hello(&client_info()))
        .await
        .expect_err("no HelloAck");
    assert_eq!(error, ClientHandshakeError::Timeout);
    assert!(!error.is_server_fault());
    // The client went away: the last handle closes with the normal code.
    assert_eq!(
        soon(serving).await.expect("no panic"),
        u64::from(CloseCode::Normal.code())
    );
}
