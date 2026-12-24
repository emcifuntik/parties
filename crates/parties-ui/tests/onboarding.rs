//! Headless tests of the first run: creating an identity, bringing one
//! back, saving the recovery phrase.

mod common;

use common::{Harness, close};
use parties_ui::{
    Command,
    fixtures::{self, FIXTURE_FINGERPRINT, FIXTURE_PHRASE, Pictures},
    model::{KeyHome, Onboarding, Picture, Prompt, RestoreIdentity, RestoreMethod, View},
};

fn welcome() -> Harness {
    Harness::with(fixtures::glass_welcome(&Pictures::none()))
}

fn step(shell: &Harness) -> Option<Onboarding> {
    shell.model.snapshot().onboarding
}

#[test]
fn the_first_run_takes_the_place_of_the_views() {
    let mut shell = welcome();
    // No switcher, no panels: the brand, the words and the card.
    assert!(shell.exists("title-bar"));
    assert!(!shell.exists("switcher"));
    assert!(!shell.exists("left-panel"));
    assert_eq!(shell.text("onboarding-title"), "Create your identity");
    assert_eq!(shell.text("welcome-title"), "Your identity is a key,");

    let card = shell.bounds("create-card");
    assert_eq!((card.0, card.2, card.3), (828.0, 460.0, 670.0));
    assert!(close(card.1, 121.0));
    assert!(close(shell.bounds("welcome").0, 156.0));

    assert!(shell.has_class("key-home-passkey", "current"));
    assert!(!shell.has_class("key-home-device", "current"));
    shell.click("key-home-hardware-key");
    assert!(shell.has_class("key-home-hardware-key", "current"));
    assert!(matches!(
        step(&shell),
        Some(Onboarding::Create(create)) if create.home == KeyHome::HardwareKey
    ));
}

#[test]
fn an_identity_needs_a_name() {
    let mut shell = welcome();
    shell.model.onboarding_name_signal().set("   ".to_owned());
    shell.pass();
    assert!(shell.has_class("create-identity", "inert"));
    shell.model.dispatch(Command::CreateIdentity);
    assert!(step(&shell).is_some(), "nothing was created");

    shell
        .model
        .onboarding_name_signal()
        .set(" Mila ".to_owned());
    shell.pass();
    assert!(!shell.has_class("create-identity", "inert"));
    shell.click("create-identity");
    // A key in a passkey has a recovery phrase to save first (doc 13,
    // 7.2), then the window opens on Home.
    let Some(Onboarding::Backup(backup)) = step(&shell) else {
        panic!("the recovery phrase, not {:?}", step(&shell));
    };
    assert!(backup.in_passkey);
    shell.model.dispatch(Command::SetPhraseWritten(true));
    shell.model.dispatch(Command::FinishBackup);
    let state = shell.model.snapshot();
    assert_eq!(state.onboarding, None);
    assert_eq!(state.switcher.view, View::Home);
    assert_eq!(state.me.name, "Mila");
    assert!(shell.exists("switcher"));
}

#[test]
fn a_key_on_this_device_shows_its_recovery_phrase_before_anything_else() {
    let mut shell = welcome();
    shell.click("key-home-device");
    shell.click("create-identity");
    let Some(Onboarding::Backup(backup)) = step(&shell) else {
        panic!("the phrase is shown next");
    };
    assert_eq!(*backup.words, FIXTURE_PHRASE);
    assert!(!backup.written);
    assert_eq!(shell.text("onboarding-title"), "Save your recovery phrase");

    // A card of its own in the middle of the window.
    let card = shell.bounds("backup-card");
    assert_eq!((card.0, card.2), (450.0, 540.0));
    // The twelve boxes stand in four rows of three.
    let first = shell.bounds("phrase-word-1");
    let fourth = shell.bounds("phrase-word-4");
    let third = shell.bounds("phrase-word-3");
    assert_eq!(fourth.1 - first.1, 44.0);
    assert_eq!(first.1, third.1);
    assert!(close(third.0 + third.2, card.0 + card.2 - 24.0));

    // Continue waits for "I wrote it down".
    assert!(shell.has_class("backup-continue", "inert"));
    shell.model.dispatch(Command::FinishBackup);
    assert!(step(&shell).is_some());
    shell.click("backup-written");
    assert!(shell.has_class("backup-written", "on"));
    shell.click("backup-continue");
    let state = shell.model.snapshot();
    assert_eq!(state.onboarding, None);
    assert_eq!(state.switcher.view, View::Home);
}

