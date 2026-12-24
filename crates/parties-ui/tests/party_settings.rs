//! Headless tests of the settings of a party: the pages are built and laid
//! out without a window, and driven with the pointer.

mod common;

use common::{Harness, close};
use lurq::app::events::MouseButton;
use parties_perm::Permissions;
use parties_ui::{
    Command,
    commands::AdminCommand,
    fixtures::{NIGHT_SHIFT, ROLE_EVERYONE, ROLE_MEMBER, ROLE_MODERATOR, ROLE_OWNER, USER_TUXICK},
    model::{
        AdminChannel, AuditPart, CodeFilter, CodeStatus, OverrideState, PartyAdmin,
        PartySettingsPage, RoleColor, UserId, View,
    },
};

#[test]
fn the_button_in_the_party_header_opens_the_settings_and_back_returns() {
    let mut shell = Harness::new();
    assert!(!shell.exists("party-settings-nav"));

    shell.click("party-menu");
    shell.click("party-menu-settings");
    assert_eq!(
        shell.model.snapshot().party_settings,
        Some(PartySettingsPage::Overview)
    );
    // The navigation takes the place of the channels; the voice block stays.
    assert_eq!(
        shell.bounds("party-settings-nav"),
        (12.0, 52.0, 264.0, 836.0)
    );
    let (x, y, width, height) = shell.bounds("voice-block");
    assert_eq!((x, width), (20.0, 248.0));
    assert_eq!(y + height, 880.0);
    assert!(!shell.exists("chat-panel"));
    assert!(!shell.exists("members-panel"));
    assert_eq!(shell.text("party-settings-title"), "Overview");
    assert!(shell.has_class("party-settings-overview", "current"));

    shell.click("party-settings-back");
    assert_eq!(shell.model.snapshot().party_settings, None);
    assert!(shell.exists("chat-panel"));
}

#[test]
fn the_settings_belong_to_a_party_in_view() {
    let mut shell = Harness::home();
    shell
        .model
        .dispatch(Command::ShowPartySettings(PartySettingsPage::Roles));
    shell.pass();
    assert_eq!(shell.model.snapshot().party_settings, None);

    shell
        .model
        .dispatch(Command::ShowView(View::Party(NIGHT_SHIFT)));
    shell
        .model
        .dispatch(Command::ShowPartySettings(PartySettingsPage::Roles));
    shell.pass();
    assert_eq!(shell.text("party-settings-title"), "Roles");
}

#[test]
fn every_page_opens_from_the_navigation() {
    let mut shell = Harness::party_settings(PartySettingsPage::Overview);
    for page in PartySettingsPage::ALL {
        let row = format!("party-settings-{}", page.slug());
        shell.click(&row);
        assert_eq!(shell.model.snapshot().party_settings, Some(page));
        assert_eq!(shell.text("party-settings-title"), page.title());
        assert!(shell.has_class(&row, "current"), "{row} is marked");
        for other in PartySettingsPage::ALL {
            if other != page {
                let other = format!("party-settings-{}", other.slug());
                assert!(!shell.has_class(&other, "current"), "{other} is not marked");
            }
        }
    }
}

#[test]
fn the_copy_button_of_the_partys_key_says_what_it_copied() {
    let mut shell = Harness::party_settings(PartySettingsPage::Overview);
    assert!(shell.model.snapshot().toasts.is_empty());
    shell.click("party-copy-key");
    let toasts = shell.model.snapshot().toasts;
    assert_eq!(toasts.len(), 1);
    assert_eq!(toasts[0].text, "Key fingerprint copied");
}

#[test]
fn overview_sits_where_the_design_draws_it() {
    let mut shell = Harness::party_settings(PartySettingsPage::Overview);

    // Four tiles in a row, 12 px apart, from the navigation to the edge.
    let tiles = [
        "party-stat-members",
        "party-stat-online",
        "party-stat-rooms",
        "party-stat-storage",
    ]
    .map(|id| shell.bounds(id));
    for (tile, x) in tiles.iter().zip([288.0, 576.0, 864.0, 1152.0]) {
        assert!(close(tile.0, x), "a tile starts at {x}, not {}", tile.0);
        assert_eq!((tile.1, tile.3), (160.0, 76.0));
        assert!(close(tile.2, 276.0));
    }

    // Two cards side by side that end together.
    let profile = shell.bounds("party-profile");
    let access = shell.bounds("party-access");
    assert_eq!((profile.0, profile.1), (288.0, 248.0));
    assert!(close(access.0, 864.0));
    assert!(close(profile.2, 564.0) && close(access.2, 564.0));
    assert_eq!(profile.1 + profile.3, access.1 + access.3);

    assert_eq!(shell.text("party-address"), "night.example.org:7800");
    assert_eq!(shell.text("party-fingerprint"), "71:08:BB:6E:20:91:4F:3A");
    assert_eq!(shell.text("party-description-count"), "67 / 1024");

    // The used share of the storage is drawn on its bar.
    let bar = shell.bounds("party-storage-bar");
    let used = shell.bounds("party-storage-used");
    assert!(close(used.2, bar.2 * 0.48));
}

