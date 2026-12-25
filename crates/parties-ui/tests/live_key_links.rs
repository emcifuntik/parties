//! A key of the identity at a party that has not answered `LinkKey`: it may
//! hold the key, so "Remove" tells it to stop taking the key whatever
//! became of the answer
//! (`docs/architecture/13-profiles-access-and-hardware-keys.md`, section
//! 6.4).

#![cfg(feature = "live")]

mod live_support;

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use live_support::real::TempDir;
use live_support::{Live, POLL, Peer, STEP, Setup, TestServer, snapshot};
use parties_proto::codes::CloseCode;
use parties_proto::v2::client_frame::Body;
use parties_proto::v2::response::Payload;
use parties_proto::v2::{AccountKey, IdentityKey, ListKeysResult, StatusCode};
use parties_store::MemoryKeystore;
use parties_transport::Refusal;
use parties_ui::Command;
use parties_ui::live::LiveOptions;
use parties_ui::live::authenticator::FakeAuthenticator;
use parties_ui::model::{KeyDialog, View};

const PARTY: &str = "Night Shift";

/// Long enough for a removal that waits for nobody to tell the party.
const MEANWHILE: Duration = Duration::from_millis(300);

/// A client whose security key answers at once.
async fn client(setup: Setup) -> Live {
    Live::with(Setup {
        options: LiveOptions {
            authenticator: Some(Arc::new(FakeAuthenticator::new())),
            ..LiveOptions::default()
        },
        ..setup
    })
    .await
}

/// Adds a hardware key and leaves the step that names it.
async fn add_key(live: &Live) {
    live.dispatch(Command::AddHardwareKey);
    live.until("the name of the key", |state| {
        matches!(state.key_dialog, Some(KeyDialog::NameHardwareKey(_)))
    })
    .await;
    live.dispatch(Command::KeyDialogCancel);
}

/// "Remove" of the key that was added, confirmed.
fn remove_key(live: &Live) {
    let row = live.state().keys.keys[0].id;
    live.dispatch(Command::RemoveKey(row));
    live.dispatch(Command::AcceptPrompt);
}

async fn keys_on_record(live: &Live) -> usize {
    live.store(|store| store.keys().expect("the keys").len())
        .await
}

async fn is_linked(live: &Live) -> bool {
    live.store(|store| {
        let added = store.keys().expect("the keys")[1].id;
        !store.key_links(added).expect("the links").is_empty()
    })
    .await
}

fn says(live: &Live, text: &str) -> bool {
    live.state().toasts.iter().any(|toast| toast.text == text)
}

async fn until_said(live: &Live, text: &str) {
    live.until(text, |state| {
        state.toasts.iter().any(|toast| toast.text == text)
    })
    .await;
}

fn linking(body: Body) -> Option<IdentityKey> {
    match body {
        Body::LinkKey(link) => link.key,
        _ => None,
    }
}

fn unlinking(body: Body) -> Option<IdentityKey> {
    match body {
        Body::UnlinkKey(unlink) => unlink.key,
        _ => None,
    }
}

/// "Remove" while the party has not answered `LinkKey`: the party hears
/// nothing before it does, the row waits, and a second "Remove" is none.
async fn remove_key_before_the_answer(live: &Live, peer: &mut Peer) {
    remove_key(live);
    let row = live.state().keys.keys[0].id;
    live.until("the row that waits", |state| state.keys.removing == [row])
        .await;
    remove_key(live);
    let heard = tokio::time::timeout(MEANWHILE, peer.request()).await;
    assert!(heard.is_err(), "it was told too early: {heard:?}");
    let state = live.state();
    assert_eq!((state.prompt, state.toasts.len()), (None, 0));
    assert_eq!(keys_on_record(live).await, 2);
}

/// The party is told to stop taking `key`, and only then the key is gone.
async fn told_and_removed(live: &Live, peer: &mut Peer, key: &IdentityKey) {
    let (id, unlinked) = peer.expect(unlinking).await;
    assert_eq!(&unlinked, key);
    assert_eq!(keys_on_record(live).await, 2);
    assert!(!says(live, "Key removed"));
    peer.ok(id, None).await;
    until_said(live, "Key removed").await;
    live.settled().await;
    // Once: a second removal would find no such key.
    assert!(!says(live, "This key is not one of your keys any more."));
    assert!(live.state().keys.removing.is_empty());
    assert_eq!(keys_on_record(live).await, 1);
}

/// The user removes the key while the party thinks about `LinkKey`, and
/// the party takes it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_key_removed_while_a_party_answers_is_taken_back_there() {
    let mut server = TestServer::start(1, snapshot(PARTY));
    let live = client(Setup::default()).await;
    live.join(&server).await;
    let mut peer = server.peer().await;
    add_key(&live).await;
    let (link, key) = peer.expect(linking).await;
    remove_key_before_the_answer(&live, &mut peer).await;
    peer.ok(link, None).await;
    told_and_removed(&live, &mut peer, &key).await;
}

/// The same for a party that is given the key as it connects.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_key_removed_while_a_party_that_came_later_answers_is_taken_back_there() {
    let mut server = TestServer::start(1, snapshot(PARTY));
    let live = client(Setup::default()).await;
    add_key(&live).await;
    live.settled().await;
    live.join(&server).await;
    let mut peer = server.peer().await;
    let (link, key) = peer.expect(linking).await;
    remove_key_before_the_answer(&live, &mut peer).await;
    peer.ok(link, None).await;
    told_and_removed(&live, &mut peer, &key).await;
}

