//! Headless tests of the dialogs about keys.

mod common;

use common::{Harness, close};
use parties_ui::{
    Command,
    fixtures::{self, Pictures, WRONG_PIN},
    model::{
        KeyDialog, KeyHome, KeyKind, KeyLinkState, KeyOffer, KeyProblem, PinField, Prompt,
        RestoreMethod, SettingsPage, ShellState, ToastKind,
    },
};

fn dialog_of(name: &str) -> Harness {
    Harness::with(
        fixtures::glass_key_dialog(&Pictures::none(), name).expect("a dialog of that name"),
    )
}

fn open(shell: &Harness) -> Option<KeyDialog> {
    shell.model.snapshot().key_dialog
}

/// The dialog is 440 wide, in the middle of the window, 20 px above it.
fn assert_placed(shell: &mut Harness, height: f32) {
    let bounds = shell.bounds("key-dialog");
    assert_eq!((bounds.0, bounds.2, bounds.3), (500.0, 440.0, height));
    // On whole pixels, also where the height is odd.
    assert!(close(bounds.1, ((900.0 - height) / 2.0 - 20.0).round()));
}

#[test]
fn every_dialog_has_the_size_of_its_frame() {
    for (name, height, title) in [
        ("unlock", 294.0, "Unlock with your passkey"),
        ("intro", 353.0, "Keep your key in a passkey"),
        ("linked", 320.0, "Passkey added"),
        ("problem", 332.0, "This passkey cannot hold your key"),
        ("touch", 294.0, "Touch your security key"),
        ("pin", 336.0, "Enter the PIN of your key"),
        ("name", 354.0, "Add a hardware key"),
        ("no-key", 332.0, "No security key found"),
    ] {
        let mut shell = dialog_of(name);
        assert_placed(&mut shell, height);
        assert_eq!(shell.text("key-dialog-title"), title, "{name}");
        // The buttons end 24 px above the edge of the dialog.
        let dialog = shell.bounds("key-dialog");
        let last = if shell.exists("key-dialog-accept") {
            shell.bounds("key-dialog-accept")
        } else {
            shell.bounds("key-dialog-cancel")
        };
        assert!(
            close(last.1 + last.3, dialog.1 + dialog.3 - 24.0),
            "{name}: the buttons end at {}, the dialog at {}",
            last.1 + last.3,
            dialog.1 + dialog.3
        );
        assert!(close(last.0 + last.2, dialog.0 + dialog.2 - 24.0), "{name}");
    }
    assert!(fixtures::glass_key_dialog(&Pictures::none(), "nothing").is_none());
}

#[test]
fn a_wait_is_answered_by_the_system_not_by_a_button() {
    let mut shell = dialog_of("unlock");
    assert!(!shell.exists("key-dialog-accept"));
    shell.model.dispatch(Command::KeyDialogAccept);
    assert!(matches!(open(&shell), Some(KeyDialog::Waiting(_))));
    // A passkey can give way to another key; a touch can only be cancelled.
    assert!(shell.exists("key-dialog-alternative"));
    shell.click("key-dialog-alternative");
    assert_eq!(open(&shell), None);

    let mut shell = dialog_of("touch");
    assert!(!shell.exists("key-dialog-alternative"));
    shell.click("key-dialog-cancel");
    assert_eq!(open(&shell), None);
    assert!(!shell.exists("key-dialog"));
}

#[test]
fn the_keys_page_adds_a_passkey_through_its_dialogs() {
    let mut shell = Harness::settings(SettingsPage::Keys);
    let before = shell.model.snapshot().keys.keys.len();
    shell.model.dispatch(Command::AddPasskey);
    shell.pass();
    assert_eq!(open(&shell), Some(KeyDialog::PasskeyIntro));
    assert!(shell.exists("key-dialog-points"));

    shell.click("key-dialog-accept");
    let Some(KeyDialog::PasskeyLinked(lines)) = open(&shell) else {
        panic!("the parties it is linked to come next");
    };
    assert_eq!(lines.len(), 4);
    assert_eq!(lines[2].state, KeyLinkState::Linking);
    for index in 0..4 {
        assert!(shell.exists(&format!("key-link-{index}")));
    }
    let keys = shell.model.snapshot().keys.keys;
    assert_eq!(keys.len(), before + 1);
    assert_eq!(keys.last().unwrap().kind, KeyKind::Passkey);

    shell.click("key-dialog-accept");
    assert_eq!(open(&shell), None);
}

