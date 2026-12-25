//! Headless tests that the menus, the pages and the buttons of a party
//! follow what the user may do there: the permissions and the rank the
//! session mirrors.

mod common;

use common::Harness;
use parties_ui::{
    Command,
    fixtures::{self, Pictures},
    model::{Access, MemberActions, PartySettingsPage, ShellState, UserId},
};

/// A moderator of the party settings frame: they may kick and mute, see
/// the members and the audit log, and nothing else. Of the members, only
/// Maks (5) is below them.
fn moderator(page: PartySettingsPage) -> ShellState {
    let mut state = fixtures::glass_party_settings(&Pictures::none(), page);
    state.party.owned = false;
    state.party.access = Access {
        pages: vec![PartySettingsPage::Members, PartySettingsPage::AuditLog],
        create_codes: false,
        manage_channels: false,
        refused: Vec::new(),
    };
    for row in &mut state.party_admin.members.rows {
        row.actions = if row.user == UserId(5) {
            MemberActions {
                mute: true,
                kick: true,
                ..MemberActions::default()
            }
        } else {
            MemberActions::default()
        };
    }
    state
}

#[test]
fn the_navigation_lists_only_the_pages_the_permissions_open() {
    let mut shell = Harness::with(moderator(PartySettingsPage::Members));
    for page in PartySettingsPage::ALL {
        let listed = matches!(
            page,
            PartySettingsPage::Members | PartySettingsPage::AuditLog
        );
        assert_eq!(
            shell.exists(&format!("party-settings-{}", page.slug())),
            listed,
            "{page:?}"
        );
    }
}

#[test]
fn a_moderator_without_ban_sees_no_ban_and_nothing_on_higher_ranks() {
    let mut shell = Harness::with(moderator(PartySettingsPage::Members));
    // The owner and the members of the same rank or higher have no menu.
    for user in [1, 2] {
        assert!(
            !shell.exists(&format!("member-row-{user}-more")),
            "member {user}"
        );
    }
    // The frame opens the menu of Maks.
    assert!(shell.has_class("member-row-5-more", "open"));
    assert!(shell.exists("member-menu-mute"));
    assert!(shell.exists("member-menu-kick"));
    assert!(
        !shell.exists("member-menu-ban"),
        "no Ban without its permission"
    );
    assert!(!shell.exists("member-menu-roles"));
    assert!(!shell.exists("member-menu-nickname"));
}

#[test]
fn the_card_of_a_member_offers_only_what_the_user_may() {
    let mut state = moderator(PartySettingsPage::Members);
    state.party_settings = None;
    let mut shell = Harness::with(state);
    shell.model.dispatch(Command::ToggleProfileCard(UserId(5)));
    shell.pass();
    let card = shell.model.snapshot().profile_card;
    // The fixture core makes the card from the row of the Members page.
    assert_eq!(
        card.map(|card| card.actions),
        Some(MemberActions {
            mute: true,
            moves: true,
            kick: true,
            ..MemberActions::default()
        })
    );
    assert!(shell.exists("profile-card-kick"));
    assert!(shell.exists("profile-card-move"));
    assert!(!shell.exists("profile-card-ban"));

    // Nothing at all on the owner.
    shell.model.dispatch(Command::ToggleProfileCard(UserId(1)));
    shell.pass();
    assert_eq!(
        shell.model.snapshot().profile_card.map(|card| card.user),
        Some(UserId(1))
    );
    assert!(!shell.exists("profile-card-kick") && !shell.exists("profile-card-server-mute"));
}

#[test]
fn the_party_menu_offers_a_join_code_and_the_settings_only_with_their_permission() {
    let mut state = moderator(PartySettingsPage::Members);
    state.party_settings = None;
    let mut shell = Harness::with(state);
    shell.click("party-menu");
    assert!(
        !shell.exists("party-menu-code"),
        "no join code without the permission"
    );
    assert!(shell.exists("party-menu-settings"));
    // The settings open on the first page the user may open.
    shell.click("party-menu-settings");
    assert_eq!(
        shell.model.snapshot().party_settings,
        Some(PartySettingsPage::Members)
    );

    // Without a page there are no settings.
    let mut state = moderator(PartySettingsPage::Members);
    state.party_settings = None;
    state.party.access = Access::none();
    let mut shell = Harness::with(state);
    shell.click("party-menu");
    assert!(!shell.exists("party-menu-settings") && !shell.exists("party-menu-code"));
    assert!(shell.exists("party-menu-address"));
}

#[test]
fn a_list_the_party_refused_says_so() {
    let mut state = moderator(PartySettingsPage::AuditLog);
    state.party.access.refused = vec![PartySettingsPage::AuditLog];
    let mut shell = Harness::with(state);
    assert_eq!(shell.text("audit-log-refused-text"), "You may not see this");
    // The bans are not the moderator's to see: their card is not there.
    assert!(!shell.exists("bans-refused"));
    let refused = shell.bounds("audit-log-refused");
    assert!(refused.2 > 0.0 && refused.3 > 0.0);
}
