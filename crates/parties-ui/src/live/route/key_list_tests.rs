//! The keys an identity has: which of them a party is still to be given,
//! and how one is removed.

use core::time::Duration;

use parties_core::ConnectionState;

use super::super::effect::{KeyOutcome, Outcome};
use super::super::project::project;
use super::super::source::{SessionKey, StoredKey};
use super::super::testing::{NOW, came, data, one_party};
use super::*;
use crate::model::{KeyLinkState, PartyLinkLine, ToastKind};

fn go(view: &mut ViewState, sources: &Sources, command: Command) -> Vec<Effect> {
    route(view, sources, command, NOW)
}

fn texts(view: &ViewState) -> Vec<(&str, ToastKind)> {
    view.toasts
        .iter()
        .map(|entry| (entry.toast.text.as_str(), entry.toast.kind.clone()))
        .collect()
}

/// A party that comes back by itself is told of the keys it does not hold
/// yet; an identity without a passkey or a hardware key has none to tell.
#[test]
fn a_party_that_is_back_is_given_the_keys_it_lacks() {
    let mut away = one_party();
    data(&mut away).connection = ConnectionState::Reconnecting {
        attempt: 1,
        retry_in: Duration::ZERO,
    };
    let mut back = one_party();
    let mut view = ViewState::new(true, "Mila");
    assert!(sessions_changed(&mut view, &away.sessions, &back, NOW).is_empty());

    let Some(identity) = &mut back.client.identity else {
        panic!("an identity");
    };
    identity.keys = vec![StoredKey {
        id: 2,
        kind: KeyKind::Passkey,
        label: "Passkey".to_owned(),
        added_at_ms: NOW,
        last_used_at_ms: None,
    }];
    assert_eq!(
        sessions_changed(&mut view, &away.sessions, &back, NOW),
        [Effect::LinkKeys {
            session: SessionKey(1)
        }]
    );
    // A party that was joined since the key was added is given it too.
    assert_eq!(
        sessions_changed(&mut view, &[], &back, NOW),
        [Effect::LinkKeys {
            session: SessionKey(1)
        }]
    );
    // Connected before and after: nothing is asked again.
    assert!(sessions_changed(&mut view, &back.sessions, &back, NOW).is_empty());
}

#[test]
fn a_key_is_removed_after_a_question() {
    let mut sources = one_party();
    let Some(identity) = &mut sources.client.identity else {
        panic!("an identity");
    };
    identity.keys = vec![
        StoredKey {
            id: 2,
            kind: KeyKind::Passkey,
            label: "Passkey".to_owned(),
            added_at_ms: NOW,
            last_used_at_ms: None,
        },
        StoredKey {
            id: 3,
            kind: KeyKind::HardwareKey,
            label: "Blue YubiKey".to_owned(),
            added_at_ms: NOW,
            last_used_at_ms: None,
        },
    ];
    let mut view = ViewState::new(true, "Mila");
    // A key the identity does not have.
    assert!(go(&mut view, &sources, Command::RemoveKey(9)).is_empty());
    assert_eq!(view.prompt, None);

    assert!(go(&mut view, &sources, Command::RemoveKey(3)).is_empty());
    let Some(Prompt::Confirm(confirm)) = view.prompt.clone() else {
        panic!("a question first");
    };
    assert_eq!(confirm.action, ConfirmAction::RemoveKey(3));
    assert_eq!(confirm.title, "Remove Blue YubiKey?");
    assert_eq!(
        confirm.body,
        "Your parties stop taking this key, and this device forgets it. The hardware key itself keeps what is on it."
    );
    assert_eq!(confirm.accept, "Remove");
    assert_eq!(
        go(&mut view, &sources, Command::AcceptPrompt),
        [Effect::RemoveKey { key: 3 }]
    );
    assert_eq!(view.prompt, None);

    // Its parties take their time: it is removed once, and the row waits.
    assert!(go(&mut view, &sources, Command::RemoveKey(3)).is_empty());
    assert_eq!(view.prompt, None);
    assert_eq!(project(&sources, &view, NOW).keys.removing, [3]);

    // The passkey stays with its provider, and the question says so.
    go(&mut view, &sources, Command::RemoveKey(2));
    let Some(Prompt::Confirm(confirm)) = view.prompt.take() else {
        panic!("a question first");
    };
    assert!(confirm.body.ends_with("delete it there too."));

    settle(&mut view, &sources, Outcome::KeyRemoved(2, Ok(())), NOW);
    settle(
        &mut view,
        &sources,
        Outcome::KeyRemoved(
            3,
            Err(
                "Connect to Cinema Sunday first: it takes this key, and has to be told to stop."
                    .to_owned(),
            ),
        ),
        NOW,
    );
    assert_eq!(
        texts(&view),
        [
            ("Key removed", ToastKind::Done),
            (
                "Connect to Cinema Sunday first: it takes this key, and has to be told to stop.",
                ToastKind::Failed
            ),
        ]
    );
}

