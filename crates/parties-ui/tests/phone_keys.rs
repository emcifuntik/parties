//! "Keys": the key of this phone, the others, and the recovery phrase, which
//! is there for as long as its sheet and no longer.

mod common;

use common::{
    entrance::{first_contact, join_whole},
    looks::{SIZES, cut, has_icon, ink, look, texts},
    own::{me, other_keys, page, page_at},
    phone::Phone,
};
use parties_ui::{
    Command,
    components::icon::Icon,
    fixtures::FIXTURE_PHRASE,
    model::{
        Confirm, ConfirmAction, JoinServer, KeyDialog, KeyFault, KeyKind, KeyProblem, KeyStorage,
        KeyTask, Prompt, SettingsPage, ShellState, View,
    },
    theme::Tokens,
};

const SHEET: &str = "phone-phrase-sheet";

fn tokens(phone: &Phone) -> Tokens {
    Tokens::for_light(phone.window.model.light())
}

fn phrase(state: &mut ShellState) {
    let words = FIXTURE_PHRASE.map(str::to_owned).to_vec();
    state.key_dialog = Some(KeyDialog::RecoveryPhrase(words.into()));
}

/// Whether a word of the phrase is anywhere in the window or in the state.
fn holds_words(phone: &Phone) -> bool {
    let shown = common::audit::nodes(&phone.window.tree);
    let is_shown = shown.iter().any(|node| {
        node.text
            .as_deref()
            .is_some_and(|text| FIXTURE_PHRASE.contains(&text))
    });
    is_shown || phone.window.model.snapshot().key_dialog.is_some()
}

#[test]
fn the_key_of_this_phone_stands_first_with_all_of_its_fingerprint() {
    for size in SIZES {
        let mut phone = page_at(me(), "keys", size);
        let tokens = tokens(&phone);
        assert_eq!(phone.title(), "Keys");
        let fingerprint = phone.window.model.identity().fingerprint;
        let says = texts(&phone, "phone-key-here");
        assert_eq!(says, ["This phone", &fingerprint, "Used now"]);
        assert_eq!(cut(&phone), [] as [String; 0]);
        let (_, y, _, height) = phone.bounds("phone-key-here");
        assert!(height >= 64.0);
        assert!(phone.bounds("phone-keys-list").1 <= y);
        let sign = Icon::Fingerprint;
        assert!(has_icon(
            &mut phone,
            "phone-key-here",
            sign,
            tokens.text_secondary
        ));
        // This one is not taken away: with it the user would be nobody.
        assert!(!phone.exists("phone-key-0-remove"));
    }
}

#[test]
fn another_key_is_taken_away_after_a_question() {
    let mut state = me();
    state.keys.keys = other_keys();
    let mut phone = page(state, "keys");
    let tokens = tokens(&phone);
    let detail = "Added 11 Nov 2026, last used today";
    assert_eq!(
        texts(&phone, "phone-key-3"),
        ["Passkey of the laptop", detail]
    );
    let quiet = tokens.text_secondary;
    assert!(has_icon(
        &mut phone,
        "phone-key-3",
        Icon::Fingerprint,
        quiet
    ));
    assert!(has_icon(&mut phone, "phone-key-8", Icon::Key, quiet));
    let (_, _, width, height) = phone.bounds("phone-key-8-remove");
    assert_eq!((width, height), (44.0, 44.0));
    phone.slow_core();
    phone.sent();
    phone.press("phone-key-8-remove");
    assert_eq!(phone.sent(), [Command::RemoveKey(8)]);
    assert!(phone.exists("phone-key-8"), "nothing happened yet");
    phone.change(|state| {
        state.prompt = Some(Prompt::Confirm(Confirm {
            action: ConfirmAction::RemoveKey(8),
            title: "Remove Blue key?".to_owned(),
            body: "It no longer signs you in.".to_owned(),
            accept: "Remove".to_owned(),
        }));
    });
    assert_eq!(texts(&phone, "sheet")[0], "Remove Blue key?");
    phone.change(|state| {
        state.prompt = None;
        state.keys.keys.remove(1);
    });
    assert!(!phone.exists("phone-key-8"));
    assert!(phone.exists("phone-key-3"));
}

