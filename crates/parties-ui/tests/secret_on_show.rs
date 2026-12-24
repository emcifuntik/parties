//! Which secret the window says it shows: from the first frame with it to
//! the last, whatever put it away.

mod common;

use common::{
    entrance::{PHRASE, first_start, restore, step},
    phone::Phone,
};
use parties_ui::{
    Command, ShellModel,
    commands::AdminCommand,
    fixtures::{self, Pictures},
    model::{KeyKind, Onboarding, PartySettingsPage, Prompt, RestoreIdentity, SecretOnShow},
};

const PHRASE_SHOWN: Option<SecretOnShow> = Some(SecretOnShow::RecoveryPhrase);
const CODE_SHOWN: Option<SecretOnShow> = Some(SecretOnShow::JoinCode);

fn on_show(phone: &Phone) -> Option<SecretOnShow> {
    phone.window.model.secret_on_show()
}

#[test]
fn the_phrase_is_a_secret_while_its_page_stands_and_no_longer() {
    let mut phone = Phone::new(first_start("Mila"));
    assert_eq!(on_show(&phone), None);
    phone.press("phone-name-continue");
    assert!(phone.exists("phone-write-down"));
    assert_eq!(on_show(&phone), PHRASE_SHOWN);
    phone.window.model.dispatch(Command::SetPhraseWritten(true));
    phone.window.model.dispatch(Command::FinishBackup);
    phone.settle();
    assert!(!phone.exists("phone-write-down"));
    assert_eq!(on_show(&phone), None);
}

#[test]
fn a_phrase_that_is_typed_is_one_from_the_empty_field_until_back() {
    let mut phone = Phone::new(first_start("Mila"));
    phone.press("phone-have-key");
    assert!(phone.exists("phone-restore-accept"));
    assert_eq!(on_show(&phone), PHRASE_SHOWN, "nothing is typed yet");
    assert!(phone.back());
    assert_eq!(on_show(&phone), None);

    let phone = Phone::new(restore(&PHRASE.join(" ")));
    assert_eq!(on_show(&phone), PHRASE_SHOWN);
}

/// The key of a hardware key is asked for with its PIN: no phrase is typed.
#[test]
fn a_restore_without_a_phrase_shows_none() {
    let asked = RestoreIdentity {
        missing: Some(fixtures::FIXTURE_FINGERPRINT.to_owned()),
        kept: Some(KeyKind::HardwareKey),
        ..RestoreIdentity::new()
    };
    let model = ShellModel::new(step(Onboarding::Restore(asked)));
    assert_eq!(model.secret_on_show(), None);
}

/// The phrase of a key the user has, from the settings.
#[test]
fn a_phrase_that_is_asked_for_later_is_one_until_its_dialog_is_closed() {
    let model = ShellModel::new(fixtures::glass_shell(&Pictures::none()));
    model.dispatch(Command::AddPasskey);
    assert!(model.snapshot().key_dialog.is_some());
    assert_eq!(model.secret_on_show(), None, "no phrase is in this one");
    model.dispatch(Command::ShowRecoveryPhrase);
    assert_eq!(model.secret_on_show(), PHRASE_SHOWN);
    model.dispatch(Command::KeyDialogCancel);
    assert_eq!(model.secret_on_show(), None);
}

#[test]
fn a_join_code_is_one_once_it_is_made_until_it_is_closed() {
    let mut phone = Phone::new(fixtures::glass_shell(&Pictures::none()));
    phone.window.model.dispatch(Command::CreatePartyJoinCode);
    phone.settle();
    assert!(phone.exists("phone-code-draft"));
    assert_eq!(on_show(&phone), None, "it is only asked about");
    phone.tap_in_sheet("phone-code-make");
    assert_eq!(on_show(&phone), CODE_SHOWN);
    phone.tap_in_sheet("phone-code-close");
    assert_eq!(on_show(&phone), None);
}

#[test]
fn a_code_on_the_page_of_the_codes_and_as_a_picture_is_one_too() {
    let page = PartySettingsPage::JoinCodes;
    let model = ShellModel::new(fixtures::glass_party_settings(&Pictures::none(), page));
    assert_eq!(model.secret_on_show(), CODE_SHOWN);
    model.dispatch(Command::Admin(AdminCommand::ShowJoinQr));
    assert!(matches!(model.prompt(), Some(Prompt::JoinQr(_))));
    model.dispatch(Command::ShowPartySettings(PartySettingsPage::Overview));
    assert_eq!(model.secret_on_show(), CODE_SHOWN, "the picture stands");
    model.dispatch(Command::CancelPrompt);
    assert_eq!(model.secret_on_show(), None);
}
