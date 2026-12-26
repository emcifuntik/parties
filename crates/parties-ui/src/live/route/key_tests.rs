//! Passkeys and hardware keys: what the commands ask the driver for, and
//! what its answers do to the window. The system is not asked here: the
//! effects are compared, and the outcomes are made by hand.

use super::super::authenticator::{AuthenticatorError, KeyFailure};
use super::super::effect::{KeyAsk, KeyOutcome, Outcome};
use super::super::testing::{NOW, asks, came, one_party, sources};
use super::*;
use crate::model::{
    HardwareKeyName, KeyFault, KeyLinkState, KeyProblem, KeyWait, PartyLinkLine, RestoreMethod,
    ToastKind,
};

fn go(view: &mut ViewState, sources: &Sources, command: Command) -> Vec<Effect> {
    route(view, sources, command, NOW)
}

fn texts(view: &ViewState) -> Vec<(&str, ToastKind)> {
    view.toasts
        .iter()
        .map(|entry| (entry.toast.text.as_str(), entry.toast.kind.clone()))
        .collect()
}

/// The first run, with a name typed and `home` chosen.
fn first_run(home: KeyHome) -> ViewState {
    let mut view = ViewState::new(false, "");
    let Some(Onboarding::Create(create)) = &mut view.onboarding else {
        panic!("the first step is open");
    };
    create.name = " Mila ".to_owned();
    create.home = home;
    view
}

fn failed(error: AuthenticatorError) -> KeyOutcome {
    KeyOutcome::Failed(KeyFailure::Asked(error))
}

const KINDS: [(KeyHome, KeyKind); 2] = [
    (KeyHome::Passkey, KeyKind::Passkey),
    (KeyHome::HardwareKey, KeyKind::HardwareKey),
];

#[test]
fn the_first_run_asks_the_system_for_a_passkey_or_a_hardware_key() {
    let sources = sources(vec![]);
    for (home, kind) in KINDS {
        let mut view = first_run(home);
        assert_eq!(
            go(&mut view, &sources, Command::CreateIdentity),
            asks(
                &view,
                KeyAsk::Create {
                    name: "Mila".to_owned(),
                    kind
                }
            )
        );
        // The window waits, and says that the system asks twice.
        let Some(KeyDialog::Waiting(wait)) = &view.key_dialog else {
            panic!("the wait is open, not {:?}", view.key_dialog);
        };
        assert_eq!(*wait, KeyWait::of(kind, KeyTask::Create));
        assert!(wait.line.starts_with("Windows asks twice"));
        assert_eq!(wait.instead, None);
        // One request at a time: a second press asks for nothing.
        assert!(go(&mut view, &sources, Command::CreateIdentity).is_empty());
        assert!(go(&mut view, &sources, Command::KeyDialogAccept).is_empty());
        assert!(matches!(view.key_dialog, Some(KeyDialog::Waiting(_))));

        // The identity is there. A key in a passkey has a recovery phrase,
        // written down first; a key on a hardware key has none (doc 13,
        // 6.7 and 7.2).
        let words: Vec<String> = (0..12).map(|n| format!("word{n}")).collect();
        let passkey = kind == KeyKind::Passkey;
        let given = passkey.then(|| words.clone().into());
        came(&mut view, &sources, KeyOutcome::Created { words: given });
        assert_eq!(view.key_dialog, None);
        assert_eq!(view.display_name, "Mila");
        assert!(view.toasts.is_empty());
        if passkey {
            assert_eq!(
                view.onboarding,
                Some(Onboarding::Backup(crate::model::BackupPhrase {
                    words: words.into(),
                    written: false,
                    in_passkey: true,
                }))
            );
        } else {
            assert_eq!((view.onboarding.as_ref(), view.view), (None, View::Home));
        }
    }
}

