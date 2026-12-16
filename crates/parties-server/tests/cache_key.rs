//! The cache key of a server (`docs/rust-rewrite/06-server-design.md`
//! section 7.1, `docs/rust-rewrite/03-protocol-v2.md` section 5.3): made
//! once, kept in the database, given with the state snapshot of every
//! login that is accepted, and with nothing else. First against the world
//! alone, then against a server on the loopback interface.

mod common;
mod wire;

use core::time::Duration;
use std::sync::Arc;

use common::{Harness, OWNER_SEED, assemble};
use parties_proto::bytes::Bytes;
use parties_proto::limits::PICTURE_CACHE_KEY_LEN;
use parties_proto::query::QueryRequest;
use parties_proto::v2::{self, client_frame::Body};
use parties_server::outcome::{Admitted, Refused};
use parties_transport::handshake::client::{Authentication, Login, ServerCheck};
use parties_transport::handshake::server::AdmissionRequest;
use parties_transport::{Refusal, ServerTrust};
use wire::{TempDir, claim, code, sign_in, soon, start, test_limits};

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Whether `text` holds any eight bytes in a row of `key`, in one of the
/// forms a program prints bytes in: hexadecimal digits in either case,
/// the list of numbers `Debug` prints for a slice, or the escaped string
/// `Debug` prints for `Bytes`.
fn shows(text: &str, key: &[u8]) -> bool {
    let lower = text.to_lowercase();
    key.windows(8).any(|window| {
        let numbers: Vec<String> = window.iter().map(u8::to_string).collect();
        let escaped = format!("{:?}", Bytes::copy_from_slice(window));
        let escaped = escaped
            .strip_prefix("b\"")
            .and_then(|rest| rest.strip_suffix('"'))
            .expect("the form of Bytes");
        lower.contains(&hex(window)) || text.contains(&numbers.join(", ")) || text.contains(escaped)
    })
}

/// Whether `bytes` hold any eight bytes in a row of `key`.
fn holds(bytes: &[u8], key: &[u8]) -> bool {
    key.windows(8)
        .any(|part| bytes.windows(8).any(|window| window == part))
}

/// The key the database of a world holds.
fn stored(harness: &Harness) -> Vec<u8> {
    harness
        .world
        .storage()
        .picture_cache_key()
        .expect("the database is readable")
        .expect("a world has a cache key once it was opened")
        .expose()
        .to_vec()
}

/// One login, as the transport hands it over, straight to the world.
fn admit(harness: &mut Harness, seed: u8, name: &str) -> Result<Admitted, Box<Refused>> {
    let request = AdmissionRequest {
        remote_address: common::address(seed),
        user_key: common::public_key(seed),
        exporter: common::exporter(seed),
        hello: v2::Hello::default(),
        authenticate: v2::Authenticate {
            display_name: name.to_owned(),
            ..Default::default()
        },
        attempt: 1,
    };
    harness.world.admit(&request, harness.now).map_err(Box::new)
}

#[test]
fn what_looks_for_a_key_finds_one_in_every_form() {
    let key: Vec<u8> = (0..32_u8).map(|n| n.wrapping_mul(37) ^ 0x5C).collect();
    assert!(shows(&hex(&key), &key));
    assert!(shows(&hex(&key).to_uppercase(), &key));
    assert!(shows(&format!("{key:?}"), &key));
    assert!(shows(&format!("{:?}", Bytes::from(key.clone())), &key));
    assert!(holds(&key, &key));
    let other: Vec<u8> = key.iter().rev().copied().collect();
    assert!(!shows(&hex(&key), &other) && !holds(&key, &other));
}

