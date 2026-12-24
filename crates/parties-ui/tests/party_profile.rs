//! Headless tests of the profile of a party on the Overview page: the bar
//! that says what is not saved, and the ways to save it.

mod common;

use common::Harness;
use lurq::app::events::ScrollPhase;
use parties_ui::{
    Command,
    commands::AdminCommand,
    fixtures::NIGHT_SHIFT,
    model::{PartyAdmin, PartySettingsPage},
};

const SAVED: &str = "Late-evening voice hangout for friends. Streams welcome, no agenda.";

fn overview() -> Harness {
    Harness::party_settings(PartySettingsPage::Overview)
}

fn admin(shell: &Harness) -> PartyAdmin {
    shell.model.snapshot().party_admin
}

fn typed(shell: &mut Harness, name: &str, description: &str) {
    let texts = shell.model.admin_texts();
    texts.name.set(name.to_owned());
    texts.description.set(description.to_owned());
    shell.pass();
}

/// Enter with the key of commands, and without it.
fn enter(shell: &mut Harness, command: bool) {
    let (ctrl, meta) = (
        command && !cfg!(target_os = "macos"),
        command && cfg!(target_os = "macos"),
    );
    let name = || "Enter".to_owned();
    shell
        .tree
        .key_down_with_meta(name(), name(), false, ctrl, false, meta);
    shell
        .tree
        .key_up_with_meta(name(), name(), false, ctrl, false, meta);
    shell.pass();
}

/// The bar has nothing to save.
fn at_rest(shell: &mut Harness) -> bool {
    shell.exists("party-profile-saved") && !shell.exists("party-profile-unsaved")
}

#[test]
fn the_bar_says_what_is_not_saved_and_saves_it() {
    let mut shell = overview();
    assert!(at_rest(&mut shell));
    let bar = shell.bounds("party-profile-bar");

    typed(&mut shell, "Night Shift", "No agenda.");
    assert!(shell.exists("party-profile-unsaved"));
    assert_eq!(shell.bounds("party-profile-bar"), bar);
    assert_eq!(
        shell.text("party-profile-unsaved-summary"),
        "A new description"
    );
    typed(&mut shell, "  Late Shift ", "No agenda.");
    assert_eq!(
        shell.text("party-profile-unsaved-summary"),
        "A new name and a new description"
    );

    shell.click("party-profile-save");
    assert!(at_rest(&mut shell));
    let state = shell.model.snapshot();
    assert_eq!(state.party.name, "Late Shift");
    assert_eq!(state.party_admin.name, "Late Shift");
    assert_eq!(state.party_admin.saved_profile.description, "No agenda.");
    let tab = state
        .switcher
        .parties
        .iter()
        .find(|tab| tab.id == NIGHT_SHIFT)
        .expect("the party has a tab");
    assert_eq!(tab.name, "Late Shift");
}

#[test]
fn reset_puts_back_what_the_party_has() {
    let mut shell = overview();
    typed(&mut shell, "Late Shift", "No agenda.");
    shell.click("party-profile-reset");
    assert!(at_rest(&mut shell));
    let admin = admin(&shell);
    assert_eq!((&*admin.name, &*admin.description), ("Night Shift", SAVED));
}

#[test]
fn enter_saves_from_the_name_and_makes_a_line_in_the_description() {
    let mut shell = overview();
    typed(&mut shell, "Late Shift", "No agenda.");
    shell.click("party-name-input");
    shell.key("Enter");
    let saved = admin(&shell).saved_profile;
    assert_eq!(
        (&*saved.name, &*saved.description),
        ("Late Shift", "No agenda.")
    );

    // In the description Enter is a new line and saves nothing.
    shell.click("party-description-input");
    shell.key("End");
    enter(&mut shell, false);
    assert_eq!(admin(&shell).description, "No agenda.\n");
    // A new line at the end is no change: the party trims it away. The key
    // of commands with Enter saves, and makes no line.
    typed(&mut shell, "Late Shift", "Bring tea.");
    enter(&mut shell, true);
    let admin = admin(&shell);
    assert_eq!(admin.description, "Bring tea.");
    assert_eq!(admin.saved_profile.description, "Bring tea.");
}