#[test]
fn a_hardware_key_is_added_under_the_name_typed() {
    let mut shell = Harness::settings(SettingsPage::Keys);
    let before = shell.model.snapshot().keys.keys.len();
    shell.model.dispatch(Command::AddHardwareKey);
    shell.pass();
    assert!(shell.has_class("key-step-1", "done"));
    assert!(shell.has_class("key-step-2", "done"));
    assert!(!shell.has_class("key-step-3", "done"));
    assert_eq!(
        shell.model.key_dialog_text_signal().get_untracked(),
        "YubiKey 5C NFC"
    );

    // A key needs a name.
    shell.model.key_dialog_text_signal().set("  ".to_owned());
    shell.pass();
    assert!(shell.has_class("key-dialog-accept", "inert"));
    shell.model.dispatch(Command::KeyDialogAccept);
    assert!(open(&shell).is_some());

    shell
        .model
        .key_dialog_text_signal()
        .set(" Spare key ".to_owned());
    shell.pass();
    shell.click("key-dialog-accept");
    assert_eq!(open(&shell), None);
    let keys = shell.model.snapshot().keys.keys;
    assert_eq!(keys.len(), before + 1);
    let added = keys.last().unwrap();
    assert_eq!(
        (added.kind, added.name.as_str()),
        (KeyKind::HardwareKey, "Spare key")
    );

    // Cancel adds nothing.
    shell.model.dispatch(Command::AddHardwareKey);
    shell.pass();
    shell.click("key-dialog-cancel");
    assert_eq!(shell.model.snapshot().keys.keys.len(), before + 1);
}

#[test]
fn a_wrong_pin_costs_an_attempt() {
    let mut shell = dialog_of("pin");
    assert_eq!(shell.text("key-pin-attempts"), "3 attempts left");
    assert!(!shell.has_class("key-pin-show", "on"));
    shell.click("key-pin-show");
    assert!(shell.has_class("key-pin-show", "on"));

    let field = shell.model.pin_field(PinField::First);
    field.set(WRONG_PIN.to_owned());
    shell.pass();
    shell.click("key-dialog-accept");
    let Some(KeyDialog::Pin(pin)) = open(&shell) else {
        panic!("the dialog stays for another try");
    };
    assert_eq!(pin.attempts_left, 2);
    assert!(!pin.typed, "the wrong PIN is cleared");
    assert_eq!(field.get_untracked(), "");
    assert_eq!(
        shell.text("key-pin-attempts"),
        "Wrong PIN. 2 attempts left."
    );

    // Nothing typed, nothing sent.
    shell.click("key-dialog-accept");
    assert!(matches!(open(&shell), Some(KeyDialog::Pin(pin)) if pin.attempts_left == 2));

    field.set("482913".to_owned());
    shell.pass();
    shell.click("key-dialog-accept");
    assert_eq!(open(&shell), None);
}

#[test]
fn a_problem_offers_another_try_and_a_way_around() {
    let mut shell = dialog_of("problem");
    assert!(shell.exists("key-dialog-problem"));
    shell.click("key-dialog-accept");
    assert_eq!(open(&shell), Some(KeyDialog::PasskeyIntro));

    let mut shell = dialog_of("no-key");
    shell.click("key-dialog-accept");
    assert!(matches!(
        open(&shell),
        Some(KeyDialog::Waiting(wait)) if wait.kind == KeyKind::HardwareKey
    ));

    let mut shell = dialog_of("no-key");
    assert_eq!(
        open(&shell),
        Some(KeyDialog::Problem(KeyProblem::NO_HARDWARE_KEY))
    );
    shell.click("key-dialog-alternative");
    assert_eq!(open(&shell), None);
}

/// "Use another identity" sits on the card of the identity and asks first,
/// saying what is lost.
#[test]
fn another_identity_is_offered_on_the_keys_page_and_asks_first() {
    let mut shell = Harness::settings(SettingsPage::Keys);
    let card = shell.bounds("settings-identity");
    let button = shell.bounds("keys-use-another-identity");
    assert!(button.0 + button.2 <= card.0 + card.2 && button.1 >= card.1);
    shell.click("keys-use-another-identity");
    let Some(Prompt::Confirm(confirm)) = shell.model.snapshot().prompt else {
        panic!("a question first");
    };
    assert_eq!(confirm.title, "Use another identity?");
    assert_eq!(
        confirm.body,
        "Your key is removed from this device. Unless you keep its recovery phrase, it is lost, and with it your membership of every party."
    );
    assert_eq!(confirm.accept, "Remove my key");
    shell.click("prompt-cancel");
    assert_eq!(shell.model.snapshot().prompt, None);
    assert_eq!(shell.model.snapshot().onboarding, None);
}

