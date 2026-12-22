//! The server query on a real socket: the hook takes the queries off the
//! server's socket, the client's query gets the signed reply, and QUIC on
//! the same socket goes on as if nothing happened.

mod common;

use core::time::Duration;
use std::sync::Arc;

use common::{SERVER, admit_everyone, client, client_info, key, loopback, server_config, soon};
use parties_identity::KeyHash;
use parties_proto::query::{QueryFlags, QueryInfo, QueryRequest};
use parties_transport::handshake::client::{Authentication, Login, ServerCheck};
use parties_transport::{
    QueryInbox, QueryKey, ServerEndpoint, ServerIdentity, ServerQueryError, query_server,
};

/// What the server answers, naming its own key.
fn info() -> QueryInfo {
    named(*key(SERVER).public_key().as_bytes())
}

/// What a server answers that names `server_key` as its key.
fn named(server_key: [u8; 32]) -> QueryInfo {
    QueryInfo {
        server_key,
        flags: QueryFlags::FULL,
        protocol_major: 2,
        protocol_minor_min: 0,
        protocol_minor_max: 0,
        users: 3,
        capacity: 10,
        name: "Friday Night".to_owned(),
    }
}

/// A server endpoint with the query hook, and a task that answers every
/// query with `info`, signed by the server key.
fn server_answering() -> (Arc<ServerEndpoint>, tokio::task::JoinHandle<QueryInbox>) {
    server_answering_with(info())
}

/// A server endpoint with the query hook, and a task that answers every
/// query with `answer`, signed by the server key whatever key it names.
fn server_answering_with(
    answer: QueryInfo,
) -> (Arc<ServerEndpoint>, tokio::task::JoinHandle<QueryInbox>) {
    let identity =
        ServerIdentity::self_signed(Arc::new(key(SERVER))).expect("a certificate is generated");
    let (endpoint, mut inbox) =
        ServerEndpoint::bind_with_queries(loopback(), identity, server_config())
            .expect("the socket is bound");
    let answering = tokio::spawn(async move {
        let signer = key(SERVER);
        while let Some(query) = inbox.recv().await {
            let Ok(request) = QueryRequest::decode(query.datagram()) else {
                continue;
            };
            let signed = answer.signed_bytes(request.token).expect("fits");
            let reply = answer
                .encode_reply(request.token, &signer.sign(&signed).to_bytes())
                .expect("fits");
            let _ = query.reply(&reply);
            if request.token == [0xFF; 4] {
                break;
            }
        }
        inbox
    });
    (Arc::new(endpoint), answering)
}

#[tokio::test]
async fn a_query_is_answered_and_verified_with_the_pin() {
    let (endpoint, answering) = server_answering();
    let address = endpoint.local_addr().expect("bound");
    let pin = key(SERVER).public_key();

    let answer = soon(query_server(
        address,
        [1, 2, 3, 4],
        QueryKey::Pinned(&pin),
        Duration::from_secs(2),
    ))
    .await
    .expect("answered");
    assert!(answer.verified);
    assert_eq!(answer.info, info());

    // The hash of a join code: the reply names the key, the key has the
    // hash, and the signature holds under it.
    let hashed = soon(query_server(
        address,
        [2; 4],
        QueryKey::Hash(&KeyHash::of(&pin)),
        Duration::from_secs(2),
    ))
    .await
    .expect("answered");
    assert!(hashed.verified);

    let unpinned = soon(query_server(
        address,
        [5; 4],
        QueryKey::Unknown,
        Duration::from_secs(2),
    ))
    .await
    .expect("answered");
    assert!(!unpinned.verified);

    // Another key pinned, or the hash of another key: the reply is
    // someone else's.
    let other = key(9).public_key();
    for expected in [
        QueryKey::Pinned(&other),
        QueryKey::Hash(&KeyHash::of(&other)),
    ] {
        let forged = soon(query_server(
            address,
            [6; 4],
            expected,
            Duration::from_millis(300),
        ))
        .await;
        assert!(matches!(forged, Err(ServerQueryError::BadSignature)));
    }

    let _ = soon(query_server(
        address,
        [0xFF; 4],
        QueryKey::Unknown,
        Duration::from_secs(2),
    ))
    .await;
    let inbox = soon(answering).await.expect("the task ends");
    let stats = inbox.stats();
    assert_eq!(stats.queued, 6);
    assert_eq!(stats.replied, 6);
}

#[tokio::test]
async fn a_reply_that_names_a_key_it_was_not_signed_with_counts_for_nothing() {
    // The server names the key a join code expects, and signs with its
    // own: the key has the hash, the signature does not hold under it.
    let other = key(9).public_key();
    let (endpoint, answering) = server_answering_with(named(*other.as_bytes()));
    let address = endpoint.local_addr().expect("bound");
    for expected in [
        QueryKey::Hash(&KeyHash::of(&other)),
        QueryKey::Pinned(&other),
    ] {
        let forged = soon(query_server(
            address,
            [3; 4],
            expected,
            Duration::from_millis(300),
        ))
        .await;
        assert!(matches!(forged, Err(ServerQueryError::BadSignature)));
    }
    // Nor is it an answer to a client that knows no key: whatever it says
    // is not what the key it names signed.
    let unknown = soon(query_server(
        address,
        [0xFF; 4],
        QueryKey::Unknown,
        Duration::from_millis(300),
    ))
    .await;
    assert!(matches!(unknown, Err(ServerQueryError::Timeout)));
    drop(soon(answering).await.expect("the task ends"));
}

