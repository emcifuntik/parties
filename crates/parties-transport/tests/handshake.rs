//! The handshake of `docs/architecture/03-protocol-v2.md` section 4 between
//! the crate's client and server, and what the server makes of logins that
//! do not verify or that the policy refuses.

mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use common::{
    SERVER, TestServer, USER, admit, admit_everyone, auth_ok, client, client_info, connect, key,
    large_snapshot, raw, served, server_config, sign_in, snapshot, soon,
};
use parties_identity::JoinCode;
use parties_identity::handshake::{PasswordKdfParams, sign_user_auth};
use parties_proto::bytes::Bytes;
use parties_proto::codes::CloseCode;
use parties_proto::frame::{FrameCodec, FrameError};
use parties_proto::limits::MAX_AUTH_ATTEMPTS;
use parties_proto::v2::{
    AuthRefusalReason, Authenticate, ClientFrame, ClientHandshake, IdentityKey, JoinPolicy,
    JoinRequirements, KdfAlgorithm, KeyAlgorithm, LeaveVoice, PasswordKdf, Response, ServerFrame,
    authenticate, client_frame,
};
use parties_transport::handshake::client::{
    Authentication, ClientInfo, JoinCredential, LocalToken, Login,
};
use parties_transport::handshake::server::{
    Admission, AdmissionRequest, LoginError, ServerInfo, ServerInfoTooLong,
};
use parties_transport::{
    ClientHandshakeError, ConnectionLost, ReadyFrames, Refusal, ServerConfig, ServerHandshakeError,
};

// ---------------------------------------------------------------------------
// A login that is accepted
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_full_handshake_ends_with_the_assembled_snapshot() {
    let server = TestServer::start();
    let task = server.serve(admit_everyone());
    let endpoint = client();

    let connection = connect(&endpoint, &server).await;
    assert_eq!(connection.server_key(), &server.key);
    let greeted = soon(connection.hello(&client_info()))
        .await
        .expect("HelloAck");
    let greeting = greeted.server().clone();
    assert_eq!(greeting.server_key, server.key);
    assert_eq!(greeting.server_name, "Friday Night");
    assert_eq!(greeting.protocol_minor, 0);
    assert!(greeting.features.is_empty());
    assert_eq!(greeting.join.policy(), JoinPolicy::Open);
    assert_eq!(greeted.attempts_left(), MAX_AUTH_ATTEMPTS);

    let mut session = soon(greeted.authenticate(&key(USER), &Login::default()))
        .await
        .expect("an answer")
        .accepted()
        .expect("admitted");
    assert_eq!(session.ready, snapshot());
    assert_eq!(session.accepted, auth_ok());
    assert_eq!(session.server, greeting);

    let mut at_server = served(task).await.expect("the handshake succeeds");
    assert_eq!(at_server.user_key, key(USER).public_key());
    assert_eq!(at_server.hello.client_name, "parties-transport tests");
    assert_eq!(at_server.hello.platform, "loopback");
    assert_eq!(at_server.attempts, 1);
    assert_eq!(at_server.discarded_datagrams, 0);

    // The control stream now carries the envelope, in both directions.
    let request = ClientFrame {
        request_id: 7,
        reason: String::new(),
        body: Some(client_frame::Body::LeaveVoice(LeaveVoice {})),
    };
    soon(session.control_tx.send(&request)).await.expect("sent");
    assert_eq!(
        soon(at_server.control_rx.next()).await.expect("a frame"),
        Some(request)
    );
    let response = ServerFrame::from(Response {
        request_id: 7,
        status: None,
        payload: None,
    });
    soon(at_server.control_tx.send(&response))
        .await
        .expect("sent");
    assert_eq!(
        soon(session.control_rx.next()).await.expect("a frame"),
        Some(response)
    );
}