#[test]
fn the_recovery_phrase_of_a_key_in_a_passkey_is_shown_only_after_the_passkey_answered() {
    let mut sources = one_party();
    let mut view = ViewState::new(true, "Mila");
    // A key on this device: the words are read from the keystore.
    assert_eq!(
        go(&mut view, &sources, Command::ShowRecoveryPhrase),
        [Effect::ReadRecoveryPhrase]
    );
    assert_eq!(view.key_dialog, None);

    // A key in a passkey: the window waits for the system, which asks
    // the passkey before any word is read.
    let Some(identity) = &mut sources.client.identity else {
        panic!("an identity");
    };
    identity.storage = KeyStorage::Passkey;
    assert_eq!(
        go(&mut view, &sources, Command::ShowRecoveryPhrase),
        asks(&view, KeyAsk::Reveal)
    );
    assert_eq!(
        view.key_dialog,
        Some(KeyDialog::Waiting(KeyWait::of(
            KeyKind::Passkey,
            KeyTask::Reveal
        )))
    );
    // One request at a time.
    assert!(go(&mut view, &sources, Command::ShowRecoveryPhrase).is_empty());
    let words = crate::model::Secret::new((0..12).map(|n| format!("word{n}")).collect::<Vec<_>>());
    came(&mut view, &sources, KeyOutcome::Words(words.clone()));
    assert_eq!(view.key_dialog, Some(KeyDialog::RecoveryPhrase(words)));

    // The passkey did not answer: no words, and the window says so.
    view.key_dialog = None;
    go(&mut view, &sources, Command::ShowRecoveryPhrase);
    came(&mut view, &sources, failed(AuthenticatorError::Cancelled));
    assert_eq!(view.key_dialog, None);
    assert_eq!(
        texts(&view),
        [(
            "Cancelled. The recovery phrase was not shown.",
            ToastKind::Failed
        )]
    );
    // It gave another key: the problem says so, and "Try again" asks again.
    go(&mut view, &sources, Command::ShowRecoveryPhrase);
    came(
        &mut view,
        &sources,
        KeyOutcome::Failed(KeyFailure::WrongKey),
    );
    assert!(matches!(
        view.key_dialog,
        Some(KeyDialog::Problem(KeyProblem {
            fault: KeyFault::WrongKey,
            task: KeyTask::Reveal,
            ..
        }))
    ));
    assert_eq!(
        go(&mut view, &sources, Command::KeyDialogAccept),
        asks(&view, KeyAsk::Reveal)
    );
}

#[test]
fn a_name_is_needed_before_the_system_is_asked() {
    let sources = sources(vec![]);
    let mut view = ViewState::new(false, "");
    go(&mut view, &sources, Command::SetKeyHome(KeyHome::Passkey));
    assert!(go(&mut view, &sources, Command::CreateIdentity).is_empty());
    assert_eq!(view.key_dialog, None);
}

