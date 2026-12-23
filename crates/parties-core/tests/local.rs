//! Signing in with the local token of a server
//! ([`ServerRef::with_local_token`];
//! `docs/architecture/07-server-management.md` section 7.1): the token
//! reaches the server only after the server presented the key the caller
//! named, the real server admits its bearer as a local session, and the
//! session never reconnects.

mod support;

use parties_core::{
    Connect, ConnectError, ConnectionState, DisconnectReason, LocalToken, ServerRef, SessionId,
};
use parties_perm::Permissions;
use parties_proto::codes::CloseCode;
use parties_proto::ids::SessionId as WireSessionId;
use parties_server::local::{LocalAccess, LocalToken as ServerToken};
use parties_server::outcome::Outcome;
use parties_transport::Refusal;
use support::real::RealServer;
use support::{Client, TestServer, snapshot, soon, wait_for};

/// Bytes that would show in any print of them.
const TOKEN: [u8; 32] = [0xAB; 32];

/// Tells the server to accept `TOKEN` as its local token, as the server's
/// executable does once the token's file is written.
fn offer(server: &RealServer) {
    server
        .server
        .set_local_access(Some(LocalAccess::new(&ServerToken::from_bytes(TOKEN))));
}

fn metric(server: &RealServer, label: &str) -> u64 {
    server
        .server
        .metrics_text()
        .lines()
        .find_map(|line| line.strip_prefix(label))
        .unwrap_or_else(|| panic!("no {label} in the metrics"))
        .trim()
        .parse()
        .expect("a count")
}

const LOCAL_ADMITTED: &str = "parties_local_logins_total{result=\"admitted\"} ";
const LOCAL_REFUSED: &str = "parties_local_logins_total{result=\"refused\"} ";

/// The server of `server`, by its link and with a local token.
fn with_token(server: &RealServer, token: [u8; 32]) -> ServerRef {
    let reference = ServerRef::link(&server.link(None))
        .expect("a link")
        .with_display_name("Operator")
        .with_local_token(LocalToken::new(token));
    // The token is a secret: it is not in what a log would print.
    let printed = format!("{reference:?}");
    assert!(!printed.to_lowercase().contains("abab"), "{printed}");
    assert!(!printed.contains("171, 171"), "{printed}");
    assert!(!printed.to_lowercase().contains("token"), "{printed}");
    reference
}