#[tokio::test]
async fn a_snapshot_that_needs_several_frames_arrives_whole() {
    let large = large_snapshot(3000);
    let frames = ReadyFrames::split(large.clone()).expect("within the limits");
    assert!(
        frames.len() >= 4,
        "3000 members take several frames, not {}",
        frames.len()
    );
    assert!(frames.wire_len() > 3 * 64 * 1024);

    let server = TestServer::start();
    let snapshot = large.clone();
    let task = server.serve(move |_request: AdmissionRequest| {
        let snapshot = snapshot.clone();
        async move { admit(snapshot) }
    });
    let endpoint = client();
    let session = sign_in(&endpoint, &server).await;
    assert_eq!(session.ready.members.len(), 3000);
    assert_eq!(session.ready, large);
    served(task).await.expect("the handshake succeeds");
}

#[tokio::test]
async fn frames_of_a_member_are_larger_than_frames_of_a_stranger() {
    // Before authentication a frame carries 4 KiB; a member's frame 64 KiB.
    // The same connection must take the larger frame once it is admitted.
    let common::Pair {
        client, session, ..
    } = &mut common::established().await;
    let request = ClientFrame {
        request_id: 1,
        reason: "r".repeat(60_000),
        body: None,
    };
    soon(client.control_tx.send(&request)).await.expect("sent");
    assert_eq!(
        soon(session.control_rx.next()).await.expect("a frame"),
        Some(request)
    );
    // And one over the limit is refused before it is sent.
    let oversized = ClientFrame {
        request_id: 2,
        reason: "r".repeat(70_000),
        body: None,
    };
    assert!(matches!(
        soon(client.control_tx.send(&oversized)).await,
        Err(parties_transport::FrameWriteError::Frame(_))
    ));
    assert_eq!(FrameCodec::CONTROL.max_len(), 64 * 1024);
}

#[tokio::test]
async fn the_policy_sees_the_verified_login_and_the_channel_binding() {
    let server = TestServer::start();
    let (seen_tx, seen_rx) = tokio::sync::oneshot::channel();
    let mut seen_tx = Some(seen_tx);
    let task = server.serve(move |request: AdmissionRequest| {
        if let Some(seen) = seen_tx.take() {
            let _ = seen.send(request);
        }
        async { admit(snapshot()) }
    });
    let endpoint = client();

    let connection = connect(&endpoint, &server).await;
    let client_exporter = connection.exporter().expect("an exporter");
    let greeted = soon(connection.hello(&client_info()))
        .await
        .expect("HelloAck");
    assert_eq!(greeted.exporter(), &client_exporter);
    let login = Login {
        display_name: "Mila".to_owned(),
        picture_sha512: Bytes::from(vec![7; 64]),
        identity_level_counter: 123_456,
        join: Some(JoinCredential::Code(
            JoinCode::parse("7KQ2M-9X01T").expect("a join code"),
        )),
    };
    soon(greeted.authenticate(&key(USER), &login))
        .await
        .expect("an answer")
        .accepted()
        .expect("admitted");
    served(task).await.expect("the handshake succeeds");

    let request = soon(seen_rx).await.expect("the policy was asked");
    assert_eq!(request.user_key, key(USER).public_key());
    assert_eq!(request.exporter, client_exporter);
    assert_eq!(request.attempt, 1);
    assert_eq!(
        request.remote_address,
        endpoint.local_addr().expect("bound")
    );
    assert_eq!(request.hello.client_name, "parties-transport tests");
    assert_eq!(request.authenticate.display_name, "Mila");
    assert_eq!(request.authenticate.identity_level_counter, 123_456);
    assert_eq!(request.authenticate.picture_sha512, vec![7; 64]);
    assert_eq!(
        request.authenticate.join_credential,
        Some(authenticate::JoinCredential::JoinCode(
            "7KQ2M9X01T".to_owned()
        ))
    );
    // The join code stays out of a debug print of the request.
    let printed = format!("{request:?}");
    assert!(!printed.contains("7KQ2M"), "{printed}");
}

