//! A key this window asks itself, as on a Mac: the dialog follows the
//! steps, time and the answers.

use core::time::Duration;

use parties_identity::pin::Pin;

use super::super::authenticator::{
    Authenticator, AuthenticatorError, FakeAuthenticator, KeyFailure, ScriptedAuthenticator,
};
use super::super::effect::{Effect, Outcome};
use super::super::project::project;
use super::super::source::Sources;
use super::super::testing::{NOW, one_party, sources};
use super::super::view::{KeyRequests, ViewState};
use super::{route, settle};
use crate::commands::Command;
use crate::model::{
    KeyAsker, KeyDialog, KeyFault, KeyHome, KeyKind, KeyOffer, KeyReply, KeyStep, KeyTask,
    Onboarding, PinAsked, PinField, RestoreMethod, TypedPin,
};

const STEPS: [KeyStep; 9] = [
    KeyStep::PlugIn { taken_out: false },
    KeyStep::PlugIn { taken_out: true },
    KeyStep::Choose { keys: 2 },
    PIN,
    NEW_PIN,
    KeyStep::Replug { attempts_left: 5 },
    KeyStep::Finger { refused: None },
    KeyStep::Touch { second: false },
    KeyStep::Touch { second: true },
];
const PIN: KeyStep = KeyStep::Pin {
    why: PinAsked::First,
    attempts_left: 8,
};
const NEW_PIN: KeyStep = KeyStep::NewPin {
    least: 4,
    refused: false,
};

/// The window on a party, with a key it asks itself.
fn window() -> (ViewState, Sources) {
    let mut view = ViewState::new(true, "Mila");
    let key = ScriptedAuthenticator::new(FakeAuthenticator::new());
    view.keys = KeyRequests::of(Some(&key));
    (view, one_party())
}

fn at(view: &mut ViewState, sources: &Sources, command: Command, after: Duration) -> Vec<Effect> {
    route(view, sources, command, NOW + millis(after))
}

fn millis(after: Duration) -> i64 {
    i64::try_from(after.as_millis()).expect("a short time")
}

fn go(view: &mut ViewState, sources: &Sources, command: Command) -> Vec<Effect> {
    at(view, sources, command, Duration::ZERO)
}

fn told(view: &mut ViewState, sources: &Sources, step: KeyStep) {
    settle(view, sources, Outcome::KeyStep(step), NOW);
}

/// The window with "Add a hardware key" pressed, and the key at `step`.
fn adding(step: KeyStep) -> (ViewState, Sources) {
    let (mut view, sources) = window();
    let effects = go(&mut view, &sources, Command::AddHardwareKey);
    assert_eq!(
        effects,
        [Effect::AddKey {
            kind: KeyKind::HardwareKey
        }]
    );
    told(&mut view, &sources, step);
    (view, sources)
}

fn note(view: &ViewState) -> Option<&str> {
    match &view.key_dialog {
        Some(KeyDialog::Waiting(wait)) => Some(&wait.note),
        _ => None,
    }
}

fn typed(text: &str) -> Pin {
    Pin::new(text.to_owned())
}

fn notices(view: &ViewState) -> Vec<&str> {
    view.toasts
        .iter()
        .map(|entry| entry.toast.text.as_str())
        .collect()
}

/// A key that is in answers within a moment, and its first dialog is not
/// "Plug in your security key". One that is not is asked for after it.
#[test]
fn a_key_is_looked_for_a_moment_before_it_is_missed() {
    let (mut view, sources) = window();
    go(&mut view, &sources, Command::AddHardwareKey);
    assert_eq!(view.key_dialog, None);
    // It is under way: another press asks for nothing.
    assert!(go(&mut view, &sources, Command::AddHardwareKey).is_empty());
    assert_eq!(view.keys.next_due(), Some(NOW + 300));
    view.key_request_tick(NOW + 299);
    assert_eq!(view.key_dialog, None);
    view.key_request_tick(NOW + 300);
    assert_eq!(
        note(&view),
        Some("It becomes one more key of your identity.")
    );

    // It said what it waits for in time.
    let (mut view, _) = adding(PIN);
    assert_eq!(view.keys.next_due(), None);
    view.key_request_tick(NOW + 60_000);
    assert!(matches!(view.key_dialog, Some(KeyDialog::Pin(_))));
}

