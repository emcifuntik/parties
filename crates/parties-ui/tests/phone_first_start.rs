//! The first start on the phone: a name, the recovery phrase of the key that
//! was made, and the phrase of a key the user has. The words are on their page
//! and nowhere else.

mod common;

use common::{
    audit,
    entrance::{self, PHRASE, first_start, restore, step, write_down},
    looks::{fills, has_icon, ink, texts},
    phone::{KEYBOARD, Phone},
};
use lurq::{
    components::{ContentKind, KeyboardKind, ReturnKey},
    layout::quad::QuadContent,
};
use parties_ui::{
    Command,
    components::icon::Icon,
    fixtures::{FIXTURE_FINGERPRINT, FIXTURE_PHRASE},
    model::{
        CreateIdentity, KeyDialog, KeyHome, KeyKind, Onboarding, Picture, RestoreIdentity,
        RestoreMethod, ShellState,
    },
    theme::Tokens,
};

fn tokens(phone: &Phone) -> Tokens {
    Tokens::for_light(phone.window.model.light())
}

fn is_deaf(phone: &mut Phone, id: &str) -> bool {
    phone.window.has_class(id, "dim")
}

/// Everything that is written in the window: what every element holds, the
/// fields too, and what is painted.
fn written(phone: &mut Phone) -> String {
    let nodes = audit::nodes(&phone.window.tree);
    let held = nodes
        .into_iter()
        .flat_map(|node| [node.id, node.text])
        .flatten();
    let painted = phone.window.tree.painted_quads().into_iter();
    let painted = painted.filter_map(|quad| match quad.content {
        QuadContent::Text { text, .. } => Some(text.to_string()),
        _ => None,
    });
    held.chain(painted).collect::<Vec<_>>().join("\n")
}

/// What the state holds of a phrase: its `Debug` says nothing of that.
fn hidden(state: &ShellState) -> String {
    let mut words = Vec::new();
    match &state.onboarding {
        Some(Onboarding::Backup(backup)) => words.extend(backup.words.iter().cloned()),
        Some(Onboarding::Restore(restore)) => {
            words.push(restore.phrase.to_string());
            words.extend(
                restore
                    .asking
                    .iter()
                    .flat_map(|asked| asked.iter().cloned()),
            );
            let checked = restore.checked.iter();
            words.extend(checked.flat_map(|checked| checked.words.iter().cloned()));
        }
        Some(Onboarding::Create(_)) | None => {}
    }
    if let Some(KeyDialog::RecoveryPhrase(shown)) = &state.key_dialog {
        words.extend(shown.iter().cloned());
    }
    words.join("\n")
}

/// The words of `phrase` that are anywhere in the window or its state, but
/// for those the state has anyway ("echo" is a setting as well).
fn left_of(phone: &mut Phone, phrase: &[&str]) -> Vec<String> {
    let model = phone.window.model.clone();
    let state = model.snapshot();
    let state = format!("{state:?}") + &hidden(&state);
    let kept = model.onboarding_phrase_signal().get_untracked();
    let everything = written(phone) + &state + &kept;
    let anyway = format!("{:?}", entrance::home());
    phrase
        .iter()
        .filter(|word| !anyway.contains(**word))
        .filter(|word| everything.contains(**word))
        .map(|word| (*word).to_owned())
        .collect()
}

// --- The name ---

#[test]
fn the_first_start_asks_for_a_name_and_makes_the_key_on_the_phone() {
    let mut phone = Phone::new(first_start(""));
    assert_eq!(
        phone.window.text("phone-whole-title"),
        "What do your friends call you?"
    );
    assert_eq!(
        phone.window.text("phone-whole-line"),
        "A key for you is made on this phone and stays on it."
    );
    assert!(!phone.exists("phone-whole-back") && !phone.exists("phone-tabs"));
    // Without a name there is nothing to go on with.
    assert!(is_deaf(&mut phone, "phone-name-continue"));
    phone.press("phone-name-continue");
    assert_eq!(phone.sent(), []);

    let model = phone.window.model.clone();
    model.onboarding_name_signal().set("  ".to_owned());
    phone.settle();
    assert!(
        is_deaf(&mut phone, "phone-name-continue"),
        "spaces are none"
    );
    model.onboarding_name_signal().set("Mila".to_owned());
    phone.settle();
    phone.press("phone-name-continue");
    assert_eq!(phone.sent(), [Command::CreateIdentity]);
    assert!(phone.exists("phone-phrase"), "its phrase comes next");
}