#[test]
fn committing_the_profile_renames_the_party_everywhere() {
    let mut shell = Harness::party_settings(PartySettingsPage::Overview);
    shell
        .model
        .admin_texts()
        .name
        .set("  Late Shift ".to_owned());
    shell
        .model
        .dispatch(Command::Admin(AdminCommand::CommitPartyProfile));
    shell.pass();

    let state = shell.model.snapshot();
    assert_eq!(state.party.name, "Late Shift");
    assert_eq!(state.party_admin.name, "Late Shift");
    let tab = state
        .switcher
        .parties
        .iter()
        .find(|tab| tab.id == NIGHT_SHIFT)
        .expect("the party has a tab");
    assert_eq!(tab.name, "Late Shift");

    // A party keeps its name when the field is emptied.
    shell.model.admin_texts().name.set("   ".to_owned());
    shell
        .model
        .dispatch(Command::Admin(AdminCommand::CommitPartyProfile));
    assert_eq!(shell.model.snapshot().party_admin.name, "Late Shift");
}

#[test]
fn a_description_over_the_limit_is_counted_and_cut_when_committed() {
    let mut shell = Harness::party_settings(PartySettingsPage::Overview);
    let long = "x".repeat(PartyAdmin::DESCRIPTION_MAX + 10);
    shell.model.admin_texts().description.set(long);
    shell.pass();
    assert_eq!(shell.text("party-description-count"), "1034 / 1024");

    shell
        .model
        .dispatch(Command::Admin(AdminCommand::CommitPartyProfile));
    shell.pass();
    assert_eq!(shell.text("party-description-count"), "1024 / 1024");
}

// --- Roles ---

fn roles(shell: &Harness) -> parties_ui::model::Roles {
    shell.model.snapshot().party_admin.roles
}

#[test]
fn the_roles_page_shows_the_editor_and_what_is_not_saved() {
    let mut shell = Harness::party_settings(PartySettingsPage::Roles);

    let list = shell.bounds("roles-list");
    assert_eq!((list.0, list.1, list.2), (288.0, 160.0, 300.0));
    let editor = shell.bounds("role-editor");
    assert!(close(editor.0, 600.0) && close(editor.2, 828.0));
    assert_eq!((editor.1, editor.3), (160.0, 170.0));
    let permissions = shell.bounds("role-permissions");
    assert_eq!(permissions.1, editor.1 + editor.3 + 12.0);

    assert!(shell.has_class("role-3", "current"));
    assert!(!shell.has_class("role-4", "current"));
    assert!(shell.has_class("role-color-blue", "current"));
    assert!(shell.has_class("role-hoisted", "on"));
    assert!(!shell.has_class("role-mentionable", "on"));

    // The frame: Ban members turned on for Moderator, waiting in the bar.
    assert!(shell.has_class("role-perm-banmembers", "on"));
    assert!(shell.exists("role-perm-banmembers-changed"));
    assert!(!shell.exists("role-perm-kickmembers-changed"));
    assert_eq!(shell.bounds("roles-unsaved"), (288.0, 832.0, 1140.0, 56.0));
    assert_eq!(
        shell.text("roles-unsaved-summary"),
        "Ban members turned on for Moderator"
    );
}

#[test]
fn the_first_change_moves_nothing_on_the_page() {
    // The bar is there before anything is changed: a bar that came with
    // the first change took the place of the rows in view.
    let mut shell = Harness::party_settings(PartySettingsPage::Roles);
    shell.click("roles-reset");
    assert!(!shell.exists("roles-unsaved"));
    assert!(shell.exists("roles-saved"));
    let bar = shell.bounds("roles-bar");
    let row = shell.bounds("role-perm-kickmembers");
    let page = shell.bounds("party-settings-page");

    shell.click("role-perm-kickmembers");
    assert!(shell.exists("roles-unsaved"));
    assert_eq!(shell.bounds("roles-bar"), bar);
    assert_eq!(shell.bounds("roles-unsaved"), bar);
    assert_eq!(shell.bounds("role-perm-kickmembers"), row);
    assert_eq!(shell.bounds("party-settings-page"), page);
}