#[test]
fn after_fifteen_seconds_without_a_key_the_note_says_what_to_do() {
    for taken_out in [false, true] {
        let (mut view, sources) = adding(KeyStep::PlugIn { taken_out });
        let first = note(&view).expect("a wait").to_owned();
        assert_eq!(view.keys.next_due(), Some(NOW + 15_000));
        view.key_request_tick(NOW + 14_999);
        assert_eq!(note(&view), Some(first.as_str()));
        view.key_request_tick(NOW + 15_000);
        assert_eq!(
            note(&view),
            Some("Already in? Take it out and put it in again.")
        );
        assert_eq!(view.keys.next_due(), None);
        // It is in: the dialog goes on, and no time changes it any more.
        told(&mut view, &sources, KeyStep::Touch { second: false });
        view.key_request_tick(NOW + 90_000);
        assert_eq!(note(&view), Some("Most keys blink while they wait."));
    }
}

/// "Cancel" ends the request in every step, a PIN being typed or checked
/// among them, and before the first; and a step that was on its way opens
/// nothing any more.
#[test]
fn cancel_ends_the_request_in_every_step() {
    let cancelled = |view: &mut ViewState, sources: &Sources| {
        assert_eq!(
            go(view, sources, Command::KeyDialogCancel),
            [Effect::CancelKey]
        );
        assert_eq!(view.key_dialog, None);
        assert_eq!(notices(view), ["Cancelled. No key was added."]);
        for step in STEPS {
            told(view, sources, step);
            view.key_request_tick(NOW + 60_000);
            assert_eq!(view.key_dialog, None);
        }
        assert!(!view.asks_a_key());
        // A second "Cancel" has nothing to end.
        assert!(go(view, sources, Command::KeyDialogCancel).is_empty());
        assert_eq!(notices(view).len(), 1);
    };
    for step in STEPS {
        let (mut view, sources) = adding(step);
        cancelled(&mut view, &sources);
    }
    // While the key checks what was typed.
    let (mut view, sources) = adding(PIN);
    view.keys.typed = Some(TypedPin::Pin(typed("482913")));
    go(&mut view, &sources, Command::KeyDialogAccept);
    cancelled(&mut view, &sources);
}

#[test]
fn what_was_typed_goes_to_the_key_once() {
    let (mut view, sources) = adding(PIN);
    // Nothing typed: nothing sent.
    assert!(go(&mut view, &sources, Command::KeyDialogAccept).is_empty());
    view.keys.typed = Some(TypedPin::Pin(typed("482913")));
    assert_eq!(
        go(&mut view, &sources, Command::KeyDialogAccept),
        [Effect::AnswerKey(KeyReply::Pin(typed("482913")))]
    );
    assert_eq!(view.keys.typed, None);
    assert!(matches!(&view.key_dialog, Some(KeyDialog::Pin(pin)) if pin.checking));
    // Pressed again while the key checks it.
    view.keys.typed = Some(TypedPin::Pin(typed("482913")));
    assert!(go(&mut view, &sources, Command::KeyDialogAccept).is_empty());

    let (mut view, sources) = adding(NEW_PIN);
    view.keys.typed = Some(TypedPin::New(typed("482913")));
    assert_eq!(
        go(&mut view, &sources, Command::KeyDialogAccept),
        [Effect::AnswerKey(KeyReply::NewPin(typed("482913")))]
    );
    // The key does not take it: asked for anew, in a dialog of its own.
    let before = view.key_dialog.as_ref().and_then(KeyDialog::pin_opening);
    told(
        &mut view,
        &sources,
        KeyStep::NewPin {
            least: 4,
            refused: true,
        },
    );
    let after = view.key_dialog.as_ref().and_then(KeyDialog::pin_opening);
    assert!(before.is_some() && after.is_some() && before != after);

    // The code of a key goes nowhere.
    let (mut view, sources) = adding(PIN);
    view.keys.typed = Some(TypedPin::Code(PinField::First));
    assert!(go(&mut view, &sources, Command::KeyDialogAccept).is_empty());
    assert!(matches!(&view.key_dialog, Some(KeyDialog::Pin(pin)) if !pin.checking));
}