#[test]
fn copying_the_phrase_says_so() {
    let mut shell = Harness::with(fixtures::glass_backup(&Pictures::none()));
    shell.click("backup-copy");
    let toasts = shell.model.snapshot().toasts;
    assert_eq!(toasts.len(), 1);
    assert_eq!(toasts[0].text, "Recovery phrase copied");
}

#[test]
fn the_phrase_is_typed_into_twelve_boxes_through_one_input() {
    let mut shell = Harness::with(fixtures::glass_restore(&Pictures::none()));
    assert_eq!(shell.text("onboarding-title"), "Restore your identity");
    assert!(shell.has_class("restore-phrase", "current"));
    // Seven words are in, the eighth is being typed.
    assert_eq!(
        shell.text("restore-progress"),
        "7 of 12 words \u{b7} Paste the whole phrase to fill every box"
    );
    assert!(shell.has_class("phrase-word-8", "active"));
    assert!(!shell.has_class("phrase-word-7", "active"));

    // The input lies over all the boxes.
    let input = shell.bounds("restore-phrase-input");
    let first = shell.bounds("phrase-word-1");
    let last = shell.bounds("phrase-word-12");
    assert!(close(input.0, first.0) && close(input.1, first.1));
    assert!(close(input.0 + input.2, last.0 + last.2));
    assert!(close(input.1 + input.3, last.1 + last.3));

    // A pasted phrase fills every box, whatever separates the words.
    let phrase = shell.model.onboarding_phrase_signal();
    phrase.set(FIXTURE_PHRASE.join("\n").to_uppercase());
    shell.pass();
    assert_eq!(
        shell.text("restore-progress"),
        "12 of 12 words \u{b7} Paste the whole phrase to fill every box"
    );
    assert!(shell.has_class("phrase-word-12", "active"));
    // The first press reads the phrase and shows the key it makes; nothing
    // is restored yet.
    assert!(!shell.exists("restore-found"));
    let before = shell.bounds("restore-card").3;
    shell.click("restore-accept");
    assert!(step(&shell).is_some());
    assert_eq!(shell.text("restore-fingerprint"), FIXTURE_FINGERPRINT);
    assert_eq!(
        shell.text("restore-found-hint"),
        "Restore it only if this is your fingerprint. A word out of place makes another key."
    );
    assert_eq!(shell.bounds("restore-card").3, before + 15.0 + 84.0);
    let found = shell.bounds("restore-found");
    let accept = shell.bounds("restore-accept");
    assert!(
        found.1 + found.3 <= accept.1,
        "the key stands above the button"
    );
    // The second restores it.
    shell.click("restore-accept");
    let state = shell.model.snapshot();
    assert_eq!(state.onboarding, None);
    assert_eq!(state.switcher.view, View::Home);
}

/// What is drawn in the round picture: a letter, or a picture.
fn picture_shown(shell: &Harness) -> Vec<String> {
    let nodes = common::audit::nodes(&shell.tree);
    let parts = (0..nodes.len()).filter(|at| common::audit::is_in(&nodes, *at, "create-picture"));
    let said = |at: usize| nodes[at].text.clone();
    parts
        .map(|at| said(at).unwrap_or_else(|| nodes[at].tag.clone()))
        .collect()
}

#[test]
fn the_name_and_the_picture_are_there_again_after_a_look_at_the_way_back_in() {
    let mut shell = welcome();
    shell.model.onboarding_name_signal().set("Mila".to_owned());
    shell.pass();
    let is_picture = |shell: &Harness| {
        let shown = picture_shown(shell);
        let has = |part: &str| shown.iter().any(|here| here == part);
        assert_ne!(has("M"), has("PictureHost"), "{shown:?}");
        has("PictureHost")
    };
    assert!(!is_picture(&shell));
    let picture = Picture::from_bytes(vec![1, 2, 3]);
    let mut state = shell.model.snapshot();
    if let Some(Onboarding::Create(create)) = &mut state.onboarding {
        create.picture = Some(picture.clone());
    }
    shell.model.apply(state);
    shell.pass();
    assert!(is_picture(&shell));

    shell.model.dispatch(Command::ShowRestore);
    shell.pass();
    shell.click("restore-back");
    // The second click of two.
    shell.model.dispatch(Command::BackToCreate);
    shell.pass();
    let Some(Onboarding::Create(create)) = step(&shell) else {
        panic!("the first step");
    };
    assert_eq!(
        (create.name.as_str(), create.picture),
        ("Mila", Some(picture))
    );
    assert!(is_picture(&shell));
}

