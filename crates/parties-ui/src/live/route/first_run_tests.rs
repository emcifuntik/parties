//! The first run while the engine works: one key is made and one phrase is
//! read at a time, and a failure lets the user try again.

use super::super::effect::Outcome;
use super::super::testing::{NOW, sources};
use super::*;
use crate::model::{CreateIdentity, Picture, RestoreIdentity, RestoreMethod};

/// Twelve words nobody has a key of.
const WORDS: &str = "one two three four five six seven eight nine ten eleven twelve";

fn go(view: &mut ViewState, command: Command) -> Vec<Effect> {
    route(view, &sources(vec![]), command, NOW)
}

fn settled(view: &mut ViewState, outcome: Outcome) {
    settle(view, &sources(vec![]), outcome, NOW);
}

fn making(view: &ViewState) -> bool {
    matches!(&view.onboarding, Some(Onboarding::Create(create)) if create.making)
}

fn restore(view: &mut ViewState) -> &mut RestoreIdentity {
    match &mut view.onboarding {
        Some(Onboarding::Restore(restore)) => restore,
        other => panic!("the phrase is asked for, not {other:?}"),
    }
}

#[test]
fn one_key_is_made_however_often_continue_is_pressed() {
    let mut view = ViewState::new(false, "");
    if let Some(Onboarding::Create(create)) = &mut view.onboarding {
        create.name = "Mila".to_owned();
    }
    let made = Effect::CreateIdentity {
        name: "Mila".to_owned(),
    };
    assert_eq!(go(&mut view, Command::CreateIdentity), [made]);
    assert!(making(&view));
    assert!(go(&mut view, Command::CreateIdentity).is_empty());

    // It failed: the user hears why and may try again.
    settled(&mut view, Outcome::IdentityFailed("No room.".to_owned()));
    assert!(!making(&view));
    assert_eq!(view.toasts.len(), 1);
    assert_eq!(go(&mut view, Command::CreateIdentity).len(), 1);
}

#[test]
fn a_phrase_is_read_once_however_often_restore_is_pressed() {
    let mut view = ViewState::new(false, "");
    go(&mut view, Command::ShowRestore);
    go(&mut view, Command::SetRestoreMethod(RestoreMethod::Phrase));
    restore(&mut view).phrase = WORDS.to_owned().into();
    let words = restore(&mut view).words();
    let phrase = WORDS.to_owned();
    assert_eq!(
        go(&mut view, Command::RestoreIdentity),
        [Effect::CheckPhrase {
            phrase: phrase.clone().into()
        }]
    );
    assert!(go(&mut view, Command::RestoreIdentity).is_empty());

    let read = Ok("71:08:BB:6E:20:91:4F:3A".to_owned());
    settled(
        &mut view,
        Outcome::PhraseChecked {
            words: words.into(),
            read,
        },
    );
    assert_eq!(
        go(&mut view, Command::RestoreIdentity),
        [Effect::RestoreIdentity {
            phrase: phrase.into()
        }]
    );
    assert!(go(&mut view, Command::RestoreIdentity).is_empty());

    settled(&mut view, Outcome::IdentityFailed("No room.".to_owned()));
    assert_eq!(restore(&mut view).error.as_deref(), Some("No room."));
    assert!(view.toasts.is_empty(), "it is said in the step");
    assert_eq!(go(&mut view, Command::RestoreIdentity).len(), 1);
}

#[test]
fn the_way_back_from_a_restore_finds_the_name_and_the_picture_again() {
    let mut view = ViewState::new(false, "");
    let entered = CreateIdentity {
        picture: Some(Picture::from_bytes(vec![1, 2, 3])),
        ..CreateIdentity::new("Mila".to_owned(), KeyHome::Device)
    };
    view.onboarding = Some(Onboarding::Create(entered.clone()));
    go(&mut view, Command::ShowRestore);
    restore(&mut view).phrase = WORDS.to_owned().into();
    // A second press leaves the step it is on.
    go(&mut view, Command::ShowRestore);
    go(&mut view, Command::BackToCreate);
    assert_eq!(view.onboarding, Some(Onboarding::Create(entered.clone())));
    // Nor does a second press go back from the step it led to.
    go(&mut view, Command::BackToCreate);
    assert_eq!(view.onboarding, Some(Onboarding::Create(entered)));

    // The phrase is not kept for the next time.
    go(&mut view, Command::ShowRestore);
    assert!(restore(&mut view).phrase.is_empty());
}