#[test]
fn reset_drops_the_changes_and_save_keeps_them() {
    let mut shell = Harness::party_settings(PartySettingsPage::Roles);
    shell.click("roles-reset");
    assert!(!shell.exists("roles-unsaved"));
    assert!(!shell.has_class("role-perm-banmembers", "on"));
    assert!(!roles(&shell).unsaved());

    shell.click("role-perm-kickmembers");
    assert_eq!(
        shell.text("roles-unsaved-summary"),
        "Kick members turned off for Moderator"
    );
    shell.click("roles-save");
    assert!(!shell.exists("roles-unsaved"));
    let state = shell.model.snapshot();
    let moderator = state.party_admin.roles.get(ROLE_MODERATOR).unwrap();
    assert!(!moderator.permissions.contains(Permissions::KICK_MEMBERS));
    assert_eq!(
        state.party_admin.audit.entries[0].action,
        vec![AuditPart::Text(
            "changed permissions of Moderator".to_owned()
        )]
    );
}

#[test]
fn a_role_is_edited_through_its_colour_its_switches_and_its_name() {
    let mut shell = Harness::party_settings(PartySettingsPage::Roles);
    shell.click("role-color-green");
    assert!(shell.has_class("role-color-green", "current"));
    shell.click("role-mentionable");
    assert!(shell.has_class("role-mentionable", "on"));
    assert_eq!(
        shell.text("roles-unsaved-summary"),
        "3 changes to Moderator"
    );

    shell
        .model
        .admin_texts()
        .role_name
        .set(" Guard ".to_owned());
    shell.model.dispatch(Command::Admin(AdminCommand::SaveRole));
    shell.pass();
    let saved = roles(&shell);
    let role = saved.get(ROLE_MODERATOR).unwrap();
    assert_eq!(role.name, "Guard");
    assert_eq!(role.color, RoleColor::Green);
    assert!(role.mentionable);
    assert!(!saved.unsaved());
    assert!(!shell.exists("roles-unsaved"));
}

#[test]
fn another_role_comes_into_the_editor_but_never_the_owner() {
    let mut shell = Harness::party_settings(PartySettingsPage::Roles);
    shell.click("role-4");
    assert!(shell.has_class("role-4", "current"));
    assert_eq!(roles(&shell).draft.id, ROLE_MEMBER);
    // The changes of the role that was there are gone with it.
    assert!(!shell.exists("roles-unsaved"));

    shell.click("role-1");
    assert_eq!(roles(&shell).draft.id, ROLE_MEMBER);
    // The row of the owner is marked as one that takes no press, and the
    // rows of the roles are not.
    assert!(shell.has_class("role-1", "inert"));
    assert!(!shell.has_class("role-4", "inert"));

    // `everyone` keeps its name, its colour and its place.
    shell.click("role-5");
    assert_eq!(roles(&shell).draft.id, ROLE_EVERYONE);
    assert!(!shell.exists("role-delete"));
    assert!(!shell.exists("role-color-blue"));
    assert!(!shell.exists("role-add-holder"));
    // No button stands for a preview that is not built.
    assert!(!shell.exists("role-view-as"));
}

#[test]
fn a_role_is_added_above_everyone_and_deleted_again() {
    let mut shell = Harness::party_settings(PartySettingsPage::Roles);
    shell.click("role-new");
    let now = roles(&shell);
    assert_eq!(now.list.len(), 6);
    assert_eq!(now.list[4].id, now.draft.id);
    assert_eq!(now.draft.name, "New role");
    assert_eq!(now.list[5].id, ROLE_EVERYONE);

    // Deleting asks first.
    shell.click("role-delete");
    assert_eq!(shell.text("prompt-title"), "Delete New role?");
    assert_eq!(roles(&shell).list.len(), 6);
    shell.click("prompt-accept");
    let now = roles(&shell);
    assert_eq!(now.list.len(), 5);
    assert!(now.get(now.draft.id).is_some());
}

#[test]
fn taking_a_role_from_a_holder_changes_the_members_page_too() {
    let mut shell = Harness::party_settings(PartySettingsPage::Roles);
    shell.click("roles-reset");
    assert!(shell.exists("role-holder-2"));
    shell.click("role-holder-2-remove");
    assert!(!shell.exists("role-holder-2"));
    let admin = shell.model.snapshot().party_admin;
    assert_eq!(admin.roles.get(ROLE_MODERATOR).unwrap().member_count, 1);
    // A change of membership is not an edit of the role.
    assert!(!admin.roles.unsaved());
    let ice_troll = admin
        .members
        .rows
        .iter()
        .find(|row| row.user == UserId(2))
        .unwrap();
    assert_eq!(ice_troll.role, ROLE_MEMBER);
}