/// The answer to the first `LinkKey` is lost with the connection, and the
/// second one is refused: that says nothing about the first, so the party
/// is told all the same.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_party_that_refused_the_key_after_a_lost_answer_is_told() {
    let mut server = TestServer::start(1, snapshot(PARTY));
    let live = client(Setup::default()).await;
    live.join(&server).await;
    let mut peer = server.peer().await;
    add_key(&live).await;
    let (_, key) = peer.expect(linking).await;
    peer.close(CloseCode::ServerShutdown);
    let mut peer = server.peer().await;
    let (again, _) = peer.expect(linking).await;
    peer.refuse(again, StatusCode::LimitExceeded).await;
    live.settled().await;
    remove_key(&live);
    told_and_removed(&live, &mut peer, &key).await;
}

/// The party took the key and the connection broke before it said so. The
/// key is not removed while the party is away; when it is back it is asked
/// again, and what it says of an account that has the key is looked up.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_party_that_was_lost_before_it_answered_is_told_as_well() {
    let mut server = TestServer::start(1, snapshot(PARTY));
    let live = client(Setup::default()).await;
    live.join(&server).await;
    let mut peer = server.peer().await;
    add_key(&live).await;
    let (_, key) = peer.expect(linking).await;
    server.script(|script| script.refusal = Some(Refusal::ServerFull));
    peer.close(CloseCode::ServerShutdown);
    live.until("the banner", |state| state.reconnecting.is_some())
        .await;
    live.settled().await;
    assert!(!is_linked(&live).await, "nobody knows");
    remove_key(&live);
    let first = "Connect to Night Shift first: it takes this key, and has to be told to stop.";
    until_said(&live, first).await;
    assert_eq!(keys_on_record(&live).await, 2);

    server.script(|script| script.refusal = None);
    let mut peer = server.peer().await;
    let (again, asked) = peer.expect(linking).await;
    assert_eq!(asked, key);
    peer.refuse(again, StatusCode::Conflict).await;
    let (list, ()) = peer
        .expect(|body| matches!(body, Body::ListKeys(_)).then_some(()))
        .await;
    let held = AccountKey {
        key: Some(key.clone()),
        ..AccountKey::default()
    };
    let keys = Payload::ListKeys(ListKeysResult { keys: vec![held] });
    peer.ok(list, Some(keys)).await;
    let deadline = tokio::time::Instant::now() + STEP;
    while !is_linked(&live).await {
        assert!(tokio::time::Instant::now() < deadline, "never linked");
        tokio::time::sleep(POLL).await;
    }
    remove_key(&live);
    told_and_removed(&live, &mut peer, &key).await;
}

/// The files of the database as they are now: what is left on the disk
/// when the client ends in this moment.
fn copy_database(from: &Path, to: &Path) {
    for suffix in ["", "-wal"] {
        let with_suffix = |path: &Path| {
            let mut name = path.as_os_str().to_owned();
            name.push(suffix);
            name
        };
        std::fs::copy(with_suffix(from), with_suffix(to)).expect("a file of the database");
    }
}

/// The client ends while the party answers. The next run cannot ask the
/// party again, because the hardware key is not at hand, and still tells it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_client_that_ended_before_the_answer_tells_the_party_in_the_next_run() {
    let mut server = TestServer::start(1, snapshot(PARTY));
    let files = TempDir::new("key-links");
    let keystore = Arc::new(MemoryKeystore::new());
    let (before, after) = (files.file("before.db"), files.file("after.db"));
    let live = client(Setup {
        device: Some((before.clone(), Arc::clone(&keystore))),
        ..Setup::default()
    })
    .await;
    live.join(&server).await;
    let mut peer = server.peer().await;
    add_key(&live).await;
    let (link, key) = peer.expect(linking).await;
    copy_database(&before, &after);
    // The first run is let go; what it still learns is not in the copy.
    peer.refuse(link, StatusCode::Internal).await;
    live.settled().await;
    live.core.stop().await;
    keystore.forget_held();

    let live = client(Setup {
        identity: None,
        device: Some((after, keystore)),
        ..Setup::default()
    })
    .await;
    let party = live.state().home.parties[0].id;
    live.dispatch(Command::ShowView(View::Party(party)));
    live.until("the party", |state| {
        state.home.parties[0].link.is_connected()
    })
    .await;
    let mut peer = server.peer().await;
    remove_key(&live);
    told_and_removed(&live, &mut peer, &key).await;
    live.core.stop().await;
}

/// A party that refused the key holds nothing: "Remove" tells nobody.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_party_that_refused_the_key_is_not_told() {
    let mut server = TestServer::start(1, snapshot(PARTY));
    let live = client(Setup::default()).await;
    live.join(&server).await;
    let mut peer = server.peer().await;
    add_key(&live).await;
    let (link, _) = peer.expect(linking).await;
    peer.refuse(link, StatusCode::LimitExceeded).await;
    live.settled().await;
    remove_key(&live);
    until_said(&live, "Key removed").await;
    assert_eq!(keys_on_record(&live).await, 1);
}

/// Another account has the key: this one does not, and is not told either.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_key_of_another_account_is_not_linked() {
    let mut server = TestServer::start(1, snapshot(PARTY));
    let live = client(Setup::default()).await;
    live.join(&server).await;
    let mut peer = server.peer().await;
    add_key(&live).await;
    let (link, _) = peer.expect(linking).await;
    peer.refuse(link, StatusCode::Conflict).await;
    let (list, ()) = peer
        .expect(|body| matches!(body, Body::ListKeys(_)).then_some(()))
        .await;
    let keys = Payload::ListKeys(ListKeysResult::default());
    peer.ok(list, Some(keys)).await;
    live.settled().await;
    assert!(!is_linked(&live).await);
    remove_key(&live);
    until_said(&live, "Key removed").await;
}
