//! Headless tests of the card of a member.

mod common;

use common::{Harness, audit, close};
use lurq::app::events::MouseButton;
use parties_ui::{
    Command,
    fixtures::{self, CHANNEL_OFF_TOPIC, Pictures, ROLE_MODERATOR, USER_TUXICK},
    model::{MemberActions, MemberKey, Presence, ProfileCard, RoomStream, StreamSource, UserId},
};

fn open_card(shell: &Harness) -> Option<ProfileCard> {
    shell.model.snapshot().profile_card
}

#[test]
fn the_right_button_on_a_member_opens_their_card_next_to_the_panel() {
    let mut shell = Harness::new();
    assert!(!shell.exists("profile-card"));
    shell.right_click("member-2");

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

    // 9 px from the members panel, level with the row it was opened from.
    let bounds = shell.bounds("profile-card");
    let panel = shell.bounds("members-panel");
    assert_eq!((bounds.0, bounds.2), (845.0, 310.0));
    assert_eq!(bounds.1, shell.bounds("member-2").1);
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
    shell.right_click("member-1");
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
    shell.click_between_panels();
    shell.right_click("member-2");
    assert!(shell.bounds("profile-card").3 > own + 150.0);
}

#[test]
fn a_press_outside_closes_the_card_and_does_what_it_is_on() {
    let mut shell = Harness::new();
    shell.right_click("member-2");
    shell.click("channel-3");
    assert_eq!(open_card(&shell), None);
    assert!(!shell.exists("profile-card"));
    assert_eq!(shell.model.snapshot().selected_channel, CHANNEL_OFF_TOPIC);

    // A press inside the card keeps it open.
    shell.right_click("member-2");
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
    shell.right_click("member-2");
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
    shell.click_between_panels();
    shell.right_click("member-3");
    assert_eq!(
        open_card(&shell).map(|card| (card.volume, card.muted_for_me)),
        Some((100, false))
    );
    shell.click_between_panels();
    shell.right_click("member-2");
    assert_eq!(
        open_card(&shell).map(|card| (card.volume, card.muted_for_me)),
        Some((80, true))
    );
    assert_eq!(shell.text("profile-card-volume-value"), "80%");
}

#[test]
fn the_card_moderates_through_the_same_questions() {
    let mut shell = Harness::new();
    shell.right_click("member-5");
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
    shell.right_click("member-4");
    shell.click("profile-card-copy");
    let toasts = shell.model.snapshot().toasts;
    assert_eq!(toasts.last().unwrap().text, "Fingerprint copied");
}

#[test]
fn the_card_stands_at_the_edge_when_the_members_panel_is_hidden() {
    let mut shell = Harness::new();
    shell.right_click("member-2");
    shell.model.dispatch(Command::ToggleMembersPanel);
    shell.pass();
    // The command closed nothing: the card moved to the edge of the window.
    let bounds = shell.bounds("profile-card");
    assert_eq!(bounds.0, 1440.0 - 12.0 - 9.0 - 310.0);
}

/// The buttons of a moderator lie wholly inside the card with everything
/// they say, whichever of them the user may press and whatever the mute
/// says; what is not permitted leaves no hole.
#[test]
fn the_buttons_of_a_moderator_are_whole_and_fill_the_card() {
    const BUTTONS: [&str; 3] = [
        "profile-card-server-mute",
        "profile-card-kick",
        "profile-card-ban",
    ];
    let mut shell = Harness::new();
    shell.right_click("member-5");
    let open = shell.model.snapshot();
    for may in 1..8_u8 {
        for server_muted in [false, true] {
            let mut state = open.clone();
            let card = state.profile_card.as_mut().expect("the card is open");
            card.server_muted = server_muted;
            card.actions = MemberActions {
                mute: may & 1 != 0,
                kick: may & 2 != 0,
                ban: may & 4 != 0,
                ..MemberActions::default()
            };
            let mut shell = Harness::with(state);
            let what = format!("{may:03b}, muted: {server_muted}");
            let nodes = audit::nodes(&shell.tree);
            let cut = audit::cut_short(&shell.tree, &nodes);
            let place = |id: &str| nodes.iter().find(|node| node.id.as_deref() == Some(id));
            let card = place("profile-card").expect("the card").rect;
            for id in BUTTONS.into_iter().filter(|id| place(id).is_some()) {
                let button = place(id).expect("the button").rect;
                assert!(
                    button.is_within(&card),
                    "{what}: {id} {button:?} in {card:?}"
                );
                let words: Vec<_> = (0..nodes.len())
                    .filter(|&index| nodes[index].is_text() && audit::is_in(&nodes, index, id))
                    .collect();
                assert_eq!(words.len(), 1, "{what}: {id} says one thing");
                assert!(!cut.contains(&words[0]), "{what}: {id} is cut short");
                let words = &nodes[words[0]];
                assert!(!words.dropped && words.width() > 1.0, "{what}: {id}");
                assert!(words.rect.is_within(&button), "{what}: the words of {id}");
            }

            // The mute has a line of its own, the two others share one.
            let line = shell.bounds("profile-card-volume");
            let whole =
                |bounds: (f32, f32, f32, f32)| close(bounds.0, line.0) && close(bounds.2, line.2);
            let mut lowest = 0.0_f32;
            if may & 1 != 0 {
                let mute = shell.bounds("profile-card-server-mute");
                assert!(whole(mute), "{what}: {mute:?} over {line:?}");
                lowest = mute.1 + mute.3;
            }
            match (may & 2 != 0, may & 4 != 0) {
                (true, true) => {
                    let (kick, ban) = (
                        shell.bounds("profile-card-kick"),
                        shell.bounds("profile-card-ban"),
                    );
                    assert!(close(kick.2, ban.2) && close(kick.1, ban.1), "{what}");
                    assert!(close(kick.0, line.0) && close(ban.0 + ban.2, line.0 + line.2));
                    assert!(kick.1 > lowest);
                    lowest = ban.1 + ban.3;
                }
                (false, false) => {}
                (kick, _) => {
                    let id = if kick {
                        "profile-card-kick"
                    } else {
                        "profile-card-ban"
                    };
                    let only = shell.bounds(id);
                    assert!(whole(only), "{what}: {only:?} over {line:?}");
                    lowest = only.1 + only.3;
                }
            }
            // Under the last of them there is the padding and no more.
            let card = shell.bounds("profile-card");
            let under = card.1 + card.3 - lowest;
            assert!(
                (12.0..=16.0).contains(&under),
                "{what}: {under} under {lowest}"
            );
        }
    }
}

