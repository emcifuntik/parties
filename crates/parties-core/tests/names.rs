//! A server reached by name: every address the name resolves to is tried,
//! in order and staggered, by the connect, the reconnect and the server
//! query (`parties_core::Resolver`, `docs/rust-rewrite/08-client-design.md`
//! section 5.2.1).
//!
//! The engine's resolver is replaced by one that answers a name with the
//! addresses a test chose, so that a name can point at an address where
//! nothing listens (or something silent, or another server) in front of
//! the one where the server is. Everything stays on the loopback
//! interface; the tests that need `::1` say nothing and pass when the
//! machine has no IPv6.
//!
//! The addresses are tried a stagger of 250 ms apart and given up after
//! timeouts of a few hundred milliseconds, and the tests say how long
//! that took: each runs in a process of its own, ahead of a build that
//! may run next to it ([`parties_testkit::ahead`]), so that it measures
//! the engine's timers and not how late its own threads were.

mod support;

use core::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use core::time::Duration;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use parties_core::limits::{ADDRESS_STAGGER, MAX_ADDRESSES_PER_NAME};
use parties_core::{
    Connect, ConnectError, EngineConfig, NamedKey, QueryFailure, QueryPolicy, Resolver, ServerRef,
};
use parties_identity::Host;
use parties_proto::codes::CloseCode;
use parties_store::PartyAddress;
use parties_testkit::ahead::ahead_of_other_work;
use parties_transport::{ClientConfig, ConnectError as TransportConnectError};
use support::query::{QueryPeer, info};
use support::real::RealServer;
use support::{Client, TestServer, config, snapshot, soon, wait_for};
use tokio::time::Instant;

/// The name every test resolves.
const NAME: &str = "party.test";

/// The handshake timeout of the tests that time silent addresses.
const HANDSHAKE: Duration = Duration::from_millis(600);

/// A resolver that answers [`NAME`] with what `addresses` holds when it is
/// asked, and counts how often it was asked.
fn resolver(addresses: &Arc<Mutex<Vec<SocketAddr>>>, asked: &Arc<AtomicUsize>) -> Resolver {
    let addresses = Arc::clone(addresses);
    let asked = Arc::clone(asked);
    Resolver::new(move |name, _port| {
        asked.fetch_add(1, Ordering::Relaxed);
        assert_eq!(name, NAME, "only the test's name is resolved");
        addresses.lock().expect("the addresses").clone()
    })
}

/// A client whose resolver answers [`NAME`] with `addresses`.
fn client_resolving(seed: u8, addresses: Vec<SocketAddr>) -> Client {
    client_with(seed, addresses, config())
}

fn client_with(seed: u8, addresses: Vec<SocketAddr>, config: EngineConfig) -> Client {
    let addresses = Arc::new(Mutex::new(addresses));
    let asked = Arc::new(AtomicUsize::new(0));
    Client::with_config(
        seed,
        EngineConfig {
            resolver: resolver(&addresses, &asked),
            ..config
        },
    )
}

/// [`NAME`] at `port`, as the user types it.
fn named(port: u16) -> PartyAddress {
    PartyAddress::new(Host::parse(NAME).expect("a host"), port).expect("a port")
}

/// Whether this machine has an IPv6 loopback address to listen on.
fn has_ipv6() -> bool {
    std::net::UdpSocket::bind((Ipv6Addr::LOCALHOST, 0)).is_ok()
}

/// A UDP socket on the IPv4 loopback address that takes datagrams and
/// never answers: a server that is not there, without the system saying
/// so.
fn silent() -> (std::net::UdpSocket, SocketAddr) {
    let socket = std::net::UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).expect("a loopback socket");
    let address = socket.local_addr().expect("the bound address");
    (socket, address)
}

/// What connecting to `NAME` at `port` gives, with the key the caller
/// vouches for, if any.
async fn connect(
    client: &Client,
    port: u16,
    key: Option<parties_identity::PublicKey>,
) -> Result<Connect, ConnectError> {
    let mut server = ServerRef::address(named(port));
    if let Some(key) = key {
        server = server.with_server_key(key);
    }
    soon(client.engine.connect(server)).await
}

