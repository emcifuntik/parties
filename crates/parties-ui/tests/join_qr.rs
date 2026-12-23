//! Headless tests of the join link shown as a QR code.

mod common;

use common::{Harness, close};
use parties_ui::{
    Command,
    commands::AdminCommand,
    model::{PartySettingsPage, Prompt},
};

#[test]
fn the_link_of_a_new_code_is_shown_as_a_qr_code() {
    let mut shell = Harness::party_settings(PartySettingsPage::JoinCodes);
    if shell
        .model
        .snapshot()
        .party_admin
        .join_codes
        .created
        .is_none()
    {
        shell
            .model
            .dispatch(Command::Admin(AdminCommand::CreateJoinCode));
    }
    let created = shell
        .model
        .snapshot()
        .party_admin
        .join_codes
        .created
        .expect("a code was just created");

    shell
        .model
        .dispatch(Command::Admin(AdminCommand::ShowJoinQr));
    shell.pass();
    let Some(Prompt::JoinQr(qr)) = shell.model.snapshot().prompt else {
        panic!("the link is shown as a code");
    };
    assert_eq!(qr.link, created.link);
    assert_eq!(qr.party, "Night Shift");
    assert_eq!(shell.text("prompt-title"), "Scan to join");

    // The code is a square in the middle of the dialog.
    let dialog = shell.bounds("prompt");
    assert_eq!(dialog.2, 440.0);
    let height = 48.0 + 24.0 + 6.0 + 20.0 + 16.0 + 232.0 + 12.0 + 18.0 + 20.0 + 36.0;
    assert!(close(dialog.3, height));
    let code = shell.bounds("qr-code");
    assert_eq!((code.2, code.3), (232.0, 232.0));
    assert!(close(code.0, dialog.0 + (440.0 - 232.0) / 2.0));

    // Copying the link says so and leaves the code up.
    let toasts = shell.model.snapshot().toasts.len();
    shell.click("qr-copy-link");
    assert!(shell.model.snapshot().toasts.len() > toasts || toasts == 3);
    assert!(matches!(
        shell.model.snapshot().prompt,
        Some(Prompt::JoinQr(_))
    ));

    // Done closes the dialog; the panel of the new code is still there.
    shell.click("prompt-cancel");
    assert_eq!(shell.model.snapshot().prompt, None);
    assert_eq!(
        shell.model.snapshot().party_admin.join_codes.created,
        Some(created)
    );
}

#[test]
fn without_a_new_code_there_is_no_link_to_show() {
    let shell = Harness::party_settings(PartySettingsPage::JoinCodes);
    shell
        .model
        .dispatch(Command::Admin(AdminCommand::CloseNewJoinCode));
    assert_eq!(shell.model.snapshot().party_admin.join_codes.created, None);
    shell
        .model
        .dispatch(Command::Admin(AdminCommand::ShowJoinQr));
    assert_eq!(shell.model.snapshot().prompt, None);
}