/// The most lines a description may have, saved and still in its box, which
/// scrolls.
#[test]
fn a_description_of_many_lines_is_saved_and_stays_in_its_box() {
    let mut shell = overview();
    let rest = ["party-profile-bar", "party-access"].map(|id| shell.bounds(id));
    let field = shell.bounds("party-description-input");
    let lines = vec!["Bring tea."; 32].join("\n");
    typed(&mut shell, "Night Shift", &lines);
    assert_eq!(
        shell.text("party-profile-unsaved-summary"),
        "A new description"
    );
    shell.click("party-profile-save");
    assert!(at_rest(&mut shell));
    let admin = admin(&shell);
    assert_eq!(admin.description, lines);
    assert_eq!(admin.saved_profile.description, lines);
    assert_eq!(shell.bounds("party-description-input"), field);
    let after = ["party-profile-bar", "party-access"].map(|id| shell.bounds(id));
    assert_eq!(after, rest, "nothing moved");
}

/// The counter and the bar go by the same count: a break that was pasted as
/// two characters is one, and white space at the ends is none.
#[test]
fn the_counter_counts_as_the_party_does() {
    let mut shell = overview();
    let pasted = format!("{}{}  ", "x\r\n".repeat(10), "x".repeat(1004));
    typed(&mut shell, "Night Shift", &pasted);
    assert_eq!(shell.text("party-description-count"), "1024 / 1024");
    assert!(shell.exists("party-profile-save"));
    typed(&mut shell, "Night Shift", &format!("{pasted}x"));
    assert_eq!(shell.text("party-description-count"), "1027 / 1024");
    assert!(!shell.exists("party-profile-save"));
}

#[test]
fn what_the_party_would_refuse_cannot_be_saved_and_is_not_cut() {
    let mut shell = overview();
    let long = "x".repeat(PartyAdmin::DESCRIPTION_MAX + 10);
    let lines = vec!["x"; 33].join("\n");
    let cases = [
        ("   ", SAVED, "A party needs a name"),
        (
            "Night Shift",
            &long,
            "The description is too long: 1024 characters at most",
        ),
        (
            "Night Shift",
            &lines,
            "The description is too long: 32 lines at most",
        ),
    ];
    for (name, description, said) in cases {
        typed(&mut shell, name, description);
        assert_eq!(shell.text("party-profile-unsaved-summary"), said);
        assert!(!shell.exists("party-profile-save"), "Save is off");
        shell.click("party-profile-save-idle");
        shell.click("party-name-input");
        shell.key("Enter");
        shell
            .model
            .dispatch(Command::Admin(AdminCommand::CommitPartyProfile));
        shell.pass();
        let admin = admin(&shell);
        assert_eq!((&*admin.name, &*admin.description), (name, description));
        assert_eq!(admin.saved_profile.name, "Night Shift");
        assert_eq!(admin.saved_profile.description, SAVED);
        // The way back is there.
        assert!(shell.exists("party-profile-reset"));
    }
    typed(&mut shell, "Night Shift", &long);
    assert_eq!(shell.text("party-description-count"), "1034 / 1024");
}

#[test]
fn another_page_and_the_way_back_keep_what_was_typed() {
    let mut shell = overview();
    typed(&mut shell, "Night Shift", "No agenda.");
    shell.click("party-settings-roles");
    assert!(!shell.exists("party-profile-bar"));
    shell.model.dispatch(Command::GoBack);
    shell.pass();
    assert_eq!(shell.text("party-settings-title"), "Overview");
    assert_eq!(admin(&shell).description, "No agenda.");
    assert!(shell.exists("party-profile-unsaved"));

    shell.click("party-settings-back");
    shell.click("party-menu");
    shell.click("party-menu-settings");
    assert_eq!(admin(&shell).description, "No agenda.");
    assert!(shell.exists("party-profile-unsaved"));
}

#[test]
fn the_page_scrolls_above_the_bar_in_the_smallest_window() {
    let mut shell = overview();
    shell.tree.resize(1020, 640);
    shell.pass();
    typed(&mut shell, "", SAVED);
    let (x, y, width, height) = shell.bounds("party-profile-bar");
    assert!(x + width <= 1020.0 && y + height <= 640.0, "in the window");
    let (left, _, wide, _) = shell.bounds("party-profile-unsaved-summary");
    let (reset, ..) = shell.bounds("party-profile-reset");
    assert!(left + wide <= reset, "the words end before the buttons");
    // The page is higher than its room, and scrolls to the end of the card
    // that is lowest.
    let bottom = |shell: &mut Harness| {
        let (_, y, _, height) = shell.bounds("party-access");
        y + height
    };
    assert!(bottom(&mut shell) > y);
    for _ in 0..40 {
        let (x, y) = (x + 200.0, 300.0);
        shell.tree.scroll(x, y, 0.0, -120.0, ScrollPhase::Scroll);
        shell.pass();
    }
    let end = bottom(&mut shell);
    assert!(
        end <= y,
        "the last card ends at {end}, above the bar at {y}"
    );
}