#[test]
fn a_state_that_begins_with_another_home_for_the_key_gets_the_phone() {
    let create = CreateIdentity::new("Mila".to_owned(), KeyHome::Passkey);
    let mut phone = Phone::new(step(Onboarding::Create(create)));
    phone.press("phone-name-continue");
    assert_eq!(
        phone.sent(),
        [
            Command::SetKeyHome(KeyHome::Device),
            Command::CreateIdentity
        ]
    );
}

#[test]
fn return_on_the_name_goes_on() {
    let mut phone = Phone::new(first_start(""));
    let told = entrance::traits(&mut phone, "phone-name");
    assert_eq!(told.2, ReturnKey::Go);
    phone.window.key("Enter");
    assert_eq!(phone.sent(), [], "not without a name");
    let name = phone.window.model.onboarding_name_signal();
    name.set("Mila".to_owned());
    phone.settle();
    phone.window.key("Enter");
    assert_eq!(phone.sent(), [Command::CreateIdentity]);
}

#[test]
fn while_the_key_is_made_nothing_can_be_pressed_and_a_failure_ends_that() {
    let mut phone = Phone::new(first_start("Mila"));
    let making = |making: bool| {
        move |state: &mut parties_ui::model::ShellState| {
            if let Some(Onboarding::Create(create)) = &mut state.onboarding {
                create.making = making;
            }
        }
    };
    phone.change(making(true));
    for id in ["phone-name-continue", "phone-have-key"] {
        assert!(is_deaf(&mut phone, id), "{id}");
        phone.press(id);
    }
    phone.press("phone-name");
    phone.window.key("Enter");
    assert_eq!(phone.sent(), []);
    phone.change(making(false));
    assert!(!is_deaf(&mut phone, "phone-name-continue"));
}

#[test]
fn the_picture_is_a_plus_until_one_was_chosen() {
    let mut phone = Phone::new(first_start("Mila"));
    let (_, _, width, height) = phone.bounds("phone-choose-picture");
    assert_eq!((width, height), (64.0, 64.0));
    let look = tokens(&phone);
    assert!(has_icon(
        &mut phone,
        "phone-choose-picture",
        Icon::Plus,
        look.text
    ));
    phone.slow_core();
    phone.press("phone-choose-picture");
    assert_eq!(phone.sent(), [Command::ChangePicture]);
    // The page that adjusts it lies over this one.
    let crop = entrance::picture().crop;
    phone.change(|state| state.crop = crop);
    assert!(phone.exists("phone-picture-square") && !phone.exists("phone-name"));
    phone.change(|state| state.crop = None);
    assert!(phone.exists("phone-name"));
}

#[test]
fn only_the_phone_and_only_the_phrase_are_offered() {
    let mut phone = Phone::new(first_start("Mila"));
    let shown = written(&mut phone);
    for word in [
        "Passkey",
        "Hardware key",
        "Key file",
        "Where your key lives",
    ] {
        assert!(!shown.contains(word), "{word} on the first page");
    }
    phone.press("phone-have-key");
    assert_eq!(
        phone.sent(),
        [
            Command::ShowRestore,
            Command::SetRestoreMethod(RestoreMethod::Phrase)
        ]
    );
    let shown = written(&mut phone);
    for word in ["Passkey", "Hardware key", "Key file", "another identity"] {
        assert!(!shown.contains(word), "{word} on the way back in");
    }
}

// --- What "back" does ---

#[test]
fn back_leaves_the_first_page_to_the_system_and_the_phrase_where_it_is() {
    let mut phone = Phone::new(first_start("Mila"));
    assert!(!phone.back(), "there is nothing before it");
    assert_eq!(phone.sent(), []);

    let mut phone = Phone::new(write_down());
    assert!(!phone.exists("phone-whole-back"));
    assert!(phone.back(), "it is taken, and nothing happens");
    assert_eq!(phone.sent(), []);
    assert!(phone.exists("phone-phrase"));

    let mut phone = Phone::new(restore(""));
    phone.press("phone-whole-back");
    assert_eq!(phone.sent(), [Command::BackToCreate]);
    assert!(phone.exists("phone-name"));

    // A known identity whose key is gone has nothing before it either.
    let missing = RestoreIdentity::missing(FIXTURE_FINGERPRINT.to_owned());
    let mut phone = Phone::new(step(Onboarding::Restore(missing)));
    assert!(!phone.exists("phone-whole-back"));
    assert!(!phone.back());
    assert_eq!(phone.sent(), []);
}