#[tokio::test]
async fn a_password_proof_made_for_this_connection_reaches_the_policy() {
    use parties_identity::handshake::PasswordKey;

    let salt = [0x5A; 16];
    let params = PasswordKdfParams::new(
        PasswordKdfParams::MIN_MEMORY_KIB,
        PasswordKdfParams::MIN_ITERATIONS,
        1,
        &salt,
    )
    .expect("the weakest accepted parameters");
    let info = ServerInfo::new(
        "Locked",
        JoinRequirements {
            policy: JoinPolicy::Password.into(),
            password_kdf: Some(PasswordKdf {
                algorithm: KdfAlgorithm::Argon2id.into(),
                salt: Bytes::copy_from_slice(&salt),
                memory_kib: params.memory_kib(),
                iterations: params.iterations(),
                parallelism: params.parallelism(),
            }),
            min_identity_level: 0,
        },
    )
    .expect("fits HelloAck");

    let stored = PasswordKey::derive("correct horse", &params).expect("derived");
    let server = TestServer::start();
    let task = server.serve_as(info, move |request: AdmissionRequest| {
        // The server verifies the proof against the exporter of the
        // connection the login arrived on.
        let verdict = match &request.authenticate.join_credential {
            Some(authenticate::JoinCredential::PasswordProof(proof)) => {
                stored.verify(&request.exporter, proof).is_ok()
            }
            _ => false,
        };
        async move {
            if verdict {
                admit(snapshot())
            } else {
                Admission::Refuse(Refusal::JoinRequired)
            }
        }
    });

    let endpoint = client();
    let connection = connect(&endpoint, &server).await;
    let greeted = soon(connection.hello(&client_info()))
        .await
        .expect("HelloAck");
    assert_eq!(greeted.server().join.policy(), JoinPolicy::Password);
    let announced = greeted
        .server()
        .password_kdf()
        .expect("parameters within the bounds")
        .expect("the server announced parameters");
    assert_eq!(announced, params);
    let proof = PasswordKey::derive("correct horse", &announced)
        .expect("derived")
        .proof(greeted.exporter());
    let login = Login {
        join: Some(JoinCredential::PasswordProof(proof)),
        ..Login::default()
    };
    soon(greeted.authenticate(&key(USER), &login))
        .await
        .expect("an answer")
        .accepted()
        .expect("the proof verifies");
    served(task).await.expect("the handshake succeeds");
}

#[tokio::test]
async fn a_local_token_reaches_the_policy_as_a_credential_of_its_own_and_is_never_printed() {
    let server = TestServer::start();
    let (seen_tx, seen_rx) = tokio::sync::oneshot::channel();
    let mut seen_tx = Some(seen_tx);
    let task = server.serve(move |request: AdmissionRequest| {
        if let Some(seen) = seen_tx.take() {
            let _ = seen.send(request);
        }
        async { admit(snapshot()) }
    });
    let endpoint = client();
    let connection = connect(&endpoint, &server).await;
    let greeted = soon(connection.hello(&client_info()))
        .await
        .expect("HelloAck");

    // Bytes that would show in any print of them.
    let token = LocalToken::new([0xAB; 32]);
    let credential = JoinCredential::Local(token.clone());
    let login = Login {
        join: Some(credential.clone()),
        ..Login::default()
    };
    for printed in [
        format!("{token:?}"),
        format!("{credential:?}"),
        format!("{login:?}"),
    ] {
        assert!(printed.contains("LocalToken(..)"), "{printed}");
        assert!(!printed.to_lowercase().contains("ab"), "{printed}");
        assert!(!printed.contains("171"), "{printed}");
    }
    assert_eq!(token.expose(), &[0xAB; 32]);

    soon(greeted.authenticate(&key(USER), &login))
        .await
        .expect("an answer")
        .accepted()
        .expect("admitted");
    served(task).await.expect("the handshake succeeds");

    // The server's policy gets the 32 bytes in the field of the local
    // token, and the address they came from: what it decides on.
    let request = soon(seen_rx).await.expect("the policy was asked");
    assert_eq!(
        request.authenticate.join_credential,
        Some(authenticate::JoinCredential::LocalToken(Bytes::from(vec![
            0xAB;
            32
        ])))
    );
    assert!(request.remote_address.ip().is_loopback());
    // And it stays out of a debug print of the request, as hex and as a
    // list of bytes.
    let printed = format!("{request:?}");
    assert!(!printed.to_lowercase().contains("abab"), "{printed}");
    assert!(!printed.contains("171, 171"), "{printed}");
}