// --- Members ---

fn members(shell: &Harness) -> parties_ui::model::PartyMembers {
    shell.model.snapshot().party_admin.members
}

/// A press on the backdrop. While a menu is open it only closes the menu:
/// what is under the pointer does not get the press.
fn press_outside(shell: &mut Harness) {
    shell.tree.mouse_down(700.0, 120.0, MouseButton::Left);
    shell.tree.mouse_up(700.0, 120.0, MouseButton::Left);
    shell.pass();
}

#[test]
fn the_members_page_lists_everyone_with_the_menu_of_the_frame() {
    let mut shell = Harness::party_settings(PartySettingsPage::Members);
    let card = shell.bounds("members-card");
    assert_eq!((card.0, card.1), (288.0, 160.0));
    assert!(close(card.2, 1140.0));
    for user in 1..=10 {
        assert!(shell.exists(&format!("member-row-{user}")));
    }
    // Rows are 48 px apart.
    let first = shell.bounds("member-row-1");
    let second = shell.bounds("member-row-2");
    assert_eq!(second.1 - first.1, 48.0);
    assert_eq!(shell.text("members-summary"), "Showing 10 of 31 members");
    assert!(shell.exists("members-load-more"));

    // The menu of Maks hangs under the button of his row, flush right.
    assert!(shell.has_class("member-row-5-more", "open"));
    let button = shell.bounds("member-row-5-more");
    let menu = shell.bounds("member-menu");
    assert_eq!(menu.2, 200.0);
    assert!(close(menu.0 + menu.2, button.0 + button.2));
    assert!(close(menu.1, button.1 + button.3 + 6.0));
    for row in ["roles", "nickname", "mute", "kick", "ban"] {
        assert!(shell.exists(&format!("member-menu-{row}")));
    }
}

#[test]
fn the_filters_and_the_search_narrow_the_members() {
    let mut shell = Harness::party_settings(PartySettingsPage::Members);
    // The first press while the menu is open closes it and nothing more.
    shell.click("members-filter-offline");
    assert_eq!(members(&shell).menu, None);
    assert!(!shell.has_class("members-filter-offline", "current"));
    shell.click("members-filter-offline");
    assert!(shell.has_class("members-filter-offline", "current"));
    for (user, listed) in [(1, false), (7, false), (8, true), (9, true), (10, true)] {
        assert_eq!(shell.exists(&format!("member-row-{user}")), listed);
    }
    assert_eq!(
        shell.text("members-summary"),
        "3 of the 10 loaded members match"
    );
    // Someone who is not loaded yet may match as well.
    assert!(shell.exists("members-load-more"));

    shell.click("members-filter-all");
    // The role chip moves through the roles and back to any role.
    shell.click("members-filter-role");
    assert_eq!(members(&shell).role_filter, Some(ROLE_OWNER));
    assert!(shell.exists("member-row-1") && !shell.exists("member-row-2"));
    for _ in 0..3 {
        shell.click("members-filter-role");
    }
    assert_eq!(members(&shell).role_filter, Some(ROLE_MEMBER));
    shell.click("members-filter-role");
    assert_eq!(members(&shell).role_filter, None);

    // The search matches a name or a fingerprint.
    let search = shell.model.admin_texts().member_search.clone();
    search.set("ice".to_owned());
    shell.pass();
    assert!(shell.exists("member-row-2") && !shell.exists("member-row-3"));
    search.set("66:f3".to_owned());
    shell.pass();
    assert!(shell.exists("member-row-5") && !shell.exists("member-row-2"));
    search.set("nobody".to_owned());
    shell.pass();
    assert!(shell.exists("members-empty"));
}

#[test]
fn the_menu_mutes_kicks_and_bans() {
    let mut shell = Harness::party_settings(PartySettingsPage::Members);
    shell.click("member-menu-mute");
    assert!(!shell.exists("member-menu"));
    assert!(shell.exists("member-row-5-muted"));
    let maks = |shell: &Harness| {
        members(shell)
            .rows
            .into_iter()
            .find(|row| row.user == UserId(5))
    };
    assert!(maks(&shell).unwrap().server_muted);

    shell.click("member-row-5-more");
    assert_eq!(members(&shell).menu, Some(UserId(5)));
    shell.click("member-menu-kick");
    shell.click("prompt-accept");
    assert!(maks(&shell).is_none());
    assert!(!shell.exists("member-row-5"));
    assert_eq!(shell.text("members-summary"), "Showing 9 of 30 members");
    let state = shell.model.snapshot();
    assert_eq!(state.party_admin.stats.members, 30);
    assert_eq!(state.party_admin.stats.online, 11);
    assert!(
        state
            .voice_rooms
            .iter()
            .all(|room| room.members.iter().all(|member| member.user != UserId(5))),
        "a kicked member leaves the rooms"
    );

    shell.click("member-row-7-more");
    shell.click("member-menu-ban");
    shell.click("prompt-accept");
    let admin = shell.model.snapshot().party_admin;
    assert_eq!(admin.bans.len(), 4);
    assert_eq!(admin.bans[0].name.as_deref(), Some("Liam"));
    assert_eq!(admin.bans[0].fingerprint, "4D:B0:27:9F:E1:83:56:0C");
    assert_eq!(admin.members.total, 29);
}