#[test]
fn a_member_who_shares_music_has_a_second_volume_while_they_do() {
    let mut shell = Harness::with(fixtures::glass_music(&Pictures::none()));
    shell.right_click("member-2");
    let voice = shell.bounds("profile-card-volume");
    let music = shell.bounds("profile-card-music");
    assert!(music.1 > shell.bounds("profile-card-mute").1);
    assert!(close(music.0 + music.2, voice.0 + voice.2));
    let high = shell.bounds("profile-card").3;

    // A press at three quarters of the slider, then the mute: both are of
    // the music and leave the voice alone.
    shell.press("profile-card-music-slider", 0.75, MouseButton::Left);
    let heard = shell.model.snapshot().music_heard[0];
    assert_eq!(heard.owner, UserId(2));
    assert!((145..=155).contains(&heard.volume), "{heard:?}");
    assert_eq!(
        shell.text("profile-card-music-value"),
        format!("{}%", heard.volume)
    );
    shell.click("profile-card-music-mute");
    assert!(shell.model.snapshot().music_heard[0].muted);
    assert!(shell.has_class("profile-card-music-mute", "on"));
    assert_eq!(
        open_card(&shell).map(|card| (card.volume, card.muted_for_me)),
        Some((100, false))
    );

    // The music stops and starts again while the card is open.
    let sharing = shell.model.snapshot();
    let mut silent = sharing.clone();
    for room in &mut silent.voice_rooms {
        room.streams
            .retain(|stream| stream.source != StreamSource::Music);
    }
    shell.model.apply(silent);
    shell.pass();
    assert!(shell.exists("profile-card"));
    assert!(!shell.exists("profile-card-music"));
    assert!(shell.bounds("profile-card").3 < high - 40.0);
    shell.model.apply(sharing);
    shell.pass();
    assert!(shell.exists("profile-card-music"));
    assert_eq!(shell.bounds("profile-card").3, high);
}

#[test]
fn only_music_the_user_hears_has_a_volume_on_a_card() {
    let mut state = fixtures::glass_music(&Pictures::none());
    let own = RoomStream {
        owner: state.me.user,
        ..state.voice_rooms[0].streams[1].clone()
    };
    state.voice_rooms[0].streams.push(own);
    let mut shell = Harness::with(state);
    // Their own is not played back to them; Liam's is in another room,
    // and Sara shares none.
    for member in ["own-room-row", "room-2-member-7", "room-1-member-3"] {
        shell.right_click(member);
        assert!(shell.exists("profile-card"), "{member}");
        assert!(!shell.exists("profile-card-music"), "{member}");
        shell.click_between_panels();
    }
}

/// What a party does not tell about a member is not drawn: a card without
/// a key has neither the two facts of a key nor the button that would copy
/// nothing, and the Members page has no column for it. That is what a
/// party of this protocol gives: it names no key of a member.
#[test]
fn a_member_whose_key_the_party_does_not_tell_has_no_key_on_show() {
    let mut shell = Harness::new();
    shell.right_click("member-2");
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