// ---------------------------------------------------------------------
// The connect
// ---------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_name_connects_through_its_second_address_when_the_first_has_no_server() {
    if ahead_of_other_work(
        "a_name_connects_through_its_second_address_when_the_first_has_no_server",
    ) {
        return;
    }
    // The case of the field: `localhost` is `::1` first, and the server
    // listens on 127.0.0.1 only.
    let server = RealServer::start(201);
    let port = server.address.port();
    let client = client_resolving(
        9,
        vec![
            SocketAddr::from((Ipv6Addr::LOCALHOST, port)),
            server.address,
        ],
    );
    let reference = ServerRef::address(named(port))
        .with_server_key(server.key.public_key())
        .with_display_name("Mila")
        .with_join_code(server.owner_code());
    let session = match soon(client.engine.connect(reference))
        .await
        .expect("the server admits the session")
    {
        Connect::Connected(session) => session,
        Connect::TrustNeeded(_) => panic!("the caller vouched for the key"),
    };
    let state = client.state(session);
    assert_eq!(state.server_key, server.key.public_key());
    // The party is known by its name, not by the address that answered.
    assert_eq!(state.address, named(port));
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_name_connects_through_its_second_address_the_other_way_round() {
    if ahead_of_other_work("a_name_connects_through_its_second_address_the_other_way_round") {
        return;
    }
    if !has_ipv6() {
        return;
    }
    let server = RealServer::start_at(202, SocketAddr::from((Ipv6Addr::LOCALHOST, 0)));
    let port = server.address.port();
    let client = client_resolving(
        9,
        vec![
            SocketAddr::from((Ipv4Addr::LOCALHOST, port)),
            server.address,
        ],
    );
    let reference = ServerRef::address(named(port))
        .with_server_key(server.key.public_key())
        .with_display_name("Mila")
        .with_join_code(server.owner_code());
    let connected = soon(client.engine.connect(reference))
        .await
        .expect("the server admits the session");
    assert!(matches!(connected, Connect::Connected(_)));
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn silent_addresses_fail_in_the_time_of_one_plus_the_staggers() {
    if ahead_of_other_work("silent_addresses_fail_in_the_time_of_one_plus_the_staggers") {
        return;
    }
    let quick = EngineConfig {
        transport: ClientConfig {
            handshake_timeout: HANDSHAKE,
            ..ClientConfig::default()
        },
        ..config()
    };
    let silent_sockets: Vec<_> = (0..3).map(|_| silent()).collect();
    let addresses: Vec<SocketAddr> = silent_sockets.iter().map(|(_, at)| *at).collect();
    let port = addresses[0].port();

    // One silent address: the handshake timeout.
    let one = client_with(9, addresses[..1].to_vec(), quick.clone());
    let started = Instant::now();
    let failed = connect(&one, port, None).await;
    let alone = started.elapsed();
    assert!(
        matches!(
            failed,
            Err(ConnectError::Unreachable(TransportConnectError::Timeout))
        ),
        "{failed:?}"
    );

    // Three: the last starts two staggers after the first, and each has
    // its own timeout. One after the other they would take three
    // timeouts.
    let three = client_with(9, addresses.clone(), quick);
    let started = Instant::now();
    let failed = connect(&three, port, None).await;
    let together = started.elapsed();
    assert!(
        matches!(
            failed,
            Err(ConnectError::Unreachable(TransportConnectError::Timeout))
        ),
        "{failed:?}"
    );
    let staggers = ADDRESS_STAGGER * 2;
    assert!(
        together >= HANDSHAKE + staggers,
        "the last address got its whole time: {together:?}"
    );
    assert!(
        together < alone + staggers + Duration::from_millis(400),
        "three silent addresses took {together:?}, one took {alone:?}"
    );
    assert!(together < HANDSHAKE * 3, "{together:?}");
    drop(silent_sockets);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn another_server_at_the_first_address_neither_is_trusted_nor_keeps_the_right_one_away() {
    if ahead_of_other_work(
        "another_server_at_the_first_address_neither_is_trusted_nor_keeps_the_right_one_away",
    ) {
        return;
    }
    let mut hostile = TestServer::start(3, snapshot("Not The Party"));
    let mut right = TestServer::start(4, snapshot("Friday Night"));
    let client = client_resolving(9, vec![hostile.address, right.address]);
    // A join link, or a saved party: the key is known.
    let started = Instant::now();
    let session = match connect(&client, right.address.port(), Some(right.key))
        .await
        .expect("the right server is reached")
    {
        Connect::Connected(session) => session,
        Connect::TrustNeeded(_) => panic!("the caller vouched for the key"),
    };
    // The first address presented another key: its attempt failed in the
    // TLS handshake, and the second started at once instead of after the
    // stagger.
    assert!(started.elapsed() < Duration::from_secs(5));
    assert_eq!(client.state(session).server_key, right.key);
    let peer = right.peer().await;
    assert_eq!(peer.session_id, client.state(session).server_session_id);
    // The other server got no sign-in, nor anything else of the user's.
    assert!(hostile.no_peer());

    // The other way round, the right one wins at once.
    let client = client_resolving(10, vec![right.address, hostile.address]);
    let connected = connect(&client, right.address.port(), Some(right.key))
        .await
        .expect("the right server is reached");
    assert!(matches!(connected, Connect::Connected(_)));
    right.peer().await;
    assert!(hostile.no_peer());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn another_key_is_a_key_change_only_when_no_address_presents_the_right_one() {
    if ahead_of_other_work(
        "another_key_is_a_key_change_only_when_no_address_presents_the_right_one",
    ) {
        return;
    }
    let mut hostile = TestServer::start(3, snapshot("Not The Party"));
    let right_key = support::key(4).public_key();
    let quick = EngineConfig {
        transport: ClientConfig {
            handshake_timeout: HANDSHAKE,
            ..ClientConfig::default()
        },
        ..config()
    };

    // Only the other server answers: a key change, with both keys.
    let client = client_with(9, vec![hostile.address], quick.clone());
    let failed = connect(&client, hostile.address.port(), Some(right_key)).await;
    match failed {
        Err(ConnectError::KeyChanged(change)) => {
            assert_eq!(change.pinned_key(), Some(&right_key));
            assert_eq!(change.presented_key, hostile.key);
        }
        other => panic!("a key change was expected, not {other:?}"),
    }

    // The other server answers and the second address is silent: the
    // user is told of the other key all the same. Nothing is trusted.
    let (_socket, quiet) = silent();
    let client = client_with(9, vec![hostile.address, quiet], quick);
    let failed = connect(&client, hostile.address.port(), Some(right_key)).await;
    match failed {
        Err(ConnectError::KeyChanged(change)) => {
            assert_eq!(change.presented_key, hostile.key);
        }
        other => panic!("a key change was expected, not {other:?}"),
    }
    assert!(hostile.no_peer());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn without_a_key_the_first_address_that_answers_is_shown_to_the_user() {
    if ahead_of_other_work("without_a_key_the_first_address_that_answers_is_shown_to_the_user") {
        return;
    }
    let mut first = TestServer::start(3, snapshot("First"));
    let mut second = TestServer::start(4, snapshot("Second"));

    // Nothing tells the addresses apart: the first answers first, and its
    // key is what the user is asked about. Nothing is trusted yet, and
    // nothing was sent to either.
    let client = client_resolving(9, vec![first.address, second.address]);
    let prompt = match connect(&client, first.address.port(), None)
        .await
        .expect("a server answers")
    {
        Connect::TrustNeeded(prompt) => prompt,
        Connect::Connected(_) => panic!("nobody vouched for a key"),
    };
    assert_eq!(*prompt.server_key(), first.key);
    assert_eq!(prompt.address(), &named(first.address.port()));
    prompt.reject();
    assert!(first.no_peer() && second.no_peer());

    // The first address is silent: the second answers after the stagger.
    let (_socket, quiet) = silent();
    let client = client_resolving(9, vec![quiet, second.address]);
    let prompt = match connect(&client, quiet.port(), None)
        .await
        .expect("a server answers")
    {
        Connect::TrustNeeded(prompt) => prompt,
        Connect::Connected(_) => panic!("nobody vouched for a key"),
    };
    assert_eq!(*prompt.server_key(), second.key);
    // Accepting goes on with that connection, at that address.
    prompt.accept(false).await.expect("the session signs in");
    second.peer().await;
    assert!(first.no_peer());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_address_is_not_looked_up() {
    if ahead_of_other_work("an_address_is_not_looked_up") {
        return;
    }
    let mut server = TestServer::start(4, snapshot("Friday Night"));
    let addresses = Arc::new(Mutex::new(Vec::new()));
    let asked = Arc::new(AtomicUsize::new(0));
    let client = Client::with_config(
        9,
        EngineConfig {
            resolver: resolver(&addresses, &asked),
            ..config()
        },
    );
    let session = client.join(&server).await;
    server.peer().await;
    assert!(client.state(session).connection.is_connected());
    assert_eq!(
        asked.load(Ordering::Relaxed),
        0,
        "a literal needs no lookup"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_name_that_resolves_to_nothing_usable_is_an_address_error() {
    if ahead_of_other_work("a_name_that_resolves_to_nothing_usable_is_an_address_error") {
        return;
    }
    let unusable = vec![
        SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 7800),
        SocketAddr::new(IpAddr::V4(Ipv4Addr::BROADCAST), 7800),
        SocketAddr::new(IpAddr::V4(Ipv4Addr::new(224, 0, 0, 1)), 7800),
        SocketAddr::new(IpAddr::V6(Ipv6Addr::UNSPECIFIED), 7800),
        SocketAddr::new(IpAddr::V6(Ipv6Addr::new(0xff02, 0, 0, 0, 0, 0, 0, 1)), 7800),
    ];
    let client = client_resolving(9, unusable);
    let failed = connect(&client, 7800, None).await;
    assert!(matches!(failed, Err(ConnectError::Address)), "{failed:?}");
    let client = client_resolving(9, Vec::new());
    let failed = connect(&client, 7800, None).await;
    assert!(matches!(failed, Err(ConnectError::Address)), "{failed:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_reconnect_resolves_the_name_again_and_passes_over_another_server() {
    if ahead_of_other_work("a_reconnect_resolves_the_name_again_and_passes_over_another_server") {
        return;
    }
    let mut first = TestServer::start(4, snapshot("Friday Night"));
    let addresses = Arc::new(Mutex::new(vec![first.address]));
    let asked = Arc::new(AtomicUsize::new(0));
    let client = Client::with_config(
        9,
        EngineConfig {
            resolver: resolver(&addresses, &asked),
            ..config()
        },
    );
    let session = match connect(&client, first.address.port(), Some(first.key))
        .await
        .expect("the server admits the session")
    {
        Connect::Connected(session) => session,
        Connect::TrustNeeded(_) => panic!("the caller vouched for the key"),
    };
    let peer = first.peer().await;
    let mut reader = client.reader(session);
    let before = asked.load(Ordering::Relaxed);

    // The server moves to another address, with the same key; in front of
    // it the name now has an address where another server answers.
    let mut moved = TestServer::start(4, snapshot("Friday Night"));
    let mut hostile = TestServer::start(3, snapshot("Not The Party"));
    *addresses.lock().expect("the addresses") = vec![hostile.address, moved.address];
    peer.close(CloseCode::ServerShutdown);

    let again = moved.peer().await;
    wait_for(&mut reader, |state| {
        state.connection.is_connected() && state.server_session_id == again.session_id
    })
    .await;
    assert!(
        asked.load(Ordering::Relaxed) > before,
        "the name was resolved again"
    );
    assert!(hostile.no_peer());
    assert!(first.no_peer());
}

// ---------------------------------------------------------------------
// The server query
// ---------------------------------------------------------------------

/// The times of the query for these tests.
fn query_policy(timeout: Duration) -> QueryPolicy {
    QueryPolicy {
        timeout,
        resolve_timeout: Duration::from_secs(2),
        ..QueryPolicy::DEFAULT
    }
}

fn query_client(addresses: Vec<SocketAddr>, timeout: Duration) -> Client {
    client_with(
        9,
        addresses,
        EngineConfig {
            queries: query_policy(timeout),
            ..config()
        },
    )
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_query_answers_through_the_second_address() {
    if ahead_of_other_work("the_query_answers_through_the_second_address") {
        return;
    }
    let peer = QueryPeer::bind(1).await;
    let port = peer.address.port();
    let asker = query_client(
        vec![SocketAddr::from((Ipv6Addr::LOCALHOST, port)), peer.address],
        Duration::from_secs(2),
    );
    let mut lookups = asker.engine.queries().lookups();
    let key = peer.public_key();
    let asking =
        tokio::spawn(async move { lookups.ask(named(port), Some(NamedKey::Key(key))).await });
    let asked = peer.asked().await;
    peer.answer(&asked, &info("Friday Night", 5)).await;
    let answer = soon(asking)
        .await
        .expect("the query ends")
        .expect("answered");
    assert_eq!(answer.name, "Friday Night");
    assert!(answer.verified);
    assert!(asker.engine.queries().counters().sent <= 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_query_answers_through_the_second_address_the_other_way_round() {
    if ahead_of_other_work("the_query_answers_through_the_second_address_the_other_way_round") {
        return;
    }
    if !has_ipv6() {
        return;
    }
    let peer = QueryPeer::bind_at(SocketAddr::from((Ipv6Addr::LOCALHOST, 0)), 1).await;
    let port = peer.address.port();
    let asker = query_client(
        vec![SocketAddr::from((Ipv4Addr::LOCALHOST, port)), peer.address],
        Duration::from_secs(2),
    );
    let mut lookups = asker.engine.queries().lookups();
    let key = peer.public_key();
    let asking =
        tokio::spawn(async move { lookups.ask(named(port), Some(NamedKey::Key(key))).await });
    let asked = peer.asked().await;
    peer.answer(&asked, &info("Friday Night", 5)).await;
    let answer = soon(asking)
        .await
        .expect("the query ends")
        .expect("answered");
    assert!(answer.verified);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn with_a_key_only_its_answer_counts_from_whichever_address() {
    if ahead_of_other_work("with_a_key_only_its_answer_counts_from_whichever_address") {
        return;
    }
    let hostile = QueryPeer::bind(3).await;
    let right = QueryPeer::bind(4).await;
    let asker = query_client(vec![hostile.address, right.address], Duration::from_secs(2));
    let mut lookups = asker.engine.queries().lookups();
    let key = right.public_key();
    let port = right.address.port();
    let asking =
        tokio::spawn(async move { lookups.ask(named(port), Some(NamedKey::Key(key))).await });
    // The first address answers at once, signed with its own key.
    let asked = hostile.asked().await;
    hostile.answer(&asked, &info("Not The Party", 1)).await;
    // The second is asked after the stagger, and its answer counts.
    let asked = right.asked().await;
    right.answer(&asked, &info("Friday Night", 5)).await;
    let answer = soon(asking)
        .await
        .expect("the query ends")
        .expect("answered");
    assert_eq!(answer.name, "Friday Night");
    assert!(answer.verified);

    // Only the other key answers: another key.
    let asker = query_client(vec![hostile.address], Duration::from_millis(400));
    let mut lookups = asker.engine.queries().lookups();
    let port = hostile.address.port();
    let asking =
        tokio::spawn(async move { lookups.ask(named(port), Some(NamedKey::Key(key))).await });
    let asked = hostile.asked().await;
    hostile.answer(&asked, &info("Not The Party", 1)).await;
    assert_eq!(
        soon(asking).await.expect("the query ends"),
        Err(QueryFailure::WrongKey)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn without_a_key_the_first_answer_counts_and_is_unverified() {
    if ahead_of_other_work("without_a_key_the_first_answer_counts_and_is_unverified") {
        return;
    }
    let first = QueryPeer::bind(3).await;
    let second = QueryPeer::bind(4).await;
    let asker = query_client(vec![first.address, second.address], Duration::from_secs(2));
    let mut lookups = asker.engine.queries().lookups();
    let port = first.address.port();
    let asking = tokio::spawn(async move { lookups.ask(named(port), None).await });
    let asked = first.asked().await;
    first.answer(&asked, &info("First", 1)).await;
    let answer = soon(asking)
        .await
        .expect("the query ends")
        .expect("answered");
    assert_eq!(answer.name, "First");
    assert!(!answer.verified);
    // The second address was never asked: the first answered within the
    // stagger.
    assert!(second.asked_within(ADDRESS_STAGGER * 2).await.is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn silent_addresses_are_asked_within_the_one_deadline_of_the_query() {
    if ahead_of_other_work("silent_addresses_are_asked_within_the_one_deadline_of_the_query") {
        return;
    }
    let silent_sockets: Vec<_> = (0..3).map(|_| silent()).collect();
    let addresses: Vec<SocketAddr> = silent_sockets.iter().map(|(_, at)| *at).collect();
    let timeout = Duration::from_millis(400);
    let asker = query_client(addresses.clone(), timeout);
    let mut lookups = asker.engine.queries().lookups();
    let started = Instant::now();
    let failed = soon(lookups.ask(named(addresses[0].port()), None)).await;
    let took = started.elapsed();
    assert_eq!(failed, Err(QueryFailure::NoAnswer));
    assert!(
        took >= timeout && took < timeout + Duration::from_millis(300),
        "the query took {took:?}"
    );
    // Asked at 0 and 250 ms; the third's turn came after the deadline.
    assert_eq!(asker.engine.queries().counters().sent, 2);
    drop(silent_sockets);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_query_sends_at_most_one_datagram_to_each_of_a_bounded_list() {
    if ahead_of_other_work("a_query_sends_at_most_one_datagram_to_each_of_a_bounded_list") {
        return;
    }
    let silent_sockets: Vec<_> = (0..MAX_ADDRESSES_PER_NAME + 2).map(|_| silent()).collect();
    let addresses: Vec<SocketAddr> = silent_sockets.iter().map(|(_, at)| *at).collect();
    // Time enough for every address of the list and more.
    let asker = query_client(addresses.clone(), Duration::from_millis(1500));
    let mut lookups = asker.engine.queries().lookups();
    let failed = soon(lookups.ask(named(addresses[0].port()), None)).await;
    assert_eq!(failed, Err(QueryFailure::NoAnswer));
    assert_eq!(
        asker.engine.queries().counters().sent,
        u64::try_from(MAX_ADDRESSES_PER_NAME).expect("small")
    );
    // The ones beyond the bound got nothing.
    for (socket, at) in &silent_sockets[MAX_ADDRESSES_PER_NAME..] {
        socket.set_nonblocking(true).expect("a socket");
        let mut buffer = [0_u8; 1024];
        assert!(socket.recv_from(&mut buffer).is_err(), "{at} was asked");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn nothing_is_sent_to_an_address_that_names_no_single_host() {
    if ahead_of_other_work("nothing_is_sent_to_an_address_that_names_no_single_host") {
        return;
    }
    let peer = QueryPeer::bind(1).await;
    let port = peer.address.port();
    let mut addresses: Vec<SocketAddr> = [
        IpAddr::V4(Ipv4Addr::UNSPECIFIED),
        IpAddr::V4(Ipv4Addr::BROADCAST),
        IpAddr::V4(Ipv4Addr::new(224, 0, 0, 1)),
        IpAddr::V6(Ipv6Addr::UNSPECIFIED),
        IpAddr::V6(Ipv6Addr::new(0xff02, 0, 0, 0, 0, 0, 0, 1)),
    ]
    .into_iter()
    .map(|ip| SocketAddr::new(ip, port))
    .collect();
    addresses.push(peer.address);
    let asker = query_client(addresses, Duration::from_secs(2));
    let mut lookups = asker.engine.queries().lookups();
    let key = peer.public_key();
    let asking =
        tokio::spawn(async move { lookups.ask(named(port), Some(NamedKey::Key(key))).await });
    let asked = peer.asked().await;
    peer.answer(&asked, &info("Friday Night", 5)).await;
    assert!(soon(asking).await.expect("the query ends").is_ok());
    // One datagram: to the one address that names one host.
    assert_eq!(asker.engine.queries().counters().sent, 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_query_of_an_address_is_not_looked_up() {
    if ahead_of_other_work("the_query_of_an_address_is_not_looked_up") {
        return;
    }
    let peer = QueryPeer::bind(1).await;
    let looked_up = Arc::new(AtomicBool::new(false));
    let seen = Arc::clone(&looked_up);
    let asker = Client::with_config(
        9,
        EngineConfig {
            queries: query_policy(Duration::from_secs(2)),
            resolver: Resolver::new(move |_, _| {
                seen.store(true, Ordering::Release);
                Vec::new()
            }),
            ..config()
        },
    );
    let mut lookups = asker.engine.queries().lookups();
    let address = peer.party_address();
    let asking = tokio::spawn(async move { lookups.ask(address, None).await });
    let asked = peer.asked().await;
    peer.answer(&asked, &info("Friday Night", 5)).await;
    assert!(soon(asking).await.expect("the query ends").is_ok());
    assert!(!looked_up.load(Ordering::Acquire));
    assert_eq!(asker.engine.queries().counters().sent, 1);
}
