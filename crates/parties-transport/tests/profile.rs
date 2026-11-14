//! The transport profile of `docs/rust-rewrite/03-protocol-v2.md` section 1
//! and the bounds of section 9, as the endpoints apply them: defaults,
//! idle timeout and keep-alive, no session tickets, no server name, and the
//! windows of a connection before and after authentication.

mod common;

use core::time::Duration;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use common::{
    Pair, SERVER, TestServer, USER, admit, admit_everyone, client, client_config, client_info,
    established_with, key, large_snapshot, loopback, raw, served, server_config, snapshot, soon,
};
use parties_proto::bytes::Bytes;
use parties_proto::codes::CloseCode;
use parties_proto::limits::{
    AUTH_DEADLINE, IDLE_TIMEOUT, KEEP_ALIVE_INTERVAL, MAX_BUFFERED_VIDEO_INGRESS,
    MAX_CONTROL_FRAME_LEN_PRE_AUTH, UNI_STREAM_RECEIVE_WINDOW,
};
use parties_proto::version::{ALPN, PROTOCOL_MINOR};
use parties_transport::config::{
    DEFAULT_DATAGRAM_RECEIVE_BUFFER, DEFAULT_DATAGRAM_SEND_BUFFER, PRE_AUTH_RECEIVE_WINDOW,
};
use parties_transport::handshake::client::ServerCheck;
use parties_transport::handshake::server::AdmissionRequest;
use parties_transport::{
    ClientConfig, ClientEndpoint, ConnectionLost, EndpointError, ServerConfig, ServerEndpoint,
    ServerHandshakeError, ServerIdentity, ServerTrust, TransportProfile,
};
use rustls::NamedGroup;
use rustls::client::{ClientSessionStore, Tls12ClientSessionValue, Tls13ClientSessionValue};
use rustls::pki_types::ServerName;

const SLOW_CONSUMER: u64 = 9;

// ---------------------------------------------------------------------------
// Defaults
// ---------------------------------------------------------------------------

#[test]
fn the_defaults_are_the_values_of_the_protocol() {
    let profile = TransportProfile::default();
    assert_eq!(profile.alpn_protocols, [ALPN.to_vec()]);
    assert_eq!(profile.idle_timeout, IDLE_TIMEOUT);
    assert_eq!(profile.idle_timeout, Duration::from_secs(30));
    assert_eq!(profile.stream_receive_window, UNI_STREAM_RECEIVE_WINDOW);
    assert_eq!(profile.receive_window, MAX_BUFFERED_VIDEO_INGRESS);
    assert_eq!(profile.datagram_send_buffer, DEFAULT_DATAGRAM_SEND_BUFFER);
    assert_eq!(
        profile.datagram_receive_buffer,
        DEFAULT_DATAGRAM_RECEIVE_BUFFER
    );
    // A full audio datagram must fit what a peer may send.
    assert!(profile.datagram_receive_buffer >= 1200);

    let server = ServerConfig::default();
    assert_eq!(server.profile, profile);
    assert_eq!(server.auth_deadline, AUTH_DEADLINE);
    assert_eq!(server.auth_deadline, Duration::from_secs(10));
    assert_eq!(server.pre_auth_receive_window, PRE_AUTH_RECEIVE_WINDOW);
    assert_eq!(
        PRE_AUTH_RECEIVE_WINDOW,
        4 * u64::try_from(MAX_CONTROL_FRAME_LEN_PRE_AUTH).expect("fits")
    );
    assert_eq!(server.min_protocol_minor, 0);

    let client = ClientConfig::default();
    assert_eq!(client.profile, profile);
    assert_eq!(client.keep_alive_interval, KEEP_ALIVE_INTERVAL);
    assert_eq!(client.keep_alive_interval, Duration::from_secs(10));
    assert_eq!(client.protocol_minor, PROTOCOL_MINOR);
    // Keep-alives are of no use unless they come well before the timeout.
    assert!(client.keep_alive_interval * 2 < profile.idle_timeout);
}

#[tokio::test]
async fn a_configuration_quic_cannot_express_is_refused() {
    let identity = ServerIdentity::self_signed(Arc::new(key(SERVER))).expect("generated");
    let error = ServerEndpoint::bind(
        loopback(),
        identity,
        ServerConfig {
            profile: TransportProfile {
                idle_timeout: Duration::MAX,
                ..TransportProfile::default()
            },
            ..ServerConfig::default()
        },
    )
    .expect_err("an idle timeout of half a trillion years");
    assert!(matches!(error, EndpointError::OutOfRange("idle_timeout")));

    let error = ClientEndpoint::bind(
        loopback(),
        ClientConfig {
            profile: TransportProfile {
                receive_window: u64::MAX,
                ..TransportProfile::default()
            },
            ..ClientConfig::default()
        },
    )
    .expect_err("a window above 2^62");
    assert!(matches!(error, EndpointError::OutOfRange("receive_window")));
}

