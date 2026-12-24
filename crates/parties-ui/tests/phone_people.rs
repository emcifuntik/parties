//! The people on the page of the room, a tile for each, the music they share,
//! and the controls under them.

mod common;

use common::{
    close,
    looks::{SIZES, has_icon, ids, ink, is_surface, restless, safe_area, texts},
    phone::Phone,
    room::{IVAN, SARA, TROLL, acts, crowd, quiet, room, share_music, shared},
};
use lurq::{app::events::ScrollPhase, layout::quad::QuadContent};
use parties_ui::{
    Command,
    components::icon::Icon,
    model::{RoomActivity, ShellState, StreamSource, UserId},
    theme::{
        Tokens,
        tokens::{RADIUS_BLOCK, RADIUS_CHIP, RADIUS_CONTROL},
    },
};

fn open(state: ShellState) -> Phone {
    at_size(state, common::phone::SIZE)
}

fn at_size(state: ShellState, size: (u32, u32)) -> Phone {
    let mut phone = Phone::sized(state, size, safe_area(size));
    phone.press("phone-tab-room");
    phone.sent();
    phone
}

fn tokens(phone: &Phone) -> Tokens {
    Tokens::for_light(phone.window.model.light())
}

/// The tiles in the order they stand in.
fn tiles(phone: &Phone) -> Vec<String> {
    let mut tiles = ids(phone, "phone-tile-");
    tiles.retain(|id| !id.ends_with("-name") && !id.ends_with("-chip"));
    tiles
}

// --- The tiles ---

#[test]
fn the_user_comes_first_and_nobody_moves_because_they_speak() {
    let mut state = quiet();
    // The user stands anywhere in the list of the party.
    room(&mut state).members.rotate_left(2);
    let others: Vec<String> = room(&mut state)
        .members
        .iter()
        .filter(|person| person.user.0 != 1)
        .map(|person| format!("phone-tile-{}", person.user.0))
        .collect();
    let mut phone = open(state);
    let order = tiles(&phone);
    assert_eq!(order[0], "phone-tile-1");
    assert_eq!(order[1..], others);
    assert_eq!(phone.window.text("phone-tile-1-name"), "You");
    for user in [SARA, IVAN] {
        phone.change(|state| acts(state, user, RoomActivity::Speaking));
        assert_eq!(tiles(&phone), order);
    }
}

#[test]
fn the_tiles_stand_in_three_equal_columns() {
    for (width, tile) in [(390, 114.0), (360, 104.0), (430, 382.0 / 3.0)] {
        let mut phone = at_size(quiet(), (width, 844));
        let places: Vec<_> = tiles(&phone).iter().map(|id| phone.bounds(id)).collect();
        assert_eq!(places.len(), 5);
        for (number, (x, y, w, h)) in places.into_iter().enumerate() {
            assert!(close(w, tile) && close(h, 112.0), "{width}: {w}x{h}");
            assert!(close(x, 12.0 + (number % 3) as f32 * (tile + 12.0)));
            let top = phone.bounds("phone-people").1;
            assert!(close(y, top + (number / 3) as f32 * 124.0));
        }
    }
}

#[test]
fn a_tile_says_what_its_person_does() {
    for (activity, sign) in [
        (RoomActivity::Speaking, Some((Icon::Speaking, true))),
        (RoomActivity::SharingScreen, Some((Icon::Sharing, true))),
        (RoomActivity::Muted, Some((Icon::MicOff, false))),
        (RoomActivity::Deafened, Some((Icon::SpeakerOff, false))),
        (RoomActivity::Listening, None),
    ] {
        let mut state = quiet();
        for user in [UserId(1), SARA] {
            acts(&mut state, user, activity);
        }
        acts(&mut state, IVAN, RoomActivity::Listening);
        let mut phone = open(state);
        let tokens = tokens(&phone);
        // The user's own tile looks as any other.
        for id in ["phone-tile-1", "phone-tile-3"] {
            for icon in [
                Icon::Speaking,
                Icon::Sharing,
                Icon::MicOff,
                Icon::SpeakerOff,
            ] {
                let lit = has_icon(&mut phone, id, icon, tokens.accent);
                let quiet = has_icon(&mut phone, id, icon, tokens.text_muted);
                let is_it = |is_lit| sign == Some((icon, is_lit));
                assert_eq!((lit, quiet), (is_it(true), is_it(false)), "{activity:?}");
            }
            let speaks = activity == RoomActivity::Speaking;
            let (surface, name) = if speaks {
                (tokens.block_lit, tokens.text)
            } else {
                (tokens.control, tokens.text_body)
            };
            assert!(
                is_surface(&mut phone, id, surface, RADIUS_BLOCK),
                "{activity:?}"
            );
            let place = format!("{id}-name");
            assert_eq!(ink(&mut phone, &place), [name], "{activity:?}");
            assert_eq!(ink(&mut phone, "phone-tile-4-name"), [tokens.text_body]);
        }
    }
}