/// A removal that ended, or never began, can be asked for again.
#[test]
fn a_key_that_stayed_can_be_removed_again() {
    let mut sources = one_party();
    let Some(identity) = &mut sources.client.identity else {
        panic!("an identity");
    };
    identity.keys = vec![StoredKey {
        id: 3,
        kind: KeyKind::HardwareKey,
        label: "Blue YubiKey".to_owned(),
        added_at_ms: NOW,
        last_used_at_ms: None,
    }];
    let mut view = ViewState::new(true, "Mila");
    let failed = |view: &mut ViewState, _: Vec<Effect>| {
        let removed = Outcome::KeyRemoved(3, Err("Not now.".to_owned()));
        settle(view, &sources, removed, NOW);
    };
    let never_began = |view: &mut ViewState, asked: Vec<Effect>| view.not_asked(&asked);
    for ends in [
        &failed as &dyn Fn(&mut ViewState, Vec<Effect>),
        &never_began,
    ] {
        go(&mut view, &sources, Command::RemoveKey(3));
        let asked = go(&mut view, &sources, Command::AcceptPrompt);
        assert_eq!(asked, [Effect::RemoveKey { key: 3 }]);
        ends(&mut view, asked);
        assert!(project(&sources, &view, NOW).keys.removing.is_empty());
    }
}

/// "Passkey added" opens as the key is stored, and says of each party when
/// it took the key; the news of another key changes nothing in it.
#[test]
fn passkey_added_follows_the_parties_that_take_the_key() {
    let sources = one_party();
    let mut view = ViewState::new(true, "Mila");
    let line = |state| {
        vec![PartyLinkLine {
            party: "Night Shift".to_owned(),
            state,
        }]
    };
    go(&mut view, &sources, Command::AddPasskey);
    go(&mut view, &sources, Command::KeyDialogAccept);
    let added = KeyOutcome::Added {
        key: 2,
        links: line(KeyLinkState::Linking),
    };
    came(&mut view, &sources, added);
    assert!(
        !view.asks_a_key(),
        "the key is stored: nothing is left to end"
    );
    let shown = |state| Some(KeyDialog::PasskeyLinked(line(state)));
    assert_eq!(view.key_dialog, shown(KeyLinkState::Linking));
    for (key, state, wanted) in [
        (3, KeyLinkState::Later, KeyLinkState::Linking),
        (2, KeyLinkState::Linked, KeyLinkState::Linked),
    ] {
        let links = line(state);
        settle(&mut view, &sources, Outcome::KeyLinks { key, links }, NOW);
        assert_eq!(view.key_dialog, shown(wanted));
    }
    // "Done", and the news of a party that was slow opens nothing.
    go(&mut view, &sources, Command::KeyDialogAccept);
    let links = line(KeyLinkState::Linked);
    settle(
        &mut view,
        &sources,
        Outcome::KeyLinks { key: 2, links },
        NOW,
    );
    assert_eq!(view.key_dialog, None);
}
