//! Headless tests of the tiles of the people in a voice room: where they
//! stand, how high they are, and the keyboard on the user's own name.

mod common;

use common::{Harness, audit, close};
use parties_ui::{
    fixtures::{self, Pictures},
    model::{CenterView, RoomActivity, ShellState, UserId},
    theme::metrics::{WINDOW_MIN_HEIGHT, WINDOW_MIN_WIDTH},
};

/// The highest a row of tiles is.
const TALLEST: f32 = 285.0;
const GAP: f32 = 12.0;
/// A tall window, the usual small one, and the smallest there is.
const WINDOWS: [(u32, u32); 3] = [
    (1300, 1300),
    (1280, 800),
    (WINDOW_MIN_WIDTH, WINDOW_MIN_HEIGHT),
];

fn people(count: usize, music: bool, size: (u32, u32)) -> Harness {
    let mut shell = Harness::with(fixtures::glass_people(&Pictures::none(), count, music));
    shell.tree.resize(size.0, size.1);
    shell.pass();
    shell
}

type Bounds = (f32, f32, f32, f32);

/// Every element whose id is `prefix` and a number, with where it is, in
/// the order they are drawn.
fn tiles(shell: &mut Harness, prefix: &str) -> Vec<(String, Bounds)> {
    let ids: Vec<String> = audit::nodes(&shell.tree)
        .into_iter()
        .filter_map(|node| node.id)
        .filter(|id| {
            id.strip_prefix(prefix)
                .is_some_and(|user| user.parse::<u64>().is_ok())
        })
        .collect();
    ids.into_iter()
        .map(|id| {
            let bounds = shell.bounds(&id);
            (id, bounds)
        })
        .collect()
}

/// The middle of the picture and of the name on the tile of `user`: its
/// first two texts, the pictures of these people being their initials.
fn face(shell: &Harness, user: UserId) -> [(f32, f32); 2] {
    let nodes = audit::nodes(&shell.tree);
    let tile = format!("stage-person-{}", user.0);
    let mut texts = (0..nodes.len())
        .filter(|&index| nodes[index].is_text() && audit::is_in(&nodes, index, &tile))
        .map(|index| nodes[index].middle());
    [(); 2].map(|()| texts.next().expect("a picture and a name"))
}

/// `state` with `speaking` as the one who speaks in the room of the user.
fn spoken_by(mut state: ShellState, speaking: Option<UserId>) -> ShellState {
    for member in &mut state.voice_rooms[0].members {
        member.activity = if Some(member.user) == speaking {
            RoomActivity::Speaking
        } else {
            RoomActivity::Listening
        };
    }
    state
}

#[test]
fn no_tile_moves_when_somebody_starts_or_stops_to_speak() {
    let none = Pictures::none();
    for (state, prefix, first) in [
        (fixtures::glass_people(&none, 5, false), "stage-person-", 1),
        (fixtures::glass_people(&none, 5, true), "stage-person-", 1),
        (fixtures::glass_room(&none), "stage-person-", 1),
        (fixtures::glass_stream(&none), "strip-person-", 1),
    ] {
        let mut shell = Harness::with(spoken_by(state.clone(), None));
        let silent = tiles(&mut shell, prefix);
        assert_eq!(silent[0].0, format!("{prefix}{first}"));
        let members = state.voice_rooms[0].members.clone();
        for member in members {
            let id = format!("{prefix}{}", member.user.0);
            if !silent.iter().any(|(tile, _)| *tile == id) {
                // Their stream stands in for them.
                continue;
            }
            shell
                .model
                .apply(spoken_by(state.clone(), Some(member.user)));
            shell.pass();
            assert!(shell.has_class(&id, "speaking"), "{id} is lit");
            assert_eq!(tiles(&mut shell, prefix), silent, "{id} speaks");
            shell.model.apply(spoken_by(state.clone(), None));
            shell.pass();
            assert_eq!(tiles(&mut shell, prefix), silent, "{id} spoke");
        }
    }
}

