//! Which server key the client trusts, and what it pins
//! (`docs/rust-rewrite/04-connection-security.md` section 4).

mod support;

use core::time::Duration;
use std::sync::Arc;

use parties_core::{
    Connect, ConnectError, ConnectionState, Engine, HeadlessPlatform, NamedKey, ServerRef,
    SessionId,
};
use parties_identity::{JoinCode, KeyHash};
use parties_proto::codes::CloseCode;
use parties_proto::v2::authenticate::JoinCredential;
use parties_store::{Party, Store};
use parties_transport::handshake::client::ClientInfo;
use parties_transport::{ConnectionLost, Refusal, ServerConfig};
use support::{Client, TestServer, key, snapshot, soon};

async fn parties(client: &Client) -> Vec<Party> {
    client
        .store(|store| store.parties().expect("the list of parties"))
        .await
}

/// Connects and expects to be asked about the key.
async fn ask(client: &Client, server: ServerRef) -> Box<parties_core::TrustPrompt> {
    match soon(client.engine.connect(server))
        .await
        .expect("the server is reached")
    {
        Connect::TrustNeeded(prompt) => prompt,
        Connect::Connected(_) => panic!("an unknown key must not be trusted silently"),
    }
}

/// Connects and expects no question.
async fn connected(client: &Client, server: ServerRef) -> SessionId {
    match soon(client.engine.connect(server))
        .await
        .expect("the server admits the session")
    {
        Connect::Connected(session) => session,
        Connect::TrustNeeded(_) => panic!("the key is known"),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn first_contact_asks_then_pins() {
    let mut server = TestServer::start(1, snapshot("Night Shift"));
    let client = Client::new(9);

    let prompt = ask(&client, ServerRef::address(server.party_address())).await;
    assert_eq!(prompt.server_key(), &server.key);
    assert_eq!(prompt.fingerprint(), server.key.fingerprint());
    assert_eq!(
        prompt.words().to_string(),
        server.key.fingerprint().words().to_string()
    );
    assert_eq!(prompt.address(), &server.party_address());
    // Nothing is known, nothing is written and nobody signed in until the
    // user has decided.
    assert!(parties(&client).await.is_empty());
    assert!(server.no_peer());
    assert!(client.engine.sessions().is_empty());

    let session = soon(prompt.accept(true)).await.expect("the session");
    let peer = server.peer().await;
    assert_eq!(peer.hello.client_name, "parties-core tests");

    let state = client.state(session);
    assert_eq!(state.connection, ConnectionState::Connected);
    assert_eq!(state.server_key, server.key);
    assert_eq!(state.server_name(), "Night Shift");

    let list = parties(&client).await;
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].name, "Night Shift");
    assert_eq!(list[0].address, server.party_address());
    assert_eq!(list[0].pin.map(|pin| pin.key), Some(server.key));
    assert!(list[0].last_connected_at.is_some());
    assert_eq!(state.party, Some(list[0].id));

    // The next connect finds the pin and asks nobody.
    assert!(client.engine.disconnect(session).await);
    assert_eq!(
        peer.closed().await,
        ConnectionLost::ClosedByPeer(CloseCode::Normal)
    );
    connected(&client, ServerRef::party(list[0].id)).await;
    connected_twice_is_refused(&client, list[0].id).await;
}