#[test]
fn the_menu_of_the_own_row_offers_only_the_nickname() {
    let mut shell = Harness::party_settings(PartySettingsPage::Members);
    press_outside(&mut shell);
    shell.click("member-row-1-more");
    assert_eq!(members(&shell).menu, Some(USER_TUXICK));
    assert!(shell.exists("member-menu-nickname"));
    for row in ["roles", "mute", "kick", "ban"] {
        assert!(!shell.exists(&format!("member-menu-{row}")));
    }
    // Nobody removes themself from the Members page.
    shell
        .model
        .dispatch(Command::Admin(AdminCommand::KickMember(USER_TUXICK)));
    assert_eq!(shell.model.snapshot().prompt, None);
    assert_eq!(members(&shell).rows.len(), 10);
}

#[test]
fn a_press_outside_closes_the_menu_of_a_member() {
    let mut shell = Harness::party_settings(PartySettingsPage::Members);
    assert!(shell.exists("member-menu"));
    press_outside(&mut shell);
    assert_eq!(members(&shell).menu, None);
    assert!(!shell.exists("member-menu"));
}

// --- Join codes ---

fn codes(shell: &Harness) -> parties_ui::model::JoinCodes {
    shell.model.snapshot().party_admin.join_codes
}

/// Where the panel of a new join code stands (from its top: y, width,
/// height) when its code takes two lines, and how much taller a line
/// makes it.
const PANEL_OF_TWO_LINES: (f32, f32, f32) = (160.0, 340.0, 578.0);
const CODE_LINE: f32 = 18.0;

/// A code has no groups: the panel lays it out in the code face on as many
/// lines as it needs, and is as tall as they make it. With the code of an
/// IPv4 address, and with the code of a host name of 63 characters.
#[test]
fn the_panel_of_a_new_code_is_as_tall_as_its_code() {
    for (code, lines, longest) in [
        (
            // 192.0.2.7:7800 with a secret: 44 characters.
            "EcAAAgceeDzuKiegDrAcptcE_4CYxRkqnRqYeycAuyr-",
            2,
            22,
        ),
        (
            // A host name of 63 characters with a secret: 103 characters.
            "FT8CQs40aQ0AwSQ4WQCQ8BFNiQc5JOVYhMeRIhdNiRMdEQSQIcBEAJMRFKURcAw8sQeeDzuKiegDrAcptcE_4CYxRkqnRqYeycAsMRA",
            4,
            26,
        ),
    ] {
        let mut state = parties_ui::fixtures::glass_party_settings(
            &parties_ui::fixtures::Pictures::none(),
            PartySettingsPage::JoinCodes,
        );
        state
            .party_admin
            .join_codes
            .created
            .as_mut()
            .expect("the code of the frame")
            .code = code.to_owned().into();
        let mut shell = Harness::with(state);
        let created = codes(&shell).created.expect("the code");
        let text = created.lines();
        assert_eq!(text.len(), lines);
        assert_eq!(text.iter().map(String::len).max(), Some(longest));
        assert_eq!(text.concat(), code);

        let more = (lines - 2) as f32 * CODE_LINE;
        let panel = shell.bounds("new-code");
        assert_eq!(
            (panel.1, panel.2),
            (PANEL_OF_TWO_LINES.0, PANEL_OF_TWO_LINES.1)
        );
        assert!(close(panel.3, PANEL_OF_TWO_LINES.2 + more), "{}", panel.3);
        let (box_x, box_y, box_width, box_height) = shell.bounds("new-code-box");
        assert!(close(box_height, lines as f32 * CODE_LINE + 28.0));
        // Every line is in the box, whole, and under the one before it.
        let mut bottom = box_y;
        for (index, line) in text.iter().enumerate() {
            let id = format!("new-code-line-{index}");
            assert_eq!(&shell.text(&id), line);
            let (line_x, line_y, line_width, line_height) = shell.bounds(&id);
            assert!(
                line_x >= box_x + 12.0 && line_x + line_width <= box_x + box_width - 12.0,
                "line {index} of {lines} is {line_width} wide in a box of {box_width}"
            );
            assert!(line_y >= bottom, "line {index} starts at {line_y}");
            bottom = line_y + line_height;
        }
        assert!(bottom <= box_y + box_height);
        // What follows the box is still in the panel, and the panel in
        // the window.
        let (_, copy_y, _, _) = shell.bounds("new-code-copy");
        assert!(copy_y >= box_y + box_height);
        let (_, validity_y, _, validity_height) = shell.bounds("new-code-validity");
        assert!(validity_y + validity_height <= panel.1 + panel.3);
        assert!(
            panel.1 + panel.3 <= 900.0,
            "the panel ends at {}",
            panel.1 + panel.3
        );
    }
}