/// What is on a tile keeps its place too, and the user's own, whose line
/// says how they rename themself in as many as two, is level with the rest.
#[test]
fn every_picture_and_name_is_level_whoever_speaks() {
    for size in WINDOWS {
        for count in [2, 3, 5, 12] {
            let mut shell = people(count, false, size);
            let state = shell.model.snapshot();
            let users: Vec<UserId> = state.voice_rooms[0]
                .members
                .iter()
                .map(|member| member.user)
                .collect();
            let faces = |shell: &Harness| -> Vec<[(f32, f32); 2]> {
                users.iter().map(|user| face(shell, *user)).collect()
            };
            let mut silent = None;
            for speaking in [None, Some(users[0]), Some(users[1]), None] {
                shell.model.apply(spoken_by(state.clone(), speaking));
                shell.pass();
                let what = format!("{count} people at {size:?}, {speaking:?} speaks");
                let now = faces(&shell);
                let [own, other] = [now[0], now[1]];
                for part in 0..2 {
                    assert!(
                        close(own[part].1, other[part].1),
                        "{what}: {own:?} {other:?}"
                    );
                }
                assert_eq!(*silent.get_or_insert_with(|| now.clone()), now, "{what}");
            }
        }
    }
}

#[test]
fn the_tiles_keep_their_shape_and_stand_in_the_middle_of_the_stage() {
    for size in WINDOWS {
        for count in [1, 2, 3, 5, 12] {
            for music in [false, true] {
                let what = format!("{count} people, music {music}, {size:?}");
                let mut shell = people(count, music, size);
                let panel = shell.bounds("room-panel");
                let grid = shell.bounds("room-grid");
                // The stage is the panel under its header of 52 px, less
                // 16 px on every side.
                let stage = (
                    panel.0 + 16.0,
                    panel.1 + 68.0,
                    panel.2 - 32.0,
                    panel.3 - 84.0,
                );
                // Eleven people and the music of the twelfth, which takes
                // two columns, are five rows: too many for the smallest.
                let scrolls = shell.exists("stage-scroll");
                assert_eq!(
                    scrolls,
                    count == 12 && music && size == WINDOWS[2],
                    "{what}"
                );
                assert!(scrolls || grid.3 <= stage.3 + 0.5, "{what}: too high");
                let across = [(0, 2), (1, 3)];
                for (from, length) in &across[..if scrolls { 1 } else { 2 }] {
                    let of = |bounds: Bounds| {
                        let sides = [bounds.0, bounds.1, bounds.2, bounds.3];
                        sides[*from] + sides[*length] / 2.0
                    };
                    let off = of(grid) - of(stage);
                    assert!(off.abs() < 1.0, "{what}: {off} px from the middle");
                }
                let column = (stage.2 - 2.0 * GAP) / 3.0;
                let people = tiles(&mut shell, "stage-person-");
                assert_eq!(people.len(), count - usize::from(music), "{what}");
                for (id, tile) in people {
                    assert!(close(tile.2, column), "{what}: {id} is {} wide", tile.2);
                    assert!(tile.3 <= TALLEST + 0.5, "{what}: {id} is {} high", tile.3);
                }
            }
        }
    }
}

/// The picture of a stream may be as large as it can: the limit is for the
/// people around it, who keep theirs and stand in the middle of its row.
#[test]
fn the_one_stream_of_a_room_has_its_whole_share_and_the_people_keep_their_shape() {
    for size in [(1920, 1080), (1440, 900), WINDOWS[0], WINDOWS[2]] {
        // ivan (4) shares his screen. Alone and with one more there is one
        // row, with four more there are two.
        for (others, rows) in [(0, 1), (1, 1), (4, 2)] {
            let what = format!("a stream and {others} people, {size:?}");
            let mut state = fixtures::glass_room(&Pictures::none());
            let mut left = others;
            state.voice_rooms[0].members.retain(|member| {
                let stays = member.user == UserId(4) || left > 0;
                left -= usize::from(stays && member.user != UserId(4));
                stays
            });
            let mut shell = Harness::with(state);
            shell.tree.resize(size.0, size.1);
            shell.pass();

            let panel = shell.bounds("room-panel");
            let (width, height) = (panel.2 - 32.0, panel.3 - 84.0);
            let column = (width - 2.0 * GAP) / 3.0;
            let share = (height - GAP * (rows - 1) as f32) / rows as f32;
            let stream = shell.bounds("stage-stream-4");
            assert!(close(stream.2, 2.0 * column + GAP), "{what}: {stream:?}");
            assert!(close(stream.3, share), "{what}: {stream:?}, not {share}");

            let people = tiles(&mut shell, "stage-person-");
            assert_eq!(people.len(), others, "{what}");
            for (id, tile) in &people {
                let wanted = share.min(TALLEST);
                assert!(close(tile.3, wanted), "{what}: {id} is {tile:?}");
            }
            if let Some((id, beside)) = people.first() {
                let off = beside.1 + beside.3 / 2.0 - stream.1 - stream.3 / 2.0;
                assert!(off.abs() < 1.0, "{what}: {id} is {off} px off");
            }
        }
    }
}