/// "Enter your recovery phrase": the key of the identity on record is
/// missing from the keystore. The phrase only, and "Use another identity"
/// in place of Back, which asks first.
#[test]
fn a_missing_key_asks_for_its_phrase_with_another_identity_beside() {
    let mut state = fixtures::glass_restore(&Pictures::none());
    state.onboarding = Some(Onboarding::Restore(RestoreIdentity::missing(
        FIXTURE_FINGERPRINT.to_owned(),
    )));
    let mut shell = Harness::with(state);
    assert_eq!(shell.text("onboarding-title"), "Enter your recovery phrase");
    assert_eq!(
        shell.text("restore-line"),
        "Your key is missing from this device's keystore. Its phrase brings it back."
    );
    assert!(shell.exists("restore-phrase-input"));
    for other in [
        "restore-passkey",
        "restore-key-file",
        "restore-hardware-key",
        "restore-back",
    ] {
        assert!(!shell.exists(other), "{other}");
    }
    // The card fits what it holds: the method list is one choice long.
    let card = shell.bounds("restore-card");
    let accept = shell.bounds("restore-accept");
    assert!(close(accept.1 + accept.3, card.1 + card.3 - 23.0));

    shell.click("restore-use-another");
    let Some(Prompt::Confirm(confirm)) = shell.model.snapshot().prompt else {
        panic!("a question first");
    };
    assert_eq!(confirm.title, "Use another identity?");
    assert_eq!(shell.text("prompt-title"), "Use another identity?");
    shell.click("prompt-accept");
    assert!(matches!(step(&shell), Some(Onboarding::Create(_))));
}

#[test]
fn a_phrase_that_is_short_or_wrong_is_refused_until_it_is_edited() {
    let mut shell = Harness::with(fixtures::glass_restore(&Pictures::none()));
    shell.click("restore-accept");
    assert_eq!(
        shell.text("restore-error"),
        "A recovery phrase has 12 words."
    );
    assert!(step(&shell).is_some());

    let phrase = shell.model.onboarding_phrase_signal();
    let mut wrong: Vec<&str> = FIXTURE_PHRASE.to_vec();
    wrong.swap(0, 1);
    phrase.set(wrong.join(" "));
    shell.pass();
    // The refusal belonged to the phrase it was given for.
    assert!(!shell.exists("restore-error"));
    shell.click("restore-accept");
    assert_eq!(
        shell.text("restore-error"),
        "These words do not make a key. Check their order and spelling."
    );
}

#[test]
fn the_ways_to_restore_are_one_choice_and_back_returns_to_creating() {
    let mut shell = welcome();
    shell.click("create-restore");
    assert!(matches!(
        step(&shell),
        Some(Onboarding::Restore(restore)) if restore.method == RestoreMethod::Phrase
    ));
    let open = shell.bounds("restore-card").3;

    // Another way closes the boxes of the phrase.
    shell.click("restore-key-file");
    assert!(shell.has_class("restore-key-file", "current"));
    assert!(!shell.exists("restore-phrase-input"));
    assert!(shell.exists("restore-choose-file"));
    assert_eq!(shell.bounds("restore-card").3, open - 209.0);
    shell.click("restore-passkey");
    assert!(!shell.exists("restore-choose-file"));

    shell.click("restore-back");
    assert!(matches!(step(&shell), Some(Onboarding::Create(_))));
    assert_eq!(shell.text("onboarding-title"), "Create your identity");
}

#[test]
fn a_low_window_keeps_the_title_and_the_button_of_a_step_in_sight() {
    // The smallest window, a laptop of 1920 x 1080 at 150 %, and one of
    // 1366 x 768: the card of a step is higher than each has room for.
    // Its middle scrolls; its title and its button stay.
    let pictures = Pictures::none();
    let steps = [
        (
            fixtures::glass_welcome(&pictures),
            "create-card",
            "create-identity",
        ),
        (
            fixtures::glass_restore(&pictures),
            "restore-card",
            "restore-accept",
        ),
        (
            fixtures::glass_backup(&pictures),
            "backup-card",
            "backup-continue",
        ),
    ];
    for (state, card, button) in steps {
        for size in [(1020_u32, 640_u32), (1280, 672), (1280, 720)] {
            let mut shell = Harness::with(state.clone());
            shell.tree.resize(size.0, size.1);
            shell.pass();
            shell.pass();
            let frame = shell.bounds(card);
            assert!(
                frame.1 >= 52.0 && frame.1 + frame.3 <= size.1 as f32,
                "{card} at {size:?} is at {frame:?}"
            );
            for part in ["onboarding-title", button] {
                let part_at = shell.bounds(part);
                assert!(
                    part_at.1 >= frame.1 && part_at.1 + part_at.3 <= frame.1 + frame.3,
                    "{part} of {card} at {size:?} is at {part_at:?}, the card at {frame:?}"
                );
            }
        }
    }
}
