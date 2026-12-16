//! Joining with a join code and nothing else, against the real server
//! (`docs/rust-rewrite/13-profiles-access-and-hardware-keys.md` section 5,
//! `docs/rust-rewrite/07-server-management.md` section 2;
//! `docs/rust-rewrite/12-decisions.md`, D-34).
//!
//! A join code holds where the party is, the hash of the party's key and
//! the secret that admits its bearer. The engine is handed the code a
//! person was given, as text, and nothing besides: no address, no key to
//! compare. A server whose key has the hash is the party, and its whole
//! key is the pin from then on.
//! The first owner of a new server comes in the same way, with the code
//! the server prints at its first start.

mod support;

use parties_core::{Connect, ConnectError, NamedKey, ServerRef, SessionId};
use parties_identity::{JoinLink, KeyHash, SigningKey};
use parties_proto::v2;
use parties_transport::Refusal;
use support::real::RealServer;
use support::{Client, soon};

/// Connects with what a person was handed, in either spelling, and
/// returns what the engine made of it.
async fn join(client: &Client, handed: &str) -> Result<SessionId, ConnectError> {
    let code = JoinLink::read(handed).expect("a join code or its link");
    let reference = ServerRef::link(&code)
        .expect("a code")
        .with_display_name("Mila");
    // The secret is not in what a log would print.
    let printed = format!("{reference:?}");
    if let Some(secret) = code.join_code() {
        assert!(!printed.contains(secret.expose_compact().as_str()));
        assert!(!printed.contains(secret.expose().as_str()));
    }
    match soon(client.engine.connect(reference)).await? {
        Connect::Connected(session) => Ok(session),
        Connect::TrustNeeded(_) => panic!("a join code vouches for the key"),
    }
}

