//! Headless tests of the card of a member.

mod common;

use common::{Harness, close};
use parties_ui::{
    Command,
    fixtures::{CHANNEL_CLIPS, ROLE_MODERATOR, USER_TUXICK},
    model::{MemberKey, Presence, ProfileCard, UserId},
};

fn open_card(shell: &Harness) -> Option<ProfileCard> {
    shell.model.snapshot().profile_card
}

#[test]
fn a_click_on_a_member_opens_their_card_next_to_the_panel() {
    let mut shell = Harness::new();
    assert!(!shell.exists("profile-card"));
    shell.click("member-2");

    let card = open_card(&shell).expect("the card is open");
    assert_eq!(card.user, UserId(2));
    assert_eq!(card.name, "IceTroll");
    assert_eq!(card.presence, Presence::Online);
    assert_eq!(card.role, Some(ROLE_MODERATOR));
    assert_eq!(card.status, "Online, speaking in General");
    assert_eq!(card.member_since, "14 Mar 2026");
    assert_eq!(card.joined_with, "Join code from tuxick");
    assert_eq!(card.key, MemberKey::Hardware);
    assert_eq!((card.volume, card.muted_for_me), (100, false));

    // 9 px from the members panel, under the header of the stage.
    let bounds = shell.bounds("profile-card");
    let panel = shell.bounds("members-panel");
    assert_eq!((bounds.0, bounds.1, bounds.2), (845.0, 121.0, 310.0));
    assert!(close(bounds.0 + bounds.2 + 9.0, panel.0));
    assert_eq!(shell.text("profile-card-name"), "IceTroll");
    assert_eq!(
        shell.text("profile-card-fingerprint"),
        "A8:14:6D:F0:52:C7:9B:23"
    );
    assert!(shell.exists("profile-card-role"));
    assert!(shell.has_class("member-2", "open"));
    assert!(!shell.has_class("member-3", "open"));
    for id in [
        "profile-card-volume",
        "profile-card-mute",
        "profile-card-server-mute",
        "profile-card-kick",
        "profile-card-ban",
    ] {
        assert!(shell.exists(id), "{id} is on the card");
    }
}

#[test]
fn the_own_card_has_nothing_to_turn_down_and_nobody_to_moderate() {
    let mut shell = Harness::new();
    shell.click("member-1");
    let card = open_card(&shell).expect("the card is open");
    assert_eq!(card.user, USER_TUXICK);
    assert!(card.is_self);
    assert_eq!(card.joined_with, "Claimed ownership");
    for id in [
        "profile-card-volume",
        "profile-card-mute",
        "profile-card-server-mute",
        "profile-card-kick",
    ] {
        assert!(!shell.exists(id), "{id} is not on the own card");
    }
    // It is shorter by what it leaves out.
    let own = shell.bounds("profile-card").3;
    shell.click("profile-card-outside");
    shell.click("member-2");
    assert!(shell.bounds("profile-card").3 > own + 150.0);
}

#[test]
fn a_press_outside_closes_the_card_and_does_nothing_else() {
    let mut shell = Harness::new();
    shell.click("member-2");
    shell.click("channel-3");
    assert_eq!(open_card(&shell), None);
    assert!(!shell.exists("profile-card"));
    assert_eq!(shell.model.snapshot().selected_channel, CHANNEL_CLIPS);

    // A press inside the card keeps it open.
    shell.click("member-2");
    shell.click("profile-card-name");
    assert!(shell.exists("profile-card"));

    // A menu takes its place.
    shell.model.dispatch(Command::TogglePartyMenu);
    shell.pass();
    assert_eq!(open_card(&shell), None);
}

#[test]
fn what_the_card_sets_is_kept_for_the_member() {
    let mut shell = Harness::new();
    shell.click("member-2");
    shell.model.card_volume_signal().set(80);
    shell.pass();
    assert_eq!(shell.text("profile-card-volume-value"), "80%");
    shell.click("profile-card-mute");
    assert!(shell.has_class("profile-card-mute", "on"));
    assert_eq!(
        open_card(&shell).map(|card| (card.volume, card.muted_for_me)),
        Some((80, true))
    );

    // Another member has their own.
    shell.click("profile-card-outside");
    shell.click("member-3");
    assert_eq!(
        open_card(&shell).map(|card| (card.volume, card.muted_for_me)),
        Some((100, false))
    );
    shell.click("profile-card-outside");
    shell.click("member-2");
    assert_eq!(
        open_card(&shell).map(|card| (card.volume, card.muted_for_me)),
        Some((80, true))
    );
    assert_eq!(shell.text("profile-card-volume-value"), "80%");
}

#[test]
fn the_card_moderates_through_the_same_questions() {
    let mut shell = Harness::new();
    shell.click("member-5");
    shell.click("profile-card-server-mute");
    // The card stays, and says what the button does now.
    let card = open_card(&shell).expect("the card stays open");
    assert!(card.server_muted);
    let admin = shell.model.snapshot().party_admin;
    assert!(
        admin
            .members
            .rows
            .iter()
            .any(|row| row.user == UserId(5) && row.server_muted)
    );

    // Kicking asks first; the question takes the place of the card.
    shell.click("profile-card-kick");
    assert_eq!(open_card(&shell), None);
    assert_eq!(shell.text("prompt-title"), "Kick Maks?");
    shell.click("prompt-accept");
    assert!(!shell.exists("member-5"));

    // Copying the fingerprint says so.
    shell.click("member-4");
    shell.click("profile-card-copy");
    let toasts = shell.model.snapshot().toasts;
    assert_eq!(toasts.last().unwrap().text, "Fingerprint copied");
}

#[test]
fn the_card_stands_at_the_edge_when_the_members_panel_is_hidden() {
    let mut shell = Harness::new();
    shell.click("member-2");
    shell.model.dispatch(Command::ToggleMembersPanel);
    shell.pass();
    // The command closed nothing: the card moved to the edge of the window.
    let bounds = shell.bounds("profile-card");
    assert_eq!(bounds.0, 1440.0 - 12.0 - 9.0 - 310.0);
}

/// What a party does not tell about a member is not drawn: a card without
/// a key has neither the two facts of a key nor the button that would copy
/// nothing, and the Members page has no column for it. That is what a
/// party of this protocol gives: it names no key of a member.
#[test]
fn a_member_whose_key_the_party_does_not_tell_has_no_key_on_show() {
    let mut shell = Harness::new();
    shell.click("member-2");
    assert!(shell.exists("profile-card-copy"));
    let mut state = shell.model.snapshot();
    let card = state.profile_card.as_mut().expect("the card is open");
    card.fingerprint.clear();
    card.joined_with.clear();
    let mut shell = Harness::with(state);
    assert!(shell.exists("profile-card"));
    assert_eq!(shell.text("profile-card-name"), "IceTroll");
    assert!(!shell.exists("profile-card-fingerprint"));
    assert!(!shell.exists("profile-card-copy"));

    let mut shell = Harness::party_settings(parties_ui::model::PartySettingsPage::Members);
    assert!(shell.exists("members-head-key"));
    let mut state = shell.model.snapshot();
    for row in &mut state.party_admin.members.rows {
        row.fingerprint.clear();
    }
    let mut shell = Harness::with(state);
    assert!(shell.exists("members-search"));
    assert!(!shell.exists("members-head-key"));
}