#[test]
fn whatever_stands_on_a_tile_is_inside_it() {
    for (count, size) in [
        (12, WINDOWS[2]),
        (40, WINDOWS[2]),
        (12, WINDOWS[1]),
        // High enough for the hint, which has two lines in these.
        (3, WINDOWS[2]),
        (5, WINDOWS[2]),
        (3, WINDOWS[1]),
    ] {
        let mut shell = people(count, false, size);
        let tiles = tiles(&mut shell, "stage-person-");
        assert_eq!(tiles.len(), count);
        let nodes = audit::nodes(&shell.tree);
        for (id, _) in tiles {
            let of_tile = |index: &usize| audit::is_in(&nodes, *index, &id);
            let inside: Vec<usize> = (0..nodes.len()).filter(of_tile).collect();
            // The first of them is the tile itself.
            let tile = &nodes[inside[0]];
            for node in inside.iter().map(|&index| &nodes[index]) {
                assert!(
                    !node.is_text() || node.rect.is_within(&tile.rect),
                    "{count} people at {size:?}: {:?} reaches out of {id}",
                    node.text
                );
            }
        }
    }
}

#[test]
fn the_tile_of_music_has_its_note_where_it_is_whole() {
    let picture = "stage-stream-100-picture";
    assert!(people(6, true, WINDOWS[1]).exists(picture));
    // Five rows of the smallest: the lines alone.
    let mut shell = people(12, true, WINDOWS[2]);
    let (tile, caption) = ("stage-stream-106", "stage-stream-106-caption");
    assert!(shell.exists(tile) && !shell.exists("stage-stream-106-picture"));
    assert!(shell.exists(caption) && shell.exists("stage-stream-106-music-volume"));
}

#[test]
fn a_room_with_more_people_than_fit_scrolls() {
    assert!(!people(12, false, WINDOWS[2]).exists("stage-scroll"));
    let mut shell = people(40, false, WINDOWS[2]);
    assert!(shell.exists("stage-scroll"));
    assert_eq!(tiles(&mut shell, "stage-person-").len(), 40);
}

/// Goes to `id` with Tab, and with the arrow along the list of the rooms,
/// which is one stop.
fn reach(shell: &mut Harness, id: &str) {
    let mut key = "Tab";
    for _ in 0..60 {
        shell.key(key);
        let focused = shell.focused();
        if focused.as_deref() == Some(id) {
            assert!(shell.ringed());
            return;
        }
        if id == "own-room-row" && focused.as_deref() == Some("add-room") {
            key = "ArrowDown";
        }
    }
    panic!("the keyboard does not come to {id}");
}

const OWN_NAMES: [&str; 2] = ["stage-own-name", "own-room-row"];

#[test]
fn a_click_on_the_own_name_lets_go_of_the_keyboard() {
    for name in OWN_NAMES {
        for had_keyboard in [false, true] {
            let mut shell = people(3, false, WINDOWS[1]);
            if had_keyboard {
                reach(&mut shell, name);
            }
            shell.click(name);
            assert_eq!(shell.focused(), None, "{name}, had it: {had_keyboard}");
            assert!(!shell.ringed());
            // Nor does a key that is pressed after it bring the ring back.
            shell.key("v");
            assert_eq!(shell.focused(), None, "{name}, had it: {had_keyboard}");
            assert!(!shell.ringed());
        }
    }
}

