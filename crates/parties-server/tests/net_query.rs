//! The server query against a real server on the loopback interface
//! (`docs/rust-rewrite/03-protocol-v2.md` section 8,
//! `docs/rust-rewrite/06-server-design.md` section 2): the reply is signed
//! and says what the world says, a flood gets back fewer bytes than it
//! sent, a malformed request gets nothing, and QUIC on the same port goes
//! on meanwhile.

mod wire;

use core::net::{IpAddr, Ipv4Addr, SocketAddr};
use core::time::Duration;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use parties_identity::KeyHash;
use parties_proto::query::{QueryRequest, REQUEST_MAGIC};
use parties_proto::v2::{self, client_frame::Body, response::Payload};
use parties_server::net::query::{QUERY_RATE_GLOBAL, QUERY_RATE_PER_SOURCE};
use parties_transport::{QueryKey, ServerQueryError, query_server};
use wire::{Raw, TempDir, claim, soon, start, test_limits};

const OWNER: u8 = 1;

/// The owner sets what the query tells.
async fn set_visibility(owner: &mut Raw, revision: &mut u64, visibility: v2::QueryVisibility) {
    let payload = owner
        .ok(Body::UpdateServerSettings(v2::UpdateServerSettings {
            base_revision: *revision,
            query_visibility: Some(visibility as i32),
            ..v2::UpdateServerSettings::default()
        }))
        .await;
    if let Some(Payload::UpdateServerSettings(result)) = payload {
        *revision = result
            .settings
            .map_or(*revision, |settings| settings.revision);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_query_gets_a_signed_reply_with_the_public_facts() {
    let dir = TempDir::new("query");
    let server = start(dir.path(), test_limits());
    let pin = server.key.public_key();

    let answer = soon(query_server(
        server.address,
        [1, 2, 3, 4],
        QueryKey::Pinned(&pin),
        Duration::from_secs(2),
    ))
    .await
    .expect("answered");
    assert!(answer.verified);
    assert!(!answer.info.name.is_empty());
    // `Basic` by default: the counts are not told.
    assert_eq!((answer.info.users, answer.info.capacity), (0, 0));
    // The reply names the server's key: a client that knows the key only
    // by the hash in a join code checks it all the same.
    assert_eq!(answer.info.server_key, *pin.as_bytes());
    let hashed = soon(query_server(
        server.address,
        [2; 4],
        QueryKey::Hash(&KeyHash::of(&pin)),
        Duration::from_secs(2),
    ))
    .await
    .expect("answered");
    assert!(hashed.verified);
    assert_eq!(hashed.info.name, answer.info.name);

    // Another key pinned: the reply does not verify.
    let other = wire::key(9).public_key();
    let forged = soon(query_server(
        server.address,
        [5; 4],
        QueryKey::Pinned(&other),
        Duration::from_millis(500),
    ))
    .await;
    assert!(matches!(forged, Err(ServerQueryError::BadSignature)));

    // The owner tells everything: the facts follow the world, one session
    // signed in. Each answer costs a token of the source's bucket, so the
    // polling is slow.
    let mut owner = claim(&server, OWNER).await;
    let mut revision = owner
        .session
        .ready
        .settings
        .as_ref()
        .map_or(0, |settings| settings.revision);
    set_visibility(&mut owner, &mut revision, v2::QueryVisibility::Full).await;
    let mut seen = (0, 0);
    for token in 10..30_u8 {
        tokio::time::sleep(Duration::from_millis(600)).await;
        if let Ok(answer) = query_server(
            server.address,
            [token; 4],
            QueryKey::Pinned(&pin),
            Duration::from_millis(500),
        )
        .await
        {
            seen = (answer.info.users, answer.info.capacity);
            if seen.0 == 1 {
                break;
            }
        }
    }
    assert_eq!(seen.0, 1, "the reply counts the session");
    assert!(seen.1 > 0, "and tells the capacity");

    // Off: no reply at all, and no sign that anything listens.
    set_visibility(&mut owner, &mut revision, v2::QueryVisibility::Off).await;
    tokio::time::sleep(Duration::from_millis(600)).await;
    let off = soon(query_server(
        server.address,
        [40; 4],
        QueryKey::Pinned(&pin),
        Duration::from_millis(500),
    ))
    .await;
    assert!(matches!(off, Err(ServerQueryError::Timeout)), "{off:?}");
    assert!(server.server.probe().queries_answered >= 2);
    let metrics = server.server.metrics_text();
    assert!(metrics.contains("parties_queries_total{result=\"answered\"}"));
    assert!(metrics.contains("parties_sessions 1"));
    drop(owner);
    soon(server.server.shutdown()).await.expect("stopped");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn short_and_malformed_requests_get_nothing_and_are_counted() {
    let dir = TempDir::new("query-short");
    let server = start(dir.path(), test_limits());
    let socket = tokio::net::UdpSocket::bind("127.0.0.1:0")
        .await
        .expect("a socket");

    // The magic and too little after it: the request is shorter than the
    // reply could be.
    let mut short = REQUEST_MAGIC.to_vec();
    short.extend_from_slice(&[1, 2, 3, 4]);
    short.resize(100, 0);
    // One byte short of the minimum.
    let mut almost = QueryRequest { token: [2; 4] }.encode().to_vec();
    almost.pop();
    let mut sent = 0_u64;
    for _ in 0..1000 {
        for request in [&short, &almost] {
            if socket.send_to(request, server.address).await.is_ok() {
                sent += 1;
            }
        }
        if sent.is_multiple_of(100) {
            tokio::task::yield_now().await;
        }
    }

    // Nothing comes back.
    let mut buffer = [0_u8; 2048];
    let reply = tokio::time::timeout(Duration::from_millis(700), socket.recv(&mut buffer)).await;
    assert!(reply.is_err(), "a malformed request got a reply");

    // Every request the socket took is accounted for: refused by the
    // server, or dropped by the transport's bounded queue.
    let probe = server.server.probe();
    assert_eq!(probe.queries_answered, 0);
    assert!(probe.queries_refused + probe.queries_dropped <= sent);
    assert!(probe.queries_refused > 0);
    soon(server.server.shutdown()).await.expect("stopped");
}

/// The source addresses of the flood: distinct loopback addresses, as a
/// spoofing attacker would use distinct addresses.
fn flood_sources(count: u8) -> Vec<SocketAddr> {
    (0..count)
        .map(|n| SocketAddr::new(IpAddr::V4(Ipv4Addr::new(127, 0, 1, n.saturating_add(1))), 0))
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_flood_from_many_sources_gets_back_fewer_bytes_than_it_sent_while_quic_goes_on() {
    const SOURCES: u8 = 100;
    const PER_SOURCE: u64 = 60;
    let dir = TempDir::new("query-flood");
    let server = start(dir.path(), test_limits());
    let address = server.address;
    let sent_bytes = Arc::new(AtomicU64::new(0));
    let replied_bytes = Arc::new(AtomicU64::new(0));
    let replies = Arc::new(AtomicU64::new(0));
    let started = tokio::time::Instant::now();
    let window = Duration::from_millis(1500);

    let mut flood = tokio::task::JoinSet::new();
    for (index, source) in flood_sources(SOURCES).into_iter().enumerate() {
        let sent_bytes = Arc::clone(&sent_bytes);
        let replied_bytes = Arc::clone(&replied_bytes);
        let replies = Arc::clone(&replies);
        flood.spawn(async move {
            let Ok(socket) = tokio::net::UdpSocket::bind(source).await else {
                return false;
            };
            let token = u32::try_from(index).unwrap_or(0).to_le_bytes();
            let request = QueryRequest { token }.encode();
            for _ in 0..PER_SOURCE {
                if socket.send_to(&request, address).await.is_ok() {
                    sent_bytes.fetch_add(request.len() as u64, Ordering::Relaxed);
                }
                tokio::task::yield_now().await;
            }
            let mut buffer = [0_u8; 2048];
            let deadline = started + window;
            while let Ok(Ok(len)) =
                tokio::time::timeout_at(deadline, socket.recv(&mut buffer)).await
            {
                replied_bytes.fetch_add(len as u64, Ordering::Relaxed);
                replies.fetch_add(1, Ordering::Relaxed);
            }
            true
        });
    }

    // Meanwhile the owner claims the server and is answered.
    let mut owner = claim(&server, OWNER).await;
    let general = owner.channel("General");
    owner.join_voice(general).await;

    let mut bound = 0_u32;
    while let Some(result) = flood.join_next().await {
        if result.expect("no panic") {
            bound += 1;
        }
    }
    let elapsed = started.elapsed().as_secs_f64();
    assert!(bound > 0, "no flood source could be bound");

    let sent = sent_bytes.load(Ordering::Relaxed);
    let replied = replied_bytes.load(Ordering::Relaxed);
    assert!(sent > 0);
    assert!(
        replied <= sent,
        "the server sent {replied} bytes for {sent} bytes received"
    );
    // At most the global burst and the global rate over the time, and at
    // most each source's burst and rate.
    let replies = replies.load(Ordering::Relaxed);
    let global = QUERY_RATE_GLOBAL.1 + QUERY_RATE_GLOBAL.0 * elapsed;
    let per_source =
        f64::from(bound) * (QUERY_RATE_PER_SOURCE.1 + QUERY_RATE_PER_SOURCE.0 * elapsed);
    #[expect(clippy::cast_precision_loss, reason = "a count of replies")]
    let replies_f = replies as f64;
    assert!(
        replies_f <= global.min(per_source) + 1.0,
        "{replies} replies in {elapsed:.2} s"
    );
    assert!(replies > 0, "some queries are answered");
    let probe = server.server.probe();
    assert!(probe.queries_answered >= replies);
    // The transport's queue is the only buffer: what it could not take was
    // dropped and counted, never held.
    assert!(
        probe.queries_answered + probe.queries_refused + probe.queries_dropped
            <= u64::from(bound) * PER_SOURCE
    );

    // The session is still served after the flood.
    let text = owner.create_code().await;
    assert!(!text.is_empty());
    soon(server.server.shutdown()).await.expect("stopped");
}
