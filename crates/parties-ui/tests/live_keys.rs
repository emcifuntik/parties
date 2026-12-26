//! Passkeys and hardware keys, end to end: the window, the driver, the
//! client database, the keystore and the real server in process, with an
//! authenticator that answers in memory
//! ([`FakeAuthenticator`](parties_ui::live::authenticator::FakeAuthenticator)).
//! Nothing here asks the system: no dialog opens and no key is touched
//! (`docs/architecture/13-profiles-access-and-hardware-keys.md`, sections
//! 6.7 and 7).

#![cfg(feature = "live")]

mod live_support;

use std::sync::Arc;

use live_support::real::RealServer;
use live_support::{Live, POLL, STEP, Setup};
use parties_identity::{PhraseV2, PublicKey, SigningKey, passkey};
use parties_store::{
    IdentitySecret, KeyHome as StoredHome, MemoryKeystore, NewKey, Store, Timestamp,
};
use parties_ui::Command;
use parties_ui::live::LiveOptions;
use parties_ui::live::authenticator::{
    AskCredential, Attachment, AuthenticatorError, FakeAuthenticator, FakeCall,
};
use parties_ui::model::{
    ConfirmAction, KeyDialog, KeyFault, KeyHome, KeyKind, KeyLinkState, KeyStorage, KeyTask,
    Onboarding, PartyLinkLine, Prompt, RestoreMethod, SettingsPage, ToastKind, View,
};

/// The id and the seed of the first credential a [`FakeAuthenticator`]
/// makes.
const FIRST_MADE: ([u8; 4], u8) = ([0xC0, 1, 1, 1], 0x81);

fn options(fake: &FakeAuthenticator) -> LiveOptions {
    LiveOptions {
        authenticator: Some(Arc::new(fake.clone())),
        ..LiveOptions::default()
    }
}

/// A client on its first run, with `fake` as the passkeys and the
/// security keys of its system.
async fn first_run(fake: &FakeAuthenticator) -> Live {
    Live::with(Setup {
        identity: None,
        options: options(fake),
        ..Setup::default()
    })
    .await
}

/// A client with the identity of a key on this device.
async fn with_device_key(fake: &FakeAuthenticator) -> Live {
    Live::with(Setup {
        options: options(fake),
        ..Setup::default()
    })
    .await
}

/// The identity a credential of `seed` holds.
fn identity_of(seed: u8) -> (PhraseV2, SigningKey) {
    passkey::unlock(FakeAuthenticator::output_of(seed).expose(), None).expect("nothing to match")
}

/// A fingerprint as Settings shows it.
fn shown(key: &PublicKey) -> String {
    key.fingerprint().as_bytes()[..8]
        .iter()
        .map(|byte| format!("{byte:02X}"))
        .collect::<Vec<_>>()
        .join(":")
}

/// The database of a client that made its identity in an earlier run: the
/// record of the key is there, and this run's keystore has nothing.
fn kept_elsewhere(
    kind: KeyKind,
    id: &'static [u8],
    seed: u8,
) -> Box<dyn FnOnce(&mut Store) + Send> {
    Box::new(move |store| {
        let secret = IdentitySecret::from_phrase(identity_of(seed).0);
        let earlier = MemoryKeystore::new();
        let new = match kind {
            KeyKind::Passkey => NewKey::Passkey {
                secret: &secret,
                credential_id: id,
                label: "Passkey",
            },
            KeyKind::HardwareKey => NewKey::HardwareKey {
                secret: &secret,
                credential_id: id,
                label: "Hardware key",
            },
        };
        store
            .add_key(
                &earlier,
                new,
                Timestamp::from_unix_millis(1_760_000_000_000),
            )
            .expect("the key is on record");
        let mut account = store.account_settings().expect("the settings");
        account.display_name = "Mila".to_owned();
        store.set_account_settings(&account).expect("a name");
    })
}

/// Types the name and makes the identity where `home` says.
fn create(live: &Live, home: KeyHome) {
    live.model.onboarding_name_signal().set("Mila".to_owned());
    live.dispatch(Command::SetKeyHome(home));
    live.dispatch(Command::CreateIdentity);
}

/// Waits until the identity that was made is entered, through the card
/// of its recovery phrase when one comes (a key in a passkey has one, a
/// key on a hardware key none). Answers with the state and the words the
/// card showed.
async fn entered(live: &Live) -> (parties_ui::model::ShellState, Option<Vec<String>>) {
    let state = live
        .until("the identity", |state| {
            state.onboarding.is_none() || matches!(state.onboarding, Some(Onboarding::Backup(_)))
        })
        .await;
    let Some(Onboarding::Backup(backup)) = &state.onboarding else {
        return (state, None);
    };
    let words = backup.words.clone();
    assert!(backup.in_passkey, "only a key in a passkey gets here");
    live.dispatch(Command::SetPhraseWritten(true));
    live.dispatch(Command::FinishBackup);
    let state = live
        .until("the identity entered", |state| state.onboarding.is_none())
        .await;
    (state, Some(words.into_inner()))
}