/// Every failure opens the dialog that names it, for the kind of key that
/// was asked; "Try again" asks for the same thing again.
#[test]
fn every_failure_is_said_in_its_own_dialog_and_can_be_tried_again() {
    let sources = sources(vec![]);
    let failures = [
        (AuthenticatorError::Unavailable, KeyFault::Unavailable),
        (
            AuthenticatorError::TooOld { version: 3 },
            KeyFault::TooOld { version: 3 },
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
    for (home, kind) in KINDS {
        for (error, fault) in failures {
            let mut view = first_run(home);
            go(&mut view, &sources, Command::CreateIdentity);
            came(&mut view, &sources, failed(error));
            let problem = KeyProblem::new(fault, kind, KeyTask::Create);
            assert_eq!(view.key_dialog, Some(KeyDialog::Problem(problem)));
            // The first run is still open, and nothing was said twice.
            assert!(matches!(view.onboarding, Some(Onboarding::Create(_))));
            assert!(view.toasts.is_empty(), "{error:?}");

            // "Try again".
            let name = "Mila".to_owned();
            assert_eq!(
                go(&mut view, &sources, Command::KeyDialogAccept),
                asks(&view, KeyAsk::Create { name, kind })
            );
            assert!(matches!(view.key_dialog, Some(KeyDialog::Waiting(_))));
        }
    }
}

/// "No security key found" only when no key answered: the same press with
/// another failure says something else.
#[test]
fn no_security_key_found_is_said_only_when_none_answered() {
    let sources = sources(vec![]);
    let title_after = |error| {
        let mut view = first_run(KeyHome::HardwareKey);
        go(&mut view, &sources, Command::CreateIdentity);
        came(&mut view, &sources, failed(error));
        match view.key_dialog {
            Some(KeyDialog::Problem(problem)) => problem.title(),
            other => panic!("a problem, not {other:?}"),
        }
    };
    assert_eq!(
        title_after(AuthenticatorError::NoAuthenticator),
        "No security key found"
    );
    assert_eq!(
        title_after(AuthenticatorError::NoPrf),
        "This security key cannot hold your key"
    );
    assert_eq!(
        title_after(AuthenticatorError::PinBlocked),
        "The security key is locked"
    );
    assert_eq!(
        title_after(AuthenticatorError::Timeout),
        "The request ran out of time"
    );
}

#[test]
fn keep_it_on_this_device_is_the_way_around_at_the_first_run() {
    let sources = sources(vec![]);
    for (home, _) in KINDS {
        let mut view = first_run(home);
        go(&mut view, &sources, Command::CreateIdentity);
        came(&mut view, &sources, failed(AuthenticatorError::NoPrf));
        assert!(go(&mut view, &sources, Command::KeyDialogAlternative).is_empty());
        assert_eq!(view.key_dialog, None);
        assert!(matches!(
            &view.onboarding,
            Some(Onboarding::Create(create)) if create.home == KeyHome::Device
        ));
        // The next press makes the key on this device.
        assert_eq!(
            go(&mut view, &sources, Command::CreateIdentity),
            [Effect::CreateIdentity {
                name: "Mila".to_owned()
            }]
        );
    }
}

/// The user closed the system's dialog: no problem to explain, a notice
/// that says what was not done. Closing the window's own wait says
/// nothing at all, and ends the request.
#[test]
fn a_cancel_is_a_notice_and_the_users_own_cancel_is_silent() {
    let sources = one_party();
    let cases = [
        (KeyTask::Create, "Cancelled. No identity was made."),
        (KeyTask::Restore, "Cancelled. Nothing was restored."),
        (KeyTask::Unlock, "Cancelled. Your key is still locked."),
        (KeyTask::Add, "Cancelled. No key was added."),
    ];
    for (task, said) in cases {
        let mut view = ViewState::new(true, "Mila");
        view.begin_key_request(KeyKind::Passkey, task, NOW);
        came(&mut view, &sources, failed(AuthenticatorError::Cancelled));
        assert_eq!(view.key_dialog, None);
        assert_eq!(texts(&view), [(said, ToastKind::Failed)]);
    }

    let mut view = first_run(KeyHome::Passkey);
    go(&mut view, &sources, Command::CreateIdentity);
    let request = view.keys.request().expect("the passkey is asked");
    assert_eq!(
        go(&mut view, &sources, Command::KeyDialogCancel),
        [Effect::CancelKey { request }]
    );
    assert_eq!(view.key_dialog, None);
    let came_late = failed(AuthenticatorError::Cancelled);
    let late = Outcome::Key {
        request,
        came: came_late,
    };
    settle(&mut view, &sources, late, NOW);
    assert_eq!(view.key_dialog, None);
    assert!(view.toasts.is_empty());
    // The next cancel in the system's dialog is told again.
    go(&mut view, &sources, Command::CreateIdentity);
    came(&mut view, &sources, failed(AuthenticatorError::Cancelled));
    assert_eq!(texts(&view).len(), 1);

    // A dialog that does not wait is closed without a request to end.
    view.key_dialog = Some(KeyDialog::PasskeyIntro);
    assert!(go(&mut view, &sources, Command::KeyDialogCancel).is_empty());
}

/// The key answered and the identity is being stored as "Cancel" is
/// pressed: it is too late for it, nothing says that no identity was made,
/// and the window follows.
#[test]
fn an_identity_that_is_being_made_is_entered_even_after_a_cancel() {
    let sources = sources(vec![]);
    let mut view = first_run(KeyHome::HardwareKey);
    go(&mut view, &sources, Command::CreateIdentity);
    let request = view.keys.request().expect("the key is asked");
    assert!(view.keys.keep_answer(request));
    assert!(go(&mut view, &sources, Command::KeyDialogCancel).is_empty());
    assert!(matches!(view.key_dialog, Some(KeyDialog::Waiting(_))));
    came(&mut view, &sources, KeyOutcome::Created { words: None });
    assert_eq!((view.onboarding.as_ref(), view.view), (None, View::Home));
    assert_eq!((view.key_dialog.as_ref(), view.toasts.len()), (None, 0));
}

#[test]
fn a_key_that_could_not_be_kept_is_a_notice() {
    let sources = sources(vec![]);
    let mut view = first_run(KeyHome::Passkey);
    go(&mut view, &sources, Command::CreateIdentity);
    came(
        &mut view,
        &sources,
        KeyOutcome::Failed(KeyFailure::NotKept(
            "This device's keystore refused.".to_owned(),
        )),
    );
    assert_eq!(view.key_dialog, None);
    assert_eq!(
        texts(&view),
        [("This device's keystore refused.", ToastKind::Failed)]
    );
    assert!(matches!(view.onboarding, Some(Onboarding::Create(_))));
}

/// "I already have a key": the passkey or the hardware key that holds the
/// identity is asked, whichever credential the user has.
#[test]
fn an_identity_comes_back_from_its_passkey_or_its_hardware_key() {
    let sources = sources(vec![]);
    let methods = [
        (RestoreMethod::Passkey, KeyKind::Passkey),
        (RestoreMethod::HardwareKey, KeyKind::HardwareKey),
    ];
    for (method, kind) in methods {
        let mut view = ViewState::new(false, "");
        go(&mut view, &sources, Command::ShowRestore);
        go(&mut view, &sources, Command::SetRestoreMethod(method));
        assert_eq!(
            go(&mut view, &sources, Command::RestoreIdentity),
            asks(&view, KeyAsk::Restore { kind })
        );
        assert_eq!(
            view.key_dialog,
            Some(KeyDialog::Waiting(KeyWait::of(kind, KeyTask::Restore)))
        );

        // What answered has no passkey of this app.
        came(
            &mut view,
            &sources,
            failed(AuthenticatorError::NoCredential),
        );
        let problem = KeyProblem::new(KeyFault::NoCredential, kind, KeyTask::Restore);
        assert_eq!(view.key_dialog, Some(KeyDialog::Problem(problem)));
        assert_eq!(problem.way_around(), "Use recovery phrase instead");
        // "Try again".
        assert_eq!(
            go(&mut view, &sources, Command::KeyDialogAccept),
            asks(&view, KeyAsk::Restore { kind })
        );
        came(
            &mut view,
            &sources,
            failed(AuthenticatorError::NoCredential),
        );
        // "Use recovery phrase instead".
        go(&mut view, &sources, Command::KeyDialogAlternative);
        assert_eq!(view.key_dialog, None);
        assert!(matches!(
            &view.onboarding,
            Some(Onboarding::Restore(restore)) if restore.method == RestoreMethod::Phrase
        ));

        // And when it answers, the identity is there.
        go(&mut view, &sources, Command::SetRestoreMethod(method));
        go(&mut view, &sources, Command::RestoreIdentity);
        came(&mut view, &sources, KeyOutcome::Restored);
        assert_eq!(view.key_dialog, None);
        assert_eq!((view.onboarding.as_ref(), view.view), (None, View::Home));
    }
}

/// The start with an identity whose key is kept in a passkey that this
/// device has not unlocked yet, or lost from its keystore.
#[test]
fn a_passkey_identity_is_unlocked_by_its_passkey_or_its_phrase() {
    let sources = one_party();
    let mut view = ViewState::new(true, "Mila");
    view.onboarding = Some(Onboarding::Restore(crate::model::RestoreIdentity::locked(
        "71:08:BB:6E:20:91:4F:3A".to_owned(),
        KeyKind::Passkey,
    )));
    assert_eq!(
        go(&mut view, &sources, Command::RestoreIdentity),
        asks(
            &view,
            KeyAsk::Unlock {
                kind: KeyKind::Passkey
            }
        )
    );
    assert_eq!(
        view.key_dialog,
        Some(KeyDialog::Waiting(KeyWait::of(
            KeyKind::Passkey,
            KeyTask::Unlock
        )))
    );

    // Another passkey answered: nothing is taken from it.
    came(
        &mut view,
        &sources,
        KeyOutcome::Failed(KeyFailure::WrongKey),
    );
    let problem = KeyProblem::new(KeyFault::WrongKey, KeyKind::Passkey, KeyTask::Unlock);
    assert_eq!(view.key_dialog, Some(KeyDialog::Problem(problem)));
    assert_eq!(problem.title(), "That is another identity");
    assert!(view.onboarding.is_some());

    // Its phrase is the other way in, and goes to the key on record.
    go(&mut view, &sources, Command::KeyDialogAlternative);
    let Some(Onboarding::Restore(restore)) = &mut view.onboarding else {
        panic!("the step is open");
    };
    assert_eq!(restore.method, RestoreMethod::Phrase);
    restore.phrase = "a b c d e f g h i j k l".to_owned().into();
    assert_eq!(
        go(&mut view, &sources, Command::RestoreIdentity),
        [Effect::RestoreSecret {
            phrase: "a b c d e f g h i j k l".to_owned().into()
        }]
    );

    // A way the step does not offer is not taken.
    go(
        &mut view,
        &sources,
        Command::SetRestoreMethod(RestoreMethod::HardwareKey),
    );
    assert!(matches!(
        &view.onboarding,
        Some(Onboarding::Restore(restore)) if restore.method == RestoreMethod::Phrase
    ));

    // Back to the passkey, which answers this time.
    go(
        &mut view,
        &sources,
        Command::SetRestoreMethod(RestoreMethod::Passkey),
    );
    go(&mut view, &sources, Command::RestoreIdentity);
    came(&mut view, &sources, KeyOutcome::Restored);
    assert_eq!(view.key_dialog, None);
    assert_eq!(view.onboarding, None);
}

/// The start with an identity on a hardware key: each run asks the key
/// once, and nothing else brings the key back.
#[test]
fn a_hardware_key_identity_is_unlocked_by_its_hardware_key_only() {
    let sources = one_party();
    let mut view = ViewState::new(true, "Mila");
    view.onboarding = Some(Onboarding::Restore(crate::model::RestoreIdentity::locked(
        "71:08:BB:6E:20:91:4F:3A".to_owned(),
        KeyKind::HardwareKey,
    )));
    // It has no phrase on record: the step does not take one.
    go(
        &mut view,
        &sources,
        Command::SetRestoreMethod(RestoreMethod::Phrase),
    );
    assert!(matches!(
        &view.onboarding,
        Some(Onboarding::Restore(restore)) if restore.method == RestoreMethod::HardwareKey
    ));
    assert_eq!(
        go(&mut view, &sources, Command::RestoreIdentity),
        asks(
            &view,
            KeyAsk::Unlock {
                kind: KeyKind::HardwareKey
            }
        )
    );
    let Some(KeyDialog::Waiting(wait)) = &view.key_dialog else {
        panic!("the wait is open");
    };
    assert_eq!(wait.note, "Needed each time Parties starts.");

    came(
        &mut view,
        &sources,
        failed(AuthenticatorError::NoAuthenticator),
    );
    let Some(KeyDialog::Problem(problem)) = view.key_dialog else {
        panic!("a problem");
    };
    assert_eq!(problem.title(), "No security key found");
    assert_eq!(problem.way_around(), "Close");
    // "Close" changes nothing of the step.
    let step = view.onboarding.clone();
    go(&mut view, &sources, Command::KeyDialogAlternative);
    assert_eq!(view.key_dialog, None);
    assert_eq!(view.onboarding, step);

    // "Use another identity" is still there, and asks first.
    go(&mut view, &sources, Command::UseAnotherIdentity);
    assert!(matches!(view.prompt, Some(Prompt::Confirm(_))));
    view.prompt = None;

    go(&mut view, &sources, Command::RestoreIdentity);
    came(&mut view, &sources, KeyOutcome::Restored);
    assert_eq!(
        (view.onboarding.as_ref(), view.key_dialog.as_ref()),
        (None, None)
    );
}

#[test]
fn a_passkey_is_added_after_its_explanation_and_shows_its_links() {
    let sources = one_party();
    let mut view = ViewState::new(true, "Mila");
    assert!(go(&mut view, &sources, Command::AddPasskey).is_empty());
    assert_eq!(view.key_dialog, Some(KeyDialog::PasskeyIntro));
    // "Create passkey".
    assert_eq!(
        go(&mut view, &sources, Command::KeyDialogAccept),
        asks(
            &view,
            KeyAsk::Add {
                kind: KeyKind::Passkey
            }
        )
    );
    assert_eq!(
        view.key_dialog,
        Some(KeyDialog::Waiting(KeyWait::of(
            KeyKind::Passkey,
            KeyTask::Add
        )))
    );
    // Nothing else is started meanwhile.
    assert!(go(&mut view, &sources, Command::AddPasskey).is_empty());
    assert!(go(&mut view, &sources, Command::AddHardwareKey).is_empty());
    assert!(matches!(view.key_dialog, Some(KeyDialog::Waiting(_))));

    let links = vec![
        PartyLinkLine {
            party: "Night Shift".to_owned(),
            state: KeyLinkState::Linked,
        },
        PartyLinkLine {
            party: "Cinema Sunday".to_owned(),
            state: KeyLinkState::Later,
        },
    ];
    came(
        &mut view,
        &sources,
        KeyOutcome::Added {
            key: 2,
            links: links.clone(),
        },
    );
    assert_eq!(view.key_dialog, Some(KeyDialog::PasskeyLinked(links)));
    // "Done".
    assert!(go(&mut view, &sources, Command::KeyDialogAccept).is_empty());
    assert_eq!(view.key_dialog, None);

    // The provider has a passkey of this identity already.
    go(&mut view, &sources, Command::AddPasskey);
    go(&mut view, &sources, Command::KeyDialogAccept);
    came(&mut view, &sources, failed(AuthenticatorError::Exists));
    let Some(KeyDialog::Problem(problem)) = view.key_dialog else {
        panic!("a problem");
    };
    assert_eq!(problem.title(), "Already one of your keys");
    assert_eq!(problem.way_around(), "Close");
    // "Try again" asks the system again, without the explanation.
    assert_eq!(
        go(&mut view, &sources, Command::KeyDialogAccept),
        asks(
            &view,
            KeyAsk::Add {
                kind: KeyKind::Passkey
            }
        )
    );
}

#[test]
fn a_hardware_key_is_added_and_then_named() {
    let sources = one_party();
    let mut view = ViewState::new(true, "Mila");
    assert_eq!(
        go(&mut view, &sources, Command::AddHardwareKey),
        asks(
            &view,
            KeyAsk::Add {
                kind: KeyKind::HardwareKey
            }
        )
    );
    came(
        &mut view,
        &sources,
        KeyOutcome::Added {
            key: 5,
            links: Vec::new(),
        },
    );
    assert_eq!(
        view.key_dialog,
        Some(KeyDialog::NameHardwareKey(HardwareKeyName {
            name: String::new()
        }))
    );
    // A name is needed for "Add key".
    assert!(go(&mut view, &sources, Command::KeyDialogAccept).is_empty());
    assert!(matches!(
        view.key_dialog,
        Some(KeyDialog::NameHardwareKey(_))
    ));
    if let Some(dialog) = &mut view.key_dialog {
        dialog.set_text(" Blue YubiKey ".to_owned());
    }
    assert_eq!(
        go(&mut view, &sources, Command::KeyDialogAccept),
        [Effect::NameKey {
            key: 5,
            name: "Blue YubiKey".to_owned()
        }]
    );
    assert_eq!(view.key_dialog, None);

    // Closing the last step keeps the key under the name it was stored
    // with: nothing is asked for.
    go(&mut view, &sources, Command::AddHardwareKey);
    came(
        &mut view,
        &sources,
        KeyOutcome::Added {
            key: 6,
            links: Vec::new(),
        },
    );
    assert!(go(&mut view, &sources, Command::KeyDialogCancel).is_empty());
    assert_eq!((view.key_dialog.as_ref(), view.key_named), (None, None));
}

#[test]
fn a_key_is_added_only_to_an_identity_in_use() {
    // No identity.
    let mut none = one_party();
    none.client.identity = None;
    let mut view = ViewState::new(true, "Mila");
    assert!(go(&mut view, &none, Command::AddPasskey).is_empty());
    assert!(go(&mut view, &none, Command::AddHardwareKey).is_empty());
    assert_eq!(view.key_dialog, None);

    // An identity whose key is still to be brought back.
    let sources = one_party();
    let mut view = ViewState::new(true, "Mila");
    view.onboarding = Some(Onboarding::Restore(crate::model::RestoreIdentity::locked(
        "71:08".to_owned(),
        KeyKind::HardwareKey,
    )));
    assert!(go(&mut view, &sources, Command::AddHardwareKey).is_empty());
    assert_eq!(view.key_dialog, None);
}