#[test]
fn a_tap_on_a_person_opens_their_card_and_ones_own_tile_is_none() {
    let mut phone = open(quiet());
    phone.press("phone-tile-3");
    assert_eq!(phone.sent(), [Command::ToggleProfileCard(SARA)]);
    phone
        .window
        .model
        .dispatch(Command::ToggleProfileCard(SARA));
    phone.settle();
    phone.sent();
    phone.press("phone-tile-1");
    phone.long_press("phone-tile-1");
    assert_eq!(phone.sent(), []);
}

#[test]
fn a_camera_is_a_still_that_fills_the_tile() {
    let mut phone = open(shared());
    let tokens = tokens(&phone);
    let tile = phone.bounds("phone-tile-2");
    let still = |phone: &Phone| {
        phone.window.tree.painted_quads().into_iter().any(|quad| {
            matches!(quad.content, QuadContent::Image { .. })
                && (quad.x, quad.y, quad.width, quad.height) == tile
        })
    };
    assert!(still(&phone));
    let (x, y, _, height) = phone.bounds("phone-tile-2-chip");
    assert!(close(x, tile.0 + 6.0) && close(y + height, tile.1 + tile.3 - 6.0));
    assert!(close(height, 24.0));
    let chip = tokens.overlay_chip;
    assert!(is_surface(
        &mut phone,
        "phone-tile-2-chip",
        chip,
        RADIUS_CHIP
    ));
    assert_eq!(texts(&phone, "phone-tile-2"), ["IceTroll"]);
    // It is seen once: beside the stage are only screens.
    assert_eq!(ids(&phone, "phone-still-"), ["phone-still-3-screen"]);

    let camera = Command::WatchStream(TROLL, StreamSource::Camera);
    phone.long_press("phone-tile-2");
    assert_eq!(phone.sent(), [Command::ToggleProfileCard(TROLL)]);
    phone
        .window
        .model
        .dispatch(Command::ToggleProfileCard(TROLL));
    phone.settle();
    phone.sent();
    phone.press("phone-tile-2");
    assert_eq!(phone.sent(), [camera]);
    assert_eq!(ids(&phone, "phone-still-").len(), 2, "the two screens");
    // It is on the stage now, and the person is a person again.
    assert!(!still(&phone) && !phone.exists("phone-tile-2-chip"));
    phone.press("phone-tile-2");
    assert_eq!(phone.sent(), [Command::ToggleProfileCard(TROLL)]);
}

#[test]
fn a_camera_without_a_still_is_a_sign() {
    let mut state = shared();
    room(&mut state).streams[2].preview = None;
    let mut phone = open(state);
    let accent = tokens(&phone).accent;
    assert!(has_icon(&mut phone, "phone-tile-2", Icon::Camera, accent));
    assert!(
        texts(&phone, "phone-tile-2").contains(&"I".to_owned()),
        "no picture"
    );
    phone.press("phone-tile-2");
    let camera = Command::WatchStream(TROLL, StreamSource::Camera);
    assert_eq!(phone.sent(), [camera]);
}

#[test]
fn who_is_alone_is_told_so() {
    let mut phone = open(quiet());
    assert!(!phone.exists("phone-alone"));
    phone.change(|state| {
        let me = state.me.user;
        room(state).members.retain(|person| person.user == me);
    });
    assert_eq!(tiles(&phone), ["phone-tile-1"]);
    assert_eq!(phone.window.text("phone-alone"), "Nobody else is here yet.");
    let muted = tokens(&phone).text_muted;
    assert_eq!(ink(&mut phone, "phone-alone"), [muted]);
    let (_, y, _, height) = phone.bounds("phone-tile-1");
    assert!(close(phone.bounds("phone-alone").1, y + height + 12.0));
}