/// Comes into a new server as its owner, with its first join code.
async fn claim(live: &Live, server: &RealServer) {
    let address = server.address.to_string();
    live.dispatch(Command::JoinWithCode);
    live.model
        .join_code_dialog_signal()
        .set(server.first_code());
    live.dispatch(Command::ContinueJoin);
    live.until("the party it owns", |state| {
        matches!(state.switcher.view, View::Party(_)) && state.party.owned && state.join.is_none()
    })
    .await;
    // The party of this server, and not the one the window was on before.
    let deadline = tokio::time::Instant::now() + STEP;
    while !live
        .reader
        .engine()
        .sessions
        .iter()
        .any(|session| session.address.to_string() == address && session.connection.is_connected())
    {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the party never connected"
        );
        tokio::time::sleep(POLL).await;
    }
    live.until("the party it owns", |state| state.party.owned)
        .await;
}

/// Pastes a join code of `server` that admits nobody new.
fn present_plain_code(live: &Live, server: &RealServer) {
    live.dispatch(Command::JoinWithCode);
    live.model
        .join_code_dialog_signal()
        .set(server.code_with(None).to_code().to_string());
    live.dispatch(Command::ContinueJoin);
}

/// A new device that has nothing but the passkey of `fake`.
async fn device_with_the_passkey(fake: &FakeAuthenticator) -> Live {
    let device = first_run(fake).await;
    device.dispatch(Command::ShowRestore);
    device.dispatch(Command::SetRestoreMethod(RestoreMethod::Passkey));
    device.dispatch(Command::RestoreIdentity);
    device
        .until("the identity restored", |state| state.onboarding.is_none())
        .await;
    device
}

async fn problem(live: &Live) -> parties_ui::model::KeyProblem {
    let state = live
        .until("what went wrong with the key", |state| {
            matches!(state.key_dialog, Some(KeyDialog::Problem(_)))
        })
        .await;
    let Some(KeyDialog::Problem(problem)) = state.key_dialog else {
        unreachable!();
    };
    problem
}

async fn stored_keys(live: &Live) -> Vec<parties_store::IdentityKey> {
    live.store(|store| store.keys().expect("the keys")).await
}

/// How many sessions of the client are connected right now.
fn connected(live: &Live) -> usize {
    live.reader
        .engine()
        .sessions
        .iter()
        .filter(|session| session.connection.is_connected())
        .count()
}

/// Waits until the client has `wanted` connected sessions.
async fn until_connected(live: &Live, wanted: usize) {
    let deadline = tokio::time::Instant::now() + STEP;
    while connected(live) != wanted {
        assert!(
            tokio::time::Instant::now() < deadline,
            "never {wanted} connected sessions"
        );
        tokio::time::sleep(POLL).await;
    }
}

