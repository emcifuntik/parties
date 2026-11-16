//! A session that is disconnected leaves its server and waits for the
//! answer (`docs/rust-rewrite/03-protocol-v2.md` section 10): it finishes
//! its side of the control stream, the server ends the session and then
//! finishes its own side, and only then does `disconnect` return. A server
//! that does not answer costs [`LEAVE_TIMEOUT`] and nothing else.
//!
//! The end of the control stream that the session did not ask for stays
//! what it was, the server's own stop: `local.rs` holds that
//! (`an_ordinary_session_retries_after_the_servers_clean_stop`).

mod support;

use std::time::Instant;

use parties_core::limits::LEAVE_TIMEOUT;
use parties_core::{Connect, ConnectError, LocalToken, ServerRef, SessionId};
use parties_proto::codes::CloseCode;
use parties_proto::ids::SessionId as WireSessionId;
use parties_server::local::{LocalAccess, LocalToken as ServerToken};
use parties_server::outcome::Outcome;
use parties_transport::ConnectionLost;
use support::real::RealServer;
use support::{Client, TestServer, snapshot, soon};

const TOKEN: [u8; 32] = [0x5C; 32];

async fn connect(client: &Client, reference: ServerRef) -> Result<SessionId, ConnectError> {
    match soon(client.engine.connect(reference)).await? {
        Connect::Connected(session) => Ok(session),
        Connect::TrustNeeded(_) => panic!("a link vouches for the key"),
    }
}

/// Whether the server's world still has the session.
async fn on_server(server: &RealServer, session: u64) -> bool {
    let session = WireSessionId(session);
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
async fn a_leave_is_answered_and_the_session_is_gone_on_the_server_when_disconnect_returns() {
    let server = RealServer::start(210);
    let owner = Client::new(11);
    let reference = ServerRef::link(&server.link(None))
        .expect("a link")
        .with_display_name("Owner")
        .with_owner_claim(server.claim_token());
    let session = connect(&owner, reference).await.expect("the claim admits");
    let wire = owner.state(session).server_session_id;
    assert!(on_server(&server, wire).await);

    let started = Instant::now();
    assert!(soon(owner.engine.disconnect(session)).await);
    let took = started.elapsed();
    // The world is asked right away, before anything else could end the
    // session: it ended when the answer came.
    assert!(!on_server(&server, wire).await, "the session is gone");
    assert!(
        took < LEAVE_TIMEOUT,
        "the server answered, the bound did not pass: {took:?}"
    );
    assert!(owner.engine.sessions().is_empty());
    server.shutdown().await;
}

/// The case of a script: a command with the local token, then an ordinary
/// one with the same key. While the member has a local session the
/// ordinary login is refused with `SESSION_LIMIT`; after an answered leave
/// it never is.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn local_then_plain_with_the_same_key_is_never_refused() {
    let server = RealServer::start(211);
    server
        .server
        .set_local_access(Some(LocalAccess::new(&ServerToken::from_bytes(TOKEN))));
    let operator = Client::new(12);
    for round in 0..25 {
        let local = ServerRef::link(&server.link(None))
            .expect("a link")
            .with_display_name("Operator")
            .with_local_token(LocalToken::new(TOKEN));
        let session = connect(&operator, local)
            .await
            .unwrap_or_else(|error| panic!("round {round}: the local login: {error:?}"));
        assert!(soon(operator.engine.disconnect(session)).await);

        let plain = ServerRef::link(&server.link(None))
            .expect("a link")
            .with_display_name("Operator");
        let session = connect(&operator, plain)
            .await
            .unwrap_or_else(|error| panic!("round {round}: the plain login: {error:?}"));
        assert!(soon(operator.engine.disconnect(session)).await);
    }
    server.shutdown().await;
}

/// A server that does not answer (a build from before the answer): the
/// session finished its stream, waits the bound, and closes as before.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_server_that_never_answers_costs_exactly_the_bound() {
    let mut server = TestServer::start(1, snapshot("Night Shift"));
    let client = Client::new(9);
    let session = client.join(&server).await;
    let mut peer = server.peer().await;

    let started = Instant::now();
    let (left, finished) = tokio::join!(
        async {
            let left = soon(client.engine.disconnect(session)).await;
            (left, started.elapsed())
        },
        peer.control_ended()
    );
    let (left, took) = left;
    assert!(left);
    assert!(finished, "the session finished its control stream");
    assert!(took >= LEAVE_TIMEOUT, "the bound was waited: {took:?}");
    assert!(
        took < LEAVE_TIMEOUT + LEAVE_TIMEOUT / 2,
        "and not much more: {took:?}"
    );
    assert_eq!(
        peer.closed().await,
        ConnectionLost::ClosedByPeer(CloseCode::Normal)
    );
    assert!(client.engine.sessions().is_empty());
    server.shutdown().await;
}

/// The engine closes: every connected session leaves, the answered way.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn closing_the_engine_leaves_every_server() {
    let server = RealServer::start(212);
    let owner = Client::new(13);
    let reference = ServerRef::link(&server.link(None))
        .expect("a link")
        .with_display_name("Owner")
        .with_owner_claim(server.claim_token());
    let session = connect(&owner, reference).await.expect("the claim admits");
    let wire = owner.state(session).server_session_id;

    let started = Instant::now();
    soon(owner.engine.close()).await;
    assert!(started.elapsed() < LEAVE_TIMEOUT, "{:?}", started.elapsed());
    assert!(!on_server(&server, wire).await, "the session is gone");
    server.shutdown().await;
}