// ---------------------------------------------------------------------------
// Refusals by the policy, and the limit on attempts
// ---------------------------------------------------------------------------

#[tokio::test]
async fn join_required_leaves_the_connection_open_for_another_attempt() {
    let server = TestServer::start();
    let task = server.serve(|request: AdmissionRequest| async move {
        if request.authenticate.join_credential.is_some() {
            admit(snapshot())
        } else {
            Admission::Refuse(Refusal::JoinRequired)
        }
    });
    let endpoint = client();
    let connection = connect(&endpoint, &server).await;
    let greeted = soon(connection.hello(&client_info()))
        .await
        .expect("HelloAck");

    // A member needs no credential; this identity is not a member yet.
    let Authentication::Refused(refused) =
        soon(greeted.authenticate(&key(USER), &Login::default()))
            .await
            .expect("an answer")
    else {
        panic!("the first attempt is refused");
    };
    assert_eq!(refused.refusal, Refusal::JoinRequired);
    let greeted = refused.retry.expect("the connection stays open");
    assert_eq!(greeted.attempts_left(), MAX_AUTH_ATTEMPTS - 1);

    let login = Login {
        join: Some(JoinCredential::Code(
            JoinCode::parse("7KQ2M9X01T").expect("a join code"),
        )),
        ..Login::default()
    };
    let session = soon(greeted.authenticate(&key(USER), &login))
        .await
        .expect("an answer")
        .accepted()
        .expect("the second attempt is admitted");
    assert_eq!(session.ready, snapshot());
    let at_server = served(task).await.expect("the handshake succeeds");
    assert_eq!(at_server.attempts, 2);
}

#[tokio::test]
async fn the_third_refusal_is_the_last_and_closes_with_auth_failed() {
    let server = TestServer::start();
    let asked = Arc::new(AtomicU32::new(0));
    let counter = Arc::clone(&asked);
    let task = server.serve(move |_request: AdmissionRequest| {
        counter.fetch_add(1, Ordering::SeqCst);
        async { Admission::Refuse(Refusal::JoinRequired) }
    });

    let raw = raw::connect(server.address).await;
    let mut control = raw::Control::open(&raw.connection).await;
    raw::greet(&mut control).await;
    let user = key(USER);
    for attempt in 1..=MAX_AUTH_ATTEMPTS {
        control
            .send(&raw::authenticate(&raw.connection, &user, &server.key))
            .await;
        assert_eq!(
            raw::auth_result(&mut control).await,
            Err(AuthRefusalReason::JoinRequired as i32),
            "attempt {attempt}"
        );
    }
    // The client has every `AuthResult` before the close arrives.
    assert_eq!(
        raw::close_code(&raw.connection).await,
        u64::from(CloseCode::AuthFailed.code())
    );

    let error = served(task).await.expect_err("the handshake fails");
    assert_eq!(
        error,
        ServerHandshakeError::Refused {
            refusal: Refusal::JoinRequired,
            user_key: user.public_key(),
            attempts: MAX_AUTH_ATTEMPTS,
        }
    );
    assert_eq!(error.close_code(), Some(CloseCode::AuthFailed));
    assert!(error.is_failed_authentication());
    assert_eq!(asked.load(Ordering::SeqCst), MAX_AUTH_ATTEMPTS);
}