// ---------------------------------------------------------------------------
// Idle timeout and keep-alive
// ---------------------------------------------------------------------------

fn short_idle_timeout() -> TransportProfile {
    TransportProfile {
        idle_timeout: Duration::from_millis(500),
        ..TransportProfile::default()
    }
}

#[tokio::test]
async fn the_clients_keep_alives_hold_a_silent_connection_open() {
    let Pair {
        client, session, ..
    } = &established_with(
        ServerConfig {
            profile: short_idle_timeout(),
            ..server_config()
        },
        ClientConfig {
            profile: short_idle_timeout(),
            keep_alive_interval: Duration::from_millis(100),
            ..client_config()
        },
    )
    .await;

    // More than two idle timeouts of application silence.
    tokio::time::sleep(Duration::from_millis(1200)).await;
    assert_eq!(client.connection.close_reason(), None);
    assert_eq!(session.connection.close_reason(), None);
    client
        .connection
        .send_datagram(Bytes::from_static(b"still here"))
        .expect("queued");
    soon(session.connection.read_datagram())
        .await
        .expect("the connection is alive");
}

#[tokio::test]
async fn a_connection_without_keep_alives_times_out() {
    let server = TestServer::with(
        SERVER,
        ServerConfig {
            profile: short_idle_timeout(),
            ..server_config()
        },
    );
    let task = server.serve(admit_everyone());
    // The raw client sends no keep-alive, whatever the server would like.
    let raw = raw::connect(server.address).await;
    let _control = raw::sign_in(&raw.connection, &key(USER)).await;
    let session = served(task).await.expect("the handshake succeeds");

    let started = std::time::Instant::now();
    assert_eq!(
        soon(session.connection.closed()).await,
        ConnectionLost::TimedOut
    );
    // Not at once: only after the idle timeout, give or take the moment
    // the last packet of the handshake was exchanged.
    assert!(started.elapsed() >= Duration::from_millis(300));
    assert_eq!(ConnectionLost::TimedOut.close_code(), None);
}

// ---------------------------------------------------------------------------
// TLS: no ticket, no server name
// ---------------------------------------------------------------------------

/// A session store that counts what a server asks a client to remember.
#[derive(Debug, Default)]
struct CountingStore {
    tickets: AtomicUsize,
}

