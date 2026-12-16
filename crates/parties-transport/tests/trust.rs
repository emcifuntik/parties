//! Server trust inside the TLS handshake
//! (`docs/rust-rewrite/04-connection-security.md` section 4): the pin, the
//! unknown key, rotation, the ALPN token, the channel binding, and admission
//! before any state exists.

mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use common::{
    SERVER, TestServer, USER, admit, admit_everyone, client, client_info, key, raw, served,
    server_config, sign_in, snapshot, soon,
};
use parties_identity::handshake::Exporter;
use parties_identity::{KeyError, KeyHash, PinCheck, RotationStatement};
use parties_proto::codes::CloseCode;
use parties_proto::version::ALPN;
use parties_transport::handshake::client::{Login, ServerCheck};
use parties_transport::handshake::server::AdmissionRequest;
use parties_transport::{
    CertificateError, ConnectError, ConnectionLost, ServerConfig, ServerHandshakeError,
    ServerIdentity, ServerTrust, TransportProfile, certificate_key,
};

/// A policy that counts how often it is asked.
fn counting(
    asked: &Arc<AtomicU32>,
) -> impl parties_transport::handshake::server::AdmissionPolicy + 'static {
    let asked = Arc::clone(asked);
    move |_request: AdmissionRequest| {
        asked.fetch_add(1, Ordering::SeqCst);
        async { admit(snapshot()) }
    }
}