#[test]
fn the_words_are_there_with_their_sheet_and_gone_with_it() {
    type Way = (&'static str, fn(&mut Phone));
    let leave: [Way; 4] = [
        ("close", |phone| phone.tap_in_sheet("phone-phrase-close")),
        ("back", |phone| {
            phone.back();
        }),
        ("a tap beside it", |phone| phone.tap((195.0, 60.0))),
        ("a finger that drags it down", |phone| {
            let (x, y, width, _) = phone.in_sheet("sheet");
            let middle = x + width / 2.0;
            phone.swipe((middle, y + 10.0), (middle, y + 500.0));
        }),
    ];
    for (what, leave) in leave {
        let mut phone = page(me(), "keys");
        assert!(!holds_words(&phone));
        phone.sent();
        phone.press("phone-show-phrase");
        assert_eq!(phone.sent(), [Command::ShowRecoveryPhrase]);
        let shown = texts(&phone, SHEET);
        assert_eq!(shown[0], "Your recovery phrase");
        for word in FIXTURE_PHRASE {
            assert!(shown.iter().any(|here| here == word), "{word}");
        }
        let muted = tokens(&phone).text_secondary;
        assert!(ink(&mut phone, SHEET).contains(&muted), "the warning");
        leave(&mut phone);
        assert_eq!(phone.sent(), [Command::KeyDialogCancel], "{what}");
        assert!(!holds_words(&phone), "{what}");
        assert_eq!(phone.title(), "Keys", "{what}");
    }
}

/// The words of a state that shows nothing of them must not wait for the page.
#[test]
fn words_that_come_after_the_page_was_left_are_let_go_of() {
    let mut phone = page(me(), "keys");
    phone.back();
    phone.sent();
    phone.change(phrase);
    assert!(!phone.exists("sheet"));
    assert_eq!(phone.sent(), [Command::KeyDialogCancel]);
    assert!(!holds_words(&phone));

    // The page is left from outside while they are on show.
    let mut phone = page(me(), "keys");
    phone.press("phone-show-phrase");
    phone.sent();
    phone.change(|state| state.switcher.view = View::Home);
    assert!(phone.sent().contains(&Command::KeyDialogCancel));
    assert!(!holds_words(&phone));
}

/// The words are over "Keys" and over nothing else: a link that is opened,
/// or a question about the key of a party, has the whole window.
#[test]
fn a_page_of_the_whole_window_takes_the_words_away() {
    type Comes = (&'static str, fn(&mut ShellState));
    let pages: [Comes; 2] = [
        ("phone-join-page", |state| {
            state.join = join_whole(JoinServer::NotAsked).join;
        }),
        ("phone-check-key", |state| {
            state.trust = Some(first_contact(false));
        }),
    ];
    for (id, comes) in pages {
        let mut phone = page(me(), "keys");
        phone.press("phone-show-phrase");
        assert!(holds_words(&phone));
        phone.sent();
        phone.change(comes);
        assert!(phone.exists(id));
        assert!(!phone.exists("sheet"), "{id}");
        assert_eq!(phone.sent(), [Command::KeyDialogCancel], "{id}");
        assert!(!holds_words(&phone), "{id}");
        // Words that come only now are not kept for the way back either.
        phone.change(phrase);
        assert_eq!(phone.sent(), [Command::KeyDialogCancel], "{id}");
        phone.back();
        assert_eq!(phone.title(), "Keys");
        assert!(!phone.exists("sheet"), "{id}");
    }
}

#[test]
fn what_else_is_said_about_a_key_is_no_layer_of_the_phone() {
    let mut phone = page(me(), "keys");
    phone.sent();
    phone.change(|state| {
        let (kind, task) = (KeyKind::Passkey, KeyTask::Unlock);
        let problem = KeyProblem::new(KeyFault::Unavailable, kind, task);
        state.key_dialog = Some(KeyDialog::Problem(problem));
    });
    assert_eq!(phone.sent(), [Command::KeyDialogCancel]);
    assert!(!phone.exists("sheet"));
    // Also while the core has not answered: "back" goes where it is seen to.
    phone.slow_core();
    phone.change(|state| state.key_dialog = Some(KeyDialog::PasskeyIntro));
    phone.sent();
    assert!(phone.back());
    let left = Command::ShowSettingsPage(SettingsPage::Profile);
    assert_eq!(phone.sent().first(), Some(&left));
}

#[test]
fn words_are_offered_only_for_a_key_that_has_them() {
    for (storage, has_phrase, count) in [
        (KeyStorage::Device, true, "3 keys"),
        (KeyStorage::Passkey, false, "3 keys"),
        (KeyStorage::HardwareKey, false, "2 keys"),
    ] {
        let mut state = me();
        state.home.identity.key = storage;
        state.keys.keys = other_keys();
        let mut phone = page(state, "keys");
        assert_eq!(phone.exists("phone-show-phrase"), has_phrase, "{storage:?}");
        let is_here = storage != KeyStorage::HardwareKey;
        assert_eq!(phone.exists("phone-key-here"), is_here, "{storage:?}");
        phone.back();
        assert_eq!(phone.window.text("phone-you-keys-value"), count);
    }
}

#[test]
fn the_sheet_with_the_words_fits_every_window() {
    for size in SIZES {
        let mut phone = page_at(me(), "keys", size);
        phone.change(phrase);
        assert!(phone.exists(SHEET));
        look(&mut phone, "the words", false);
        assert_eq!(cut(&phone), [] as [String; 0], "{size:?}");
    }
}
