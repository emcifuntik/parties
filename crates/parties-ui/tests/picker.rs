//! Headless tests of the dialog that picks people or roles.

mod common;

use common::{Harness, close};
use parties_ui::{
    Command,
    commands::AdminCommand,
    fixtures::{ROLE_ADMIN, ROLE_MEMBER, ROLE_MODERATOR},
    model::{PartyAdmin, PartySettingsPage, PickPurpose, Picker, Prompt, RoleId, UserId},
};

const IVAN: UserId = UserId(4);

fn picker(shell: &Harness) -> Picker {
    match shell.model.snapshot().prompt {
        Some(Prompt::Pick(picker)) => picker,
        other => panic!("a list to pick from is open, not {other:?}"),
    }
}

fn admin(shell: &Harness) -> PartyAdmin {
    shell.model.snapshot().party_admin
}

fn holds(admin: &PartyAdmin, role: RoleId, user: UserId) -> bool {
    admin
        .roles
        .get(role)
        .expect("the role is there")
        .holders
        .iter()
        .any(|holder| holder.user == user)
}

fn shown_role(admin: &PartyAdmin, user: UserId) -> RoleId {
    admin
        .members
        .rows
        .iter()
        .find(|row| row.user == user)
        .expect("the member is listed")
        .role
}

/// The height of the dialog around `rows` rows, with or without a search
/// field.
fn height(rows: usize, search: bool) -> f32 {
    let search = if search { 50.0 } else { 0.0 };
    48.0 + 24.0 + 6.0 + 20.0 + 14.0 + search + rows as f32 * 40.0 + 20.0 + 36.0
}

#[test]
fn add_member_lists_those_without_the_role_and_gives_it_on_a_press() {
    let mut shell = Harness::party_settings(PartySettingsPage::Roles);
    let before = admin(&shell);
    assert!(!holds(&before, ROLE_MODERATOR, IVAN));
    assert_eq!(shown_role(&before, IVAN), ROLE_MEMBER);

    shell.click("role-add-holder");
    let open = picker(&shell);
    assert_eq!(
        open.purpose,
        PickPurpose::RoleHolder {
            role: ROLE_MODERATOR,
            role_name: "Moderator".to_owned()
        }
    );
    assert_eq!(shell.text("prompt-title"), "Add a member to Moderator");
    // IceTroll and Sara hold the role already.
    assert!(open.rows.iter().all(|row| row.id != 2 && row.id != 3));
    assert!(open.rows.iter().any(|row| row.id == IVAN.0));

    // More people than fit: the list shows seven rows and scrolls.
    assert!(open.rows.len() > Picker::VISIBLE_ROWS);
    let dialog = shell.bounds("prompt");
    assert_eq!(dialog.2, 440.0);
    assert!(close(dialog.3, height(Picker::VISIBLE_ROWS, true)));
    let list = shell.bounds("pick-list");
    assert!(close(list.3, 7.0 * 40.0));
    let cancel = shell.bounds("prompt-cancel");
    assert!(close(cancel.1 + cancel.3, dialog.1 + dialog.3 - 24.0));
    assert!(
        !shell.exists("prompt-accept"),
        "a press on a row is the pick"
    );

    // Typing narrows the rows; the dialog keeps its size.
    shell.model.prompt_name_signal().set("IVA".to_owned());
    shell.pass();
    assert!(shell.exists("pick-row-4"));
    assert!(!shell.exists("pick-row-5"));
    assert!(close(shell.bounds("prompt").3, dialog.3));
    shell.model.prompt_name_signal().set("zzz".to_owned());
    shell.pass();
    assert!(shell.exists("pick-empty"));
    assert!(!shell.exists("pick-row-4"));

    shell.model.prompt_name_signal().set(String::new());
    shell.pass();
    shell.click("pick-row-4");
    assert_eq!(shell.model.snapshot().prompt, None);
    let after = admin(&shell);
    assert!(holds(&after, ROLE_MODERATOR, IVAN));
    // Their row shows the higher role now.
    assert_eq!(shown_role(&after, IVAN), ROLE_MODERATOR);
    let count = |admin: &PartyAdmin| admin.roles.get(ROLE_MODERATOR).unwrap().member_count;
    assert_eq!(count(&after), count(&before) + 1);
    assert_eq!(after.audit.entries.len(), before.audit.entries.len() + 1);
    // The editor lists them, and the change is not an unsaved edit.
    assert!(
        after
            .roles
            .draft
            .holders
            .iter()
            .any(|holder| holder.user == IVAN)
    );
    assert_eq!(after.roles.change_summary(), before.roles.change_summary());
}

#[test]
fn enter_in_the_search_picks_the_one_row_that_is_left() {
    let mut shell = Harness::party_settings(PartySettingsPage::Roles);
    shell.click("role-add-holder");

    // Several rows are left: Enter picks nobody.
    shell.model.prompt_name_signal().set("a".to_owned());
    shell.model.dispatch(Command::AcceptPrompt);
    assert!(picker(&shell).visible().len() > 1);

    shell.model.prompt_name_signal().set("ivan".to_owned());
    shell.model.dispatch(Command::AcceptPrompt);
    assert_eq!(shell.model.snapshot().prompt, None);
    assert!(holds(&admin(&shell), ROLE_MODERATOR, IVAN));
}

#[test]
fn only_a_role_of_the_party_takes_holders() {
    let mut shell = Harness::party_settings(PartySettingsPage::Roles);
    shell.click("role-5");
    assert_eq!(admin(&shell).roles.draft.id, RoleId(5));
    shell
        .model
        .dispatch(Command::Admin(AdminCommand::AddRoleHolder));
    assert_eq!(shell.model.snapshot().prompt, None);
}