#[test]
fn of_more_than_sixty_people_only_those_near_are_built() {
    for (people, built) in [(60, 60), (200, 40)] {
        let mut state = quiet();
        crowd(&mut state, people);
        let mut phone = open(state);
        let first = tiles(&phone);
        assert!(
            first.len() <= built && first.len() >= built.min(12),
            "{}",
            first.len()
        );
        // All of them take their room, and the last is reached.
        let rows = people.div_ceil(3) as f32;
        assert!(close(phone.bounds("phone-people").3, rows * 124.0 - 12.0));
        let controls = phone.bounds("phone-controls");
        let last = format!("phone-tile-{}", 99 + people);
        for _ in 0..12 {
            let tree = &mut phone.window.tree;
            tree.scroll(195.0, 400.0, 0.0, -1000.0, ScrollPhase::Scroll);
            phone.settle();
            assert!(tiles(&phone).len() <= built);
        }
        assert!(phone.exists(&last), "{people}");
        let (_, y, _, height) = phone.bounds(&last);
        assert!(
            y + height <= controls.1,
            "the last tile is under the controls"
        );
        assert_eq!(phone.bounds("phone-controls"), controls);
        assert_eq!(restless(&mut phone), 0, "{people}");
    }
}

#[test]
fn the_arrows_go_through_the_tiles() {
    let mut phone = open(quiet());
    let order = tiles(&phone);
    for _ in 0..20 {
        phone.window.key("Tab");
        if phone.window.focused().as_deref() == Some(&order[1]) {
            break;
        }
    }
    // One's own tile does nothing, so it is no stop.
    assert_eq!(phone.window.focused().as_deref(), Some(&*order[1]));
    phone.window.key("ArrowDown");
    assert_eq!(phone.window.focused().as_deref(), Some(&*order[2]));
    phone.window.key("Tab");
    assert_eq!(phone.window.focused().as_deref(), Some("phone-mic"));
}

#[test]
fn the_keyboard_stays_with_a_person_when_something_comes_before_them() {
    let streams = room(&mut shared()).streams.clone();
    for size in [common::phone::SIZE, (844, 390)] {
        let mut phone = at_size(quiet(), size);
        for _ in 0..3 {
            phone.window.key("Tab");
        }
        assert_eq!(phone.window.focused().as_deref(), Some("phone-tile-2"));
        phone.change(|state| room(state).streams = streams.clone());
        phone.change(|state| share_music(state, SARA));
        assert_eq!(phone.window.focused().as_deref(), Some("phone-tile-2"));
        phone.change(|state| room(state).streams.clear());
        assert_eq!(phone.window.focused().as_deref(), Some("phone-tile-2"));
    }
}

#[test]
fn somebody_who_comes_and_goes_moves_nobody_before_them() {
    let mut phone = open(quiet());
    phone.with_motion();
    let first = phone.bounds("phone-tile-3");
    phone.begin(|state| {
        let members = &mut room(state).members;
        let mut next = members[0].clone();
        next.user = UserId(105);
        members.push(next);
    });
    // The others are there at once; only the one who came grows in.
    assert!(phone.exists("phone-tile-105"));
    assert_eq!(phone.bounds("phone-tile-3"), first);
    assert!(phone.window.tree.needs_redraw());
    phone.settle();
    let tile = phone.bounds("phone-tile-105");
    let is_drawn = |phone: &Phone| {
        let quads = phone.window.tree.painted_quads();
        let mut places = quads.iter().map(|quad| (quad.x, quad.y));
        places.any(|place| place == (tile.0, tile.1))
    };
    phone.begin(|state| {
        let members = &mut room(state).members;
        members.retain(|person| person.user != UserId(105));
    });
    assert!(
        is_drawn(&phone) && !phone.exists("phone-tile-105"),
        "it fades"
    );
    phone.settle();
    assert!(!is_drawn(&phone));
    assert_eq!(restless(&mut phone), 0);
}

// --- Music ---

#[test]
fn music_has_a_row_that_turns_it_off_for_the_user() {
    let mut state = quiet();
    share_music(&mut state, SARA);
    let mut phone = open(state);
    let tokens = tokens(&phone);
    let (_, y, width, height) = phone.bounds("phone-music-3");
    assert_eq!((width, height), (366.0, 56.0));
    assert!(phone.bounds("phone-people").1 > y + height);
    assert_eq!(texts(&phone, "phone-music-3"), ["Sara", "Sharing music"]);
    assert!(is_surface(
        &mut phone,
        "phone-music-3",
        tokens.control,
        RADIUS_BLOCK
    ));
    assert!(has_icon(
        &mut phone,
        "phone-music-3",
        Icon::Music,
        tokens.accent
    ));
    let button = "phone-music-3-mute";
    assert!(has_icon(&mut phone, button, Icon::Speaker, tokens.text));
    phone.press(button);
    assert_eq!(phone.sent(), [Command::SetMusicMuted(SARA, true)]);
    assert!(has_icon(
        &mut phone,
        button,
        Icon::SpeakerOff,
        tokens.danger_icon
    ));
    phone.press(button);
    assert_eq!(phone.sent(), [Command::SetMusicMuted(SARA, false)]);

    // One's own is not heard, so there is nothing to turn off.
    let mut state = quiet();
    let me = state.me.user;
    share_music(&mut state, me);
    let mut phone = open(state);
    assert!(phone.exists("phone-music-1") && !phone.exists("phone-music-1-mute"));
}

