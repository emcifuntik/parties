//! The server query from the client's side
//! (`docs/architecture/03-protocol-v2.md` section 8): how the saved
//! parties are while somebody looks at them, and what an address the user
//! named answers.
//!
//! Against the real server in process where the point is that client and
//! server agree, and against a scripted peer where the point is what a
//! hostile or broken one may do: answer late, twice, from another address,
//! with another key, with a name no server has. Everything stays on the
//! loopback interface.
//!
//! The periods, timeouts and lifetimes are a second or less here. The
//! rules themselves are tested on times of a test's own
//! (`parties_core::query::schedule`, `lookup_wait`); what these add is
//! that the engine keeps them on real sockets and real timers, in a way a
//! busy machine, whose threads wake late, cannot fail:
//!
//! - "Not before" is counted from a moment the test knows precedes the
//!   first query, not from when the test noticed that query: a test that
//!   notices late would otherwise measure too short a wait. Such a bound
//!   needs no tolerance, since a timer never fires early, and a test that
//!   notices late only measures a longer wait.
//! - "Not more often" is said that way too: the n-th query comes n - 1
//!   periods after such a moment at the earliest.
//! - What has to happen is waited for, with a bound of seconds; what must
//!   come between two things (an answer that comes after its query gave
//!   up) is made to by waiting for the first.

mod support;

use core::time::Duration;
use std::net::ToSocketAddrs;
use std::sync::{Arc, Mutex};

use parties_core::limits::{MAX_QUERIES_IN_FLIGHT, QUERY_REPLY_BYTES};
use parties_core::{
    Connect, EngineConfig, NamedKey, QueryFailure, QueryPolicy, QueryState, Reach, ServerRef,
    SessionId,
};
use parties_identity::{Host, PublicKey};
use parties_proto::query::{
    MAX_REPLY_LEN, MIN_REQUEST_LEN, REPLY_MARKER, REQUEST_MAGIC, SIGNATURE_LABEL, TOKEN_LEN,
};
use parties_proto::v2;
use parties_store::{NewParty, PartyAddress, PartyId, Timestamp};
use support::query::{QueryPeer, info};
use support::real::RealServer;
use support::{Client, config, soon};
use tokio::net::UdpSocket;
use tokio::time::Instant;

/// How often a saved party is asked in these tests. The real server
/// answers one address twice a second, so not more often than that.
const PERIOD: Duration = Duration::from_millis(700);

/// How long a query waits in these tests: what a busy machine takes on
/// loopback, and more.
const TIMEOUT: Duration = Duration::from_secs(1);

/// How long an answer is held in these tests: five periods, so that a
/// party that stopped answering is still shown well after its next query
/// gave up.
const LIFETIME: Duration = Duration::from_millis(3500);

/// The times of the engine's defaults, shortened for a test.
fn quick() -> QueryPolicy {
    QueryPolicy {
        period: PERIOD,
        backoff_max: Duration::from_millis(2800),
        timeout: TIMEOUT,
        resolve_timeout: Duration::from_secs(2),
        answer_lifetime: LIFETIME,
        silence_lifetime: Duration::from_millis(7000),
        ..QueryPolicy::DEFAULT
    }
}

fn client_with(seed: u8, queries: QueryPolicy) -> Client {
    Client::with_config(
        seed,
        EngineConfig {
            queries,
            ..config()
        },
    )
}

fn client(seed: u8) -> Client {
    client_with(seed, quick())
}

/// Adds a party to the list, as a connect would have: with the key it is
/// pinned to, or without a pin.
async fn save(client: &Client, address: PartyAddress, pin: Option<PublicKey>) -> PartyId {
    client
        .store(move |store| {
            let mut party = NewParty::new(address, "Friday Night");
            party.server_key = pin;
            store.add_party(&party, Timestamp::from_unix_millis(1_760_000_000_000))
        })
        .await
        .expect("the party is saved")
}