#[test]
fn the_way_back_from_the_phrase_finds_the_name_and_the_picture_again() {
    let mut state = first_start("");
    let picture = Picture::from_bytes(vec![1, 2, 3]);
    if let Some(Onboarding::Create(create)) = &mut state.onboarding {
        create.picture = Some(picture.clone());
    }
    let mut phone = Phone::new(state);
    let name = phone.window.model.onboarding_name_signal();
    name.set("Mila".to_owned());
    phone.press("phone-have-key");
    let phrase = phone.window.model.onboarding_phrase_signal();
    phrase.set(FIXTURE_PHRASE.join(" "));
    phone.settle();
    phone.press("phone-whole-back");
    assert_eq!(name.get_untracked(), "Mila");
    let Some(Onboarding::Create(create)) = phone.window.model.snapshot().onboarding else {
        panic!("the first page");
    };
    assert_eq!(
        (create.name.as_str(), create.picture),
        ("Mila", Some(picture))
    );
    assert!(written(&mut phone).contains("Mila"));

    phone.press("phone-have-key");
    assert_eq!(phrase.get_untracked(), "");
}

/// A link that is opened during the first start waits. "Back" does nothing to
/// it, because nobody sees it.
#[test]
fn what_waits_for_the_first_start_is_neither_seen_nor_left() {
    let mut state = first_start("Mila");
    state.join = entrance::join_whole(parties_ui::model::JoinServer::NotAsked).join;
    let mut phone = Phone::new(state);
    assert!(phone.exists("phone-name") && !phone.exists("phone-join-page"));
    assert!(!phone.back());
    assert_eq!(phone.sent(), []);
    phone.change(|state| state.onboarding = None);
    assert!(phone.exists("phone-join-page"));
}

// --- The phrase that is written down ---

#[test]
fn the_phrase_has_its_order_and_continue_waits_for_it_to_be_written() {
    let mut phone = Phone::new(write_down());
    let numbered: Vec<String> = PHRASE
        .iter()
        .enumerate()
        .flat_map(|(index, word)| [(index + 1).to_string(), (*word).to_owned()])
        .collect();
    assert_eq!(texts(&phone, "phone-phrase"), numbered);
    // Two columns: the seventh stands beside the first.
    let at = |phone: &Phone, word: &str| {
        let nodes = audit::nodes(&phone.window.tree);
        let node = nodes.iter().find(|node| node.text.as_deref() == Some(word));
        node.expect("the word").middle()
    };
    let (first, second, seventh) = (
        at(&phone, PHRASE[0]),
        at(&phone, PHRASE[1]),
        at(&phone, PHRASE[6]),
    );
    assert_eq!(first.1 + 40.0, second.1);
    assert!(seventh.0 > first.0 && seventh.1 == first.1);

    assert!(is_deaf(&mut phone, "phone-phrase-continue"));
    phone.press("phone-phrase-continue");
    assert_eq!(phone.sent(), []);
    phone.press("phone-phrase-written");
    assert_eq!(phone.sent(), [Command::SetPhraseWritten(true)]);
    assert!(!is_deaf(&mut phone, "phone-phrase-continue"));
    let accent = tokens(&phone).accent;
    assert_eq!(
        fills(&mut phone, "phone-phrase-written", (18.0, 18.0)),
        [accent]
    );
    phone.press("phone-phrase-continue");
    assert_eq!(phone.sent()[0], Command::FinishBackup);
    assert!(phone.exists("phone-parties"));
}

/// "I wrote it down" comes up where "Continue" of the first page was, and a
/// key is made quickly: the second tap of two has written nothing down.
#[test]
fn the_second_tap_on_the_first_page_does_not_say_the_phrase_is_written() {
    let mut phone = Phone::new(first_start("Mila"));
    let (x, y, width, height) = phone.bounds("phone-name-continue");
    let place = (x + width / 2.0, y + height / 2.0);
    phone.window.click_at(place);
    phone.advance(150);
    let (_, top, _, height) = phone.bounds("phone-phrase-written");
    assert!(
        (top..top + height).contains(&place.1),
        "it is there by now, under the finger"
    );
    phone.window.click_at(place);
    phone.advance(150);
    assert_eq!(phone.sent(), [Command::CreateIdentity]);
    assert!(is_deaf(&mut phone, "phone-phrase-continue"));

    // Once it can have been read, one tap is enough.
    phone.advance(400);
    phone.window.click_at(place);
    assert_eq!(phone.sent(), [Command::SetPhraseWritten(true)]);
    // And another takes it back at once: the words are still the same.
    phone.advance(20);
    phone.window.click_at(place);
    assert_eq!(phone.sent(), [Command::SetPhraseWritten(false)]);
}