async fn connect(client: &Client, reference: ServerRef) -> Result<SessionId, ConnectError> {
    match soon(client.engine.connect(reference)).await? {
        Connect::Connected(session) => Ok(session),
        Connect::TrustNeeded(_) => panic!("a link vouches for the key"),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_local_token_signs_in_a_local_session_that_never_reconnects() {
    let server = RealServer::start(200);
    offer(&server);

    // A wrong token is refused as a wrong join code is, and nothing is left
    // of the attempt.
    let stranger = Client::new(8);
    let wrong = connect(&stranger, with_token(&server, [0; 32])).await;
    assert!(matches!(
        wrong,
        Err(ConnectError::Refused {
            refusal: Refusal::JoinRequired,
            ..
        })
    ));
    assert!(stranger.engine.sessions().is_empty());
    assert_eq!(metric(&server, LOCAL_REFUSED), 1);

    // The token admits a key the server has never seen, as a local
    // session: the server says so, and the session may do what an owner
    // may.
    let operator = Client::new(9);
    let session = connect(&operator, with_token(&server, TOKEN))
        .await
        .expect("the local token admits its bearer");
    assert_eq!(metric(&server, LOCAL_ADMITTED), 1);
    let state = operator.state(session);
    assert_ne!(state.user_id, 0);
    assert_eq!(state.owner_id, 0, "nobody was made the owner");
    assert_eq!(state.server_permissions, Permissions::ALL);
    let wire_session = WireSessionId(state.server_session_id);
    let is_local = server
        .server
        .with_world(move |world, _| (world.session_is_local(wire_session), Outcome::default()))
        .await
        .expect("the world answers");
    assert!(is_local);

    // The token is in no state and in no print of the session.
    let printed = format!("{state:?}");
    assert!(!printed.to_lowercase().contains("abab"));
    assert!(!printed.contains("171, 171"));

    // The server stops. The local session is over, and says why: the code
    // the server closed with, which it reads after the end of the control
    // stream.
    let mut reader = operator.reader(session);
    server.shutdown().await;
    let ended = wait_for(&mut reader, |state| {
        matches!(state.connection, ConnectionState::Disconnected(_))
    })
    .await;
    assert_eq!(
        ended.connection,
        ConnectionState::Disconnected(DisconnectReason::Closed(CloseCode::ServerShutdown))
    );
    // For good: the readers learn that the session has ended, the engine
    // has forgotten it, and there is nothing to ask to reconnect.
    soon(async { while reader.changed().await.is_some() {} }).await;
    assert!(operator.engine.sessions().is_empty());
    assert!(!soon(operator.engine.reconnect(session)).await);
    assert_eq!(reader.snapshot().connection, ended.connection);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_token_is_not_sent_to_a_server_that_presents_another_key() {
    let server = RealServer::start(200);
    offer(&server);
    let operator = Client::new(9);

    // The caller names another key than the one the server holds: what a
    // data directory of another server would say.
    let other = support::key(201).public_key();
    let reference = ServerRef::address(
        parties_store::PartyAddress::new(
            parties_identity::Host::from_ip(server.address.ip()).expect("an address"),
            server.address.port(),
        )
        .expect("an address"),
    )
    .with_server_key(other)
    .with_local_token(LocalToken::new(TOKEN));
    let refused = connect(&operator, reference).await;
    let Err(ConnectError::KeyChanged(change)) = refused else {
        panic!("the key is not the named one: {refused:?}");
    };
    assert_eq!(change.pinned(), Some(other.fingerprint()));
    assert_eq!(change.presented(), server.key.public_key().fingerprint());
    assert!(operator.engine.sessions().is_empty());

    // The connection ended at the server's certificate: the server saw no
    // login at all, with the right token or without.
    assert_eq!(metric(&server, LOCAL_ADMITTED), 0);
    assert_eq!(metric(&server, LOCAL_REFUSED), 0);
    assert_eq!(
        metric(&server, "parties_handshakes_total{result=\"admitted\"} "),
        0
    );
    // With the key the server holds, the same token signs in.
    let session = connect(&operator, with_token(&server, TOKEN))
        .await
        .expect("admitted");
    assert_eq!(metric(&server, LOCAL_ADMITTED), 1);
    assert!(soon(operator.engine.disconnect(session)).await);
    drop(operator);
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn every_way_a_connection_ends_is_the_end_of_a_session_with_a_local_token() {
    // A scripted server: it admits whoever signs in, and closes the
    // connection the way the test says.
    //
    // The control first: a session that signed in without a local token
    // comes back by itself after `SERVER_SHUTDOWN`.
    {
        let mut server = TestServer::start(1, snapshot("Night Shift"));
        let client = Client::new(9);
        let session = client.join(&server).await;
        let peer = server.peer().await;
        peer.close(CloseCode::ServerShutdown);
        let again = server.peer().await;
        let mut reader = client.reader(session);
        wait_for(&mut reader, |state| {
            state.connection.is_connected() && state.server_session_id == again.session_id
        })
        .await;
        assert_eq!(client.engine.sessions(), vec![session]);
    }

    for (code, reason) in [
        // Codes another session reconnects after.
        (
            CloseCode::ServerShutdown,
            DisconnectReason::Closed(CloseCode::ServerShutdown),
        ),
        (
            CloseCode::RateLimited,
            DisconnectReason::Closed(CloseCode::RateLimited),
        ),
        (
            CloseCode::SlowConsumer,
            DisconnectReason::Closed(CloseCode::SlowConsumer),
        ),
        // A code after which every session stays away.
        (
            CloseCode::SessionReplaced,
            DisconnectReason::Closed(CloseCode::SessionReplaced),
        ),
    ] {
        let mut server = TestServer::start(1, snapshot("Night Shift"));
        let client = Client::new(9);
        let reference = ServerRef::link(&server.link(None))
            .expect("a link")
            .with_local_token(LocalToken::new(TOKEN));
        let session = connect(&client, reference).await.expect("admitted");
        let peer = server.peer().await;
        let mut reader = client.reader(session);
        peer.close(code);

        let ended = wait_for(&mut reader, |state| {
            matches!(state.connection, ConnectionState::Disconnected(_))
        })
        .await;
        assert_eq!(
            ended.connection,
            ConnectionState::Disconnected(reason),
            "{code:?}"
        );
        soon(async { while reader.changed().await.is_some() {} }).await;
        assert!(client.engine.sessions().is_empty(), "{code:?}");
        // No second connection is ever made.
        assert!(server.no_peer(), "{code:?}");
        server.shutdown().await;
    }

    // A server that goes away without a word: the session with a local
    // token ends there too, where another one would try again and again.
    let mut server = TestServer::start(1, snapshot("Night Shift"));
    let client = Client::new(9);
    let reference = ServerRef::link(&server.link(None))
        .expect("a link")
        .with_local_token(LocalToken::new(TOKEN));
    let session = connect(&client, reference).await.expect("admitted");
    let _peer = server.peer().await;
    let mut reader = client.reader(session);
    server.shutdown().await;
    let ended = wait_for(&mut reader, |state| !state.connection.is_connected()).await;
    assert!(
        matches!(ended.connection, ConnectionState::Disconnected(_)),
        "{:?}",
        ended.connection
    );
    soon(async { while reader.changed().await.is_some() {} }).await;
    assert!(client.engine.sessions().is_empty());
}

/// The other side of the rule above, against the real server: an ordinary
/// session comes back after the server's clean stop. The server ends the
/// control stream so that its last events arrive, and then closes with
/// `SERVER_SHUTDOWN`; the session reads that code and retries. Taking the
/// end of the stream for the server's fault, which is what the session
/// sees first, would leave it disconnected for good.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_ordinary_session_retries_after_the_servers_clean_stop() {
    let server = RealServer::start(201);
    let owner = Client::new(11);
    let reference = ServerRef::link(&server.link(None))
        .expect("a link")
        .with_display_name("Owner")
        .with_join_code(server.owner_code());
    let session = connect(&owner, reference).await.expect("the claim admits");

    let mut reader = owner.reader(session);
    server.shutdown().await;
    let after = wait_for(&mut reader, |state| !state.connection.is_connected()).await;
    assert!(
        matches!(after.connection, ConnectionState::Reconnecting { .. }),
        "{:?}",
        after.connection
    );
    // Nobody answers any more: it keeps trying, and stays one session.
    assert_eq!(owner.engine.sessions(), vec![session]);
}