#[test]
fn the_join_codes_page_shows_the_new_code_next_to_the_list() {
    let mut shell = Harness::party_settings(PartySettingsPage::JoinCodes);
    let card = shell.bounds("codes-card");
    let panel = shell.bounds("new-code");
    assert_eq!((card.0, card.1), (288.0, 160.0));
    assert!(close(card.2, 788.0));
    assert!(close(panel.0, 1088.0));
    assert_eq!((panel.1, panel.2, panel.3), PANEL_OF_TWO_LINES);
    // The whole code, on its lines: it names the party's address and key.
    let created = codes(&shell).created.expect("the code of the frame");
    assert_eq!(created.lines().len(), 2);
    assert_eq!(created.lines().concat(), *created.code);
    for (index, line) in created.lines().iter().enumerate() {
        assert_eq!(&shell.text(&format!("new-code-line-{index}")), line);
    }
    assert!(created.code.starts_with('F') && created.code.len() == 56);
    assert_eq!(
        shell.text("new-code-hint"),
        "Send it to the person privately. It names the party's address and key, and is shown only once."
    );
    // One way to hand it on as text: no link beside the code. The QR code
    // stays.
    assert!(shell.exists("new-code-copy"));
    assert!(!shell.exists("new-code-copy-link"));
    assert!(!shell.exists("new-code-link"));
    assert!(shell.exists("new-code-qr"));
    // How often it works, in plain words and not on a chip.
    assert_eq!(
        shell.text("new-code-validity"),
        "Works once, until 11 Nov 2026 21:40."
    );
    assert_eq!(shell.text("new-code-validity"), created.validity);
    let defaults = shell.bounds("codes-defaults");
    assert_eq!(defaults.1, card.1 + card.3 + 12.0);

    // Closing the panel gives its width back to the list.
    shell.click("new-code-close");
    assert!(!shell.exists("new-code"));
    assert!(close(shell.bounds("codes-card").2, 1140.0));
    assert_eq!(codes(&shell).created, None);
}

#[test]
fn the_filters_choose_which_codes_are_listed() {
    let mut shell = Harness::party_settings(PartySettingsPage::JoinCodes);
    for id in 1..=7 {
        assert!(shell.exists(&format!("code-{id}")));
    }
    shell.click("codes-filter-unused");
    for (id, listed) in [(7, true), (6, true), (5, true), (4, false), (1, false)] {
        assert_eq!(shell.exists(&format!("code-{id}")), listed);
    }
    shell.click("codes-filter-mine");
    for (id, listed) in [(7, true), (6, false), (5, true), (4, false)] {
        assert_eq!(shell.exists(&format!("code-{id}")), listed);
    }
    shell.click("codes-filter-used");
    assert!(shell.exists("code-4") && shell.exists("code-3") && !shell.exists("code-7"));
}

#[test]
fn a_code_is_revoked_and_a_new_one_is_created() {
    let mut shell = Harness::party_settings(PartySettingsPage::JoinCodes);
    assert!(shell.exists("code-6-revoke"));
    assert!(
        !shell.exists("code-4-revoke"),
        "a used code is past revoking"
    );
    shell.click("code-6-revoke");
    assert!(!shell.exists("code-6-revoke"));
    let now = codes(&shell);
    assert_eq!(now.count(CodeFilter::Unused), 2);
    let revoked = now.codes.iter().find(|code| code.id == 6).unwrap();
    assert_eq!(revoked.status, CodeStatus::Revoked);
    assert!(now.created.is_some(), "the panel of another code stays");

    // Revoking the code that was just created closes its panel.
    shell.click("code-7-revoke");
    assert!(!shell.exists("new-code"));

    // A new code is asked about first: nothing is made until "Create
    // code".
    shell.click("codes-create");
    let asked = codes(&shell);
    assert_eq!(asked.codes.len(), 7);
    assert!(asked.created.as_ref().is_some_and(|code| !code.is_made()));
    assert!(shell.exists("new-code-make") && !shell.exists("new-code-line-0"));
    shell.click("new-code-make");
    let now = codes(&shell);
    assert_eq!(now.codes.len(), 8);
    assert_eq!(now.codes[0].id, 8);
    assert!(now.codes[0].mine);
    assert_eq!(now.codes[0].status, CodeStatus::Unused);
    let created = now.created.expect("the new code is shown");
    assert_eq!(created.id, 8);
    assert_eq!(created.role, ROLE_MEMBER);
    // The row of the list names the code by the start of its secret,
    // which the link spells out.
    assert!(
        created
            .link
            .contains(&format!("/j/{}", now.codes[0].prefix))
    );
    for (index, line) in created.lines().iter().enumerate() {
        assert_eq!(&shell.text(&format!("new-code-line-{index}")), line);
    }
    assert_eq!(shell.text("new-code-validity"), created.validity);
    assert!(shell.exists("code-8-revoke"));
}