/// A datagram longer than any reply is skipped like every other stray one.
/// It used to end the query on Windows, where reading it is an error.
#[tokio::test]
async fn a_datagram_that_is_too_long_does_not_end_the_query() {
    let server = tokio::net::UdpSocket::bind(loopback())
        .await
        .expect("the socket is bound");
    let address = server.local_addr().expect("bound");
    let answering = tokio::spawn(async move {
        let mut buffer = [0; 1024];
        let (len, client) = server.recv_from(&mut buffer).await.expect("a query");
        let request = QueryRequest::decode(&buffer[..len]).expect("a query");
        for stray in [vec![0x50; 9000], vec![0x50; 20]] {
            server.send_to(&stray, client).await.expect("sent");
        }
        let signed = info().signed_bytes(request.token).expect("fits");
        let reply = info()
            .encode_reply(request.token, key(SERVER).sign(&signed).as_bytes())
            .expect("fits");
        server.send_to(&reply, client).await.expect("sent");
    });
    let answer = soon(query_server(
        address,
        [9; 4],
        QueryKey::Pinned(&key(SERVER).public_key()),
        Duration::from_secs(5),
    ))
    .await
    .expect("the reply counts");
    assert!(answer.verified);
    soon(answering).await.expect("answered");
}

#[tokio::test]
async fn nobody_answering_is_a_timeout() {
    let identity =
        ServerIdentity::self_signed(Arc::new(key(SERVER))).expect("a certificate is generated");
    let (endpoint, inbox) =
        ServerEndpoint::bind_with_queries(loopback(), identity, server_config())
            .expect("the socket is bound");
    let address = endpoint.local_addr().expect("bound");
    let result = soon(query_server(
        address,
        [1; 4],
        QueryKey::Unknown,
        Duration::from_millis(200),
    ))
    .await;
    assert!(matches!(result, Err(ServerQueryError::Timeout)));
    assert_eq!(inbox.stats().queued, 1);
}

#[tokio::test]
async fn quic_on_the_same_socket_is_unaffected_by_a_flood_of_queries() {
    let identity =
        ServerIdentity::self_signed(Arc::new(key(SERVER))).expect("a certificate is generated");
    let server_key = *identity.public_key();
    let (endpoint, inbox) =
        ServerEndpoint::bind_with_queries(loopback(), identity, server_config())
            .expect("the socket is bound");
    let endpoint = Arc::new(endpoint);
    let address = endpoint.local_addr().expect("bound");

    // Queries pour in from a plain socket and nobody reads them.
    let flooding = tokio::spawn(async move {
        let socket = tokio::net::UdpSocket::bind(loopback())
            .await
            .expect("a socket");
        let request = QueryRequest { token: [7; 4] }.encode();
        let mut sent = 0_u32;
        let until = tokio::time::Instant::now() + Duration::from_millis(1500);
        while tokio::time::Instant::now() < until {
            for _ in 0..50 {
                if socket.send_to(&request, address).await.is_ok() {
                    sent += 1;
                }
            }
            tokio::task::yield_now().await;
        }
        sent
    });

    // Meanwhile a client connects, signs in and exchanges datagrams.
    let serving = {
        let endpoint = Arc::clone(&endpoint);
        tokio::spawn(async move {
            let mut policy = admit_everyone();
            let incoming = endpoint.accept().await.expect("the endpoint is open");
            incoming
                .accept()
                .handshake(&common::info(), &mut policy)
                .await
        })
    };
    let client_endpoint = client();
    let ServerCheck::Trusted(trusted) =
        soon(client_endpoint.connect(address, &parties_transport::ServerTrust::pinned(server_key)))
            .await
            .expect("connected")
    else {
        panic!("pinned");
    };
    let greeted = soon(trusted.hello(&client_info())).await.expect("greeted");
    let Authentication::Accepted(session) = soon(greeted.authenticate(&key(2), &Login::default()))
        .await
        .expect("answered")
    else {
        panic!("admitted");
    };
    let server_session = soon(serving)
        .await
        .expect("no panic")
        .expect("the handshake succeeds");
    for n in 0..20_u8 {
        session
            .connection
            .send_datagram(vec![0x7F, n].into())
            .expect("sent");
        let received = soon(server_session.connection.read_datagram())
            .await
            .expect("a datagram");
        assert_eq!(received.bytes().as_ref(), [0x7F, n]);
    }
    let sent = soon(flooding).await.expect("the flood ends");
    let stats = inbox.stats();
    assert!(sent > 500, "the flood was sent: {sent}");
    // Every query that reached the socket was taken off it: queued until
    // the queue was full, then dropped.
    assert_eq!(stats.queued, parties_transport::query::QUERY_QUEUE as u64);
    assert!(stats.queue_full > 0);
    assert_eq!(stats.replied, 0);
}