#[test]
fn a_rename_begun_with_the_mouse_leaves_no_ring_behind() {
    for name in OWN_NAMES {
        for end in ["Enter", "Escape"] {
            for had_keyboard in [false, true] {
                let what = format!("{name}, {end}, had it: {had_keyboard}");
                let mut shell = people(3, false, WINDOWS[1]);
                if had_keyboard {
                    reach(&mut shell, name);
                }
                shell.click(name);
                shell.click(name);
                assert_eq!(
                    shell.focused().as_deref(),
                    Some("rename-self-input"),
                    "{what}"
                );
                shell.key(end);
                assert!(!shell.exists("rename-self"), "{what}");
                for key in ["", "v"] {
                    if !key.is_empty() {
                        shell.key(key);
                    }
                    assert_eq!(shell.focused(), None, "{what}, then {key:?}");
                    assert!(!shell.ringed(), "{what}, then {key:?}");
                }
            }
        }
    }
}

#[test]
fn a_rename_begun_with_a_key_gives_the_keyboard_back_to_where_it_was_begun() {
    for name in OWN_NAMES {
        for (begin, end) in [("Enter", "Enter"), ("F2", "Escape")] {
            let what = format!("{name}, {begin}, {end}");
            let mut shell = people(3, false, WINDOWS[1]);
            reach(&mut shell, name);
            shell.key(begin);
            assert_eq!(
                shell.focused().as_deref(),
                Some("rename-self-input"),
                "{what}"
            );
            shell.key(end);
            assert!(!shell.exists("rename-self"), "{what}");
            assert_eq!(shell.focused().as_deref(), Some(name), "{what}");
            assert!(shell.ringed(), "{what}");
        }
    }
}

/// The chat takes the place of the room while the name is typed, and the
/// keyboard with it: the end of the rename leaves the caret where it is.
#[test]
fn a_rename_that_ends_while_the_caret_is_elsewhere_leaves_it_there() {
    let mut shell = people(3, false, WINDOWS[1]);
    shell.click("stage-own-name");
    shell.click("stage-own-name");
    let mut state = shell.model.snapshot();
    state.center = CenterView::Chat;
    shell.model.apply(state);
    shell.pass();
    assert!(!shell.exists("stage-own-name") && shell.exists("rename-self"));
    assert_eq!(shell.focused().as_deref(), Some("composer-input"));
    shell.key("Escape");
    assert!(!shell.exists("rename-self"));
    assert_eq!(shell.focused().as_deref(), Some("composer-input"));
}

#[test]
fn the_ring_of_the_own_name_stands_around_the_words() {
    let mut shell = Harness::moving(fixtures::glass_people(&Pictures::none(), 3, false));
    let quads = |shell: &mut Harness| -> Vec<Bounds> {
        shell
            .quads()
            .iter()
            .filter(|quad| quad.border.is_some())
            .map(|quad| (quad.x, quad.y, quad.width, quad.height))
            .collect()
    };
    let before = quads(&mut shell);
    for _ in 0..100 {
        shell.key("Tab");
        if shell.focused().as_deref() == Some("stage-own-name") {
            break;
        }
    }
    assert_eq!(shell.focused().as_deref(), Some("stage-own-name"));
    assert!(shell.ringed());
    // The rings of what the keyboard came by have faded away.
    shell.settle();
    let ring: Vec<Bounds> = quads(&mut shell)
        .into_iter()
        .filter(|quad| !before.contains(quad))
        .collect();
    let [ring] = ring[..] else {
        panic!("one ring is drawn: {ring:?}");
    };
    // Two pixels of ring, and air between it and the name with its "you".
    let name = shell.bounds("stage-own-name");
    let air = [
        name.0 - ring.0,
        name.1 - ring.1,
        ring.0 + ring.2 - name.0 - name.2,
        ring.1 + ring.3 - name.1 - name.3,
    ];
    assert!(air.iter().all(|side| *side >= 4.0), "{ring:?} on {name:?}");
}
