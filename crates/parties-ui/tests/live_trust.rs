//! A party whose key changed, end to end against the real server in
//! process: the reconnect is refused, and a new join code from the owner,
//! pasted on purpose and confirmed, is the way back
//! (`docs/architecture/14-conflicts-review.md`, C-7).

#![cfg(feature = "live")]

mod live_support;

use live_support::Live;
use live_support::real::RealServer;
use parties_identity::KeyHash;
use parties_ui::Command;
use parties_ui::model::{TrustKind, View};

/// The key the only party of the list is pinned to.
async fn pin(live: &Live) -> Option<parties_identity::PublicKey> {
    live.store(|store| store.parties().expect("the list")[0].pin.map(|pin| pin.key))
        .await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_new_key_is_trusted_only_through_a_new_code_the_user_confirms() {
    let server = RealServer::start(1);
    let old_key = server.key.public_key();
    let live = Live::start().await;
    live.dispatch(Command::JoinWithCode);
    live.model
        .join_code_dialog_signal()
        .set(server.first_code());
    live.dispatch(Command::ContinueJoin);
    live.until("the party it owns", |state| {
        matches!(state.switcher.view, View::Party(_)) && state.party.owned
    })
    .await;
    assert_eq!(pin(&live).await, Some(old_key));

    // The server comes back at the same address with another key. The
    // reconnect is refused and says so; the pin stays.
    let server = server.restart_with_key(2).await;
    let new_key = server.key.public_key();
    let state = live
        .until("the key changed", |state| {
            matches!(
                state.trust.as_ref().map(|trust| &trust.kind),
                Some(TrustKind::KeyChanged { .. })
            )
        })
        .await;
    let Some(TrustKind::KeyChanged {
        known, presented, ..
    }) = state.trust.map(|trust| trust.kind)
    else {
        unreachable!()
    };
    assert_eq!(known, old_key.fingerprint().words().to_string());
    assert_eq!(presented, new_key.fingerprint().words().to_string());
    // There is no "trust it anyway".
    live.dispatch(Command::TrustParty(presented));
    live.settled().await;
    assert!(live.state().trust.is_some());
    live.dispatch(Command::CancelTrust);
    live.settled().await;
    assert_eq!(pin(&live).await, Some(old_key));

    // The owner's new join code, pasted on purpose: it names the new key,
    // and the user is asked, with both keys before them.
    let code = server.code_with(None).to_code().to_string();
    live.dispatch(Command::JoinWithCode);
    live.model.join_code_dialog_signal().set(code);
    live.dispatch(Command::ContinueJoin);
    let state = live
        .until("the question about the new key", |state| {
            matches!(
                state.trust.as_ref().map(|trust| &trust.kind),
                Some(TrustKind::NewKeyInCode { .. })
            )
        })
        .await;
    assert_eq!(
        state.trust.map(|trust| trust.kind),
        Some(TrustKind::NewKeyInCode {
            known: old_key.fingerprint().words().to_string(),
            named: KeyHash::of(&new_key).to_string(),
        })
    );
    // Nothing was trusted, and nobody signed in, before the answer.
    assert_eq!(pin(&live).await, Some(old_key));

    // Yes: the session comes, and the pin is the key the server proved.
    live.dispatch(Command::TrustParty(KeyHash::of(&new_key).to_string()));
    live.until("the party again", |state| {
        state.trust.is_none() && state.join.is_none() && state.party.owned
    })
    .await;
    live.settled().await;
    assert_eq!(pin(&live).await, Some(new_key));
    assert_eq!(
        live.store(|store| store.parties().expect("the list").len())
            .await,
        1,
        "the same party, not a second one"
    );

    server.shutdown().await;
}

/// The connect of a join that was given up is not ended: when the party lets
/// the user in, they are in it. The window stays where it is, and the party
/// stands in the list, connected, to be opened or left.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_party_that_let_the_user_in_after_they_gave_up_is_in_the_list() {
    let server = RealServer::start(1);
    let live = Live::start().await;
    live.dispatch(Command::JoinWithCode);
    live.model
        .join_code_dialog_signal()
        .set(server.first_code());
    live.dispatch(Command::ContinueJoin);
    live.dispatch(Command::CancelJoin);
    assert_eq!(live.state().join, None);
    let state = live
        .until("the party in the list", |state| {
            let mut parties = state.home.parties.iter();
            parties.any(|party| party.link.is_connected())
        })
        .await;
    assert_eq!(state.home.parties.len(), 1);
    live.settled().await;
    let state = live.state();
    assert_eq!((state.switcher.view, state.join), (View::Home, None));
    assert!(state.toasts.is_empty());

    server.shutdown().await;
}