#[test]
fn the_roles_of_a_member_are_ticked_and_saved() {
    let mut shell = Harness::party_settings(PartySettingsPage::Members);
    // The frame has the menu of a member open; the dialog takes its place.
    shell
        .model
        .dispatch(Command::Admin(AdminCommand::CloseMemberMenu));
    let before = admin(&shell);
    shell
        .model
        .dispatch(Command::Admin(AdminCommand::ChangeMemberRoles(IVAN)));
    shell.pass();

    let open = picker(&shell);
    assert_eq!(
        open.purpose,
        PickPurpose::MemberRoles {
            user: IVAN,
            name: "ivan".to_owned()
        }
    );
    assert_eq!(shell.text("prompt-title"), "Roles of ivan");
    // The roles the party made, highest first, with the one they hold
    // ticked. No search: three rows are found by looking.
    let ids: Vec<_> = open.rows.iter().map(|row| RoleId(row.id)).collect();
    assert_eq!(ids, [ROLE_ADMIN, ROLE_MODERATOR, ROLE_MEMBER]);
    assert_eq!(open.checked(), [ROLE_MEMBER.0]);
    assert!(!shell.exists("prompt-name"));
    assert!(close(shell.bounds("prompt").3, height(3, false)));
    assert!(shell.has_class("pick-row-4", "checked"));
    assert!(!shell.has_class("pick-row-3", "checked"));

    // Ticks change nothing until they are saved.
    shell.click("pick-row-3");
    shell.click("pick-row-4");
    assert!(shell.has_class("pick-row-3", "checked"));
    assert!(!shell.has_class("pick-row-4", "checked"));
    assert_eq!(admin(&shell).roles, before.roles);
    shell.click("prompt-cancel");
    assert_eq!(admin(&shell), before);

    // The same again, saved.
    shell
        .model
        .dispatch(Command::Admin(AdminCommand::ChangeMemberRoles(IVAN)));
    shell.pass();
    shell.click("pick-row-3");
    shell.click("pick-row-4");
    shell.click("prompt-accept");
    assert_eq!(shell.model.snapshot().prompt, None);
    let after = admin(&shell);
    assert!(holds(&after, ROLE_MODERATOR, IVAN));
    assert!(!holds(&after, ROLE_MEMBER, IVAN));
    assert_eq!(shown_role(&after, IVAN), ROLE_MODERATOR);
    let count = |admin: &PartyAdmin, role| admin.roles.get(role).unwrap().member_count;
    assert_eq!(
        count(&after, ROLE_MODERATOR),
        count(&before, ROLE_MODERATOR) + 1
    );
    assert_eq!(count(&after, ROLE_MEMBER), count(&before, ROLE_MEMBER) - 1);
    assert_eq!(after.audit.entries.len(), before.audit.entries.len() + 1);

    // Saving what is there already changes nothing and logs nothing.
    shell
        .model
        .dispatch(Command::Admin(AdminCommand::ChangeMemberRoles(IVAN)));
    shell.pass();
    assert_eq!(picker(&shell).checked(), [ROLE_MODERATOR.0]);
    shell.click("prompt-accept");
    assert_eq!(admin(&shell), after);
}

#[test]
fn a_channel_gets_overrides_for_the_role_that_is_picked() {
    let mut shell = Harness::party_settings(PartySettingsPage::Channels);
    assert!(!shell.exists("override-role-2"));
    shell.click("override-add-role");
    let open = picker(&shell);
    assert!(matches!(open.purpose, PickPurpose::OverrideRole { .. }));
    // Admin is the one role without overrides here.
    let ids: Vec<_> = open.rows.iter().map(|row| RoleId(row.id)).collect();
    assert_eq!(ids, [ROLE_ADMIN]);
    assert!(close(shell.bounds("prompt").3, height(1, false)));

    shell.click("pick-row-2");
    assert_eq!(shell.model.snapshot().prompt, None);
    assert!(shell.has_class("override-role-2", "current"));
    assert_eq!(admin(&shell).channels.target, ROLE_ADMIN);
    assert!(
        !shell.exists("override-add-role"),
        "every role has overrides now"
    );
    // With nothing left to add, nothing opens.
    shell
        .model
        .dispatch(Command::Admin(AdminCommand::AddOverrideRole));
    assert_eq!(shell.model.snapshot().prompt, None);
}

#[test]
fn the_member_whose_permission_is_explained_is_picked_from_everyone() {
    let mut shell = Harness::party_settings(PartySettingsPage::Channels);
    assert_eq!(admin(&shell).channels.effective.member, "Maks");
    // The line is under the permissions, below the fold of the page.
    shell
        .model
        .dispatch(Command::Admin(AdminCommand::PickEffectiveMember));
    shell.pass();
    let open = picker(&shell);
    assert_eq!(open.purpose, PickPurpose::EffectiveMember);
    assert_eq!(open.rows.len(), admin(&shell).members.rows.len());
    assert!(shell.exists("prompt-name"), "people are found by typing");

    shell.click("pick-row-3");
    assert_eq!(shell.model.snapshot().prompt, None);
    assert_eq!(admin(&shell).channels.effective.member, "Sara");

    // A row that is not on the list picks nobody.
    shell
        .model
        .dispatch(Command::Admin(AdminCommand::PickEffectiveMember));
    shell.model.dispatch(Command::Pick(9_999));
    assert!(matches!(
        shell.model.snapshot().prompt,
        Some(Prompt::Pick(_))
    ));
    assert_eq!(admin(&shell).channels.effective.member, "Sara");
}