#[tokio::test]
async fn the_client_knows_when_no_attempt_is_left() {
    let server = TestServer::start();
    let task = server
        .serve(|_request: AdmissionRequest| async { Admission::Refuse(Refusal::JoinRequired) });
    let endpoint = client();
    let connection = connect(&endpoint, &server).await;
    let mut greeted = soon(connection.hello(&client_info()))
        .await
        .expect("HelloAck");
    for left in (0..MAX_AUTH_ATTEMPTS).rev() {
        let Authentication::Refused(refused) =
            soon(greeted.authenticate(&key(USER), &Login::default()))
                .await
                .expect("an answer")
        else {
            panic!("every attempt is refused");
        };
        assert_eq!(refused.refusal, Refusal::JoinRequired);
        match refused.retry {
            Some(retry) => {
                assert_eq!(retry.attempts_left(), left);
                greeted = *retry;
            }
            None => {
                assert_eq!(left, 0, "the connection is spent after the third attempt");
                break;
            }
        }
    }
    served(task).await.expect_err("the handshake fails");
}

#[tokio::test]
async fn a_refusal_other_than_join_required_ends_the_connection_at_once() {
    let refusals = [
        (
            Refusal::Banned {
                expires_at_ms: 1_900_000_000_000,
            },
            AuthRefusalReason::Banned,
        ),
        (Refusal::PendingApproval, AuthRefusalReason::PendingApproval),
        (Refusal::ServerFull, AuthRefusalReason::ServerFull),
        (Refusal::SessionLimit, AuthRefusalReason::SessionLimit),
        (
            Refusal::IdentityLevelTooLow,
            AuthRefusalReason::IdentityLevelTooLow,
        ),
    ];
    let server = TestServer::start();
    for (refusal, reason) in refusals {
        let task = server
            .serve(move |_request: AdmissionRequest| async move { Admission::Refuse(refusal) });

        // The crate's client gets the typed refusal and no second attempt.
        let endpoint = client();
        let connection = connect(&endpoint, &server).await;
        let greeted = soon(connection.hello(&client_info()))
            .await
            .expect("HelloAck");
        let Authentication::Refused(refused) =
            soon(greeted.authenticate(&key(USER), &Login::default()))
                .await
                .expect("an answer")
        else {
            panic!("{refusal} is a refusal");
        };
        assert_eq!(refused.refusal, refusal);
        assert!(refused.retry.is_none(), "{refusal} ends the connection");
        let error = served(task).await.expect_err("the handshake fails");
        assert_eq!(
            error,
            ServerHandshakeError::Refused {
                refusal,
                user_key: key(USER).public_key(),
                attempts: 1,
            }
        );
        // Every one of them is a login that was turned down, and only the
        // ban is held against the address it came from.
        assert!(error.is_refused_login(), "{refusal}");
        assert_eq!(
            error.is_failed_authentication(),
            matches!(refusal, Refusal::Banned { .. }),
            "{refusal}"
        );

        // A raw client sees the reason on the wire, then the close code.
        let task = server
            .serve(move |_request: AdmissionRequest| async move { Admission::Refuse(refusal) });
        let raw = raw::connect(server.address).await;
        let mut control = raw::Control::open(&raw.connection).await;
        raw::greet(&mut control).await;
        control
            .send(&raw::authenticate(&raw.connection, &key(USER), &server.key))
            .await;
        assert_eq!(raw::auth_result(&mut control).await, Err(reason as i32));
        assert_eq!(
            raw::close_code(&raw.connection).await,
            u64::from(CloseCode::AuthFailed.code())
        );
        served(task).await.expect_err("the handshake fails");
    }
}