#[test]
fn nothing_copies_the_phrase_or_saves_it() {
    let mut phone = Phone::new(write_down());
    let shown = written(&mut phone);
    for word in ["Copy", "Save as", "Download"] {
        assert!(!shown.contains(word), "{word}");
    }
}

#[test]
fn the_words_that_were_shown_are_gone_with_the_page() {
    let mut phone = Phone::new(write_down());
    phone.with_motion();
    assert_eq!(
        left_of(&mut phone, &PHRASE).len(),
        12,
        "the page shows them"
    );
    phone.press("phone-phrase-written");
    phone.press("phone-phrase-continue");
    assert_eq!(left_of(&mut phone, &PHRASE), Vec::<String>::new());
    assert!(phone.window.model.snapshot().toasts.is_empty());
}

// --- The phrase that is typed ---

fn types(phone: &mut Phone, phrase: &str) {
    let signal = phone.window.model.onboarding_phrase_signal();
    signal.set(phrase.to_owned());
    phone.settle();
}

#[test]
fn a_phrase_is_read_first_and_its_key_is_said_to_be_ones_own() {
    let mut phone = Phone::new(restore(""));
    assert!(is_deaf(&mut phone, "phone-restore-accept"));
    types(&mut phone, &FIXTURE_PHRASE[..11].join(" "));
    assert!(is_deaf(&mut phone, "phone-restore-accept"));
    types(&mut phone, &FIXTURE_PHRASE.join(" "));
    assert_eq!(phone.window.text("phone-phrase-progress"), "12 of 12 words");
    assert_eq!(texts(&phone, "phone-restore-accept"), ["Restore"]);
    phone.press("phone-restore-accept");
    assert_eq!(phone.sent(), [Command::RestoreIdentity]);
    assert_eq!(
        phone.window.text("phone-phrase-fingerprint"),
        FIXTURE_FINGERPRINT
    );
    assert_eq!(texts(&phone, "phone-restore-accept"), ["Restore this key"]);

    // Another word makes another key, which is read again.
    types(&mut phone, &PHRASE.join(" "));
    assert!(!phone.exists("phone-phrase-key"));
    assert_eq!(texts(&phone, "phone-restore-accept"), ["Restore"]);

    types(&mut phone, &FIXTURE_PHRASE.join(" "));
    phone.advance(700);
    phone.press("phone-restore-accept");
    assert!(phone.exists("phone-parties"));
}

/// "Restore" becomes "Restore this key" under the finger: the second tap of
/// two, and Return, store no key that nobody looked at.
#[test]
fn a_key_nobody_looked_at_is_not_stored() {
    let mut phone = Phone::new(restore(&FIXTURE_PHRASE.join(" ")));
    phone.window.click("phone-restore-accept");
    assert_eq!(phone.sent(), [Command::RestoreIdentity]);
    phone.window.pass();
    assert!(phone.exists("phone-phrase-key"));
    for later in [0, 500] {
        phone.advance(later);
        phone.window.click("phone-restore-accept");
        assert_eq!(phone.sent(), [], "after {later} ms");
    }

    phone.press("phone-phrase-input");
    phone.window.key("Enter");
    phone.settle();
    assert_eq!(phone.sent(), []);
    phone.press("phone-restore-accept");
    assert_eq!(phone.sent()[0], Command::RestoreIdentity);
}

#[test]
fn a_phrase_that_is_read_already_is_not_sent_again() {
    let phrase = FIXTURE_PHRASE.join(" ");
    let mut phone = Phone::new(restore(&phrase));
    phone.change(|state| {
        if let Some(Onboarding::Restore(restore)) = &mut state.onboarding {
            restore.asking = Some(restore.words().into());
        }
    });
    assert!(is_deaf(&mut phone, "phone-restore-accept"));
    phone.press("phone-restore-accept");
    assert_eq!(phone.sent(), []);
}

