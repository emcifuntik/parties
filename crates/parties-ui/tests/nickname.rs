//! Headless tests of the dialog that changes a name in a party.

mod common;

use common::{Harness, close};
use parties_ui::{
    Command,
    commands::AdminCommand,
    fixtures::NIGHT_SHIFT,
    model::{Nickname, NicknameOf, PartyId, PartySettingsPage, Prompt, SettingsPage, UserId},
};

const IVAN: UserId = UserId(4);

fn dialog(shell: &Harness) -> Nickname {
    match shell.model.snapshot().prompt {
        Some(Prompt::Nickname(nickname)) => nickname,
        other => panic!("the dialog of a name is open, not {other:?}"),
    }
}

/// Every name `user` is shown under in the party in view.
fn names_of(shell: &Harness, user: UserId) -> Vec<String> {
    let state = shell.model.snapshot();
    let in_rooms = state
        .voice_rooms
        .iter()
        .flat_map(|room| &room.members)
        .filter(|member| member.user == user)
        .map(|member| member.name.clone());
    let in_panel = state
        .members
        .groups
        .iter()
        .flat_map(|group| &group.members)
        .filter(|member| member.user == user)
        .map(|member| member.name.clone());
    let on_page = state
        .party_admin
        .members
        .rows
        .iter()
        .filter(|row| row.user == user)
        .map(|row| row.name.clone());
    in_rooms.chain(in_panel).chain(on_page).collect()
}

fn nickname_in(shell: &Harness, party: PartyId) -> Option<String> {
    shell
        .model
        .snapshot()
        .profile
        .party_names
        .into_iter()
        .find(|entry| entry.party == party)
        .expect("the party is on the Profile page")
        .nickname
}

#[test]
fn a_member_gets_another_name_in_the_party() {
    let mut shell = Harness::party_settings(PartySettingsPage::Members);
    let logged = shell.model.snapshot().party_admin.audit.entries.len();
    shell
        .model
        .dispatch(Command::Admin(AdminCommand::ChangeMemberNickname(IVAN)));
    shell.pass();

    // The menu of the frame gave way to the dialog.
    assert_eq!(shell.model.snapshot().party_admin.members.menu, None);
    let open = dialog(&shell);
    assert_eq!(
        open.of,
        NicknameOf::Member {
            user: IVAN,
            current: "ivan".to_owned()
        }
    );
    assert_eq!(open.name, "ivan");
    assert_eq!(shell.text("prompt-title"), "Nickname of ivan");
    let bounds = shell.bounds("prompt");
    assert_eq!(bounds.2, 440.0);
    assert!(close(
        bounds.3,
        48.0 + 24.0 + 16.0 + 62.0 + 6.0 + 16.0 + 20.0 + 36.0
    ));

    shell.model.prompt_name_signal().set("  Vanya ".to_owned());
    shell.pass();
    shell.click("prompt-accept");
    assert_eq!(shell.model.snapshot().prompt, None);
    let names = names_of(&shell, IVAN);
    assert!(names.len() >= 2, "a row of the page and one of the panel");
    assert!(names.iter().all(|name| name == "Vanya"), "{names:?}");
    assert_eq!(
        shell.model.snapshot().party_admin.audit.entries.len(),
        logged + 1
    );

    // An empty field keeps the name, and so does Cancel.
    for way_out in ["prompt-accept", "prompt-cancel"] {
        shell
            .model
            .dispatch(Command::Admin(AdminCommand::ChangeMemberNickname(IVAN)));
        shell.model.prompt_name_signal().set("   ".to_owned());
        shell.pass();
        shell.click(way_out);
        assert_eq!(shell.model.snapshot().prompt, None);
        assert!(names_of(&shell, IVAN).iter().all(|name| name == "Vanya"));
    }
    assert_eq!(
        shell.model.snapshot().party_admin.audit.entries.len(),
        logged + 1,
        "nothing more was logged"
    );
}

#[test]
fn the_profile_page_renames_the_user_in_one_party() {
    let mut shell = Harness::settings(SettingsPage::Profile);
    let before = shell.model.snapshot();
    let display_name = before.profile.display_name.clone();
    let other = before
        .profile
        .party_names
        .iter()
        .map(|entry| entry.party)
        .find(|party| *party != NIGHT_SHIFT)
        .expect("the user is in more than one party");

    // In a party that is not in view only its line of the page changes.
    shell.click(&format!("profile-party-{}-edit", other.0));
    let open = dialog(&shell);
    assert!(matches!(open.of, NicknameOf::Own { party, .. } if party == other));
    assert!(shell.text("prompt-title").starts_with("Your name in "));
    shell.model.prompt_name_signal().set("Tux".to_owned());
    shell.pass();
    shell.click("prompt-accept");
    assert_eq!(nickname_in(&shell, other).as_deref(), Some("Tux"));
    assert_eq!(shell.model.snapshot().me.name, before.me.name);
    assert_eq!(nickname_in(&shell, NIGHT_SHIFT), before_nickname(&before));

    // In the party in view the user is shown under the new name at once.
    shell.model.dispatch(Command::EditPartyName(NIGHT_SHIFT));
    shell.model.prompt_name_signal().set("Night Tux".to_owned());
    shell.model.dispatch(Command::AcceptPrompt);
    assert_eq!(
        nickname_in(&shell, NIGHT_SHIFT).as_deref(),
        Some("Night Tux")
    );
    assert_eq!(shell.model.snapshot().me.name, "Night Tux");
    assert!(
        names_of(&shell, before.me.user)
            .iter()
            .all(|name| name == "Night Tux")
    );

    // The dialog opens on the name in use; an empty field goes back to
    // the display name, which is no name of its own.
    shell.model.dispatch(Command::EditPartyName(NIGHT_SHIFT));
    assert_eq!(dialog(&shell).name, "Night Tux");
    shell.model.prompt_name_signal().set(String::new());
    shell.model.dispatch(Command::AcceptPrompt);
    assert_eq!(nickname_in(&shell, NIGHT_SHIFT), None);
    assert_eq!(shell.model.snapshot().me.name, display_name);
    // The display name is what other parties see: it did not change.
    assert_eq!(shell.model.snapshot().profile.display_name, display_name);
}

fn before_nickname(state: &parties_ui::ShellState) -> Option<String> {
    state
        .profile
        .party_names
        .iter()
        .find(|entry| entry.party == NIGHT_SHIFT)
        .and_then(|entry| entry.nickname.clone())
}

#[test]
fn a_party_the_user_is_not_in_opens_nothing() {
    let shell = Harness::settings(SettingsPage::Profile);
    shell.model.dispatch(Command::EditPartyName(PartyId(9_999)));
    assert_eq!(shell.model.snapshot().prompt, None);
    shell
        .model
        .dispatch(Command::Admin(AdminCommand::ChangeMemberNickname(UserId(
            9_999,
        ))));
    assert_eq!(shell.model.snapshot().prompt, None);
}