#[test]
fn an_accepted_login_is_given_the_key_and_nothing_else_holds_it() {
    let mut harness = Harness::new();
    let key = stored(&harness);
    assert_eq!(key.len(), PICTURE_CACHE_KEY_LEN);
    assert!(key.iter().any(|byte| *byte != key[0]), "random bytes");

    // The owner signs in: the snapshot carries the key, in its first
    // frame and in no other.
    let admitted = admit(&mut harness, OWNER_SEED, "Owner").expect("the owner is admitted");
    let ready = assemble(&admitted.ready);
    assert_eq!(ready.picture_cache_key[..], key[..]);
    let frames = admitted.ready.frames();
    assert!(holds(&frames[0], &key));
    assert!(frames[1..].iter().all(|frame| !holds(frame, &key)));
    // The answer to the login itself does not, and nothing of what the
    // login caused does: neither as it is nor as a log line would print
    // it.
    assert!(!shows(&format!("{:?}", admitted.ok), &key));
    assert!(!shows(&format!("{admitted:?}"), &key));

    // A second session of the member is given the same key.
    let again = admit(&mut harness, OWNER_SEED, "Owner").expect("admitted again");
    assert_eq!(assemble(&again.ready).picture_cache_key[..], key[..]);

    // A stranger without a join code is refused, and is given nothing
    // that holds the key.
    let refused = admit(&mut harness, 5, "Stranger").expect_err("no join code");
    assert_eq!(refused.refusal, Refusal::JoinRequired);
    assert!(!shows(&format!("{refused:?}"), &key));

    // What an unauthenticated peer is told otherwise: the greeting and
    // the server query.
    assert!(!shows(&format!("{:?}", harness.world.hello_info()), &key));
    assert!(!shows(&format!("{:?}", harness.world.query_facts()), &key));
    // The snapshot the world gives out of a session that exists (for
    // checks and for tools) is without it, and so is everything the
    // world prints of what it remembers.
    let snapshot = harness
        .world
        .snapshot(admitted.session)
        .expect("the session exists");
    assert!(snapshot.picture_cache_key.is_empty());
    assert!(!shows(&format!("{snapshot:?}"), &key));
    assert!(!shows(&format!("{:?}", harness.world.durable()), &key));
    assert!(!shows(&format!("{:?}", harness.world.config()), &key));
}

#[test]
fn the_key_survives_restarts_and_changes_of_the_settings() {
    let mut harness = Harness::new();
    let key = stored(&harness);
    let owner = harness.join(OWNER_SEED, "Owner");

    // Every setting is written anew when one changes; the key is not one
    // of them and stays.
    let base_revision = harness.durable().settings.revision;
    harness.ok(
        owner,
        Body::UpdateServerSettings(v2::UpdateServerSettings {
            base_revision,
            name: Some("Another name".to_owned()),
            join_policy: Some(v2::JoinPolicy::Open as i32),
            ..Default::default()
        }),
    );
    assert_eq!(stored(&harness), key);
    harness.check();

    let mut harness = harness.restart();
    assert_eq!(stored(&harness), key);
    let admitted = admit(&mut harness, OWNER_SEED, "Owner").expect("the owner is admitted");
    assert_eq!(assemble(&admitted.ready).picture_cache_key[..], key[..]);
    // A member who joins after the restart is given the same key.
    let member = admit(&mut harness, 7, "Ada").expect("the policy is open");
    assert_eq!(assemble(&member.ready).picture_cache_key[..], key[..]);

    // And once more, with the clock set back: nothing makes a new one.
    let harness = harness.restart_at(common::T0);
    assert_eq!(stored(&harness), key);
}

#[test]
fn every_server_makes_a_key_of_its_own() {
    let keys: Vec<Vec<u8>> = (0..4).map(|_| stored(&Harness::new())).collect();
    for (at, key) in keys.iter().enumerate() {
        assert_eq!(key.len(), PICTURE_CACHE_KEY_LEN);
        for other in &keys[at + 1..] {
            assert_ne!(key, other);
            assert!(!holds(key, other));
        }
    }
}

#[test]
fn the_key_is_not_shown_by_what_holds_it() {
    let harness = Harness::new();
    let key = harness
        .world
        .storage()
        .picture_cache_key()
        .expect("readable")
        .expect("a key");
    assert_eq!(format!("{key:?}"), "PictureCacheKey(..)");
    assert!(!shows(&format!("{:?}", Some(&key)), key.expose()));
}

// ----------------------------------------------------------------------
// On the wire
// ----------------------------------------------------------------------