#[tokio::test]
async fn refusals_keep_their_meaning_across_the_wire() {
    let all = [
        Refusal::BadSignature,
        Refusal::JoinRequired,
        Refusal::PendingApproval,
        Refusal::Banned { expires_at_ms: 0 },
        Refusal::Banned { expires_at_ms: 77 },
        Refusal::ServerFull,
        Refusal::SessionLimit,
        Refusal::IdentityLevelTooLow,
        Refusal::UnsupportedVersion,
        Refusal::Unknown(99),
    ];
    for refusal in all {
        assert_eq!(Refusal::from_message(&refusal.to_message()), refusal);
        assert_eq!(
            refusal.allows_retry(),
            refusal == Refusal::JoinRequired,
            "{refusal}"
        );
    }
    // The unspecified reason is not a reason this version knows.
    assert_eq!(
        Refusal::from_message(&Refusal::Unknown(0).to_message()),
        Refusal::Unknown(0)
    );
}

/// Only a refusal that says something about the peer counts against its
/// address: one client waiting for a seat on a full server must not delay
/// everybody else behind the same address.
#[test]
fn only_refusals_about_the_peer_are_failed_authentications() {
    for refusal in [
        Refusal::BadSignature,
        Refusal::JoinRequired,
        Refusal::Banned { expires_at_ms: 0 },
        Refusal::Banned { expires_at_ms: 77 },
    ] {
        assert!(refusal.is_failed_authentication(), "{refusal}");
    }
    for refusal in [
        Refusal::ServerFull,
        Refusal::SessionLimit,
        Refusal::PendingApproval,
        Refusal::IdentityLevelTooLow,
        Refusal::UnsupportedVersion,
        Refusal::Unknown(99),
    ] {
        assert!(!refusal.is_failed_authentication(), "{refusal}");
    }
}

// ---------------------------------------------------------------------------
// Logins that do not verify
// ---------------------------------------------------------------------------

/// Sends one login on a fresh raw connection and returns what the client
/// saw and what the server made of it. The policy must not be asked.
async fn bad_login(
    server: &TestServer,
    login: impl FnOnce(&quinn::Connection) -> ClientHandshake,
) -> (i32, u64, ServerHandshakeError) {
    let asked = Arc::new(AtomicU32::new(0));
    let counter = Arc::clone(&asked);
    let task = server.serve(move |_request: AdmissionRequest| {
        counter.fetch_add(1, Ordering::SeqCst);
        async { admit(snapshot()) }
    });
    let raw = raw::connect(server.address).await;
    let mut control = raw::Control::open(&raw.connection).await;
    raw::greet(&mut control).await;
    control.send(&login(&raw.connection)).await;
    let reason = raw::auth_result(&mut control)
        .await
        .expect_err("the login is refused");
    let code = raw::close_code(&raw.connection).await;
    let error = served(task).await.expect_err("the handshake fails");
    assert_eq!(
        asked.load(Ordering::SeqCst),
        0,
        "a login that does not verify never reaches the policy"
    );
    (reason, code, error)
}