/// One figure of the server's metrics, by the start of its line.
fn metric(server: &RealServer, line: &str) -> u64 {
    server
        .server
        .metrics_text()
        .lines()
        .find_map(|found| found.strip_prefix(line))
        .unwrap_or_else(|| panic!("no metric {line}"))
        .trim()
        .parse()
        .expect("a number")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_first_join_code_alone_brings_its_bearer_in_as_the_owner_once() {
    let server = RealServer::start(200);
    let first = server.first_code();
    let code = first.to_code();

    // A code with a wrong secret is refused as any wrong join code is, and
    // leaves nothing behind.
    let stranger = Client::new(8);
    let wrong = JoinLink::new(
        first.host().clone(),
        first.port(),
        Some("00000-00000".parse().expect("a secret")),
        server.key.public_key(),
    )
    .expect("a code");
    assert!(matches!(
        join(&stranger, &wrong.to_code()).await,
        Err(ConnectError::Refused {
            refusal: Refusal::JoinRequired,
            ..
        })
    ));
    assert!(stranger.engine.sessions().is_empty());

    // The code as the server printed it, pasted from a message that broke
    // it over two lines and padded its end: its bearer is admitted, and
    // owns the server.
    let owner = Client::new(9);
    let pasted = format!("{}\r\n{}=\n", &code[..20], &code[20..]);
    let session = join(&owner, &pasted)
        .await
        .expect("the first join code admits");
    let state = owner.state(session);
    assert_ne!(state.user_id, 0);
    assert_eq!(state.owner_id, state.user_id, "the bearer owns the server");

    // The client database holds the party at the address of the code,
    // pinned to the whole key of the server the code named by its hash,
    // and no credential.
    let parties = owner
        .store(|store| store.parties())
        .await
        .expect("the list");
    assert_eq!(parties.len(), 1);
    assert_eq!(parties[0].address.to_string(), server.address.to_string());
    assert_eq!(
        parties[0].pin.map(|pin| pin.key),
        Some(server.key.public_key()),
        "the pin is the whole key"
    );

    // Used: the same code admits nobody else, in either spelling, and
    // nothing is left behind of the attempt.
    let second = Client::new(10);
    for spelling in [code.as_str(), first.to_uri().as_str()] {
        assert!(matches!(
            join(&second, spelling).await,
            Err(ConnectError::Refused {
                refusal: Refusal::JoinRequired,
                ..
            })
        ));
    }
    assert!(second.engine.sessions().is_empty());
    let parties = second
        .store(|store| store.parties().map(|parties| parties.len()))
        .await;
    assert_eq!(parties.ok(), Some(0), "a refused code leaves no party");

    // The owner comes back without the secret: the key is enough, and the
    // code that only says where the party is brings them there.
    assert!(owner.engine.disconnect(session).await);
    let bare = JoinLink::new(
        first.host().clone(),
        first.port(),
        None,
        server.key.public_key(),
    )
    .expect("a code");
    let back = join(&owner, &bare.to_code())
        .await
        .expect("a member needs no secret");
    let state = owner.state(back);
    assert_eq!(state.owner_id, state.user_id);

    drop(owner);
    drop(second);
    drop(stranger);
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_join_code_of_a_member_alone_brings_a_new_person_in() {
    let server = RealServer::start(201);
    let owner = Client::new(9);
    let session = join(&owner, &server.first_code().to_code())
        .await
        .expect("the owner is in");

    // What `CreateJoinCode` answers is the whole code: the address the
    // host configured, the port the server listens on, the hash of the
    // server's key and the secret.
    let created = soon(owner.engine.request(session, v2::CreateJoinCode::default()))
        .await
        .expect("a join code");
    let whole = JoinLink::parse_code(&created.code).expect("a whole join code");
    assert_eq!(whole.host().to_string(), server.address.ip().to_string());
    assert_eq!(whole.port(), server.address.port());
    assert_eq!(whole.key_hash(), &KeyHash::of(&server.key.public_key()));
    assert!(whole.join_code().is_some());
    assert_eq!(created.code, whole.to_code().as_str());

    // Handed over as it is: the new person types nothing else, and is not
    // asked about a key.
    let guest = Client::new(10);
    let joined = join(&guest, &whole.to_code())
        .await
        .expect("the code admits");
    let state = guest.state(joined);
    assert_ne!(state.user_id, 0);
    assert_ne!(state.owner_id, state.user_id);
    let parties = guest
        .store(|store| store.parties())
        .await
        .expect("the list");
    assert_eq!(
        parties[0].pin.map(|pin| pin.key),
        Some(server.key.public_key())
    );

    // Single use: the next person needs a code of their own.
    let late = Client::new(11);
    assert!(matches!(
        join(&late, &whole.to_code()).await,
        Err(ConnectError::Refused {
            refusal: Refusal::JoinRequired,
            ..
        })
    ));

    drop(owner);
    drop(guest);
    drop(late);
    server.shutdown().await;
}

/// The key a join code names by its hash is what the server at its
/// address must present. One whose key has another hash is refused inside
/// the TLS handshake: before the engine has sent a byte of its own, and
/// long before the secret. The error names the hash and the key that was
/// presented, and that the trusted one came with the code.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_code_whose_key_is_not_the_servers_is_refused_before_anything_is_sent() {
    let server = RealServer::start(202);
    let first = server.first_code();
    // The code someone tampered with, or a server that took the place of
    // the party at its address: the same address and secret, another key.
    let other_key = SigningKey::from_seed(&[77; 32]).public_key();
    assert_ne!(other_key, server.key.public_key());
    let forged = JoinLink::new(
        first.host().clone(),
        first.port(),
        first.join_code().cloned(),
        other_key,
    )
    .expect("a code");

    let client = Client::new(9);
    let refused = join(&client, &forged.to_code()).await;
    let Err(ConnectError::KeyChanged(change)) = refused else {
        panic!("a key mismatch, not {refused:?}");
    };
    assert_eq!(
        change.trusted,
        NamedKey::Hash(KeyHash::of(&other_key)),
        "the hash by which the code names its key"
    );
    assert_eq!(
        change.pinned_key(),
        None,
        "the client never held the key the code names"
    );
    assert_eq!((change.pinned(), change.pinned_words()), (None, None));
    assert_eq!(
        change.presented_key,
        server.key.public_key(),
        "the key of whoever answered"
    );
    assert!(
        change.came_with_the_code(),
        "the client had no pin of its own for this party"
    );
    assert_eq!(
        ConnectError::KeyChanged(change).to_string(),
        "the server presented another key than the trusted one"
    );

    // Nothing was sent: the server saw a connection that went away, at
    // most. It never read a login, let alone the secret: none was admitted
    // and none was refused ...
    for result in ["admitted", "auth_failed"] {
        assert_eq!(
            metric(
                &server,
                &format!("parties_handshakes_total{{result=\"{result}\"}}")
            ),
            0,
            "{result}"
        );
    }
    assert_eq!(metric(&server, "parties_sessions"), 0);
    // ... nothing was kept by the client ...
    assert!(client.engine.sessions().is_empty());
    let parties = client
        .store(|store| store.parties().map(|parties| parties.len()))
        .await;
    assert_eq!(parties.ok(), Some(0), "no party, and no pin");
    // ... and the secret is unspent: the true code still makes its bearer
    // the owner.
    let session = join(&client, &first.to_code())
        .await
        .expect("the true code admits");
    let state = client.state(session);
    assert_eq!(state.owner_id, state.user_id);

    // The whole key of the server the true code named is the pin now.
    let party = client
        .store(|store| store.parties())
        .await
        .expect("the list")
        .remove(0);
    let pin = party.pin.expect("the code pinned the key");
    assert_eq!(pin.key, server.key.public_key());

    // A code that names another key than the client has pinned for the
    // party at that address is refused too, before anything is asked of
    // the network: the record is not overruled by a code.
    assert!(client.engine.disconnect(session).await);
    let contradicted = soon(
        client
            .engine
            .connect(ServerRef::link(&forged).expect("a code")),
    )
    .await;
    let Err(ConnectError::LinkContradictsPin { pinned, link }) = contradicted else {
        panic!("the pin on record stands: {contradicted:?}");
    };
    assert_eq!(pinned, server.key.public_key().fingerprint());
    assert_eq!(link, NamedKey::Hash(KeyHash::of(&other_key)));

    drop(client);
    server.shutdown().await;
}

/// A server whose key has the hash of the code is pinned by its whole key.
/// When another key answers for the party later, that is a changed pin and
/// not a code that names another server: the error says since when the key
/// was trusted, and has both keys whole.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_server_joined_by_its_hash_is_pinned_by_its_whole_key() {
    let server = RealServer::start(203);
    let client = Client::new(9);
    let session = join(&client, &server.first_code().to_code())
        .await
        .expect("the code admits");
    assert_eq!(client.state(session).server_key, server.key.public_key());
    let party = client
        .store(|store| store.parties())
        .await
        .expect("the list")
        .remove(0);
    let pin = party.pin.expect("the code pinned the key");
    assert_eq!(pin.key, server.key.public_key(), "the whole key");
    assert!(client.engine.disconnect(session).await);

    // The code again, now that the party is on record: its hash names the
    // pinned key, and the member is back without a question.
    let bare = JoinLink::new(
        server.first_code().host().clone(),
        server.address.port(),
        None,
        server.key.public_key(),
    )
    .expect("a code");
    let back = join(&client, &bare.to_code())
        .await
        .expect("a member is back");
    assert!(client.engine.disconnect(back).await);
    let parties = client
        .store(|store| store.parties())
        .await
        .expect("the list");
    assert_eq!(parties.len(), 1, "the same party, not a second one");
    assert_eq!(parties[0].pin, Some(pin), "the pin is as it was");

    // Another server answers at the party's address, with another key.
    let impostor = RealServer::start(204);
    let address = parties_store::PartyAddress::new(
        parties_identity::Host::from_ip(impostor.address.ip()).expect("an address"),
        impostor.address.port(),
    )
    .expect("an address");
    client
        .store(move |store| store.set_party_address(party.id, &address))
        .await
        .expect("the address is free");
    let refused = soon(client.engine.connect(ServerRef::party(party.id))).await;
    let Err(ConnectError::KeyChanged(change)) = refused else {
        panic!("a changed key must be refused, not {refused:?}");
    };
    assert!(
        !change.came_with_the_code(),
        "the pin changed: no code is to blame"
    );
    assert_eq!(change.trusted, NamedKey::Key(server.key.public_key()));
    assert_eq!(change.pinned_key(), Some(&server.key.public_key()));
    assert_eq!(change.presented_key, impostor.key.public_key());
    assert_eq!(change.pinned_at, Some(pin.pinned_at));
    assert_ne!(
        change.pinned_words().map(|words| words.to_string()),
        Some(change.presented_words().to_string())
    );
    // Nothing was sent to the other server, and the pin stands.
    assert_eq!(metric(&impostor, "parties_sessions"), 0);
    for result in ["admitted", "auth_failed"] {
        assert_eq!(
            metric(
                &impostor,
                &format!("parties_handshakes_total{{result=\"{result}\"}}")
            ),
            0,
            "{result}"
        );
    }
    let parties = client
        .store(|store| store.parties())
        .await
        .expect("the list");
    assert_eq!(parties[0].pin, Some(pin));
    assert!(client.engine.sessions().is_empty());

    drop(client);
    impostor.shutdown().await;
    server.shutdown().await;
}