// --- Audit log and bans ---

#[test]
fn the_audit_page_lists_the_log_above_the_bans() {
    let mut shell = Harness::party_settings(PartySettingsPage::AuditLog);
    let log = shell.bounds("audit-card");
    let bans = shell.bounds("bans-card");
    assert_eq!((log.0, log.1), (288.0, 160.0));
    assert!(close(log.2, 1140.0));
    assert_eq!(bans.1, log.1 + log.3 + 12.0);
    assert_eq!(shell.text("bans-count"), "3");
    for index in 0..8 {
        assert!(shell.exists(&format!("audit-entry-{index}")));
    }

    shell.click("audit-filter-roles");
    assert!(shell.has_class("audit-filter-roles", "current"));
    assert!(shell.exists("audit-entry-0") && !shell.exists("audit-entry-1"));
    shell.click("audit-filter-all");

    shell.click("audit-load-older");
    assert!(!shell.exists("audit-load-older"));
    assert!(shell.exists("audit-entry-9"));
}

#[test]
fn unbanning_takes_the_key_off_the_list_and_into_the_log() {
    let mut shell = Harness::party_settings(PartySettingsPage::Bans);
    assert!(shell.exists("bans-card") && !shell.exists("audit-card"));
    shell.click("ban-2-unban");
    assert!(!shell.exists("ban-2"));
    assert_eq!(shell.text("bans-count"), "2");
    let admin = shell.model.snapshot().party_admin;
    assert_eq!(
        admin.audit.entries[0].action,
        vec![AuditPart::Text("unbanned Rook".to_owned())]
    );

    shell.click("ban-3-unban");
    shell.click("ban-1-unban");
    assert!(shell.exists("bans-empty"));
}

// --- Channels ---

fn channel_settings(shell: &Harness) -> parties_ui::model::ChannelSettings {
    shell.model.snapshot().party_admin.channels
}

#[test]
fn the_channels_page_shows_the_overrides_of_the_room_in_the_editor() {
    let mut shell = Harness::party_settings(PartySettingsPage::Channels);
    let list = shell.bounds("admin-channels");
    assert_eq!((list.0, list.1, list.2), (288.0, 160.0, 300.0));
    let editor = shell.bounds("admin-channel-editor");
    assert!(close(editor.0, 600.0) && close(editor.2, 828.0));
    assert_eq!((editor.1, editor.3), (160.0, 154.0));
    assert_eq!(shell.bounds("admin-overrides").1, 326.0);

    assert_eq!(shell.text("admin-channel-count"), "6");
    assert!(shell.has_class("admin-room-1", "current"));
    assert_eq!(shell.text("admin-channel-title"), "General");
    assert!(shell.exists("admin-channel-limit"));
    assert!(shell.has_class("override-role-5", "current"));
    assert_eq!(
        shell.text("override-count"),
        "5 of 13 overridden for everyone"
    );
    assert!(shell.has_class("override-connect-allow", "current"));
    assert!(shell.has_class("override-streamcamera-deny", "current"));
    assert!(shell.has_class("override-viewchannel-inherit", "current"));
}

#[test]
fn an_override_takes_one_of_three_states() {
    let mut shell = Harness::party_settings(PartySettingsPage::Channels);
    shell.click("override-connect-deny");
    assert!(shell.has_class("override-connect-deny", "current"));
    assert!(!shell.has_class("override-connect-allow", "current"));
    assert_eq!(
        shell.text("override-count"),
        "5 of 13 overridden for everyone"
    );
    shell.click("override-viewchannel-allow");
    assert_eq!(
        shell.text("override-count"),
        "6 of 13 overridden for everyone"
    );
    shell.click("override-connect-inherit");
    let current = *channel_settings(&shell).current().unwrap();
    assert_eq!(current.state(Permissions::CONNECT), OverrideState::Inherit);
    assert_eq!(
        current.state(Permissions::VIEW_CHANNEL),
        OverrideState::Allow
    );
}