// ---------------------------------------------------------------------------
// The pin
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_pinned_key_that_does_not_match_fails_before_anything_is_sent() {
    let server = TestServer::start();
    let asked = Arc::new(AtomicU32::new(0));
    let task = server.serve(counting(&asked));
    let endpoint = client();

    let other = key(0x0D).public_key();
    assert_ne!(other, server.key);
    let error = soon(endpoint.connect(server.address, &ServerTrust::pinned(other)))
        .await
        .expect_err("a changed key is a hard failure");
    assert_eq!(
        error,
        ConnectError::PinMismatch {
            presented: server.key
        }
    );

    // The client aborted the TLS handshake at the certificate: the server
    // never had a connection, let alone a control frame.
    let error = served(task).await.expect_err("the handshake fails");
    let ServerHandshakeError::NotEstablished(lost) = &error else {
        panic!("the connection was never established: {error}");
    };
    // 49 is the TLS alert `access_denied`: the client turned the server down.
    assert_eq!(lost.tls_alert(), Some(49), "{lost}");
    assert_eq!(error.close_code(), None);
    assert_eq!(asked.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn a_matching_pin_is_trusted_without_a_question() {
    let server = TestServer::start();
    let task = server.serve(admit_everyone());
    let endpoint = client();
    let check = soon(endpoint.connect(server.address, &server.trust()))
        .await
        .expect("connected");
    let ServerCheck::Trusted(connection) = check else {
        panic!("the pinned key is trusted");
    };
    assert_eq!(connection.pin_check(), PinCheck::Match);
    assert_eq!(connection.server_key(), &server.key);
    assert_eq!(connection.remote_address(), server.address);
    let greeted = soon(connection.hello(&client_info()))
        .await
        .expect("HelloAck");
    soon(greeted.authenticate(&key(USER), &Login::default()))
        .await
        .expect("an answer")
        .accepted()
        .expect("admitted");
    served(task).await.expect("the handshake succeeds");
}

// ---------------------------------------------------------------------------
// The hash of a join code
// ---------------------------------------------------------------------------

/// A join code names the server's key by its hash. A server whose key has
/// another hash is refused where a key that is not the pin is: at its
/// certificate, before the client has sent anything.
#[tokio::test]
async fn a_key_with_another_hash_fails_before_anything_is_sent() {
    let server = TestServer::start();
    let asked = Arc::new(AtomicU32::new(0));
    let task = server.serve(counting(&asked));
    let endpoint = client();

    let other = KeyHash::of(&key(0x0D).public_key());
    assert!(!other.matches(&server.key));
    let trust = ServerTrust::key_hash(other);
    assert_eq!(trust.hash(), Some(&other));
    assert_eq!(trust.pin(), None);
    let error = soon(endpoint.connect(server.address, &trust))
        .await
        .expect_err("a key with another hash is a hard failure");
    assert_eq!(
        error,
        ConnectError::PinMismatch {
            presented: server.key
        }
    );

    let error = served(task).await.expect_err("the handshake fails");
    let ServerHandshakeError::NotEstablished(lost) = &error else {
        panic!("the connection was never established: {error}");
    };
    // 49 is the TLS alert `access_denied`: the client turned the server down.
    assert_eq!(lost.tls_alert(), Some(49), "{lost}");
    assert_eq!(error.close_code(), None);
    assert_eq!(asked.load(Ordering::SeqCst), 0);
}

/// A server whose key has the hash is trusted without a question, and the
/// caller gets the whole key to pin.
#[tokio::test]
async fn a_key_with_the_hash_is_trusted_and_comes_back_whole() {
    let server = TestServer::start();
    let task = server.serve(admit_everyone());
    let endpoint = client();
    let trust = ServerTrust::key_hash(KeyHash::of(&server.key));
    let check = soon(endpoint.connect(server.address, &trust))
        .await
        .expect("connected");
    let ServerCheck::Trusted(connection) = check else {
        panic!("the key a join code names is trusted");
    };
    assert_eq!(connection.pin_check(), PinCheck::Match);
    assert_eq!(connection.server_key(), &server.key);
    let greeted = soon(connection.hello(&client_info()))
        .await
        .expect("HelloAck");
    soon(greeted.authenticate(&key(USER), &Login::default()))
        .await
        .expect("an answer")
        .accepted()
        .expect("admitted");
    served(task).await.expect("the handshake succeeds");
}

/// A rotation statement leads from a key to a key. From the hash of the
/// old key nothing is followed: a join code is made for the key a server
/// has now.
#[tokio::test]
async fn a_rotation_statement_is_not_followed_from_a_hash() {
    let old_key = key(0x01);
    let server = TestServer::with(0x02, server_config());
    let statement = RotationStatement::sign(&old_key, &server.key).expect("two different keys");
    let task = server.serve(admit_everyone());
    let endpoint = client();
    let trust =
        ServerTrust::key_hash(KeyHash::of(&old_key.public_key())).with_rotations(vec![statement]);
    let error = soon(endpoint.connect(server.address, &trust))
        .await
        .expect_err("the hash names the old key");
    assert_eq!(
        error,
        ConnectError::PinMismatch {
            presented: server.key
        }
    );
    served(task).await.expect_err("the handshake fails");
}

#[tokio::test]
async fn without_a_pin_the_caller_gets_the_key_and_may_continue() {
    let server = TestServer::start();
    let asked = Arc::new(AtomicU32::new(0));
    let task = server.serve(counting(&asked));
    let endpoint = client();

    let check = soon(endpoint.connect(server.address, &ServerTrust::unknown()))
        .await
        .expect("the TLS handshake completes with any key");
    let ServerCheck::Unknown(unknown) = check else {
        panic!("nothing is trusted silently");
    };
    // The key to show to the user, as its six words.
    assert_eq!(unknown.server_key(), &server.key);
    assert_eq!(unknown.remote_address(), server.address);
    assert_eq!(unknown.server_key().fingerprint().words().words().len(), 6);
    // Nothing has been sent: the policy has not been asked.
    tokio::time::sleep(core::time::Duration::from_millis(50)).await;
    assert_eq!(asked.load(Ordering::SeqCst), 0);

    // The user accepts.
    let connection = unknown.trust();
    assert_eq!(connection.pin_check(), PinCheck::Unknown);
    let greeted = soon(connection.hello(&client_info()))
        .await
        .expect("HelloAck");
    soon(greeted.authenticate(&key(USER), &Login::default()))
        .await
        .expect("an answer")
        .accepted()
        .expect("admitted");
    served(task).await.expect("the handshake succeeds");
    assert_eq!(asked.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn without_a_pin_the_caller_may_stop_and_the_server_learns_nothing() {
    let server = TestServer::start();
    let asked = Arc::new(AtomicU32::new(0));
    let task = server.serve(counting(&asked));
    let endpoint = client();

    let ServerCheck::Unknown(unknown) =
        soon(endpoint.connect(server.address, &ServerTrust::unknown()))
            .await
            .expect("the TLS handshake completes")
    else {
        panic!("nothing is trusted silently");
    };
    unknown.reject();

    let error = served(task).await.expect_err("the handshake fails");
    assert_eq!(
        error,
        ServerHandshakeError::Connection(ConnectionLost::ClosedByPeer(CloseCode::Normal))
    );
    assert_eq!(asked.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn a_user_who_takes_too_long_finds_the_connection_closed_by_the_deadline() {
    let server = TestServer::with(
        SERVER,
        ServerConfig {
            auth_deadline: core::time::Duration::from_millis(200),
            ..server_config()
        },
    );
    let task = server.serve(admit_everyone());
    let endpoint = client();
    let ServerCheck::Unknown(unknown) =
        soon(endpoint.connect(server.address, &ServerTrust::unknown()))
            .await
            .expect("the TLS handshake completes")
    else {
        panic!("nothing is trusted silently");
    };
    // The user is still reading the six words.
    assert_eq!(
        soon(unknown.closed()).await,
        ConnectionLost::ClosedByPeer(CloseCode::AuthTimeout)
    );
    assert_eq!(
        served(task).await.expect_err("the handshake fails"),
        ServerHandshakeError::Deadline
    );
}

#[tokio::test]
async fn a_rotation_statement_leads_from_the_pin_to_the_new_key() {
    let old_key = key(0x01);
    let new_seed = 0x02;
    let server = TestServer::with(new_seed, server_config());
    let statement = RotationStatement::sign(&old_key, &server.key).expect("two different keys");
    let endpoint = client();

    // With the statement the new key is accepted, and the caller is told to
    // replace its pin.
    let task = server.serve(admit_everyone());
    let trust = ServerTrust::pinned(old_key.public_key()).with_rotations(vec![statement]);
    assert_eq!(trust.pin(), Some(&old_key.public_key()));
    let ServerCheck::Trusted(connection) = soon(endpoint.connect(server.address, &trust))
        .await
        .expect("the statement vouches for the new key")
    else {
        panic!("a rotated key is trusted");
    };
    assert_eq!(connection.pin_check(), PinCheck::Rotated);
    assert_eq!(connection.server_key(), &server.key);
    let greeted = soon(connection.hello(&client_info()))
        .await
        .expect("HelloAck");
    soon(greeted.authenticate(&key(USER), &Login::default()))
        .await
        .expect("an answer")
        .accepted()
        .expect("admitted");
    served(task).await.expect("the handshake succeeds");

    // Without it the changed key is a hard failure.
    let task = server.serve(admit_everyone());
    let error = soon(endpoint.connect(server.address, &ServerTrust::pinned(old_key.public_key())))
        .await
        .expect_err("nothing vouches for the new key");
    assert_eq!(
        error,
        ConnectError::PinMismatch {
            presented: server.key
        }
    );
    served(task).await.expect_err("the handshake fails");
}

// ---------------------------------------------------------------------------
// The certificate
// ---------------------------------------------------------------------------

#[test]
fn the_certificate_is_made_from_the_identity_key() {
    let identity = ServerIdentity::self_signed(Arc::new(key(SERVER))).expect("generated");
    assert_eq!(identity.public_key(), &key(SERVER).public_key());
    assert_eq!(
        certificate_key(identity.certificate_der()),
        Ok(key(SERVER).public_key())
    );

    // The same key gives the same certificate: nothing but the key has to
    // be stored.
    let again = ServerIdentity::self_signed(Arc::new(key(SERVER))).expect("generated");
    assert_eq!(identity.certificate_der(), again.certificate_der());
    let other = ServerIdentity::self_signed(Arc::new(key(USER))).expect("generated");
    assert_ne!(identity.certificate_der(), other.certificate_der());

    // The secret key is not in the certificate.
    let seed = key(SERVER).to_seed();
    assert!(
        !identity
            .certificate_der()
            .windows(seed.len())
            .any(|window| window == seed.as_slice())
    );
}

#[test]
fn bytes_that_are_no_certificate_have_no_key() {
    assert_eq!(certificate_key(&[]), Err(CertificateError::Malformed));
    assert_eq!(
        certificate_key(b"not a certificate"),
        Err(CertificateError::Malformed)
    );
    let identity = ServerIdentity::self_signed(Arc::new(key(SERVER))).expect("generated");
    let der = identity.certificate_der();
    assert_eq!(
        certificate_key(&der[..der.len() - 1]),
        Err(CertificateError::Malformed)
    );
}

/// Any bytes as the public key of a certificate, under any algorithm, with
/// a signature that nobody checks.
struct AnyKey {
    algorithm: &'static rcgen::SignatureAlgorithm,
    public_key: Vec<u8>,
}

impl rcgen::PublicKeyData for AnyKey {
    fn der_bytes(&self) -> &[u8] {
        &self.public_key
    }

    fn algorithm(&self) -> &'static rcgen::SignatureAlgorithm {
        self.algorithm
    }
}

impl rcgen::SigningKey for AnyKey {
    fn sign(&self, _message: &[u8]) -> Result<Vec<u8>, rcgen::Error> {
        Ok(vec![0; 64])
    }
}

fn certificate_for(algorithm: &'static rcgen::SignatureAlgorithm, public_key: Vec<u8>) -> Vec<u8> {
    let mut params = rcgen::CertificateParams::default();
    params.serial_number = Some(rcgen::SerialNumber::from_slice(&[1]));
    params
        .self_signed(&AnyKey {
            algorithm,
            public_key,
        })
        .expect("a certificate is generated")
        .der()
        .to_vec()
}

#[test]
fn a_certificate_without_a_usable_ed25519_key_is_not_a_servers() {
    // A well-formed certificate for a key of another algorithm.
    let mut point = vec![0x04];
    point.extend([0x11; 64]);
    assert_eq!(
        certificate_key(&certificate_for(&rcgen::PKCS_ECDSA_P256_SHA256, point)),
        Err(CertificateError::NotEd25519)
    );

    // Ed25519 by name, and not 32 bytes of key.
    assert_eq!(
        certificate_key(&certificate_for(&rcgen::PKCS_ED25519, vec![7; 31])),
        Err(CertificateError::NotEd25519)
    );

    // The neutral element of the curve: a key whose signatures prove
    // nothing.
    let mut neutral = vec![0; 32];
    neutral[0] = 1;
    assert_eq!(
        certificate_key(&certificate_for(&rcgen::PKCS_ED25519, neutral)),
        Err(CertificateError::Key(KeyError::WeakKey))
    );

    // The control: the same construction with a real key is accepted.
    let real = key(SERVER).public_key();
    assert_eq!(
        certificate_key(&certificate_for(
            &rcgen::PKCS_ED25519,
            real.as_bytes().to_vec()
        )),
        Ok(real)
    );
}

// ---------------------------------------------------------------------------
// ALPN
// ---------------------------------------------------------------------------

#[tokio::test]
async fn another_major_version_fails_in_the_tls_handshake() {
    // A server of a later major version, and a client of this one.
    let server = TestServer::with(
        SERVER,
        ServerConfig {
            profile: TransportProfile {
                alpn_protocols: vec![b"parties/3".to_vec()],
                ..TransportProfile::default()
            },
            ..server_config()
        },
    );
    let asked = Arc::new(AtomicU32::new(0));
    let task = server.serve(counting(&asked));
    let endpoint = client();
    assert_eq!(
        soon(endpoint.connect(server.address, &server.trust()))
            .await
            .expect_err("no common ALPN protocol"),
        ConnectError::ProtocolMismatch
    );
    let error = served(task).await.expect_err("the handshake fails");
    let ServerHandshakeError::NotEstablished(lost) = &error else {
        panic!("the connection was never established: {error}");
    };
    // 120 is the TLS alert `no_application_protocol`.
    assert_eq!(lost.tls_alert(), Some(120), "{lost}");
    assert_eq!(asked.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn a_client_of_another_major_version_is_turned_away_by_tls() {
    assert_eq!(ALPN, b"parties/2");
    let server = TestServer::start();
    let task = server.serve(admit_everyone());
    let Err(error) = raw::connect_with_alpn(server.address, b"parties/1").await else {
        panic!("no common ALPN protocol");
    };
    let quinn::ConnectionError::ConnectionClosed(close) = error else {
        panic!("the server's TLS stack aborts the handshake: {error}");
    };
    // The QUIC code of a TLS alert is 0x100 plus the alert.
    assert_eq!(u64::from(close.error_code), 0x100 + 120);
    assert!(matches!(
        served(task).await,
        Err(ServerHandshakeError::NotEstablished(_))
    ));
}

// ---------------------------------------------------------------------------
// The channel binding
// ---------------------------------------------------------------------------

/// Connects, and returns the exporter as each end derived it.
async fn exporters(server: &TestServer) -> (Exporter, Exporter) {
    let (seen_tx, seen_rx) = tokio::sync::oneshot::channel();
    let mut seen_tx = Some(seen_tx);
    let task = server.serve(move |request: AdmissionRequest| {
        if let Some(seen) = seen_tx.take() {
            let _ = seen.send(request.exporter);
        }
        async { admit(snapshot()) }
    });
    let endpoint = client();
    let connection = common::connect(&endpoint, server).await;
    let at_client = connection.exporter().expect("an exporter");
    let greeted = soon(connection.hello(&client_info()))
        .await
        .expect("HelloAck");
    soon(greeted.authenticate(&key(USER), &Login::default()))
        .await
        .expect("an answer")
        .accepted()
        .expect("admitted");
    served(task).await.expect("the handshake succeeds");
    (
        at_client,
        soon(seen_rx).await.expect("the policy was asked"),
    )
}

#[tokio::test]
async fn the_exporter_is_the_same_at_both_ends_and_differs_between_connections() {
    let server = TestServer::start();
    let (client_one, server_one) = exporters(&server).await;
    let (client_two, server_two) = exporters(&server).await;
    assert_eq!(client_one, server_one);
    assert_eq!(client_two, server_two);
    assert_ne!(client_one, client_two);
    // Not a constant, and not all zero.
    assert_ne!(client_one.as_bytes(), &[0; 32]);
}

#[tokio::test]
async fn a_standard_tls_stack_accepts_the_certificate_and_derives_the_same_exporter() {
    // The raw client verifies the handshake signature with WebPKI code and
    // derives the exporter through the library's own call.
    let server = TestServer::start();
    let (seen_tx, seen_rx) = tokio::sync::oneshot::channel();
    let mut seen_tx = Some(seen_tx);
    let task = server.serve(move |request: AdmissionRequest| {
        if let Some(seen) = seen_tx.take() {
            let _ = seen.send(request.exporter);
        }
        async { admit(snapshot()) }
    });
    let raw = raw::connect(server.address).await;
    let _control = raw::sign_in(&raw.connection, &key(USER)).await;
    served(task).await.expect("the handshake succeeds");
    assert_eq!(
        raw::exporter(&raw.connection),
        soon(seen_rx).await.expect("the policy was asked")
    );
}

// ---------------------------------------------------------------------------
// Admission before any state exists
// ---------------------------------------------------------------------------

#[tokio::test]
async fn an_attempt_can_be_refused_before_the_tls_handshake() {
    let server = TestServer::start();
    let endpoint = Arc::clone(&server.endpoint);
    let refusing = tokio::spawn(async move {
        let incoming = endpoint.accept().await.expect("an attempt");
        let from = incoming.remote_address();
        assert!(!incoming.address_validated());
        incoming.refuse();
        from
    });
    let client_endpoint = client();
    assert_eq!(
        soon(client_endpoint.connect(server.address, &server.trust()))
            .await
            .expect_err("refused"),
        ConnectError::Refused
    );
    assert_eq!(
        soon(refusing).await.expect("no panic"),
        client_endpoint.local_addr().expect("bound")
    );
}

#[tokio::test]
async fn a_retry_validates_the_address_and_the_handshake_goes_on() {
    let server = TestServer::start();
    let endpoint = Arc::clone(&server.endpoint);
    let serving = tokio::spawn(async move {
        // First contact: the source address is not proven yet.
        let first = endpoint.accept().await.expect("an attempt");
        assert!(!first.address_validated());
        first
            .retry()
            .expect("an unvalidated attempt can be retried");

        // The client comes back by itself, with the token of the retry.
        let second = endpoint
            .accept()
            .await
            .expect("the attempt after the retry");
        assert!(second.address_validated());
        let second = match second.retry() {
            Ok(()) => panic!("a validated attempt cannot be retried"),
            Err(attempt) => *attempt,
        };
        let mut policy = admit_everyone();
        second
            .accept()
            .handshake(&common::info(), &mut policy)
            .await
    });
    let client_endpoint = client();
    let session = sign_in(&client_endpoint, &server).await;
    assert_eq!(session.ready, snapshot());
    soon(serving)
        .await
        .expect("no panic")
        .expect("the handshake succeeds");
}

#[tokio::test]
async fn an_ignored_attempt_gets_no_answer() {
    let server = TestServer::start();
    let endpoint = Arc::clone(&server.endpoint);
    let ignoring = tokio::spawn(async move {
        endpoint.accept().await.expect("an attempt").ignore();
    });
    let client_endpoint = common::client_with(parties_transport::ClientConfig {
        handshake_timeout: core::time::Duration::from_millis(300),
        ..common::client_config()
    });
    assert_eq!(
        soon(client_endpoint.connect(server.address, &server.trust()))
            .await
            .expect_err("no answer"),
        ConnectError::Timeout
    );
    soon(ignoring).await.expect("no panic");
}