#[test]
fn a_phrase_that_is_none_says_so_in_its_place() {
    let mut phone = Phone::new(restore(&PHRASE.join(" ")));
    phone.press("phone-restore-accept");
    let danger = tokens(&phone).danger_label;
    assert_eq!(ink(&mut phone, "phone-refused"), [danger]);
    let error = phone.window.text("phone-refused");
    assert!(PHRASE.iter().all(|word| !error.contains(word)), "{error}");
    assert!(phone.window.model.snapshot().toasts.is_empty());
    assert!(!is_deaf(&mut phone, "phone-restore-accept"), "try again");
}

#[test]
fn what_was_typed_is_gone_with_the_step() {
    // By going back, and by the key that was brought back.
    let mut phone = Phone::new(restore(&PHRASE.join(" ")));
    phone.with_motion();
    assert_eq!(left_of(&mut phone, &PHRASE).len(), 12);
    phone.back();
    assert!(phone.exists("phone-name"));
    assert_eq!(left_of(&mut phone, &PHRASE), Vec::<String>::new());
    // The page that comes next time is empty.
    phone.press("phone-have-key");
    assert_eq!(left_of(&mut phone, &PHRASE), Vec::<String>::new());

    let mut phone = Phone::new(restore(&FIXTURE_PHRASE.join(" ")));
    phone.with_motion();
    phone.press("phone-restore-accept");
    phone.press("phone-restore-accept");
    assert!(phone.exists("phone-parties"));
    assert_eq!(left_of(&mut phone, &FIXTURE_PHRASE), Vec::<String>::new());
}

/// The words are in no tooltip and no name while they are on show: the one
/// place is the field, and the one of the page that shows them its texts.
#[test]
fn the_words_are_named_nowhere() {
    let mut phone = Phone::new(restore(&PHRASE.join(" ")));
    let field = phone.bounds("phone-phrase-input");
    phone.window.tree.mouse_move(field.0 + 30.0, field.1 + 30.0);
    phone.settle();
    let nodes = audit::nodes(&phone.window.tree);
    let outside: Vec<String> = (0..nodes.len())
        .filter(|index| !audit::is_in(&nodes, *index, "phone-phrase-input"))
        .filter_map(|index| nodes[index].text.clone())
        .filter(|text| PHRASE.iter().any(|word| text.contains(word)))
        .collect();
    assert_eq!(outside, Vec::<String>::new());
}

#[test]
fn the_field_of_the_phrase_corrects_nothing_and_has_a_space() {
    let mut phone = Phone::new(restore(""));
    let told = entrance::traits(&mut phone, "phone-phrase-input");
    assert_eq!(
        told,
        (KeyboardKind::Email, ContentKind::None, ReturnKey::Done)
    );
    // Return on a phrase that is not whole only sends the keyboard away.
    phone.safe_area(KEYBOARD);
    phone.press("phone-phrase-input");
    phone.window.key("Enter");
    phone.settle();
    assert_eq!(phone.window.focused(), None);
    assert_eq!(phone.sent(), []);
    let typed = phone.window.model.onboarding_phrase_signal();
    assert_eq!(typed.get_untracked(), "", "and breaks no line");
}

#[test]
fn a_known_identity_takes_its_phrase_whatever_kept_its_key() {
    let missing = RestoreIdentity::missing(FIXTURE_FINGERPRINT.to_owned());
    let mut phone = Phone::new(step(Onboarding::Restore(missing)));
    assert_eq!(
        phone.window.text("phone-whole-hint"),
        "Your key is missing from this device's keystore. Its phrase brings it back."
    );
    types(&mut phone, &FIXTURE_PHRASE.join(" "));
    phone.press("phone-restore-accept");
    assert_eq!(phone.sent()[0], Command::RestoreIdentity);
    assert!(phone.exists("phone-parties"), "nothing else is asked");

    // One that a passkey keeps has a phrase as well.
    let locked = RestoreIdentity::locked(FIXTURE_FINGERPRINT.to_owned(), KeyKind::Passkey);
    let mut phone = Phone::new(step(Onboarding::Restore(locked)));
    types(&mut phone, &FIXTURE_PHRASE.join(" "));
    phone.press("phone-restore-accept");
    assert_eq!(
        phone.sent()[..2],
        [
            Command::SetRestoreMethod(RestoreMethod::Phrase),
            Command::RestoreIdentity
        ]
    );

    // One of a hardware key has none: there is nothing to write into.
    let locked = RestoreIdentity::locked(FIXTURE_FINGERPRINT.to_owned(), KeyKind::HardwareKey);
    let mut phone = Phone::new(step(Onboarding::Restore(locked)));
    assert!(!phone.exists("phone-phrase-input") && !phone.exists("phone-restore-accept"));
}