#[tokio::test]
async fn a_wrong_signature_gets_a_typed_refusal_and_the_connection_is_closed() {
    let server = TestServer::start();
    let user = key(USER);
    let other = key(0x0B);
    let server_key = server.key;
    let bad_signature = AuthRefusalReason::BadSignature as i32;
    let auth_failed = u64::from(CloseCode::AuthFailed.code());

    // Signed by another key than the one the login names.
    let (reason, code, error) = bad_login(&server, |connection| {
        let signature = sign_user_auth(&other, &raw::exporter(connection), &server_key);
        raw::authenticate_with(&user.public_key(), signature.as_bytes())
    })
    .await;
    assert_eq!((reason, code), (bad_signature, auth_failed));
    assert_eq!(
        error,
        ServerHandshakeError::BadLogin(LoginError::InvalidSignature)
    );
    assert!(error.is_failed_authentication());
    assert_eq!(error.close_code(), Some(CloseCode::AuthFailed));

    // Signed for another server.
    let (reason, code, error) = bad_login(&server, |connection| {
        let elsewhere = key(0x0C).public_key();
        let signature = sign_user_auth(&user, &raw::exporter(connection), &elsewhere);
        raw::authenticate_with(&user.public_key(), signature.as_bytes())
    })
    .await;
    assert_eq!((reason, code), (bad_signature, auth_failed));
    assert_eq!(
        error,
        ServerHandshakeError::BadLogin(LoginError::InvalidSignature)
    );

    // A signature of the wrong length.
    let (reason, code, error) = bad_login(&server, |_| {
        raw::authenticate_with(&user.public_key(), &[0; 63])
    })
    .await;
    assert_eq!((reason, code), (bad_signature, auth_failed));
    assert_eq!(
        error,
        ServerHandshakeError::BadLogin(LoginError::MalformedSignature)
    );

    // No key at all.
    let (reason, code, error) = bad_login(&server, |_| Authenticate::default().into()).await;
    assert_eq!((reason, code), (bad_signature, auth_failed));
    assert_eq!(
        error,
        ServerHandshakeError::BadLogin(LoginError::MissingKey)
    );

    // A key that is not a point of the curve.
    let (reason, code, error) = bad_login(&server, |_| {
        Authenticate {
            user_key: Some(IdentityKey {
                algorithm: KeyAlgorithm::Ed25519.into(),
                public_key: Bytes::from(vec![0xFF; 32]),
            }),
            signature: Bytes::from(vec![0; 64]),
            ..Authenticate::default()
        }
        .into()
    })
    .await;
    assert_eq!((reason, code), (bad_signature, auth_failed));
    assert!(matches!(
        error,
        ServerHandshakeError::BadLogin(LoginError::InvalidKey(_))
    ));
}

#[tokio::test]
async fn a_signature_made_on_another_connection_is_worthless() {
    // The relay of finding F1: a login captured on one connection is
    // replayed on a second connection to the same server.
    let server = TestServer::start();
    let user = key(USER);
    // The first connection only has to exist: its login is made and kept.
    let _first_task = server.serve(admit_everyone());
    let first = raw::connect(server.address).await;
    let captured = raw::authenticate(&first.connection, &user, &server.key);

    let server_key = server.key;
    let (reason, code, error) = bad_login(&server, move |connection| {
        assert_ne!(raw::exporter(connection), raw::exporter(&first.connection));
        // The same login is fine where it was made ...
        let fresh = raw::authenticate(connection, &user, &server_key);
        assert_ne!(fresh, captured);
        // ... and worthless anywhere else.
        captured
    })
    .await;
    assert_eq!(reason, AuthRefusalReason::BadSignature as i32);
    assert_eq!(code, u64::from(CloseCode::AuthFailed.code()));
    assert_eq!(
        error,
        ServerHandshakeError::BadLogin(LoginError::InvalidSignature)
    );
}

#[tokio::test]
async fn a_hardware_key_login_is_refused_with_a_typed_error() {
    let server = TestServer::start();
    for algorithm in [KeyAlgorithm::WebauthnEs256, KeyAlgorithm::WebauthnEd25519] {
        let (reason, code, error) = bad_login(&server, |_| {
            Authenticate {
                user_key: Some(IdentityKey {
                    algorithm: algorithm.into(),
                    public_key: Bytes::from(vec![4; 65]),
                }),
                signature: Bytes::from(vec![0; 70]),
                ..Authenticate::default()
            }
            .into()
        })
        .await;
        assert_eq!(reason, AuthRefusalReason::BadSignature as i32);
        assert_eq!(code, u64::from(CloseCode::AuthFailed.code()));
        assert_eq!(
            error,
            ServerHandshakeError::BadLogin(LoginError::HardwareKeyUnsupported)
        );
    }

    // An algorithm this version has never heard of.
    let (_, _, error) = bad_login(&server, |_| {
        Authenticate {
            user_key: Some(IdentityKey {
                algorithm: 42,
                public_key: Bytes::from(vec![4; 32]),
            }),
            ..Authenticate::default()
        }
        .into()
    })
    .await;
    assert_eq!(
        error,
        ServerHandshakeError::BadLogin(LoginError::UnknownKeyAlgorithm(42))
    );
}