#[test]
fn a_wait_has_nothing_to_accept_and_only_the_finger_a_way_around() {
    for step in STEPS {
        if matches!(step, KeyStep::Pin { .. } | KeyStep::NewPin { .. }) {
            continue;
        }
        let (mut view, sources) = adding(step);
        let before = view.key_dialog.clone();
        assert!(go(&mut view, &sources, Command::KeyDialogAccept).is_empty());
        assert_eq!(view.key_dialog, before, "{step:?}");
    }
    let (mut view, sources) = adding(KeyStep::Finger { refused: Some(2) });
    assert_eq!(
        go(&mut view, &sources, Command::KeyDialogAlternative),
        [Effect::AnswerKey(KeyReply::UsePin)]
    );
    // The wait stays until the key asks for its PIN.
    assert!(matches!(view.key_dialog, Some(KeyDialog::Waiting(_))));
}

#[test]
fn use_another_key_asks_for_the_same_thing_from_the_start() {
    let (mut view, sources) = adding(PIN);
    settle(
        &mut view,
        &sources,
        Outcome::KeyFailed {
            kind: KeyKind::HardwareKey,
            task: KeyTask::Add,
            failure: KeyFailure::Asked(AuthenticatorError::PinBlocked),
        },
        NOW,
    );
    let Some(KeyDialog::Problem(problem)) = view.key_dialog else {
        panic!("the key is locked, not {:?}", view.key_dialog);
    };
    assert_eq!(
        (problem.fault, problem.asker),
        (KeyFault::PinBlocked, KeyAsker::Window)
    );
    assert_eq!(
        go(&mut view, &sources, Command::KeyDialogAccept),
        [Effect::AddKey {
            kind: KeyKind::HardwareKey
        }]
    );
    assert_eq!((&view.key_dialog, view.asks_a_key()), (&None, true));
}

/// What the client of this system cannot ask for is offered nowhere: a Mac
/// has no passkeys, and so far no hardware keys either.
#[test]
fn a_system_offers_only_the_keys_it_can_ask_for() {
    let hardware: &dyn Authenticator = &ScriptedAuthenticator::new(FakeAuthenticator::new());
    let system: &dyn Authenticator = &FakeAuthenticator::new();
    for (authenticator, passkeys, hardware_keys) in [
        (None, false, false),
        (Some(hardware), false, true),
        (Some(system), true, true),
    ] {
        let mut view = ViewState::new(false, "");
        view.keys = KeyRequests::of(authenticator);
        let offer = KeyOffer {
            passkeys,
            hardware_keys,
        };
        assert_eq!(project(&sources(vec![]), &view, NOW).keys.offer, offer);
        assert_eq!(offer.has(KeyKind::Passkey), passkeys);
        let homes: Vec<KeyHome> = offer.homes().collect();
        assert_eq!(homes.contains(&KeyHome::Passkey), passkeys);
        assert_eq!(homes.contains(&KeyHome::HardwareKey), hardware_keys);
        assert!(homes.contains(&KeyHome::Device));
    }
}

/// Nothing asks a key by itself: neither a start nor time.
#[test]
fn no_key_is_asked_before_a_press() {
    let (mut view, _) = window();
    view.key_request_tick(NOW + 60_000);
    assert_eq!((&view.key_dialog, view.keys.next_due()), (&None, None));
    assert!(!view.asks_a_key());
}

/// The way back in from a hardware key says "Plug in your security key"
/// for what it is about to do.
#[test]
fn an_identity_comes_back_from_a_key_this_window_asks() {
    let sources = sources(vec![]);
    let mut view = ViewState::new(false, "");
    let key = ScriptedAuthenticator::new(FakeAuthenticator::new());
    view.keys = KeyRequests::of(Some(&key));
    go(&mut view, &sources, Command::ShowRestore);
    go(
        &mut view,
        &sources,
        Command::SetRestoreMethod(RestoreMethod::HardwareKey),
    );
    assert!(matches!(view.onboarding, Some(Onboarding::Restore(_))));
    assert_eq!(
        go(&mut view, &sources, Command::RestoreIdentity),
        [Effect::RestoreKeyIdentity {
            kind: KeyKind::HardwareKey
        }]
    );
    view.key_request_tick(NOW + 300);
    assert_eq!(note(&view), Some("Use the key you made the identity with."));
}