/// The reply to a server query, as bytes: the query is answered without
/// a connection and without encryption.
async fn query_reply(server: &wire::TestServer, token: [u8; 4]) -> Vec<u8> {
    let socket = tokio::net::UdpSocket::bind("127.0.0.1:0")
        .await
        .expect("a socket");
    socket
        .send_to(&QueryRequest { token }.encode(), server.address)
        .await
        .expect("sent");
    let mut buffer = [0_u8; 2048];
    let len = soon(socket.recv(&mut buffer)).await.expect("a reply");
    buffer[..len].to_vec()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn only_a_peer_that_signed_in_receives_the_key() {
    let dir = TempDir::new("cache-key");
    let server = start(dir.path(), test_limits());

    // Whoever signs in is given it: the owner, and a member who came with
    // a join code.
    let mut owner = claim(&server, 1).await;
    let key = owner.session.ready.picture_cache_key.to_vec();
    assert_eq!(key.len(), PICTURE_CACHE_KEY_LEN);
    assert!(key.iter().any(|byte| *byte != key[0]), "random bytes");
    let text = owner.create_code().await;
    let member = sign_in(&server, 2, Some(code(&text)))
        .await
        .expect("the code admits");
    assert_eq!(member.session.ready.picture_cache_key[..], key[..]);
    // The answer to the login is not where it is.
    assert!(!shows(&format!("{:?}", member.session.accepted), &key));

    // A peer that connects and greets is told who the server is, and
    // nothing of the key. One that then signs in without being a member
    // is refused, and what it is refused with holds nothing of it.
    let endpoint = wire::client_endpoint();
    let check = soon(endpoint.connect(
        server.address,
        &ServerTrust::pinned(server.key.public_key()),
    ))
    .await
    .expect("connected");
    let ServerCheck::Trusted(trusted) = check else {
        panic!("the key is pinned");
    };
    let greeted = soon(trusted.hello(&wire::client_info()))
        .await
        .expect("greeted");
    assert!(!shows(&format!("{:?}", greeted.server()), &key));
    let login = Login {
        display_name: "Stranger".to_owned(),
        ..Login::default()
    };
    match soon(greeted.authenticate(&wire::key(3), &login))
        .await
        .expect("an answer")
    {
        Authentication::Accepted(_) => panic!("a stranger without a join code is not admitted"),
        Authentication::Refused(refused) => {
            assert_eq!(refused.refusal, Refusal::JoinRequired);
            assert!(!shows(&format!("{:?}", refused.refusal), &key));
        }
    }

    // The server query is answered to anybody, in the clear: the reply
    // holds nothing of the key.
    for token in [[1, 2, 3, 4], [9; 4]] {
        let reply = query_reply(&server, token).await;
        assert!(reply.len() > 8, "a reply");
        assert!(!holds(&reply, &key));
    }
    // Nor do the numbers the operator reads.
    assert!(!shows(&server.server.metrics_text(), &key));

    // The key is the server's for as long as its database lives: after a
    // restart a member is given the same one.
    drop(owner);
    drop(member);
    let world = soon(server.server.shutdown()).await.expect("stopped");
    let identity = Arc::clone(&server.key);
    drop(world);
    let server = wire::restart(
        dir.path(),
        wire::open_world(dir.path(), &identity),
        identity,
        test_limits(),
        wire::transport(),
        None,
    );
    let owner = sign_in(&server, 1, None).await.expect("a member gets in");
    assert_eq!(owner.session.ready.picture_cache_key[..], key[..]);
    drop(owner);
    soon(server.server.shutdown()).await.expect("stopped");

    // Another server, with the same identity key even, has another.
    let other_dir = TempDir::new("cache-key-other");
    let other = start(other_dir.path(), test_limits());
    let other_owner = claim(&other, 1).await;
    let other_key = other_owner.session.ready.picture_cache_key.to_vec();
    assert_eq!(other_key.len(), PICTURE_CACHE_KEY_LEN);
    assert_ne!(other_key, key);
    drop(other_owner);
    tokio::time::sleep(Duration::from_millis(10)).await;
    soon(other.server.shutdown()).await.expect("stopped");
}
