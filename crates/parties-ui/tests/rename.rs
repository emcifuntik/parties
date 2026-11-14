//! Headless tests of renaming oneself in place, in the channel list.

mod common;

use common::Harness;
use parties_ui::{
    Command,
    fixtures::{NIGHT_SHIFT, USER_TUXICK},
};

fn nickname(shell: &Harness) -> Option<String> {
    shell
        .model
        .snapshot()
        .profile
        .party_names
        .into_iter()
        .find(|entry| entry.party == NIGHT_SHIFT)
        .and_then(|entry| entry.nickname)
}

#[test]
fn the_own_name_turns_into_a_field_with_the_name_in_it() {
    let mut shell = Harness::new();
    assert!(shell.exists("own-room-row"));
    assert!(!shell.exists("rename-self"));

    shell.model.dispatch(Command::StartRename);
    shell.pass();
    assert_eq!(shell.model.snapshot().renaming.as_deref(), Some("tuxick"));
    assert!(shell.exists("rename-self"));
    assert!(shell.exists("rename-self-input"));
    assert!(!shell.exists("own-room-row"));
    // The field stays inside the left panel.
    let field = shell.bounds("rename-self");
    let panel = shell.bounds("left-panel");
    assert!(field.0 >= panel.0 && field.0 + field.2 <= panel.0 + panel.2);

    // Escape, here as its command, keeps the old name.
    shell.model.rename_signal().set("Someone else".to_owned());
    shell.model.dispatch(Command::CancelRename);
    shell.pass();
    let state = shell.model.snapshot();
    assert_eq!(state.renaming, None);
    assert_eq!(state.me.name, "tuxick");
    assert!(shell.exists("own-room-row"));
}

#[test]
fn the_new_name_is_the_users_name_in_this_party_everywhere() {
    let mut shell = Harness::new();
    shell.model.dispatch(Command::StartRename);
    shell.model.rename_signal().set("  Tux ".to_owned());
    shell.model.dispatch(Command::CommitRename);
    shell.pass();

    let state = shell.model.snapshot();
    assert_eq!(state.renaming, None);
    assert_eq!(state.me.name, "Tux");
    // The display name is another thing: it is what other parties see.
    assert_eq!(state.profile.display_name, "tuxick");
    assert_eq!(nickname(&shell).as_deref(), Some("Tux"));
    let in_room = state
        .voice_rooms
        .iter()
        .flat_map(|room| &room.members)
        .find(|member| member.user == USER_TUXICK)
        .expect("the user is in a room");
    assert_eq!(in_room.name, "Tux");
    let listed = state
        .members
        .groups
        .iter()
        .flat_map(|group| &group.members)
        .find(|member| member.user == USER_TUXICK)
        .expect("the user is in the members panel");
    assert_eq!(listed.name, "Tux");
    let row = state
        .party_admin
        .members
        .rows
        .iter()
        .find(|row| row.user == USER_TUXICK)
        .expect("the user is on the Members page");
    assert_eq!(row.name, "Tux");

    // Going back to the display name leaves no name of its own here.
    shell.model.dispatch(Command::StartRename);
    shell.model.rename_signal().set("tuxick".to_owned());
    shell.model.dispatch(Command::CommitRename);
    assert_eq!(shell.model.snapshot().me.name, "tuxick");
    assert_eq!(nickname(&shell), None);
}

#[test]
fn an_empty_field_keeps_the_name() {
    let shell = Harness::new();
    let before = nickname(&shell);
    shell.model.dispatch(Command::StartRename);
    shell.model.rename_signal().set("   ".to_owned());
    shell.model.dispatch(Command::CommitRename);
    let state = shell.model.snapshot();
    assert_eq!(state.renaming, None);
    assert_eq!(state.me.name, "tuxick");
    assert_eq!(nickname(&shell), before, "nothing was renamed");
}