#[test]
fn the_keys_page_shows_the_recovery_phrase_while_its_dialog_is_open() {
    let mut shell = Harness::settings(SettingsPage::Keys);
    assert!(!shell.exists("phrase-word-1"));
    shell.click("keys-show-recovery-phrase");
    let Some(KeyDialog::RecoveryPhrase(words)) = open(&shell) else {
        panic!("the words are shown");
    };
    assert_eq!(words.len(), 12);

    // As wide as the twelve boxes need, in the middle of the window.
    let bounds = shell.bounds("key-dialog");
    assert_eq!((bounds.0, bounds.2), (450.0, 540.0));
    let height = 48.0 + 24.0 + 4.0 + 40.0 + 14.0 + 168.0 + 20.0 + 36.0;
    assert!(close(bounds.3, height));
    assert_eq!(shell.text("key-dialog-title"), "Your recovery phrase");
    for word in 1..=12 {
        assert!(shell.exists(&format!("phrase-word-{word}")));
    }
    let done = shell.bounds("key-dialog-accept");
    assert!(close(done.1 + done.3, bounds.1 + bounds.3 - 24.0));

    // Copying says so and leaves the words up.
    shell.click("key-dialog-copy");
    let state = shell.model.snapshot();
    let toast = state.toasts.last().expect("a notice of the copy");
    assert_eq!(
        (&toast.kind, toast.text.as_str()),
        (&ToastKind::Done, "Recovery phrase copied")
    );
    assert!(matches!(open(&shell), Some(KeyDialog::RecoveryPhrase(_))));

    // Closed, the words are in no part of the window's state.
    shell.click("key-dialog-accept");
    assert_eq!(open(&shell), None);
    assert!(!shell.exists("phrase-word-1"));

    // The scrim closes it as well.
    shell.model.dispatch(Command::ShowRecoveryPhrase);
    shell.pass();
    shell.model.dispatch(Command::KeyDialogCancel);
    assert_eq!(open(&shell), None);
}

/// Every card and button that asks for a passkey or a hardware key, on a
/// system that has what `offer` says: the first run, the way back in and
/// the Keys page. Returns which of the two are on show there.
fn offered_everywhere(offer: KeyOffer) -> [(bool, bool); 3] {
    let with = |mut state: ShellState| {
        state.keys.offer = offer;
        Harness::with(state)
    };
    let pictures = Pictures::none();
    let mut create = with(fixtures::glass_welcome(&pictures));
    let mut restore = with(fixtures::glass_restore(&pictures));
    let mut settings = with(fixtures::glass_settings(&pictures, SettingsPage::Keys));
    let home = |home: KeyHome| format!("key-home-{}", home.slug());
    let way = |method: RestoreMethod| format!("restore-{}", method.slug());
    // What needs nothing of the system stays.
    assert!(create.exists(&home(KeyHome::Device)));
    assert!(restore.exists(&way(RestoreMethod::Phrase)));
    [
        (
            create.exists(&home(KeyHome::Passkey)),
            create.exists(&home(KeyHome::HardwareKey)),
        ),
        (
            restore.exists(&way(RestoreMethod::Passkey)),
            restore.exists(&way(RestoreMethod::HardwareKey)),
        ),
        (
            settings.exists("keys-add-passkey"),
            settings.exists("keys-add-hardware-key"),
        ),
    ]
}

/// A Mac has no passkeys so far, and no hardware keys either until the
/// client can speak with one.
#[test]
fn a_key_the_system_cannot_be_asked_for_is_offered_nowhere() {
    let hardware_only = KeyOffer {
        passkeys: false,
        hardware_keys: true,
    };
    assert_eq!(offered_everywhere(KeyOffer::NONE), [(false, false); 3]);
    assert_eq!(offered_everywhere(hardware_only), [(false, true); 3]);
    assert_eq!(offered_everywhere(KeyOffer::ALL), [(true, true); 3]);
}

/// The key is being removed and a party has not answered: "Remove" is dim
/// and deaf, and the other rows are as they were.
#[test]
fn the_row_of_a_key_that_is_being_removed_waits() {
    let mut state = fixtures::glass_settings(&Pictures::none(), SettingsPage::Keys);
    state.keys.removing = vec![2];
    let mut shell = Harness::with(state);
    assert!(shell.has_class("key-2-remove", "inert"));
    assert!(!shell.has_class("key-1-remove", "inert"));
    shell.click("key-2-remove");
    assert!(shell.exists("key-2"));
    shell.click("key-1-remove");
    assert!(!shell.exists("key-1"));
}