// ---------------------------------------------------------------------------
// Versions and what a server announces
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_version_the_server_does_not_serve_is_refused_in_answer_to_hello() {
    let server = TestServer::with(
        SERVER,
        ServerConfig {
            min_protocol_minor: 1,
            ..server_config()
        },
    );
    let task = server.serve(admit_everyone());
    let endpoint = client();
    let connection = connect(&endpoint, &server).await;
    let error = soon(connection.hello(&client_info()))
        .await
        .expect_err("minor version 0 is not served");
    assert_eq!(
        error,
        ClientHandshakeError::Refused(Refusal::UnsupportedVersion)
    );
    let error = served(task).await.expect_err("the handshake fails");
    assert_eq!(
        error,
        ServerHandshakeError::UnsupportedVersion { client_minor: 0 }
    );
    assert_eq!(error.close_code(), Some(CloseCode::AuthFailed));
    assert!(!error.is_failed_authentication());
}

#[tokio::test]
async fn what_a_server_announces_must_fit_hello_ack() {
    let join = JoinRequirements {
        policy: JoinPolicy::Open.into(),
        ..JoinRequirements::default()
    };
    let info = ServerInfo::new("", join.clone()).expect("a hidden name is fine");
    assert_eq!(info.server_name(), "");
    assert_eq!(info.join(), &join);
    assert!(ServerInfo::new("n".repeat(3000), join.clone()).is_ok());
    assert!(matches!(
        ServerInfo::new("n".repeat(5000), join),
        Err(ServerInfoTooLong { max: 4096, .. })
    ));
}

#[tokio::test]
async fn a_hello_that_does_not_fit_its_frame_is_never_sent() {
    let server = TestServer::start();
    let task = server.serve(admit_everyone());
    let endpoint = client();
    let connection = connect(&endpoint, &server).await;
    let too_long = ClientInfo {
        name: "n".repeat(5000),
        ..client_info()
    };
    let error = soon(connection.hello(&too_long))
        .await
        .expect_err("5000 bytes do not fit a frame before authentication");
    assert!(matches!(
        error,
        ClientHandshakeError::MessageTooLong(FrameError::TooLong { max: 4096, .. })
    ));
    assert!(!error.is_server_fault());
    // The server saw a client that came and went.
    assert!(served(task).await.is_err());
}

#[tokio::test]
async fn a_closed_handshake_is_reported_with_the_code_the_server_gave() {
    // The server closes while the client waits for the answer to its login:
    // the client's error carries the close code, not a string.
    let server = TestServer::with(
        SERVER,
        ServerConfig {
            auth_deadline: core::time::Duration::from_millis(200),
            ..server_config()
        },
    );
    let task = server.serve(|_request: AdmissionRequest| async {
        // Longer than the deadline: the policy is dropped mid-decision.
        tokio::time::sleep(core::time::Duration::from_secs(30)).await;
        admit(snapshot())
    });
    let endpoint = client();
    let connection = connect(&endpoint, &server).await;
    let greeted = soon(connection.hello(&client_info()))
        .await
        .expect("HelloAck");
    let error = soon(greeted.authenticate(&key(USER), &Login::default()))
        .await
        .expect_err("the server gave up");
    assert_eq!(
        error,
        ClientHandshakeError::Connection(ConnectionLost::ClosedByPeer(CloseCode::AuthTimeout))
    );
    assert_eq!(
        served(task).await.expect_err("the handshake fails"),
        ServerHandshakeError::Deadline
    );
}