#[test]
fn the_overrides_are_shown_role_by_role() {
    let mut shell = Harness::party_settings(PartySettingsPage::Channels);
    shell.click("override-role-3");
    assert!(shell.has_class("override-role-3", "current"));
    assert_eq!(
        shell.text("override-count"),
        "2 of 13 overridden for Moderator"
    );
    assert!(shell.has_class("override-mutemembers-allow", "current"));

    // The role without overrides gets an empty set of them, once it is
    // picked from the list.
    assert!(!shell.exists("override-role-2"));
    shell.click("override-add-role");
    shell.click("pick-row-2");
    assert!(shell.has_class("override-role-2", "current"));
    assert_eq!(shell.text("override-count"), "0 of 13 overridden for Admin");
    assert!(
        !shell.exists("override-add-role"),
        "every role has overrides now"
    );
}

#[test]
fn another_channel_comes_into_the_editor_with_its_own_overrides() {
    let mut shell = Harness::party_settings(PartySettingsPage::Channels);
    shell.click("override-viewchannel-deny");
    shell.click("admin-channel-2");
    assert!(shell.has_class("admin-channel-2", "current"));
    assert!(!shell.has_class("admin-room-1", "current"));
    assert_eq!(shell.text("admin-channel-title"), "clips-and-links");
    // A text channel has no user limit, and the permissions of text.
    assert!(!shell.exists("admin-channel-limit"));
    assert!(shell.exists("override-sendmessages"));
    assert!(!shell.exists("override-connect"));
    assert_eq!(
        shell.text("override-count"),
        "0 of 11 overridden for everyone"
    );

    // The room keeps what was set for it.
    shell.click("admin-room-1");
    assert_eq!(
        shell.text("override-count"),
        "6 of 13 overridden for everyone"
    );
    assert!(shell.has_class("override-viewchannel-deny", "current"));
}

#[test]
fn a_channel_is_renamed_and_a_new_one_is_added() {
    let mut shell = Harness::party_settings(PartySettingsPage::Channels);
    let texts = shell.model.admin_texts().clone();
    texts.channel_name.set(" Lobby ".to_owned());
    texts.channel_topic.set("Come in.".to_owned());
    shell
        .model
        .dispatch(Command::Admin(AdminCommand::CommitChannel));
    shell.pass();
    let state = shell.model.snapshot();
    assert_eq!(state.voice_rooms[0].name, "Lobby");
    assert_eq!(state.voice_rooms[0].topic, "Come in.");
    assert_eq!(state.me.room.as_ref().unwrap().name, "Lobby");
    assert_eq!(shell.text("admin-channel-title"), "Lobby");

    // A new channel is named in a dialog first.
    shell.click("admin-add-room");
    shell.model.prompt_name_signal().set("War room".to_owned());
    shell.click("prompt-accept");
    assert_eq!(shell.text("admin-channel-count"), "7");
    let state = shell.model.snapshot();
    assert_eq!(state.voice_rooms.len(), 4);
    let added = state.voice_rooms.last().unwrap();
    assert_eq!(
        state.party_admin.channels.selected,
        AdminChannel::Voice(added.id)
    );
    assert_eq!(shell.text("admin-channel-title"), "War room");

    shell.click("admin-new-channel");
    shell.model.prompt_name_signal().set("Map Notes".to_owned());
    shell.click("prompt-accept");
    assert_eq!(shell.model.snapshot().text_channels.len(), 4);
    assert_eq!(shell.text("admin-channel-title"), "map-notes");
}

#[test]
fn the_pages_hold_at_the_smallest_supported_window() {
    use parties_ui::theme::metrics::{WINDOW_MIN_HEIGHT, WINDOW_MIN_WIDTH};

    for page in PartySettingsPage::ALL {
        let mut shell = Harness::party_settings(page);
        shell.tree.resize(WINDOW_MIN_WIDTH, WINDOW_MIN_HEIGHT);
        shell.pass();
        let (width, height) = (WINDOW_MIN_WIDTH as f32, WINDOW_MIN_HEIGHT as f32);
        let nav = shell.bounds("party-settings-nav");
        assert_eq!((nav.0, nav.2), (12.0, 264.0));
        assert_eq!(nav.1 + nav.3, height - 12.0);
        let content = shell.bounds("party-settings-page");
        assert_eq!(content.0, 288.0);
        assert!(
            content.0 + content.2 <= width,
            "{page:?} stays inside the window"
        );
    }
}
