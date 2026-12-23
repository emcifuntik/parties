//! Headless tests of moving roles and channels up and down.

mod common;

use common::Harness;
use lurq::app::events::MouseButton;
use parties_ui::{
    Command,
    commands::AdminCommand,
    fixtures::{
        ROLE_ADMIN, ROLE_EVERYONE, ROLE_MEMBER, ROLE_MODERATOR, ROLE_OWNER, ROOM_LATE_NIGHT,
    },
    model::{AdminChannel, PartySettingsPage, RoleId, RoomId},
};

fn role_order(shell: &Harness) -> Vec<RoleId> {
    shell
        .model
        .snapshot()
        .party_admin
        .roles
        .list
        .iter()
        .map(|role| role.id)
        .collect()
}

fn room_order(shell: &Harness) -> Vec<RoomId> {
    shell
        .model
        .snapshot()
        .voice_rooms
        .iter()
        .map(|room| room.id)
        .collect()
}

#[test]
fn a_role_moves_among_the_roles_the_party_made() {
    let mut shell = Harness::party_settings(PartySettingsPage::Roles);
    let start = [
        ROLE_OWNER,
        ROLE_ADMIN,
        ROLE_MODERATOR,
        ROLE_MEMBER,
        ROLE_EVERYONE,
    ];
    assert_eq!(role_order(&shell), start);
    let logged = shell.model.snapshot().party_admin.audit.entries.len();

    // Moderator is in the editor, between Admin and Member.
    assert!(!shell.has_class("role-move-up", "inert"));
    assert!(!shell.has_class("role-move-down", "inert"));
    shell.click("role-move-up");
    assert_eq!(
        role_order(&shell),
        [
            ROLE_OWNER,
            ROLE_MODERATOR,
            ROLE_ADMIN,
            ROLE_MEMBER,
            ROLE_EVERYONE
        ]
    );
    // Nothing goes above the owner's role: the button is there and does
    // nothing.
    assert!(shell.has_class("role-move-up", "inert"));
    shell.click("role-move-up");
    shell
        .model
        .dispatch(Command::Admin(AdminCommand::MoveRole { up: true }));
    assert_eq!(role_order(&shell)[1], ROLE_MODERATOR);

    shell.click("role-move-down");
    shell.click("role-move-down");
    assert_eq!(
        role_order(&shell),
        [
            ROLE_OWNER,
            ROLE_ADMIN,
            ROLE_MEMBER,
            ROLE_MODERATOR,
            ROLE_EVERYONE
        ]
    );
    // Nor under `everyone`.
    assert!(shell.has_class("role-move-down", "inert"));
    shell
        .model
        .dispatch(Command::Admin(AdminCommand::MoveRole { up: false }));
    assert_eq!(role_order(&shell)[3], ROLE_MODERATOR);

    // Three moves happened, and a move is not an edit of the role.
    let admin = shell.model.snapshot().party_admin;
    assert_eq!(admin.audit.entries.len(), logged + 3);
    assert_eq!(admin.roles.draft.id, ROLE_MODERATOR);
}

#[test]
fn everyone_has_no_place_to_move_to() {
    let mut shell = Harness::party_settings(PartySettingsPage::Roles);
    shell.click("role-5");
    assert!(!shell.exists("role-move-up"));
    assert!(!shell.exists("role-move-down"));
    let before = role_order(&shell);
    shell
        .model
        .dispatch(Command::Admin(AdminCommand::MoveRole { up: true }));
    assert_eq!(role_order(&shell), before);
}

#[test]
fn the_menu_of_a_channel_moves_it_in_its_list() {
    let mut shell = Harness::new();
    let before = room_order(&shell);
    assert_eq!(before[1], ROOM_LATE_NIGHT, "the second room of the list");

    let open_menu = |shell: &mut Harness| {
        let (x, y, width, height) = shell.bounds("room-2");
        let (x, y) = (x + width / 2.0, y + height / 2.0);
        shell.tree.mouse_move(x, y);
        shell.tree.mouse_down(x, y, MouseButton::Right);
        shell.tree.mouse_up(x, y, MouseButton::Right);
        shell.pass();
        assert!(shell.exists("channel-menu"));
    };

    open_menu(&mut shell);
    assert!(!shell.has_class("channel-menu-up", "inert"));
    shell.click("channel-menu-up");
    let moved = room_order(&shell);
    assert_eq!(moved[0], ROOM_LATE_NIGHT);
    assert_eq!(moved[1], before[0]);
    assert_eq!(shell.model.snapshot().channel_menu, None);

    // First in the list: up is there and does nothing.
    open_menu(&mut shell);
    assert!(shell.has_class("channel-menu-up", "inert"));
    assert!(!shell.has_class("channel-menu-down", "inert"));
    shell.click("channel-menu-down");
    assert_eq!(room_order(&shell), before);
}

#[test]
fn a_channel_at_the_end_of_its_list_stays() {
    let shell = Harness::new();
    let rooms = room_order(&shell);
    let last = *rooms.last().expect("the party has rooms");
    shell.model.dispatch(Command::MoveChannel {
        channel: AdminChannel::Voice(last),
        up: false,
    });
    assert_eq!(room_order(&shell), rooms);
    shell.model.dispatch(Command::MoveChannel {
        channel: AdminChannel::Voice(RoomId(9_999)),
        up: true,
    });
    assert_eq!(room_order(&shell), rooms);

    // Text channels move among themselves.
    let channels = |shell: &Harness| {
        shell
            .model
            .snapshot()
            .text_channels
            .iter()
            .map(|channel| channel.id)
            .collect::<Vec<_>>()
    };
    let before = channels(&shell);
    shell.model.dispatch(Command::MoveChannel {
        channel: AdminChannel::Text(before[0]),
        up: false,
    });
    let after = channels(&shell);
    assert_eq!((after[0], after[1]), (before[1], before[0]));
    assert_eq!(room_order(&shell), rooms);
}