impl ClientSessionStore for CountingStore {
    fn set_kx_hint(&self, _server_name: ServerName<'static>, _group: NamedGroup) {}

    fn kx_hint(&self, _server_name: &ServerName<'_>) -> Option<NamedGroup> {
        None
    }

    fn set_tls12_session(
        &self,
        _server_name: ServerName<'static>,
        _value: Tls12ClientSessionValue,
    ) {
        self.tickets.fetch_add(1, Ordering::SeqCst);
    }

    fn tls12_session(&self, _server_name: &ServerName<'_>) -> Option<Tls12ClientSessionValue> {
        None
    }

    fn remove_tls12_session(&self, _server_name: &ServerName<'static>) {}

    fn insert_tls13_ticket(
        &self,
        _server_name: ServerName<'static>,
        _value: Tls13ClientSessionValue,
    ) {
        self.tickets.fetch_add(1, Ordering::SeqCst);
    }

    fn take_tls13_ticket(
        &self,
        _server_name: &ServerName<'static>,
    ) -> Option<Tls13ClientSessionValue> {
        None
    }
}

#[tokio::test]
async fn the_server_hands_out_no_session_ticket() {
    // A client that would gladly resume and send early data gets nothing to
    // do it with: no resumption and no 0-RTT, whatever the client is.
    let server = TestServer::start();
    let task = server.serve(admit_everyone());
    let store = Arc::new(CountingStore::default());
    let mut tls = raw::tls(ALPN);
    let remembered: Arc<dyn ClientSessionStore> = Arc::clone(&store) as Arc<dyn ClientSessionStore>;
    tls.resumption = rustls::client::Resumption::store(remembered);
    tls.enable_early_data = true;
    let raw = raw::connect_with(server.address, tls, quinn::TransportConfig::default())
        .await
        .expect("connected");

    // A whole session: tickets would arrive right behind the handshake.
    let _control = raw::sign_in(&raw.connection, &key(USER)).await;
    let session = served(task).await.expect("the handshake succeeds");
    raw.connection
        .send_datagram(Bytes::from_static(b"round trip"))
        .expect("queued");
    soon(session.connection.read_datagram())
        .await
        .expect("a datagram");
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(store.tickets.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn the_client_offers_the_protocols_alpn_and_sends_no_server_name() {
    let server = raw::Server::start(0x61);
    let address = server.address;
    let server_key = server.key.public_key();
    let serving = tokio::spawn(async move {
        let (connection, _control) = server.accept().await;
        let data = connection
            .handshake_data()
            .expect("an established connection")
            .downcast::<quinn::crypto::rustls::HandshakeData>()
            .expect("the data of a rustls session");
        (data.protocol.clone(), data.server_name.clone())
    });
    let endpoint = client();
    let ServerCheck::Trusted(connection) =
        soon(endpoint.connect(address, &ServerTrust::pinned(server_key)))
            .await
            .expect("connected")
    else {
        panic!("the pinned key is trusted");
    };
    // The raw server reads `Hello` before it reports; the answer never
    // comes, which is not what this test is about.
    let hello = tokio::spawn(async move { connection.hello(&client_info()).await });
    let (protocol, server_name) = soon(serving).await.expect("no panic");
    assert_eq!(protocol.as_deref(), Some(ALPN));
    // In the pinned-key mode a name means nothing, so none is revealed.
    assert_eq!(server_name, None);
    hello.abort();
}

// ---------------------------------------------------------------------------
// Windows before and after authentication
// ---------------------------------------------------------------------------

#[tokio::test]
async fn stream_data_of_a_stranger_is_bounded_by_a_small_window() {
    // The policy holds the login until the test lets it go, so the
    // connection stays unauthenticated for as long as the test needs.
    let server = TestServer::start();
    let (release_tx, release_rx) = tokio::sync::oneshot::channel::<()>();
    let mut release_rx = Some(release_rx);
    let task = server.serve(move |_request: AdmissionRequest| {
        let release = release_rx.take();
        async move {
            if let Some(release) = release {
                let _ = release.await;
            }
            admit(snapshot())
        }
    });
    let raw = raw::connect(server.address).await;
    let mut control = raw::Control::open(&raw.connection).await;
    raw::greet(&mut control).await;
    control
        .send(&raw::authenticate(&raw.connection, &key(USER), &server.key))
        .await;

    // A hundred kilobytes do not go through: the server grants 16 KiB to a
    // connection that has not authenticated, however much it has read.
    let flood = vec![0u8; 100_000];
    assert!(
        tokio::time::timeout(Duration::from_millis(200), control.send.write_all(&flood))
            .await
            .is_err(),
        "100 kB were taken before authentication"
    );

    // Admission raises the window: the same write now completes at once.
    release_tx.send(()).expect("the policy is waiting");
    raw::auth_result(&mut control)
        .await
        .expect("the login is accepted");
    soon(control.send.write_all(&flood))
        .await
        .expect("a member's window takes it");
    served(task).await.expect("the handshake succeeds");
}

#[tokio::test]
async fn an_admitted_client_that_does_not_read_its_snapshot_is_a_slow_consumer() {
    let server = TestServer::with(
        SERVER,
        ServerConfig {
            ready_timeout: Duration::from_millis(300),
            ..server_config()
        },
    );
    let task = server.serve(|_request: AdmissionRequest| async { admit(large_snapshot(3000)) });

    // A client with a window of 8 KiB that stops reading after `AuthResult`:
    // a snapshot of several hundred kilobytes cannot be delivered.
    let mut transport = quinn::TransportConfig::default();
    transport.stream_receive_window(quinn::VarInt::from_u32(8 * 1024));
    let raw = raw::connect_with_transport(server.address, transport).await;
    let mut control = raw::Control::open(&raw.connection).await;
    raw::greet(&mut control).await;
    control
        .send(&raw::authenticate(&raw.connection, &key(USER), &server.key))
        .await;
    raw::auth_result(&mut control)
        .await
        .expect("the login is accepted");

    assert_eq!(raw::close_code(&raw.connection).await, SLOW_CONSUMER);
    let error = served(task).await.expect_err("the handshake fails");
    assert_eq!(error, ServerHandshakeError::SlowConsumer);
    assert_eq!(error.close_code(), Some(CloseCode::SlowConsumer));
}