// --- The controls ---

const CONTROLS: [&str; 3] = ["phone-mic", "phone-sound", "phone-leave"];

#[test]
fn the_controls_share_their_row_in_three() {
    for size in SIZES {
        let mut phone = at_size(quiet(), size);
        let (x, y, width, height) = phone.bounds("phone-controls");
        assert!(close(height, 60.0));
        let third = (width - 16.0) / 3.0;
        for (number, id) in CONTROLS.into_iter().enumerate() {
            let place = phone.bounds(id);
            assert!(
                close(place.0, x + number as f32 * (third + 8.0)),
                "{size:?}"
            );
            assert!(close(place.1, y) && close(place.2, third) && close(place.3, 60.0));
        }
        // What the phone cannot send has no button.
        assert_eq!(texts(&phone, "phone-controls"), ["Mic", "Sound", "Leave"]);
    }
}

#[test]
fn the_microphone_and_the_sound_say_whether_they_are_on() {
    let mut phone = open(quiet());
    let tokens = tokens(&phone);
    let off = (tokens.control_danger, tokens.danger_label);
    let looks = |phone: &mut Phone, id: &str, icon, (surface, color)| {
        assert!(is_surface(phone, id, surface, RADIUS_CONTROL), "{id}");
        assert!(has_icon(phone, id, icon, color), "{id}");
        assert_eq!(ink(phone, id), [color], "{id}");
    };
    let mic = (tokens.control_lit, tokens.accent);
    let sound = (tokens.control, tokens.text);
    looks(&mut phone, "phone-mic", Icon::Mic, mic);
    looks(&mut phone, "phone-sound", Icon::Headphones, sound);
    looks(&mut phone, "phone-leave", Icon::Leave, off);

    phone.press("phone-mic");
    assert_eq!(phone.sent(), [Command::ToggleMute]);
    looks(&mut phone, "phone-mic", Icon::MicOff, off);
    looks(&mut phone, "phone-sound", Icon::Headphones, sound);
    phone.press("phone-mic");
    phone.press("phone-sound");
    assert_eq!(phone.sent(), [Command::ToggleMute, Command::ToggleDeafen]);
    looks(&mut phone, "phone-sound", Icon::SpeakerOff, off);

    // The user comes from the lists, as every phone does: it begins there.
    phone.press("phone-tab-chat");
    phone.press("phone-tab-room");
    assert_eq!(phone.sent(), [Command::ShowLists, Command::ShowRoom]);
    phone.press("phone-leave");
    assert_eq!(phone.sent(), [Command::GiveUpRoom]);
    assert!(phone.exists("phone-no-room") && !phone.exists("phone-controls"));
}

#[test]
fn what_a_moderator_holds_off_is_said_and_does_nothing() {
    let held = [
        ((true, false), "A moderator muted you"),
        ((false, true), "A moderator deafened you"),
        ((true, true), "A moderator muted and deafened you"),
    ];
    for ((mute, deafen), said) in held {
        for size in [common::phone::SIZE, (844, 390)] {
            let mut phone = at_size(quiet(), size);
            let before = phone.bounds("phone-controls");
            assert!(!phone.exists("phone-held"));
            phone.change(|state| {
                state.me.server_muted = mute;
                state.me.server_deafened = deafen;
            });
            assert!(phone.window.text("phone-held").starts_with(said), "{said}");
            let quiet = tokens(&phone).text_secondary;
            assert_eq!(ink(&mut phone, "phone-held")[0], quiet);
            let (_, y, _, height) = phone.bounds("phone-held");
            // The controls stay, and the page gives way.
            assert_eq!(phone.bounds("phone-controls"), before);
            assert!(close(y + height + 8.0, before.1));
            let page = phone.bounds("phone-content");
            assert!(page.1 + page.3 <= y + 0.01);
            for (id, is_held, icon) in [
                ("phone-mic", mute, Icon::MicOff),
                ("phone-sound", deafen, Icon::SpeakerOff),
            ] {
                assert_eq!(phone.window.has_class(id, "dim"), is_held, "{id}");
                if is_held {
                    let color = tokens(&phone).danger_label;
                    assert!(has_icon(&mut phone, id, icon, color));
                    phone.press(id);
                    assert_eq!(phone.sent(), [], "{id}");
                }
            }
            assert!(!phone.window.has_class("phone-leave", "dim"));
        }
    }
}