// --- The first run ---

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_passkey_identity_is_made_kept_and_has_its_recovery_phrase() {
    let fake = FakeAuthenticator::new();
    let live = first_run(&fake).await;
    create(&live, KeyHome::Passkey);
    let (state, written) = entered(&live).await;
    assert_eq!(state.key_dialog, None);
    assert_eq!(state.switcher.view, View::Home);
    assert_eq!(state.me.name, "Mila");

    // The system was asked twice: to make the credential, on whatever the
    // user chooses, and for its secret.
    let (id, seed) = FIRST_MADE;
    let calls = fake.calls();
    let [FakeCall::Make(made), FakeCall::Ask(asked)] = calls.as_slice() else {
        panic!("two requests, not {calls:?}");
    };
    assert_eq!(made.attachment, Attachment::Any);
    assert_eq!(made.user_name, "Mila");
    assert!(made.exclude.is_empty());
    assert_eq!(
        *asked,
        AskCredential {
            attachment: Attachment::Any,
            credential: Some(id.to_vec()),
        }
    );

    // The identity is the one the secret of the credential leads to.
    let (phrase, key) = identity_of(seed);
    assert_eq!(state.home.identity.fingerprint, shown(&key.public_key()));
    assert_eq!(state.home.identity.key, KeyStorage::Passkey);
    let keys = stored_keys(&live).await;
    assert_eq!(keys.len(), 1);
    assert!(keys[0].primary);
    assert_eq!(keys[0].home, StoredHome::Passkey);
    assert_eq!(keys[0].credential_id.as_deref(), Some(id.as_slice()));
    assert_eq!(keys[0].label, "Passkey");
    assert_eq!(keys[0].public_key, key.public_key().as_bytes());
    // "Your keys" lists it.
    assert_eq!(state.keys.keys.len(), 1);
    assert_eq!(
        (state.keys.keys[0].kind, state.keys.keys[0].name.as_str()),
        (KeyKind::Passkey, "Passkey")
    );

    // Its recovery phrase was shown to be written down as the identity
    // was made, from what the passkey had just given (doc 13, 7.2).
    let written = written.expect("the card of the recovery phrase came");
    assert_eq!(written.join(" "), phrase.expose().as_str());

    // "Show recovery phrase" asks the passkey again before it shows the
    // same words: never from the copy on this device alone.
    live.dispatch(Command::ShowRecoveryPhrase);
    let state = live
        .until("the recovery phrase", |state| {
            matches!(state.key_dialog, Some(KeyDialog::RecoveryPhrase(_)))
        })
        .await;
    let Some(KeyDialog::RecoveryPhrase(words)) = state.key_dialog else {
        panic!("the dialog of the phrase is open");
    };
    assert_eq!(words, written);
    assert_eq!(
        fake.calls().get(2),
        Some(&FakeCall::Ask(AskCredential {
            attachment: Attachment::Any,
            credential: Some(id.to_vec()),
        }))
    );
    live.dispatch(Command::KeyDialogAccept);

    // A passkey that does not answer shows no words.
    fake.fail_next_ask(AuthenticatorError::Cancelled);
    live.dispatch(Command::ShowRecoveryPhrase);
    let state = live
        .until("the cancel", |state| {
            state
                .toasts
                .iter()
                .any(|toast| toast.text == "Cancelled. The recovery phrase was not shown.")
        })
        .await;
    assert_eq!(state.key_dialog, None);
    assert_eq!(fake.calls().len(), 4);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_hardware_key_identity_is_made_signs_in_and_has_no_recovery_phrase() {
    let fake = FakeAuthenticator::new();
    let live = first_run(&fake).await;
    create(&live, KeyHome::HardwareKey);
    let (state, written) = entered(&live).await;
    // A key on a hardware key has no phrase to write down (doc 13, 6.7).
    assert_eq!(written, None);
    let (id, seed) = FIRST_MADE;
    let calls = fake.calls();
    let [FakeCall::Make(made), FakeCall::Ask(asked)] = calls.as_slice() else {
        panic!("two requests, not {calls:?}");
    };
    // Only a key apart from the device is asked.
    assert_eq!(made.attachment, Attachment::CrossPlatform);
    assert_eq!(
        *asked,
        AskCredential {
            attachment: Attachment::CrossPlatform,
            credential: Some(id.to_vec()),
        }
    );
    let key = identity_of(seed).1.public_key();
    assert_eq!(state.home.identity.fingerprint, shown(&key));
    assert_eq!(state.home.identity.key, KeyStorage::HardwareKey);
    let keys = stored_keys(&live).await;
    assert_eq!(keys.len(), 1);
    assert_eq!(keys[0].home, StoredHome::HardwareKey);
    assert_eq!(keys[0].label, "Hardware key");
    assert_eq!(keys[0].public_key, key.as_bytes());

    // The key signs in, to more than one party, without one more touch.
    let first = RealServer::start(1);
    let second = RealServer::start(2);
    claim(&live, &first).await;
    claim(&live, &second).await;
    assert_eq!(connected(&live), 2);
    assert_eq!(fake.calls().len(), 2);

    // There is no recovery phrase, and the window says why.
    live.dispatch(Command::ShowRecoveryPhrase);
    let wanted = "A key on a hardware key has no recovery phrase. Add a second key as a spare.";
    let state = live
        .until("that there is no phrase", |state| {
            state.toasts.iter().any(|toast| toast.text == wanted)
        })
        .await;
    assert_eq!(state.key_dialog, None);
    first.shutdown().await;
    second.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn without_the_systems_passkeys_the_window_says_so() {
    let live = Live::with(Setup {
        identity: None,
        ..Setup::default()
    })
    .await;
    create(&live, KeyHome::Passkey);
    let said = problem(&live).await;
    assert_eq!(
        (said.fault, said.kind, said.task),
        (KeyFault::Unavailable, KeyKind::Passkey, KeyTask::Create)
    );
    assert_eq!(said.title(), "Passkeys are not available here");
    assert!(stored_keys(&live).await.is_empty());
    // "Keep it on this device" is the way on.
    live.dispatch(Command::KeyDialogAlternative);
    live.dispatch(Command::CreateIdentity);
    live.until("the recovery phrase of a key on this device", |state| {
        matches!(state.onboarding, Some(Onboarding::Backup(_)))
    })
    .await;
}

/// Every failure of the system has its dialog, and none leaves a key or a
/// name behind.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn every_failure_is_shown_and_nothing_is_kept() {
    let failures = [
        (AuthenticatorError::Unavailable, KeyFault::Unavailable),
        (
            AuthenticatorError::TooOld { version: 2 },
            KeyFault::TooOld { version: 2 },
        ),
        (AuthenticatorError::NoPrf, KeyFault::NoPrf),
        (AuthenticatorError::Unsupported, KeyFault::Unsupported),
        (
            AuthenticatorError::NoAuthenticator,
            KeyFault::NoAuthenticator,
        ),
        (AuthenticatorError::NoCredential, KeyFault::NoCredential),
        (AuthenticatorError::Exists, KeyFault::AlreadyAdded),
        (AuthenticatorError::Full, KeyFault::Full),
        (AuthenticatorError::Timeout, KeyFault::Timeout),
        (AuthenticatorError::PinInvalid, KeyFault::PinInvalid),
        (AuthenticatorError::PinBlocked, KeyFault::PinBlocked),
        (
            AuthenticatorError::Failed { code: 0x8009_0027 },
            KeyFault::Failed { code: 0x8009_0027 },
        ),
    ];
    for (home, kind) in [
        (KeyHome::Passkey, KeyKind::Passkey),
        (KeyHome::HardwareKey, KeyKind::HardwareKey),
    ] {
        for (error, fault) in failures {
            let fake = FakeAuthenticator::new();
            fake.fail_next(error);
            let live = first_run(&fake).await;
            create(&live, home);
            let said = problem(&live).await;
            assert_eq!(
                (said.fault, said.kind, said.task),
                (fault, kind, KeyTask::Create)
            );
            live.settled().await;
            let state = live.state();
            assert!(matches!(state.onboarding, Some(Onboarding::Create(_))));
            assert!(state.toasts.is_empty(), "{error:?}");
            assert!(stored_keys(&live).await.is_empty(), "{error:?}");
            assert!(fake.credential_ids().is_empty(), "{error:?}");
        }
    }

    // "Try again" after a failure asks again, and this time it works.
    let fake = FakeAuthenticator::new();
    fake.fail_next(AuthenticatorError::NoAuthenticator);
    let live = first_run(&fake).await;
    create(&live, KeyHome::HardwareKey);
    assert_eq!(problem(&live).await.title(), "No security key found");
    live.dispatch(Command::KeyDialogAccept);
    let state = live
        .until("the identity", |state| state.onboarding.is_none())
        .await;
    assert_eq!(state.key_dialog, None);
    assert_eq!(stored_keys(&live).await.len(), 1);
}

/// The second dialog of a new credential was closed or ran out of time:
/// the credential exists, and the next try reads it instead of making one
/// more. A credential that cannot give a secret is not tried again.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_credential_that_was_made_and_not_read_is_read_at_the_next_try() {
    let fake = FakeAuthenticator::new();
    fake.fail_next_ask(AuthenticatorError::Timeout);
    let live = first_run(&fake).await;
    create(&live, KeyHome::Passkey);
    assert_eq!(problem(&live).await.fault, KeyFault::Timeout);
    assert_eq!(fake.credential_ids().len(), 1);
    assert!(stored_keys(&live).await.is_empty());

    live.dispatch(Command::KeyDialogAccept);
    entered(&live).await;
    let calls = fake.calls();
    assert!(
        matches!(
            calls.as_slice(),
            [FakeCall::Make(_), FakeCall::Ask(_), FakeCall::Ask(_)]
        ),
        "{calls:?}"
    );
    assert_eq!(fake.credential_ids().len(), 1);
    assert_eq!(
        stored_keys(&live).await[0].credential_id.as_deref(),
        Some(FIRST_MADE.0.as_slice())
    );

    // A provider without the PRF: the credential is made, and cannot hold
    // the key. The window says which of the two it is.
    let fake = FakeAuthenticator::new();
    fake.set_no_prf(true);
    let live = first_run(&fake).await;
    create(&live, KeyHome::Passkey);
    let said = problem(&live).await;
    assert_eq!(said.fault, KeyFault::NoPrf);
    assert_eq!(said.title(), "This passkey cannot hold your key");
    assert_eq!(
        said.line(),
        "Its provider does not support the PRF extension yet."
    );
    assert!(stored_keys(&live).await.is_empty());
    // Another provider, chosen at the next try, is asked for a new one.
    fake.set_no_prf(false);
    live.dispatch(Command::KeyDialogAccept);
    entered(&live).await;
    let makes = fake
        .calls()
        .iter()
        .filter(|call| matches!(call, FakeCall::Make(_)))
        .count();
    assert_eq!(makes, 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_cancel_ends_the_request_and_keeps_nothing() {
    // The system's dialog is open and nobody answers it: "Cancel" in the
    // window ends it, and says nothing more.
    let fake = FakeAuthenticator::new();
    fake.set_waits(true);
    let live = first_run(&fake).await;
    create(&live, KeyHome::Passkey);
    let deadline = tokio::time::Instant::now() + STEP;
    while !fake.is_waiting() {
        assert!(tokio::time::Instant::now() < deadline, "nothing was asked");
        tokio::time::sleep(POLL).await;
    }
    assert!(matches!(
        live.state().key_dialog,
        Some(KeyDialog::Waiting(_))
    ));
    live.dispatch(Command::KeyDialogCancel);
    live.settled().await;
    let state = live.state();
    assert_eq!(state.key_dialog, None);
    assert!(state.toasts.is_empty());
    assert!(matches!(state.onboarding, Some(Onboarding::Create(_))));
    assert_eq!(fake.calls().last(), Some(&FakeCall::Cancel));
    assert!(stored_keys(&live).await.is_empty());

    // The user closed the system's dialog: a notice says what was not
    // done.
    fake.set_waits(false);
    fake.fail_next(AuthenticatorError::Cancelled);
    live.dispatch(Command::CreateIdentity);
    let state = live
        .until("that it was cancelled", |state| !state.toasts.is_empty())
        .await;
    assert_eq!(state.key_dialog, None);
    assert_eq!(
        (state.toasts[0].text.as_str(), &state.toasts[0].kind),
        ("Cancelled. No identity was made.", &ToastKind::Failed)
    );
    assert!(stored_keys(&live).await.is_empty());
}

// --- The next start ---

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_start_asks_the_hardware_key_once_and_then_signs_in_everywhere() {
    let fake = FakeAuthenticator::new().with_credential(b"yubi", 7, true);
    let live = Live::with(Setup {
        identity: None,
        prepare: kept_elsewhere(KeyKind::HardwareKey, b"yubi", 7),
        options: options(&fake),
        ..Setup::default()
    })
    .await;
    // The window opens on the step that asks for the key, and asks the
    // system for nothing by itself.
    let state = live.state();
    let Some(Onboarding::Restore(step)) = &state.onboarding else {
        panic!("the unlock step, not {:?}", state.onboarding);
    };
    assert_eq!(step.kept, Some(KeyKind::HardwareKey));
    assert_eq!(step.title(), "Unlock with your hardware key");
    assert_eq!(step.methods(), [RestoreMethod::HardwareKey]);
    assert_eq!(step.accept(), "Unlock");
    assert!(fake.calls().is_empty());

    // "Unlock".
    live.dispatch(Command::RestoreIdentity);
    let state = live
        .until("the key unlocked", |state| state.onboarding.is_none())
        .await;
    assert_eq!(state.key_dialog, None);
    assert_eq!(
        fake.calls(),
        [FakeCall::Ask(AskCredential {
            attachment: Attachment::CrossPlatform,
            credential: Some(b"yubi".to_vec()),
        })]
    );

    // Two parties, and no further touch of the key.
    let first = RealServer::start(1);
    let second = RealServer::start(2);
    claim(&live, &first).await;
    claim(&live, &second).await;
    assert_eq!(connected(&live), 2);
    assert_eq!(fake.calls().len(), 1);
    first.shutdown().await;
    second.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_hardware_key_of_another_identity_unlocks_nothing() {
    // The credential on record answers with another secret than the one
    // the identity was made from.
    let fake = FakeAuthenticator::new().with_credential(b"yubi", 8, true);
    let live = Live::with(Setup {
        identity: None,
        prepare: kept_elsewhere(KeyKind::HardwareKey, b"yubi", 7),
        options: options(&fake),
        ..Setup::default()
    })
    .await;
    live.dispatch(Command::RestoreIdentity);
    let said = problem(&live).await;
    assert_eq!(
        (said.fault, said.kind, said.task),
        (KeyFault::WrongKey, KeyKind::HardwareKey, KeyTask::Unlock)
    );
    assert_eq!(said.title(), "That is another identity");
    live.settled().await;
    assert!(live.state().onboarding.is_some());

    // No key answered at all.
    live.dispatch(Command::KeyDialogAlternative);
    fake.fail_next(AuthenticatorError::NoAuthenticator);
    live.dispatch(Command::RestoreIdentity);
    assert_eq!(problem(&live).await.title(), "No security key found");
    live.dispatch(Command::KeyDialogAlternative);

    // The right key, and the identity is in use.
    fake.delete(b"yubi");
    let fake = fake.with_credential(b"yubi", 7, true);
    live.dispatch(Command::RestoreIdentity);
    live.until("the key unlocked", |state| state.onboarding.is_none())
        .await;
    assert_eq!(fake.calls().len(), 3);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_passkey_identity_is_unlocked_once_by_its_passkey_or_by_its_phrase() {
    for by_phrase in [false, true] {
        let fake = FakeAuthenticator::new().with_credential(b"hello", 5, false);
        let live = Live::with(Setup {
            identity: None,
            prepare: kept_elsewhere(KeyKind::Passkey, b"hello", 5),
            options: options(&fake),
            ..Setup::default()
        })
        .await;
        let state = live.state();
        let Some(Onboarding::Restore(step)) = &state.onboarding else {
            panic!("the unlock step, not {:?}", state.onboarding);
        };
        assert_eq!(step.kept, Some(KeyKind::Passkey));
        assert_eq!(step.title(), "Unlock with your passkey");
        assert_eq!(
            step.methods(),
            [RestoreMethod::Passkey, RestoreMethod::Phrase]
        );

        if by_phrase {
            live.dispatch(Command::SetRestoreMethod(RestoreMethod::Phrase));
            live.model
                .onboarding_phrase_signal()
                .set(identity_of(5).0.expose().as_str().to_owned());
        }
        live.dispatch(Command::RestoreIdentity);
        live.until("the key unlocked", |state| state.onboarding.is_none())
            .await;
        assert_eq!(fake.calls().len(), usize::from(!by_phrase));

        // The key is in the keystore now: it signs in with nothing more
        // asked of the system. Its phrase is shown once the passkey was
        // asked once more.
        let server = RealServer::start(1);
        claim(&live, &server).await;
        assert_eq!(fake.calls().len(), usize::from(!by_phrase));
        live.dispatch(Command::ShowRecoveryPhrase);
        let state = live
            .until("the recovery phrase", |state| {
                matches!(state.key_dialog, Some(KeyDialog::RecoveryPhrase(_)))
            })
            .await;
        let Some(KeyDialog::RecoveryPhrase(words)) = state.key_dialog else {
            panic!("the dialog of the phrase is open");
        };
        assert_eq!(words.join(" "), identity_of(5).0.expose().as_str());
        assert_eq!(fake.calls().len(), usize::from(!by_phrase) + 1);
        server.shutdown().await;
    }
}

// --- "I already have a key" ---

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_new_device_takes_the_identity_from_a_passkey_or_a_hardware_key() {
    let cases = [
        (RestoreMethod::Passkey, KeyKind::Passkey, false),
        (RestoreMethod::HardwareKey, KeyKind::HardwareKey, true),
    ];
    for (method, kind, roaming) in cases {
        let fake = FakeAuthenticator::new();
        let live = first_run(&fake).await;
        live.dispatch(Command::ShowRestore);
        live.dispatch(Command::SetRestoreMethod(method));

        // Nothing of this app is on what answered.
        live.dispatch(Command::RestoreIdentity);
        let said = problem(&live).await;
        assert_eq!(
            (said.fault, said.kind, said.task),
            (KeyFault::NoCredential, kind, KeyTask::Restore)
        );
        assert!(stored_keys(&live).await.is_empty());

        // The credential the identity was made with, on its provider or
        // its key: whichever the user picks in the system's dialog.
        let fake = fake.with_credential(b"kept", 3, roaming);
        live.dispatch(Command::KeyDialogAccept);
        let state = live
            .until("the identity restored", |state| state.onboarding.is_none())
            .await;
        assert_eq!(state.key_dialog, None);
        let key = identity_of(3).1.public_key();
        assert_eq!(state.home.identity.fingerprint, shown(&key));
        let keys = stored_keys(&live).await;
        assert_eq!(keys.len(), 1);
        assert!(keys[0].primary);
        assert_eq!(keys[0].credential_id.as_deref(), Some(b"kept".as_slice()));
        assert_eq!(
            keys[0].home,
            if roaming {
                StoredHome::HardwareKey
            } else {
                StoredHome::Passkey
            }
        );
        // No credential is named: the user chooses.
        assert_eq!(
            fake.calls().last(),
            Some(&FakeCall::Ask(AskCredential {
                attachment: if roaming {
                    Attachment::CrossPlatform
                } else {
                    Attachment::Any
                },
                credential: None,
            }))
        );
    }
}

// --- "Your keys" ---

/// The parties "Passkey added" lists, once each took the key or is left for later.
async fn links_shown(live: &Live) -> Vec<PartyLinkLine> {
    let answered = |line: &PartyLinkLine| line.state != KeyLinkState::Linking;
    let state = live
        .until("where the passkey is linked", |state| {
            matches!(&state.key_dialog, Some(KeyDialog::PasskeyLinked(links)) if links.iter().all(answered))
        })
        .await;
    match state.key_dialog {
        Some(KeyDialog::PasskeyLinked(links)) => links,
        other => panic!("the dialog was closed: {other:?}"),
    }
}

/// A passkey is added to an identity that has a party: the party takes
/// the key at once, another device signs in with nothing but the passkey,
/// and after "Remove" the party takes it no longer.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_passkey_is_added_linked_used_on_another_device_and_removed() {
    let server = RealServer::start(1);
    let fake = FakeAuthenticator::new();
    let mila = with_device_key(&fake).await;
    claim(&mila, &server).await;

    mila.dispatch(Command::ShowView(View::Settings));
    mila.dispatch(Command::ShowSettingsPage(SettingsPage::Keys));
    mila.dispatch(Command::AddPasskey);
    assert_eq!(mila.state().key_dialog, Some(KeyDialog::PasskeyIntro));
    mila.dispatch(Command::KeyDialogAccept);
    let links = links_shown(&mila).await;
    assert_eq!(links.len(), 1);
    assert_eq!(links[0].state, KeyLinkState::Linked);
    mila.dispatch(Command::KeyDialogAccept);
    mila.settled().await;

    // It is a second key: the identity and its fingerprint stay.
    let keys = stored_keys(&mila).await;
    assert_eq!(keys.len(), 2);
    assert!(keys[0].primary && keys[0].home == StoredHome::Device);
    let added = keys[1].clone();
    assert_eq!(added.home, StoredHome::Passkey);
    assert_eq!(
        added.public_key,
        identity_of(FIRST_MADE.1).1.public_key().as_bytes()
    );
    let links = mila
        .store(move |store| store.key_links(added.id).expect("the links"))
        .await;
    assert_eq!(links.len(), 1);
    let state = mila.state();
    assert_eq!(state.keys.keys.len(), 1);
    assert_eq!(state.keys.keys[0].kind, KeyKind::Passkey);
    let row = state.keys.keys[0].id;

    // One more on the same provider is refused by it.
    mila.dispatch(Command::AddPasskey);
    mila.dispatch(Command::KeyDialogAccept);
    let said = problem(&mila).await;
    assert_eq!(said.fault, KeyFault::AlreadyAdded);
    assert_eq!(said.title(), "Already one of your keys");
    mila.dispatch(Command::KeyDialogAlternative);
    assert_eq!(stored_keys(&mila).await.len(), 2);

    // Another device: the passkey is all it has, and the party knows the
    // account behind it. No join code that admits is needed.
    let laptop = device_with_the_passkey(&fake).await;
    present_plain_code(&laptop, &server);
    laptop
        .until("the party of the same account", |state| {
            matches!(state.switcher.view, View::Party(_)) && state.party.owned
        })
        .await;

    // "Remove", after the question.
    mila.dispatch(Command::RemoveKey(row));
    let Some(Prompt::Confirm(confirm)) = mila.state().prompt else {
        panic!("a question first");
    };
    assert_eq!(confirm.action, ConfirmAction::RemoveKey(row));
    mila.dispatch(Command::AcceptPrompt);
    let state = mila
        .until("that the key is removed", |state| {
            state.toasts.iter().any(|toast| toast.text == "Key removed")
        })
        .await;
    assert!(state.keys.keys.is_empty());
    assert_eq!(stored_keys(&mila).await.len(), 1);

    // The party takes the passkey no longer: a third device that has it
    // is a stranger.
    let stranger = device_with_the_passkey(&fake).await;
    present_plain_code(&stranger, &server);
    let state = stranger
        .until("that a code is needed", |state| {
            state
                .join
                .as_ref()
                .is_some_and(|dialog| dialog.error.is_some())
        })
        .await;
    assert_eq!(
        state.join.and_then(|dialog| dialog.error).as_deref(),
        Some("This party needs a join code that admits you.")
    );
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_hardware_key_is_added_named_listed_and_removed() {
    let fake = FakeAuthenticator::new();
    let live = with_device_key(&fake).await;
    live.dispatch(Command::AddHardwareKey);
    let state = live
        .until("the name of the key", |state| {
            matches!(state.key_dialog, Some(KeyDialog::NameHardwareKey(_)))
        })
        .await;
    // It is stored before it is named: closing the step loses nothing.
    assert_eq!(state.keys.keys.len(), 1);
    assert_eq!(state.keys.keys[0].name, "Hardware key");
    let calls = fake.calls();
    let [FakeCall::Make(made), FakeCall::Ask(_)] = calls.as_slice() else {
        panic!("two requests, not {calls:?}");
    };
    assert_eq!(made.attachment, Attachment::CrossPlatform);
    assert_eq!(made.user_name, "Mila");

    live.model
        .key_dialog_text_signal()
        .set("Blue YubiKey".to_owned());
    live.dispatch(Command::KeyDialogAccept);
    let state = live
        .until("that the key is added", |state| {
            state
                .toasts
                .iter()
                .any(|toast| toast.text == "Hardware key added")
        })
        .await;
    assert_eq!(state.key_dialog, None);
    assert_eq!(
        (state.keys.keys[0].kind, state.keys.keys[0].name.as_str()),
        (KeyKind::HardwareKey, "Blue YubiKey")
    );
    let keys = stored_keys(&live).await;
    assert_eq!(keys.len(), 2);
    assert_eq!(keys[1].home, StoredHome::HardwareKey);
    assert_eq!(keys[1].label, "Blue YubiKey");
    // The identity still has its key on this device.
    assert_eq!(live.state().home.identity.key, KeyStorage::Device);

    // The same key again: it holds a credential of this identity.
    live.dispatch(Command::AddHardwareKey);
    let said = problem(&live).await;
    assert_eq!(
        (said.fault, said.kind, said.task),
        (KeyFault::AlreadyAdded, KeyKind::HardwareKey, KeyTask::Add)
    );
    let calls = fake.calls();
    let Some(FakeCall::Make(again)) = calls.last() else {
        panic!("a request to make one, not {calls:?}");
    };
    assert_eq!(again.exclude, [FIRST_MADE.0.to_vec()]);
    assert_eq!(stored_keys(&live).await.len(), 2);
    live.dispatch(Command::KeyDialogAlternative);

    // No party holds it: "Remove" has nobody to tell.
    let row = live.state().keys.keys[0].id;
    live.dispatch(Command::RemoveKey(row));
    live.dispatch(Command::AcceptPrompt);
    let state = live
        .until("that the key is removed", |state| {
            state.toasts.iter().any(|toast| toast.text == "Key removed")
        })
        .await;
    assert!(state.keys.keys.is_empty());
    assert_eq!(stored_keys(&live).await.len(), 1);
}

/// The key an identity signs in with is not removed by its row.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_key_that_signs_in_is_not_removed() {
    let fake = FakeAuthenticator::new();
    let live = first_run(&fake).await;
    create(&live, KeyHome::Passkey);
    let (state, _) = entered(&live).await;
    let row = state.keys.keys[0].id;
    live.dispatch(Command::RemoveKey(row));
    live.dispatch(Command::AcceptPrompt);
    let state = live
        .until("why it stays", |state| !state.toasts.is_empty())
        .await;
    assert_eq!(state.toasts[0].kind, ToastKind::Failed);
    assert_eq!(
        state.toasts[0].text,
        "This is your only key: it cannot be removed. \"Use another identity\" removes the identity."
    );
    assert_eq!(stored_keys(&live).await.len(), 1);

    // With a second key it is still the one this device signs in with.
    live.dispatch(Command::AddHardwareKey);
    live.until("the name of the key", |state| {
        matches!(state.key_dialog, Some(KeyDialog::NameHardwareKey(_)))
    })
    .await;
    live.dispatch(Command::KeyDialogCancel);
    assert_eq!(live.state().keys.keys.len(), 2);
    live.dispatch(Command::RemoveKey(row));
    live.dispatch(Command::AcceptPrompt);
    let wanted = "This is the key you sign in with on this device: it cannot be removed here.";
    live.until("why it stays", |state| {
        state.toasts.iter().any(|toast| toast.text == wanted)
    })
    .await;
    assert_eq!(stored_keys(&live).await.len(), 2);
}

/// A key that was added while a party was away is linked when the user
/// comes to a party; a party that holds a key and is away keeps the key
/// from being removed.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_party_that_is_away_gets_the_key_later_and_keeps_it_from_being_removed() {
    let home = RealServer::start(1);
    let away = RealServer::start(2);
    let fake = FakeAuthenticator::new();
    let mila = with_device_key(&fake).await;
    claim(&mila, &away).await;
    claim(&mila, &home).await;
    away.shutdown().await;
    until_connected(&mila, 1).await;

    mila.dispatch(Command::AddPasskey);
    mila.dispatch(Command::KeyDialogAccept);
    let links = links_shown(&mila).await;
    let linked = |wanted: KeyLinkState| links.iter().filter(|line| line.state == wanted).count();
    assert_eq!(
        (
            links.len(),
            linked(KeyLinkState::Linked),
            linked(KeyLinkState::Later)
        ),
        (2, 1, 1)
    );
    mila.dispatch(Command::KeyDialogAccept);

    // A party the user comes to afterwards takes the key as it connects.
    let third = RealServer::start(3);
    claim(&mila, &third).await;
    let added = stored_keys(&mila).await[1].id;
    let deadline = tokio::time::Instant::now() + STEP;
    while mila
        .store(move |store| store.key_links(added).expect("the links").len())
        .await
        < 2
    {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the key was not linked"
        );
        tokio::time::sleep(POLL).await;
    }
    let laptop = device_with_the_passkey(&fake).await;
    present_plain_code(&laptop, &third);
    laptop
        .until("the party of the same account", |state| {
            matches!(state.switcher.view, View::Party(_)) && state.party.owned
        })
        .await;

    // A party that holds the key goes away: the key stays until that
    // party can be told.
    let port = format!(":{}", third.address.port());
    let name = mila
        .store(move |store| {
            store
                .parties()
                .expect("the list")
                .into_iter()
                .find(|party| party.address.to_string().ends_with(&port))
                .map(|party| party.name)
        })
        .await
        .expect("the third party is in the list");
    third.shutdown().await;
    until_connected(&mila, 1).await;
    let row = mila.state().keys.keys[0].id;
    mila.dispatch(Command::RemoveKey(row));
    mila.dispatch(Command::AcceptPrompt);
    let wanted = format!("Connect to {name} first: it takes this key, and has to be told to stop.");
    mila.until("that a party has to be told first", |state| {
        state.toasts.iter().any(|toast| toast.text == wanted)
    })
    .await;
    // Nothing was taken away anywhere.
    assert_eq!(stored_keys(&mila).await.len(), 2);
    assert_eq!(
        mila.store(move |store| store.key_links(added).expect("the links").len())
            .await,
        2
    );
    home.shutdown().await;
}