async fn connected_twice_is_refused(client: &Client, party: parties_store::PartyId) {
    let again = soon(client.engine.connect(ServerRef::party(party))).await;
    assert!(matches!(again, Err(ConnectError::AlreadyConnected(_))));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rejected_key_leaves_nothing_behind() {
    let mut server = TestServer::start(1, snapshot("Night Shift"));
    let client = Client::new(9);

    let prompt = ask(&client, ServerRef::address(server.party_address())).await;
    prompt.reject();
    assert!(parties(&client).await.is_empty());
    assert!(client.engine.sessions().is_empty());

    // Dropping the prompt rejects too, and the next connect asks again.
    drop(ask(&client, ServerRef::address(server.party_address())).await);
    let prompt = ask(&client, ServerRef::address(server.party_address())).await;
    assert!(server.no_peer());
    prompt.reject();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_key_accepted_for_once_is_not_pinned() {
    let mut server = TestServer::start(1, snapshot("Night Shift"));
    let client = Client::new(9);

    let prompt = ask(&client, ServerRef::address(server.party_address())).await;
    let session = soon(prompt.accept(false)).await.expect("the session");
    server.peer().await;
    // The party is in the list, without a pin.
    let list = parties(&client).await;
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].pin, None);
    // The session itself holds the key for its reconnects.
    assert_eq!(client.state(session).server_key, server.key);

    client.engine.disconnect(session).await;
    let prompt = ask(&client, ServerRef::party(list[0].id)).await;
    let session = soon(prompt.accept(true)).await.expect("the session");
    assert_eq!(
        parties(&client).await[0].pin.map(|pin| pin.key),
        Some(server.key)
    );
    assert_eq!(client.state(session).party, Some(list[0].id));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_user_who_takes_longer_than_the_deadline_still_connects() {
    // Long enough for the second connection to sign in on a slow machine,
    // short enough to wait for in a test.
    let config = ServerConfig {
        auth_deadline: Duration::from_millis(1000),
        ..ServerConfig::default()
    };
    let mut server = TestServer::start_with(1, snapshot("Night Shift"), config);
    let client = Client::new(9);

    let prompt = ask(&client, ServerRef::address(server.party_address())).await;
    // The server gives up on the silent connection.
    assert_eq!(
        soon(prompt.expired()).await,
        ConnectionLost::ClosedByPeer(CloseCode::AuthTimeout)
    );
    // Accepting connects again, with the accepted key as the pin.
    let session = soon(prompt.accept(true)).await.expect("the session");
    // Kept: a peer that is dropped closes its connection, and the session
    // would be on its way out while it is looked at.
    let _peer = server.peer().await;
    assert_eq!(client.state(session).connection, ConnectionState::Connected);
    assert_eq!(
        parties(&client).await[0].pin.map(|pin| pin.key),
        Some(server.key)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_changed_key_is_refused() {
    let mut trusted = TestServer::start(1, snapshot("Night Shift"));
    let client = Client::new(9);
    let session = client.join(&trusted).await;
    trusted.peer().await;
    client.engine.disconnect(session).await;
    let party = parties(&client).await.remove(0);
    let pin = party.pin.expect("the link pinned the key");

    // Another server answers at the party's address, with another key.
    let mut impostor = TestServer::start(2, snapshot("Night Shift"));
    let address = impostor.party_address();
    client
        .store(move |store| store.set_party_address(party.id, &address))
        .await
        .expect("the address is free");

    let refused = soon(client.engine.connect(ServerRef::party(party.id))).await;
    let Err(ConnectError::KeyChanged(change)) = refused else {
        panic!("a changed key must be refused, not {refused:?}");
    };
    assert_eq!(change.pinned(), Some(trusted.key.fingerprint()));
    assert_eq!(change.presented(), impostor.key.fingerprint());
    assert_eq!(change.trusted, NamedKey::Key(trusted.key));
    assert_eq!(change.pinned_key(), Some(&trusted.key));
    assert_eq!(change.presented_key, impostor.key);
    assert_eq!(change.pinned_at, Some(pin.pinned_at));
    assert!(!change.came_with_the_code());
    assert_ne!(
        change.pinned_words().map(|words| words.to_string()),
        Some(change.presented_words().to_string())
    );

    // Nothing was sent to the impostor, the pin stands, there is no
    // session, and there is nothing here to accept the new key with.
    assert!(impostor.no_peer());
    assert_eq!(parties(&client).await[0].pin, Some(pin));
    assert!(client.engine.sessions().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_link_pins_without_asking_and_carries_its_code() {
    let mut server = TestServer::start(1, snapshot("Night Shift"));
    let client = Client::new(9);

    let link = server.link(Some("7KQ2M-9X01T"));
    let reference = ServerRef::link(&link)
        .expect("a link")
        .with_display_name("Mila");
    let session = connected(&client, reference).await;
    let peer = server.peer().await;

    let code = JoinCode::parse("7KQ2M-9X01T").expect("a join code");
    assert_eq!(
        peer.authenticate.join_credential,
        Some(JoinCredential::JoinCode(code.expose_compact().to_string()))
    );
    assert_eq!(peer.authenticate.display_name, "Mila");
    assert_eq!(
        parties(&client).await[0].pin.map(|pin| pin.key),
        Some(server.key)
    );
    assert_eq!(client.state(session).server_session_id, peer.session_id);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_link_to_another_key_than_the_server_has_is_refused() {
    let mut server = TestServer::start(1, snapshot("Night Shift"));
    let client = Client::new(9);

    // The link names the key of seed 3; the server holds the key of seed 1.
    let named = key(3).public_key();
    let reference = ServerRef::address(server.party_address()).with_server_key(named);
    let refused = soon(client.engine.connect(reference)).await;
    let Err(ConnectError::KeyChanged(change)) = refused else {
        panic!("the server does not hold the key of the link: {refused:?}");
    };
    assert_eq!(change.trusted, NamedKey::Key(named));
    assert_eq!(change.presented_key, server.key);
    assert_eq!(change.pinned_at, None);
    assert!(server.no_peer());
    assert!(parties(&client).await.is_empty());

    // The same for a key that is named by its hash, as a join code names
    // it: nothing is sent, and nothing is kept.
    let hash = KeyHash::of(&named);
    let reference = ServerRef::address(server.party_address()).with_key_hash(hash);
    let refused = soon(client.engine.connect(reference)).await;
    let Err(ConnectError::KeyChanged(change)) = refused else {
        panic!("the server's key does not have the hash: {refused:?}");
    };
    assert_eq!(change.trusted, NamedKey::Hash(hash));
    assert_eq!(change.pinned_key(), None);
    assert_eq!(change.presented_key, server.key);
    assert!(change.came_with_the_code());
    assert!(server.no_peer());
    assert!(parties(&client).await.is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_link_does_not_overrule_a_pin() {
    let mut server = TestServer::start(1, snapshot("Night Shift"));
    let client = Client::new(9);
    let session = client.join(&server).await;
    server.peer().await;
    client.engine.disconnect(session).await;

    let other = key(3).public_key();
    let reference = ServerRef::address(server.party_address()).with_server_key(other);
    let refused = soon(client.engine.connect(reference)).await;
    let Err(ConnectError::LinkContradictsPin { pinned, link }) = refused else {
        panic!("the pin on record stands: {refused:?}");
    };
    assert_eq!(pinned, server.key.fingerprint());
    assert_eq!(link, NamedKey::Key(other));
    assert!(server.no_peer());

    // Nor does a join code, which names the key by its hash.
    let reference = ServerRef::address(server.party_address()).with_key_hash(KeyHash::of(&other));
    let refused = soon(client.engine.connect(reference)).await;
    let Err(ConnectError::LinkContradictsPin { pinned, link }) = refused else {
        panic!("the pin on record stands: {refused:?}");
    };
    assert_eq!(pinned, server.key.fingerprint());
    assert_eq!(link, NamedKey::Hash(KeyHash::of(&other)));
    assert!(server.no_peer());
}

/// "Trust the new key": a join code the user pasted on purpose names
/// another key than the pin, and the user chose it. The pin gives way only
/// to a server that proves the named key, and only once it admitted the
/// session.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_code_the_user_trusts_over_the_pin_replaces_it_once_the_server_proves_its_key() {
    let mut server = TestServer::start(1, snapshot("Night Shift"));
    let client = Client::new(9);
    // The party at this address is pinned to a key the server no longer
    // holds: the key of seed 3.
    let address = server.party_address();
    let old = key(3).public_key();
    client
        .store(move |store| {
            let mut party = parties_store::NewParty::new(address, "Night Shift");
            party.server_key = Some(old);
            store
                .add_party(&party, parties_store::Timestamp::from_unix_millis(1))
                .expect("the party is added");
        })
        .await;
    let code = ServerRef::address(server.party_address()).with_key_hash(KeyHash::of(&server.key));

    // A plain code is refused: the record is not overruled.
    let refused = soon(client.engine.connect(code.clone())).await;
    assert!(
        matches!(refused, Err(ConnectError::LinkContradictsPin { .. })),
        "{refused:?}"
    );
    // The user's yes to a code whose key the server does not hold changes
    // nothing either: it is refused in the handshake, and the pin stays.
    let wrong = ServerRef::address(server.party_address())
        .with_key_hash(KeyHash::of(&key(4).public_key()))
        .replacing_pin();
    let refused = soon(client.engine.connect(wrong)).await;
    assert!(
        matches!(refused, Err(ConnectError::KeyChanged(_))),
        "{refused:?}"
    );
    assert_eq!(parties(&client).await[0].pin.map(|pin| pin.key), Some(old));
    assert!(server.no_peer());

    // The user's yes to the code of the server: it signs in, and the pin
    // is the key the server proved.
    let session = connected(&client, code.replacing_pin()).await;
    server.peer().await;
    assert_eq!(client.state(session).server_key, server.key);
    let list = parties(&client).await;
    assert_eq!(list.len(), 1, "the same party, not a second one");
    assert_eq!(list[0].pin.map(|pin| pin.key), Some(server.key));
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_server_that_moved_is_known_by_its_key() {
    let mut old = TestServer::start(1, snapshot("Night Shift"));
    let client = Client::new(9);
    let session = client.join(&old).await;
    old.peer().await;
    client.engine.disconnect(session).await;

    // The same key at a new address, typed by the user: no link, no pin
    // for that address.
    let mut moved = TestServer::start(1, snapshot("Night Shift"));
    assert_eq!(moved.key, old.key);
    let session = connected(&client, ServerRef::address(moved.party_address())).await;
    moved.peer().await;

    // Still one party, at its new address, with its pin.
    let list = parties(&client).await;
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].address, moved.party_address());
    assert_eq!(list[0].pin.map(|pin| pin.key), Some(moved.key));
    assert_eq!(client.state(session).party, Some(list[0].id));
}

/// A join code names the key by its hash. A party on record under a key
/// with that hash is that party, wherever the code says it is now: the pin
/// is held against the hash before anything goes on the wire.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_server_that_moved_is_known_by_the_hash_of_its_key() {
    let mut old = TestServer::start(1, snapshot("Night Shift"));
    let client = Client::new(9);
    let session = client.join(&old).await;
    old.peer().await;
    client.engine.disconnect(session).await;
    let pin = parties(&client).await[0].pin.expect("a pin");

    // The same key at a new address, in a join code.
    let mut moved = TestServer::start(1, snapshot("Night Shift"));
    assert_eq!(moved.key, old.key);
    let code = moved.link(None);
    assert_eq!(code.key_hash(), &KeyHash::of(&old.key));
    let reference = ServerRef::link(&code).expect("a code");
    let session = connected(&client, reference.clone()).await;
    moved.peer().await;

    // Still one party, at its new address, with the pin it had.
    let list = parties(&client).await;
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].address, moved.party_address());
    assert_eq!(list[0].pin, Some(pin));
    assert_eq!(client.state(session).party, Some(list[0].id));

    // The code again while the session lasts: the engine has this server
    // already, and says so without asking the network.
    let again = soon(client.engine.connect(reference)).await;
    assert!(
        matches!(again, Err(ConnectError::AlreadyConnected(id)) if id == session),
        "{again:?}"
    );
    assert!(moved.no_peer());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_sign_in_is_typed_and_leaves_no_party() {
    let mut server = TestServer::start(1, snapshot("Night Shift"));
    server.script(|script| script.refusal = Some(Refusal::JoinRequired));
    let client = Client::new(9);

    let link = server.link(None);
    let refused = soon(
        client
            .engine
            .connect(ServerRef::link(&link).expect("a link")),
    )
    .await;
    let Err(ConnectError::Refused {
        refusal,
        server: greeting,
    }) = refused
    else {
        panic!("the server refuses: {refused:?}");
    };
    assert_eq!(refusal, Refusal::JoinRequired);
    assert_eq!(greeting.server_key, server.key);
    assert_eq!(greeting.server_name, "Night Shift");
    assert!(parties(&client).await.is_empty());
    assert!(client.engine.sessions().is_empty());

    // With what was missing, the same reference connects.
    server.script(|script| script.refusal = None);
    let reference = ServerRef::address(server.party_address())
        .with_server_key(greeting.server_key)
        .with_join_code(JoinCode::parse("7KQ2M-9X01T").expect("a join code"));
    connected(&client, reference).await;
    assert!(server.peer().await.authenticate.join_credential.is_some());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn without_an_identity_nothing_is_sent() {
    let mut server = TestServer::start(1, snapshot("Night Shift"));
    let platform = HeadlessPlatform::in_memory(ClientInfo::default());
    let store = Store::open_in_memory().expect("a database in memory");
    let engine =
        Engine::with_config(Arc::new(platform), store, support::config()).expect("a runtime");

    let link = server.link(None);
    let refused = soon(engine.connect(ServerRef::link(&link).expect("a link"))).await;
    assert!(matches!(refused, Err(ConnectError::NoIdentity)));
    assert!(server.no_peer());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_party_that_is_not_in_the_list_cannot_be_connected() {
    let mut server = TestServer::start(1, snapshot("Night Shift"));
    let client = Client::new(9);
    let session = client.join(&server).await;
    server.peer().await;
    client.engine.disconnect(session).await;
    let party = parties(&client).await[0].id;
    assert!(
        client
            .store(move |store| store.remove_party(party))
            .await
            .expect("the party is removed")
    );

    let refused = soon(client.engine.connect(ServerRef::party(party))).await;
    assert!(matches!(refused, Err(ConnectError::UnknownParty)));
}
