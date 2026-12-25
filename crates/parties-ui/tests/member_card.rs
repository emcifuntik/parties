//! Headless tests of what opens the card of a member: every place the
//! window draws one, with the right button and from the keyboard, and
//! where the card then stands.

mod common;

use common::{Harness, close};
use parties_ui::{
    fixtures::{self, Pictures},
    model::{CenterView, RoomStream, ShellState, UserId},
    theme::metrics::{WINDOW_MIN_HEIGHT, WINDOW_MIN_WIDTH},
};

/// Between the card and what it was opened from.
const GAP: f32 = 9.0;
/// The rows of a member of the user's room and of one of another room, in
/// the left panel.
const ICE_TROLL: &str = "room-1-member-2";
const MAYA: &str = "room-2-member-6";

fn card_of(shell: &Harness) -> Option<UserId> {
    shell.model.snapshot().profile_card.map(|card| card.user)
}

/// The room of the fixture without its stream: everybody has a tile.
fn room_of_people() -> ShellState {
    let mut state = fixtures::glass_room(&Pictures::none());
    for room in &mut state.voice_rooms {
        room.streams.clear();
    }
    state
}

#[test]
fn either_button_on_a_member_under_a_room_opens_their_card_beside_the_row() {
    for (row, user) in [(ICE_TROLL, 2), (MAYA, 6)] {
        for right in [false, true] {
            let mut shell = Harness::new();
            if right {
                shell.right_click(row);
            } else {
                shell.click(row);
            }
            assert_eq!(card_of(&shell), Some(UserId(user)), "{row}, right: {right}");
            // To the right of the panel, level with the row.
            let (card, panel) = (shell.bounds("profile-card"), shell.bounds("left-panel"));
            assert!(close(card.0, panel.0 + panel.2 + GAP), "{card:?} {panel:?}");
            assert_eq!(card.1, shell.bounds(row).1);
            // The row stays lit while its card is open.
            assert!(shell.has_class(row, "open"));
        }
    }
}

#[test]
fn the_users_own_row_renames_on_the_left_button_and_opens_their_card_on_the_right() {
    let mut shell = Harness::new();
    shell.click("own-room-row");
    assert_eq!(card_of(&shell), None);
    shell.right_click("own-room-row");
    assert_eq!(card_of(&shell), Some(shell.model.snapshot().me.user));
    assert_eq!(shell.model.snapshot().renaming, None);
    shell.click_between_panels();
    // A click and the one after it are a double click: it renames.
    shell.click("own-room-row");
    shell.click("own-room-row");
    assert!(shell.model.snapshot().renaming.is_some());
}

#[test]
fn the_right_button_on_a_row_of_the_members_panel_opens_the_card_and_closes_it() {
    let mut shell = Harness::new();
    shell.right_click("member-3");
    assert_eq!(card_of(&shell), Some(UserId(3)));
    assert!(shell.has_class("member-3", "open"));
    shell.right_click("member-3");
    assert_eq!(card_of(&shell), None);
    // The left one is for nothing but holding a member (`move_members`),
    // and closes the card like a press on anything else beside it.
    shell.right_click("member-3");
    shell.click("member-3");
    assert_eq!(card_of(&shell), None);
}

#[test]
fn the_right_button_on_a_tile_of_the_room_opens_the_card_beside_the_tile() {
    let mut shell = Harness::with(room_of_people());
    // A tile is no button for the left one.
    shell.click("stage-person-3");
    assert_eq!(card_of(&shell), None);
    for user in 1..=5 {
        let id = format!("stage-person-{user}");
        shell.right_click(&id);
        assert_eq!(card_of(&shell), Some(UserId(user)));
        let (card, tile) = (shell.bounds("profile-card"), shell.bounds(&id));
        assert!(
            close(card.0, tile.0 + tile.2 + GAP) || close(card.0 + card.2 + GAP, tile.0),
            "{id}: {card:?} beside {tile:?}"
        );
        shell.key("Escape");
        assert_eq!(card_of(&shell), None);
    }
}

/// Whoever shares has a tile of their stream in place of their own, and
/// under a stream that is watched the others stand in a strip.
#[test]
fn a_member_with_a_stream_and_one_in_the_strip_have_their_card_too() {
    let mut shell = Harness::room();
    shell.right_click("stage-stream-4-picture");
    assert_eq!(card_of(&shell), Some(UserId(4)));
    let mut shell = Harness::with(fixtures::glass_music(&Pictures::none()));
    shell.right_click("stage-stream-2-picture");
    assert_eq!(card_of(&shell), Some(UserId(2)));
    let mut shell = Harness::stream();
    shell.right_click("strip-person-2");
    assert_eq!(card_of(&shell), Some(UserId(2)));
}

#[test]
fn a_press_of_the_right_button_outside_closes_the_card_and_opens_the_menu_it_is_on() {
    let mut shell = Harness::new();
    shell.right_click(ICE_TROLL);
    shell.right_click("room-2");
    assert_eq!(card_of(&shell), None);
    assert!(shell.model.snapshot().channel_menu.is_some());
}