/// Claims a new server: the client is its owner, and the party is saved
/// with its pin.
async fn claim(client: &Client, server: &RealServer) -> SessionId {
    let reference = ServerRef::link(&server.link(None))
        .expect("a link")
        .with_display_name("Mila")
        .with_join_code(server.owner_code());
    match soon(client.engine.connect(reference))
        .await
        .expect("the claim admits")
    {
        Connect::Connected(session) => session,
        Connect::TrustNeeded(_) => panic!("a link vouches for the key"),
    }
}

/// Where the real server is reached, as the client database writes it.
fn address_of(server: &RealServer) -> PartyAddress {
    let host = Host::from_ip(server.address.ip()).expect("a loopback address");
    PartyAddress::new(host, server.address.port()).expect("a port")
}

/// How many queries reached the server, answered or not.
fn asked(server: &RealServer) -> u64 {
    let probe = server.server.probe();
    probe.queries_answered + probe.queries_refused + probe.queries_dropped
}

/// Waits until `wanted` holds, looking every 20 ms.
async fn until(mut wanted: impl FnMut() -> bool) {
    soon(async {
        while !wanted() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
}

/// Whether no query of `client` is under way: each datagram it sent was
/// to a party of one address, and has ended.
fn none_under_way(client: &Client) -> bool {
    let counted = client.engine.queries().counters();
    counted.sent == counted.answered + counted.unanswered + counted.wrong_key
}

/// Follows the state of the queries and keeps every state it saw.
fn record(client: &Client) -> Arc<Mutex<Vec<Arc<QueryState>>>> {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut queries = client.engine.queries();
    let kept = Arc::clone(&seen);
    tokio::spawn(async move {
        loop {
            let state = queries.changed().await;
            kept.lock().expect("the states").push(state);
        }
    });
    seen
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_saved_party_is_online_with_its_count_while_somebody_looks_and_is_not_asked_otherwise() {
    let server = RealServer::start(201);
    let owner = client(9);
    let session = claim(&owner, &server).await;
    let party = owner.state(session).party.expect("the party is saved");
    // The operator shows everything: the counts and the join requirement.
    let revision = owner.state(session).settings.revision;
    soon(owner.engine.request(
        session,
        v2::UpdateServerSettings {
            base_revision: revision,
            query_visibility: Some(v2::QueryVisibility::Full as i32),
            ..v2::UpdateServerSettings::default()
        },
    ))
    .await
    .expect("the owner sets what the query tells");
    // A second member, so that there is somebody to count.
    let code = soon(owner.engine.request(session, v2::CreateJoinCode::default()))
        .await
        .expect("a join code")
        .code;
    let guest = client(10);
    let invited = ServerRef::link(&server.link(None))
        .expect("a link")
        .with_display_name("Jonas")
        .with_join_code(support::real::secret(&code));
    assert!(matches!(
        soon(guest.engine.connect(invited)).await,
        Ok(Connect::Connected(_))
    ));

    // While the engine has a session with the party, the session says how
    // the party is: nothing is asked, whoever looks.
    let mut queries = owner.engine.queries();
    queries.set_watching(true);
    tokio::time::sleep(2 * PERIOD).await;
    assert_eq!(asked(&server), 0);
    assert_eq!(queries.counters().sent, 0);
    let state = queries.state();
    assert!(state.watching && state.parties.is_empty());
    queries.set_watching(false);

    // Disconnected, and nobody looks: nothing is asked.
    assert!(owner.engine.disconnect(session).await);
    tokio::time::sleep(3 * PERIOD).await;
    assert_eq!(asked(&server), 0, "nobody looks, and the party was asked");
    assert_eq!(queries.counters().sent, 0);
    assert!(queries.state().parties.is_empty());

    // Somebody looks: the party is online, with its count.
    queries.set_watching(true);
    let state = soon(queries.wait_for(|state| {
        matches!(
            state.parties.get(&party),
            Some(Reach::Online(answer)) if answer.details.is_some_and(|told| told.users == 1)
        )
    }))
    .await;
    let answer = state.parties[&party].answer().expect("online");
    assert!(answer.verified, "the pinned key signed the answer");
    assert!(answer.compatible);
    assert_eq!(answer.name, "Parties");
    let told = answer.details.expect("the operator shows everything");
    assert!(told.capacity > 0);
    assert!(
        told.needs_join_credential,
        "a new server admits by join code"
    );

    // Paced: one query a period, not more. The third query from now
    // comes two periods after now at the earliest, and it comes.
    let before = asked(&server);
    let from = Instant::now();
    until(|| asked(&server) >= before + 3).await;
    let took = from.elapsed();
    assert!(took >= 2 * PERIOD, "three queries in {took:?}");
    assert_eq!(
        server.server.probe().queries_refused,
        0,
        "within the server's rate"
    );

    // Nobody looks any more: nothing is asked, and what was known runs
    // out. A query that was under way ends, and the server has seen it.
    queries.set_watching(false);
    until(|| none_under_way(&owner) && asked(&server) == queries.counters().sent).await;
    let quiet = (asked(&server), queries.counters().sent);
    // How long the answer is held is a rule of the schedule, tested on
    // times of its own; here it runs out.
    soon(queries.wait_for(|state| state.parties.is_empty())).await;
    tokio::time::sleep(2 * PERIOD).await;
    assert_eq!((asked(&server), queries.counters().sent), quiet);
    assert!(!queries.state().watching);

    drop(guest);
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_server_that_stops_is_silent_once_its_answer_ran_out() {
    let server = RealServer::start(202);
    let owner = client(9);
    let session = claim(&owner, &server).await;
    let party = owner.state(session).party.expect("the party is saved");
    assert!(owner.engine.disconnect(session).await);

    let mut queries = owner.engine.queries();
    queries.set_watching(true);
    let state =
        soon(queries.wait_for(|state| matches!(state.parties.get(&party), Some(Reach::Online(_)))))
            .await;
    // By default the operator tells the name and no more.
    let answer = state.parties[&party].answer().expect("online");
    assert_eq!((answer.name.as_str(), answer.details), ("Parties", None));
    assert!(answer.verified);

    let seen = record(&owner);
    // The last answer comes after this moment.
    let before_last = Instant::now();
    let answered = queries.counters().answered;
    until(|| queries.counters().answered > answered).await;
    server.shutdown().await;
    // The answer is held: one query without an answer does not turn the
    // party off.
    let unanswered = queries.counters().unanswered;
    until(|| queries.counters().unanswered > unanswered).await;
    assert!(matches!(
        queries.state().parties.get(&party),
        Some(Reach::Online(_))
    ));
    // Once it has run out, the party is silent: a lifetime after the last
    // answer at the earliest.
    soon(queries.wait_for(|state| state.parties.get(&party) == Some(&Reach::Silent))).await;
    let after = before_last.elapsed();
    assert!(after >= LIFETIME, "silent after {after:?}");
    // It was never anything in between.
    for state in seen.lock().expect("the states").iter() {
        assert!(matches!(
            state.parties.get(&party),
            Some(Reach::Online(_) | Reach::Silent)
        ));
    }
    // It stays silent while it is asked, and is asked less often than
    // once a period: at least two periods apart by now.
    let sent = queries.counters().sent;
    let from = Instant::now();
    tokio::time::sleep(3 * PERIOD).await;
    assert_eq!(queries.state().parties.get(&party), Some(&Reach::Silent));
    let more = queries.counters().sent - sent;
    let periods = from.elapsed().as_millis() / (2 * PERIOD).as_millis();
    assert!(
        u128::from(more) <= 1 + periods,
        "{more} queries of a silent party in {:?}",
        from.elapsed()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_answer_signed_by_another_key_is_not_shown_as_the_partys() {
    // The server has one key; the client has pinned another for the party
    // at its address.
    let server = RealServer::start(203);
    let pinned = support::key(77).public_key();
    let saver = client(9);
    let party = save(&saver, address_of(&server), Some(pinned)).await;

    let seen = record(&saver);
    let mut queries = saver.engine.queries();
    queries.set_watching(true);
    soon(queries.wait_for(|state| state.parties.get(&party) == Some(&Reach::WrongKey))).await;
    // The server did answer; nothing of what it said is the party's.
    assert!(server.server.probe().queries_answered >= 1);
    for state in seen.lock().expect("the states").iter() {
        assert!(
            !matches!(state.parties.get(&party), Some(Reach::Online(_))),
            "an answer of another key was shown as the party's"
        );
    }
    let counted = queries.counters();
    assert!(counted.wrong_key >= 1);
    assert_eq!(counted.answered, 0);
    queries.set_watching(false);
    tokio::time::sleep(PERIOD).await;

    // The same holds for the address typed into a dialog: the pin of the
    // saved party is the key, whatever the caller brings.
    let mut lookups = queries.lookups();
    let typed = soon(lookups.ask(address_of(&server), None)).await;
    assert_eq!(typed, Err(QueryFailure::WrongKey));
    tokio::time::sleep(PERIOD).await;
    let linked = soon(lookups.ask(
        address_of(&server),
        Some(NamedKey::Key(server.key.public_key())),
    ))
    .await;
    assert_eq!(linked, Err(QueryFailure::WrongKey));

    // A client that has nothing saved: a link's key verifies the answer,
    // another key refuses it, and without a key nobody vouches for it.
    let stranger = client(10);
    let mut lookups = stranger.engine.queries().lookups();
    tokio::time::sleep(PERIOD).await;
    let verified = soon(lookups.ask(
        address_of(&server),
        Some(NamedKey::Key(server.key.public_key())),
    ))
    .await
    .expect("answered");
    assert!(verified.verified);
    assert_eq!(verified.name, "Parties");
    tokio::time::sleep(PERIOD).await;
    let forged = soon(lookups.ask(address_of(&server), Some(NamedKey::Key(pinned)))).await;
    assert_eq!(forged, Err(QueryFailure::WrongKey));
    tokio::time::sleep(PERIOD).await;
    let unverified = soon(lookups.ask(address_of(&server), None))
        .await
        .expect("answered");
    assert!(!unverified.verified, "nobody vouches for this answer");
    assert_eq!(unverified.name, "Parties");
    // Nothing was stored of any of it.
    let parties = stranger
        .store(|store| store.parties())
        .await
        .expect("readable");
    assert!(parties.is_empty());

    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_address_where_nobody_answers_is_no_answer_and_not_an_error() {
    let server = RealServer::start(204);
    let address = address_of(&server);
    let asker = client(9);
    let mut lookups = asker.engine.queries().lookups();
    assert!(soon(lookups.ask(address.clone(), None)).await.is_ok());

    // The server is gone: nothing listens at its port.
    server.shutdown().await;
    let started = Instant::now();
    let gone = soon(lookups.ask(address, None)).await;
    assert_eq!(gone, Err(QueryFailure::NoAnswer));
    // Within its time, which a busy machine overruns by less than another
    // of it.
    assert!(started.elapsed() < 2 * TIMEOUT, "{:?}", started.elapsed());

    // Something listens and says nothing: the query waits its time, and
    // no longer.
    let mute = QueryPeer::bind(1).await;
    let started = Instant::now();
    let silent = soon(lookups.ask(mute.party_address(), None)).await;
    assert_eq!(silent, Err(QueryFailure::NoAnswer));
    let waited = started.elapsed();
    assert!(
        waited >= TIMEOUT && waited < 2 * TIMEOUT,
        "waited {waited:?}"
    );
    let counted = asker.engine.queries().counters();
    assert_eq!(
        (counted.sent, counted.answered, counted.unanswered),
        (3, 1, 2)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_request_is_padded_and_only_the_address_asked_may_answer() {
    let peer = QueryPeer::bind(1).await;
    // Another socket with the same key: what it sends is signed as well as
    // what the peer sends.
    let other = QueryPeer::bind(1).await;
    let asker = client(9);
    let mut lookups = asker.engine.queries().lookups();
    let (address, key) = (peer.party_address(), peer.public_key());
    let asking = tokio::spawn(async move { lookups.ask(address, Some(NamedKey::Key(key))).await });

    // The request is the protocol's: the magic, a token, and zeros up to
    // 512 bytes, so that no answer is longer than what was sent.
    let asked = peer.asked().await;
    assert_eq!(asked.datagram.len(), MIN_REQUEST_LEN);
    assert!(asked.datagram.starts_with(&REQUEST_MAGIC));
    assert!(
        asked.datagram[REQUEST_MAGIC.len() + asked.token.len()..]
            .iter()
            .all(|byte| *byte == 0)
    );

    // A well-signed answer with the right token from another address is
    // nobody's answer.
    other
        .send(
            &other.reply(asked.token, &info("Somebody Else", 9)),
            asked.from,
        )
        .await;
    // And so is an answer of the right address with another token.
    let mut wrong = asked.token;
    wrong[0] ^= 0xFF;
    peer.send(&peer.reply(wrong, &info("Another Query", 8)), asked.from)
        .await;
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert!(!asking.is_finished(), "an answer of nobody was taken");

    // The address asked answers.
    peer.answer(&asked, &info("Friday Night", 3)).await;
    let answer = soon(asking)
        .await
        .expect("the query ends")
        .expect("answered");
    assert_eq!(answer.name, "Friday Night");
    assert!(answer.verified);
    assert_eq!(answer.details.map(|told| told.users), Some(3));
    // A second answer finds nobody: the query is over.
    peer.answer(&asked, &info("Twice", 99)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_late_a_second_and_a_stale_answer_change_nothing() {
    let peer = QueryPeer::bind(1).await;
    let saver = client(9);
    let party = save(&saver, peer.party_address(), Some(peer.public_key())).await;
    let seen = record(&saver);
    let mut queries = saver.engine.queries();
    queries.set_watching(true);

    let users = |state: &QueryState| {
        state
            .parties
            .get(&party)
            .and_then(Reach::answer)
            .and_then(|answer| answer.details)
            .map(|told| told.users)
    };

    let first = peer.asked().await;
    peer.answer(&first, &info("Friday Night", 1)).await;
    soon(queries.wait_for(|state| users(state) == Some(1))).await;
    // The same query answered a second time.
    peer.answer(&first, &info("Friday Night", 50)).await;

    // The next query is answered after it gave up.
    let unanswered = queries.counters().unanswered;
    let second = peer.asked().await;
    until(|| queries.counters().unanswered > unanswered).await;
    peer.answer(&second, &info("Friday Night", 99)).await;

    // The one after it gets the answer to the first query again, and then
    // its own.
    let third = peer.asked().await;
    peer.send(
        &peer.reply(first.token, &info("Friday Night", 77)),
        third.from,
    )
    .await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(users(&queries.state()), Some(1));
    peer.answer(&third, &info("Friday Night", 2)).await;
    soon(queries.wait_for(|state| users(state) == Some(2))).await;

    // Whatever was shown in between was one of the two real answers.
    for state in seen.lock().expect("the states").iter() {
        assert!(
            matches!(users(state), None | Some(1 | 2)),
            "{:?} was shown",
            users(state)
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_name_no_server_has_and_a_reply_that_is_too_long_are_not_shown() {
    let peer = QueryPeer::bind(1).await;
    let asker = client(9);
    let (address, key) = (peer.party_address(), peer.public_key());

    // A name that would be drawn as something else than it is, signed by
    // the right key: the answer counts, the name is left out.
    let mut lookups = asker.engine.queries().lookups();
    let (to, with) = (address.clone(), key);
    let asking = tokio::spawn(async move { lookups.ask(to, Some(NamedKey::Key(with))).await });
    let asked = peer.asked().await;
    peer.answer(&asked, &info("Friday\u{202e}thgiN \u{200b}", 3))
        .await;
    let answer = soon(asking)
        .await
        .expect("the query ends")
        .expect("answered");
    assert_eq!(answer.name, "");
    assert_eq!(answer.details.map(|told| told.users), Some(3));

    // An answer of a later minor version may carry fields this version
    // does not know, under the signature. There is room for them up to the
    // bound, and what is read up to there is an answer.
    let later = |token: [u8; TOKEN_LEN], len: usize| {
        let mut told = info("Friday Night", 3);
        told.server_key = *peer.key.public_key().as_bytes();
        let mut signed = told.signed_bytes(token).expect("the name fits");
        let fields = signed.len() - SIGNATURE_LABEL.len() - 1 - TOKEN_LEN;
        let known = REPLY_MARKER.len() + TOKEN_LEN + fields + 64;
        // The fields of the later version: zeros, signed with the rest.
        signed.resize(signed.len() + (len - known), 0);
        let mut reply = REPLY_MARKER.to_vec();
        reply.extend_from_slice(&signed[SIGNATURE_LABEL.len() + 1..]);
        reply.extend_from_slice(&peer.key.sign(&signed).to_bytes());
        assert_eq!(reply.len(), len);
        reply
    };
    assert_eq!(QUERY_REPLY_BYTES, 2 * MAX_REPLY_LEN);
    let mut lookups = asker.engine.queries().lookups();
    let (to, with) = (address.clone(), key);
    let asking = tokio::spawn(async move { lookups.ask(to, Some(NamedKey::Key(with))).await });
    let asked = peer.asked().await;
    peer.send(&later(asked.token, QUERY_REPLY_BYTES), asked.from)
        .await;
    let answer = soon(asking)
        .await
        .expect("the query ends")
        .expect("an answer as long as the bound is read whole");
    assert_eq!(answer.name, "Friday Night");
    assert!(answer.verified);

    // One byte more is not read as an answer, although it is signed as
    // well as the one before: the rest of a longer datagram is never
    // looked at.
    let mut lookups = asker.engine.queries().lookups();
    let asking = tokio::spawn(async move { lookups.ask(address, Some(NamedKey::Key(key))).await });
    let asked = peer.asked().await;
    peer.send(&later(asked.token, QUERY_REPLY_BYTES + 1), asked.from)
        .await;
    let refused = soon(asking).await.expect("the query ends");
    assert!(refused.is_err(), "{refused:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_dialog_sends_no_more_queries_than_its_budget() {
    // Long enough that the three queries of the budget, which nobody
    // answers, are sent well within it on a busy machine.
    let window = Duration::from_secs(4);
    let asker = client_with(
        9,
        QueryPolicy {
            timeout: Duration::from_millis(150),
            lookups: 3,
            lookup_window: window,
            ..quick()
        },
    );
    let peer = QueryPeer::bind(1).await;
    let mut lookups = asker.engine.queries().lookups();
    let address = peer.party_address();
    // Before the first query can have been sent.
    let began = Instant::now();
    let asking = tokio::spawn(async move {
        for _ in 0..4 {
            let _ = lookups.ask(address.clone(), None).await;
        }
    });
    for _ in 0..3 {
        peer.asked().await;
    }
    // Three within the window.
    let three = began.elapsed();
    assert!(three < window, "three queries took {three:?}");
    // Another dialog has a budget of its own: it is asked while the
    // fourth query of the first still waits for the window.
    let mut other = asker.engine.queries().lookups();
    let address = peer.party_address();
    let other_asking = tokio::spawn(async move { other.ask(address, None).await });
    peer.asked().await;
    let other_asked = began.elapsed();
    assert!(
        other_asked < window,
        "the other dialog was asked after {other_asked:?}"
    );
    let _ = soon(other_asking).await;
    // The fourth waited until the first was a window old. The first was
    // sent after `began`, so the fourth cannot have arrived a window after
    // `began` unless it waited too little.
    peer.asked().await;
    let fourth = began.elapsed();
    assert!(fourth >= window, "the fourth query came after {fourth:?}");
    soon(asking).await.expect("the lookups end");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn no_more_queries_are_under_way_than_the_bound() {
    // Long enough that the first queries are all sent, on a busy machine,
    // before any of them gives up.
    let timeout = Duration::from_secs(2);
    let saver = client_with(9, QueryPolicy { timeout, ..quick() });
    // More silent parties than there are places.
    let parties = MAX_QUERIES_IN_FLIGHT + 4;
    let mut watchers = tokio::task::JoinSet::new();
    for seed in 0..parties {
        // A key of its own each: a pin belongs to one party.
        let peer = QueryPeer::bind(u8::try_from(20 + seed).expect("a few")).await;
        save(&saver, peer.party_address(), Some(peer.public_key())).await;
        watchers.spawn(async move {
            peer.asked_within(Duration::from_secs(8))
                .await
                .map(|_| Instant::now())
        });
    }
    // Before the first query can have been sent.
    let began = Instant::now();
    saver.engine.queries().set_watching(true);
    let mut arrived = Vec::new();
    while let Some(when) = soon(watchers.join_next()).await {
        arrived.push(when.expect("no panic").expect("every party is asked"));
    }
    arrived.sort();
    assert_eq!(arrived.len(), parties);
    // The first ones at once, as many as there are places, before any
    // place was given back; the rest when those gave up, which none did
    // before its time: a timeout after `began` at the earliest.
    let first = arrived[MAX_QUERIES_IN_FLIGHT - 1] - began;
    assert!(first < timeout, "the first queries took {first:?}");
    let next = arrived[MAX_QUERIES_IN_FLIGHT] - began;
    assert!(
        next >= timeout,
        "a ninth query was under way after {next:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_party_is_asked_once_a_period_and_a_silent_one_less_and_less_often() {
    let answering = Arc::new(QueryPeer::bind(1).await);
    let silent = QueryPeer::bind(2).await;
    let saver = client(9);
    save(
        &saver,
        answering.party_address(),
        Some(answering.public_key()),
    )
    .await;
    save(&saver, silent.party_address(), Some(silent.public_key())).await;

    // When the queries arrive, from a moment before the first can have
    // been sent: a test that notices a query late only finds it later.
    let began = Instant::now();
    let answers = {
        let peer = Arc::clone(&answering);
        tokio::spawn(async move {
            let mut arrived = Vec::new();
            for _ in 0..4 {
                let asked = peer.asked().await;
                arrived.push(began.elapsed());
                peer.answer(&asked, &info("Friday Night", 1)).await;
            }
            arrived
        })
    };
    let silence = tokio::spawn(async move {
        let mut arrived = Vec::new();
        for _ in 0..3 {
            silent.asked().await;
            arrived.push(began.elapsed());
        }
        arrived
    });
    saver.engine.queries().set_watching(true);
    let answers = soon(answers).await.expect("no panic");
    let silence = soon(silence).await.expect("no panic");

    // The party that answers: once a period, never sooner. The n-th
    // query comes n - 1 periods after the first at the earliest.
    for (n, at) in answers.iter().enumerate() {
        let periods = u32::try_from(n).expect("a few");
        assert!(
            *at >= PERIOD * periods,
            "query {} came after {at:?}: {answers:?}",
            n + 1
        );
    }
    // The silent one: a period after the first query gave up, then twice
    // as long after the second gave up. Without the backoff the third
    // would come a period sooner.
    let second = TIMEOUT + PERIOD;
    let third = second + TIMEOUT + 2 * PERIOD;
    assert!(
        silence[1] >= second && silence[2] >= third,
        "{silence:?}, not before {second:?} and {third:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn only_pinned_parties_are_asked_and_nothing_outlives_the_engine() {
    // A party whose key was accepted for one session only: no pin.
    let unpinned = QueryPeer::bind(1).await;
    let pinned = QueryPeer::bind(2).await;
    let saver = client(9);
    save(&saver, unpinned.party_address(), None).await;
    let party = save(&saver, pinned.party_address(), Some(pinned.public_key())).await;

    // An engine that is not told whether anybody looks asks nothing.
    assert!(pinned.asked_within(2 * PERIOD).await.is_none());
    assert_eq!(saver.engine.queries().counters().sent, 0);

    let mut queries = saver.engine.queries();
    queries.set_watching(true);
    let asked = pinned.asked().await;
    pinned.answer(&asked, &info("Friday Night", 4)).await;
    let state = soon(queries.wait_for(|state| state.parties.contains_key(&party))).await;
    // Nothing could be verified of the party without a pin: it is not
    // asked, and nothing is known of it.
    assert_eq!(state.parties.len(), 1);
    assert!(unpinned.asked_within(2 * PERIOD).await.is_none());

    // A party that leaves the list is not asked again, and nothing is
    // held of it.
    saver
        .store(move |store| store.remove_party(party))
        .await
        .expect("removed");
    soon(queries.wait_for(|state| state.parties.is_empty())).await;
    // The queries that were sent while the test looked elsewhere wait at
    // the peer; after those, none comes.
    pinned.drain().await;
    assert!(pinned.asked_within(2 * PERIOD).await.is_none());

    // The engine ends: so does everything it asked.
    save(&saver, pinned.party_address(), Some(pinned.public_key())).await;
    pinned.asked().await;
    drop(queries);
    drop(saver);
    pinned.drain().await;
    assert!(
        pinned.asked_within(3 * PERIOD).await.is_none(),
        "a query was sent after the engine ended"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_lookup_that_is_let_go_ends_and_frees_its_place() {
    let peer = Arc::new(QueryPeer::bind(1).await);
    let asker = client_with(
        9,
        QueryPolicy {
            // Long enough that a query that was not ended would still hold
            // its place at the end of the test.
            timeout: Duration::from_secs(30),
            ..quick()
        },
    );
    // More lookups than there are places, each let go while it waits for
    // its answer: a dialog that closed.
    for _ in 0..MAX_QUERIES_IN_FLIGHT + 2 {
        let mut lookups = asker.engine.queries().lookups();
        let address = peer.party_address();
        let asking = tokio::spawn(async move { lookups.ask(address, None).await });
        let asked = peer.asked().await;
        asking.abort();
        assert!(soon(asking).await.is_err(), "the lookup was let go");
        // The query ends a moment after its caller: once its port is free.
        soon(async {
            while UdpSocket::bind(asked.from).await.is_err() {
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
        })
        .await;
        // Its answer finds nobody.
        peer.answer(&asked, &info("Friday Night", 1)).await;
    }
    // Every place is free again: the next one is asked at once and
    // answered.
    let mut lookups = asker.engine.queries().lookups();
    let address = peer.party_address();
    let asking = tokio::spawn(async move { lookups.ask(address, None).await });
    let asked = peer.asked().await;
    peer.answer(&asked, &info("Friday Night", 1)).await;
    let answer = soon(asking)
        .await
        .expect("the query ends")
        .expect("answered");
    assert_eq!(answer.name, "Friday Night");
    let counted = asker.engine.queries().counters();
    assert_eq!(
        counted.answered, 1,
        "an answer to a lookup that was let go counted"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_name_is_resolved_and_the_party_behind_it_asked() {
    // The one name that resolves without asking anybody: this machine.
    let Some(local) = ("localhost", 0)
        .to_socket_addrs()
        .ok()
        .and_then(|mut found| found.next())
    else {
        // A machine that does not know itself by name has nothing to
        // resolve here.
        return;
    };
    let Ok(socket) = std::net::UdpSocket::bind((local.ip(), 0)) else {
        return;
    };
    let at = socket.local_addr().expect("the bound address");
    drop(socket);
    let peer = QueryPeer::bind_at(at, 1).await;
    let asker = client(9);
    let mut lookups = asker.engine.queries().lookups();
    let named =
        PartyAddress::new(Host::parse("localhost").expect("a host"), at.port()).expect("a port");
    let key = peer.public_key();
    let asking = tokio::spawn(async move { lookups.ask(named, Some(NamedKey::Key(key))).await });
    let asked = peer.asked().await;
    peer.answer(&asked, &info("Friday Night", 5)).await;
    let answer = soon(asking)
        .await
        .expect("the query ends")
        .expect("answered");
    assert_eq!(answer.name, "Friday Night");
    assert!(answer.verified);
}