#[test]
fn the_menu_key_opens_the_card_and_escape_gives_the_keyboard_back() {
    for id in [ICE_TROLL, "own-room-row", "member-3"] {
        for (key, shift) in [("ContextMenu", false), ("F10", true)] {
            let mut shell = Harness::new();
            let mut row = shell.tree.get_element_by_id_mut(id).expect("the row");
            row.focus();
            shell.pass();
            shell.keys(key, shift);
            assert!(card_of(&shell).is_some(), "{key} on {id}");
            let level = shell.bounds(id).1;
            assert_eq!(shell.bounds("profile-card").1, level, "{key} on {id}");
            assert_ne!(
                shell.focused().as_deref(),
                Some(id),
                "the card has the keys"
            );
            shell.key("Escape");
            assert_eq!(card_of(&shell), None);
            assert_eq!(shell.focused().as_deref(), Some(id), "after {key}");
        }
    }
}

/// The highest card there is (every action, a voice and music to turn
/// down), opened from everywhere in the smallest window.
#[test]
fn a_card_is_wholly_inside_the_smallest_window_wherever_it_is_opened_from() {
    let (width, height) = (WINDOW_MIN_WIDTH as f32, WINDOW_MIN_HEIGHT as f32);
    let chat = |mut state: ShellState| {
        state.center = CenterView::Chat;
        state
    };
    let music = || fixtures::glass_music(&Pictures::none());
    let places = [
        (chat(music()), ICE_TROLL),
        (chat(music()), MAYA),
        (chat(music()), "own-room-row"),
        (chat(music()), "member-1"),
        (chat(music()), "member-2"),
        (chat(music()), "member-4"),
        (music(), "stage-stream-2-picture"),
        (music(), "stage-stream-4-picture"),
        (room_of_people(), "stage-person-1"),
        (room_of_people(), "stage-person-5"),
    ];
    for (state, from) in places {
        let mut shell = Harness::with(state);
        shell.tree.resize(WINDOW_MIN_WIDTH, WINDOW_MIN_HEIGHT);
        shell.pass();
        shell.right_click(from);
        let card = shell.bounds("profile-card");
        assert!(
            card.0 >= 0.0 && card.0 + card.2 <= width,
            "{from}: {card:?}"
        );
        assert!(
            card.1 >= 0.0 && card.1 + card.3 <= height,
            "{from}: {card:?}"
        );
        let bar = shell.bounds("title-bar");
        assert!(card.1 >= bar.1 + bar.3, "{from}: {card:?} under {bar:?}");
    }
}

/// The rooms with music in them, of the user as well.
fn music_of_the_user_too() -> ShellState {
    let mut state = fixtures::glass_music(&Pictures::none());
    let own = RoomStream {
        owner: state.me.user,
        ..state.voice_rooms[0].streams[1].clone()
    };
    state.voice_rooms[0].streams.push(own);
    state
}

/// The user's own row, by the member: it has an id of its own.
const OWN: &str = "room-1-member-1";
/// Liam, who shares music into a room the user is not in.
const LIAM: &str = "room-2-member-7";

#[test]
fn a_member_who_shares_music_has_a_note_beside_what_they_do() {
    let mut shell = Harness::with(music_of_the_user_too());
    // IceTroll speaks over their music, Liam in the other room hears
    // nothing: neither mark takes the place of the other.
    for row in [ICE_TROLL, LIAM] {
        let note = shell.bounds(&format!("{row}-music"));
        let activity = shell.bounds(&format!("{row}-activity"));
        assert!(note.2 > 0.0 && note.0 + note.2 <= activity.0);
        let row = shell.bounds(row);
        assert!(activity.0 + activity.2 <= row.0 + row.2);
    }
    assert!(shell.exists(&format!("{OWN}-music")));
    // Whoever shares a screen, or nothing, has no note.
    for row in ["room-1-member-4", "room-1-member-3", MAYA] {
        assert!(!shell.exists(&format!("{row}-music")), "{row}");
    }
    assert!(shell.exists("room-1-member-4-activity"));

    // It goes with the music.
    let mut state = shell.model.snapshot();
    for room in &mut state.voice_rooms {
        room.streams.clear();
    }
    shell.model.apply(state);
    shell.pass();
    for row in [ICE_TROLL, LIAM, OWN] {
        assert!(!shell.exists(&format!("{row}-music")), "{row}");
    }
}

/// The marks are pictures: each is called what it stands for. The toolkit
/// keeps names only for its tools.
#[cfg(feature = "mcp")]
#[test]
fn the_marks_of_a_member_have_names() {
    let mut shell = Harness::with(music_of_the_user_too());
    for (id, name) in [
        (format!("{ICE_TROLL}-music"), "Sharing music"),
        (format!("{OWN}-music"), "Sharing music"),
        (format!("{LIAM}-music"), "Sharing music"),
        (format!("{ICE_TROLL}-activity"), "Speaking"),
        (format!("{LIAM}-activity"), "Deafened"),
        ("room-1-member-4-activity".to_owned(), "Sharing a screen"),
        ("room-1-member-5-activity".to_owned(), "Muted"),
    ] {
        let mark = shell.tree.get_element_by_id_mut(&id).expect("the mark");
        assert_eq!(mark.description("a11y_name").as_deref(), Some(name), "{id}");
    }
}
