//! The way into a voice room: what the strip and the page of the room show from
//! the tap on.

mod common;

use common::{
    close,
    looks::{
        SIZES, has_glass_border, has_icon, ids, ink, is_surface, look, painted_in, safe_area, texts,
    },
    phone::{Phone, SIZE},
    room::{IVAN, SARA, TROLL, acts, is_apart, lose, quiet, room, share_music, shared, watched},
    voice::{NOTICE, arrives, at, going, lists, lists_at, said},
};
use lurq::{
    app::window::SafeAreaInsets,
    layout::quad::{Quad, QuadContent},
    node::color::Color,
};
use parties_ui::{
    Command,
    components::icon::Icon,
    fixtures::{self, PARTY_OLD_GUILD, ROOM_GENERAL, ROOM_LATE_NIGHT},
    model::{GoingInto, RoomActivity, RoomRef, ShellState},
    theme::{Surface, Tokens, tokens::RADIUS_CONTROL},
};

const LEAVE: &str = "phone-strip-leave";

fn tokens(phone: &Phone) -> Tokens {
    Tokens::for_light(phone.window.model.light())
}

/// What the strip says under the name, in its colour.
fn line(phone: &mut Phone) -> (String, Color) {
    let color = ink(phone, "phone-strip-place")[0];
    (phone.window.text("phone-strip-place"), color)
}

// --- The strip ---

#[test]
fn the_strip_says_which_room_the_user_is_going_into() {
    let mut unknown = going();
    unknown.me.going_into = Some(GoingInto::Unknown);
    // Who changes rooms reads the new one.
    let mut change = shared();
    let there = RoomRef::here(ROOM_LATE_NIGHT, "Late night", fixtures::NIGHT_SHIFT);
    change.me.going_into = Some(GoingInto::Room(there));
    // One that nobody hears the user in, and that they leave for another.
    let mut unheard = fixtures::unheard(change.clone());
    unheard.me.room.as_mut().unwrap().party = None;
    for (state, said) in [
        (going(), "Going into General"),
        (
            fixtures::going_in_elsewhere(shared()),
            "Going into Lounge · Old Guild",
        ),
        (unknown, "Going into the room"),
        (change, "Going into Late night"),
        (unheard, "Going into Late night"),
    ] {
        let mut phone = lists(state);
        let muted = tokens(&phone).text_muted;
        assert_eq!(line(&mut phone), (said.to_owned(), muted));
    }
}

#[test]
fn a_lost_connection_is_said_before_the_way_into_its_room() {
    let mut phone = lists(going());
    lose(&mut phone);
    let idle = tokens(&phone).idle;
    let lost = "Connection lost, trying again".to_owned();
    assert_eq!(line(&mut phone), (lost, idle));
    // It is not the party of the room the user goes into.
    let mut phone = lists(fixtures::going_in_elsewhere(shared()));
    lose(&mut phone);
    assert_eq!(line(&mut phone).0, "Going into Lounge · Old Guild");
}

#[test]
fn the_strip_is_there_from_the_tap_on_and_leaves() {
    let mut state = going();
    state.me.going_into = None;
    let mut phone = lists(state);
    assert!(!phone.exists("phone-voice-strip"));
    phone.begin(|state| state.me.going_into = going().me.going_into);
    // In the first frame, without a wait.
    assert!(phone.exists("phone-voice-strip"));
    let leave = phone.bounds(LEAVE);
    phone.window.click(LEAVE);
    assert_eq!(phone.sent(), [Command::GiveUpRoom]);
    phone.settle();
    assert!(!phone.exists("phone-voice-strip"));
    assert!(!phone.window.model.me().can_leave());

    // Once the user is in, it is at the same place.
    let mut phone = lists(going());
    phone.begin(arrives);
    assert_eq!(phone.bounds(LEAVE), leave);
    assert_eq!(phone.window.text("phone-strip-place"), "In General");
}

#[test]
fn the_microphone_of_the_strip_works_on_the_way() {
    let mut phone = lists(going());
    let tokens = tokens(&phone);
    let mic = "phone-strip-mic";
    assert!(has_icon(&mut phone, mic, Icon::Mic, tokens.text));
    phone.press(mic);
    assert_eq!(phone.sent(), [Command::ToggleMute]);
    assert!(phone.window.model.me().muted);
    let danger = tokens.danger_icon;
    assert!(has_icon(&mut phone, mic, Icon::MicOff, danger));
}

#[test]
fn a_tap_on_the_strip_shows_the_room_that_is_ahead() {
    let mut phone = lists(going());
    phone.press("phone-strip-room");
    assert_eq!(phone.title(), "General");
    assert!(phone.exists("phone-room") && phone.exists("phone-controls"));

    // One of another party is shown in that party.
    let mut phone = lists(fixtures::going_in_elsewhere(shared()));
    phone.press("phone-strip-room");
    let connected = phone.window.model.switcher().connected;
    assert_eq!(connected, Some(PARTY_OLD_GUILD));
}

// --- The page ---

#[test]
fn a_tap_on_a_room_opens_its_page_before_the_party_answers() {
    let mut state = going();
    let ahead = state.me.going_into.take();
    let mut phone = lists(state);
    phone.slow_core();
    phone.press("phone-room-1");
    assert_eq!(phone.sent(), [Command::JoinRoom(ROOM_GENERAL)]);
    phone.begin(|state| state.me.going_into = ahead);
    assert_eq!(texts(&phone, "phone-head")[0], "General");
    assert_eq!(phone.window.text("phone-line"), "Night Shift, 4 people");
    assert!(phone.exists("phone-room") && phone.exists("phone-controls"));
    assert!(!phone.exists("phone-voice-strip"));
    // Everybody that is known, and the user is not in yet.
    let tiles: Vec<bool> = [1, 2, 3, 4, 5]
        .map(|user| phone.exists(&format!("phone-tile-{user}")))
        .into();
    assert_eq!(tiles, [false, true, true, true, true]);
}

#[test]
fn an_empty_room_says_that_nobody_is_in_it_yet() {
    let mut state = going();
    room(&mut state).members.clear();
    room(&mut state).streams.clear();
    let mut phone = at(state, SIZE);
    let line = phone.window.text("phone-line");
    assert_eq!(line, "Night Shift, Nobody yet");
    assert_eq!(ids(&phone, "phone-tile-"), [""; 0]);
    // The one who is alone is the user once they are in.
    assert!(!phone.exists("phone-alone"));
}

#[test]
fn a_room_that_cannot_be_named_leaves_the_page_without_one() {
    let mut state = going();
    state.me.going_into = Some(GoingInto::Unknown);
    let mut phone = at(state, SIZE);
    assert_eq!(phone.title(), "Room");
    assert!(phone.exists("phone-voice-strip") && !phone.exists("phone-controls"));
    // It offers the rooms and does not say that the user is in none.
    assert!(phone.exists("phone-room-1") && !phone.exists("phone-no-room"));
}

#[test]
fn a_room_of_another_party_is_only_on_the_strip() {
    let mut phone = at(fixtures::going_in_elsewhere(shared()), SIZE);
    assert_eq!(phone.title(), "Room");
    assert!(phone.exists("phone-room-1") && !phone.exists("phone-no-room"));
    assert!(!phone.exists("phone-controls") && !phone.exists(NOTICE));
    assert_eq!(line(&mut phone).0, "Going into Lounge · Old Guild");

    // Who is in a room here meanwhile has its page, and reads where they go.
    let mut state = shared();
    state.me.going_into = fixtures::going_in_elsewhere(shared()).me.going_into;
    let mut phone = at(state, SIZE);
    assert_eq!(phone.title(), "General");
    assert_eq!(said(&phone), ["Going into Lounge · Old Guild"]);
    assert!(phone.exists("phone-tile-1"));
}

#[test]
fn a_way_of_more_than_300_ms_is_said_over_the_controls() {
    let mut state = going();
    let ahead = state.me.going_into.take();
    let mut phone = at(state, SIZE);
    phone.begin(|state| state.me.going_into = ahead);
    phone.advance(290);
    assert!(phone.exists("phone-controls") && !phone.exists(NOTICE));
    phone.advance(20);
    phone.advance(0);
    assert_eq!(said(&phone), ["Going into General"]);

    // Where it takes less nothing is said.
    let mut phone = at(going(), SIZE);
    phone.change(arrives);
    assert!(!phone.exists(NOTICE));
    phone.begin(|state| *state = going());
    phone.advance(200);
    phone.begin(arrives);
    for _ in 0..10 {
        phone.advance(100);
        assert!(!phone.exists(NOTICE));
    }
}

#[test]
fn the_time_of_the_way_does_not_begin_anew_with_another_room() {
    let mut phone = at(going(), SIZE);
    phone.begin(|state| {
        let there = RoomRef::here(ROOM_LATE_NIGHT, "Late night", fixtures::NIGHT_SHIFT);
        state.me.going_into = Some(GoingInto::Room(there));
    });
    assert_eq!(phone.title(), "Late night");
    assert_eq!(said(&phone), ["Going into Late night"]);
}

/// The ring of the notice as the toolkit paints it: its part that is lit.
fn lit_ring(phone: &mut Phone) -> Option<Quad> {
    let accent = tokens(phone).accent;
    painted_in(phone, NOTICE)
        .into_iter()
        .find(|quad| match &quad.content {
            QuadContent::Text { style, .. } => style.color == accent,
            QuadContent::Svg { .. } => true,
            _ => false,
        })
}

#[test]
fn the_line_over_the_controls_looks_as_it_is_drawn() {
    let mut phone = at(going(), SIZE);
    let tokens = tokens(&phone);
    let (x, y, width, height) = phone.bounds(NOTICE);
    let controls = phone.bounds("phone-controls");
    assert_eq!((x, width, height), (12.0, 366.0, 44.0));
    assert!(close(y + height + 8.0, controls.1));
    let border = tokens.divider;
    assert!(has_glass_border(&mut phone, NOTICE, border, RADIUS_CONTROL));
    assert!(ink(&mut phone, NOTICE).contains(&tokens.text));
    assert!(lit_ring(&mut phone).is_some());
    // Nobody presses it.
    phone.sent();
    phone.press(NOTICE);
    assert_eq!(phone.sent(), []);
    assert_eq!(phone.title(), "General");
}

#[test]
fn the_ring_turns_and_with_less_motion_too() {
    for with_motion in [true, false] {
        let mut phone = at(going(), SIZE);
        if with_motion {
            phone.with_motion();
        }
        let turned = |phone: &mut Phone| lit_ring(phone).expect("a ring").transform;
        let before = turned(&mut phone);
        phone.advance(130);
        assert_ne!(turned(&mut phone), before, "with motion: {with_motion}");
    }
}

#[test]
fn nobody_speaks_before_the_user_hears_them() {
    let mut state = going();
    acts(&mut state, SARA, RoomActivity::Speaking);
    acts(&mut state, IVAN, RoomActivity::Muted);
    room(&mut state).streams.clear();
    let mut phone = at(state, SIZE);
    let tokens = tokens(&phone);
    let speaks = |phone: &mut Phone| {
        let sign = has_icon(phone, "phone-tile-3", Icon::Speaking, tokens.accent);
        let lit = is_surface(phone, "phone-tile-3", tokens.block_lit, 14.0);
        assert_eq!(sign, lit);
        sign
    };
    assert!(!speaks(&mut phone));
    // What the party tells of the others stands.
    let quads = painted_in(&mut phone, "phone-tile-4");
    let signs = quads
        .iter()
        .filter(|quad| matches!(quad.content, QuadContent::Svg { .. }));
    assert!(signs.count() > 0);
    phone.change(arrives);
    assert!(speaks(&mut phone), "it is shown once they are in");
}

#[test]
fn a_stream_is_a_still_that_nobody_watches_yet() {
    let mut state = going();
    share_music(&mut state, SARA);
    let mut phone = at(state, SIZE);
    assert!(phone.exists("phone-stage") && phone.exists("phone-stills"));
    for id in ["phone-stream-watch", "phone-stage-press"] {
        assert!(!phone.exists(id), "{id}");
    }
    assert_eq!(texts(&phone, "phone-stage"), ["ivan"]);
    phone.press("phone-stage");
    phone.press("phone-still-3-screen");
    phone.press("phone-music-3");
    assert_eq!(phone.sent(), []);
    // A tile leads to its person, also that of a camera.
    phone.press("phone-tile-2");
    assert_eq!(phone.sent(), [Command::ToggleProfileCard(TROLL)]);
}

#[test]
fn a_stream_from_the_room_before_is_not_shown_on_the_way_out_of_it() {
    let mut state = common::room::filled(watched());
    let there = RoomRef::here(ROOM_LATE_NIGHT, "Late night", fixtures::NIGHT_SHIFT);
    state.me.going_into = Some(GoingInto::Room(there));
    let mut phone = Phone::new(state);
    assert!(phone.exists("phone-tabs"), "it does not fill the phone");
    phone.press("phone-tab-room");
    assert_eq!(phone.title(), "Late night");
    assert!(!phone.exists("phone-stream-close"));
}

#[test]
fn the_controls_work_on_the_way_and_leave_gives_it_up() {
    let mut phone = at(going(), SIZE);
    let tokens = tokens(&phone);
    assert!(has_icon(&mut phone, "phone-mic", Icon::Mic, tokens.text));
    let plain = Surface {
        radius: RADIUS_CONTROL,
        ..tokens.control
    };
    assert!(is_surface(&mut phone, "phone-mic", plain, RADIUS_CONTROL));
    assert_eq!(ink(&mut phone, "phone-mic"), [tokens.text]);
    phone.press("phone-mic");
    phone.press("phone-sound");
    assert_eq!(phone.sent(), [Command::ToggleMute, Command::ToggleDeafen]);
    let danger = tokens.danger_label;
    assert!(has_icon(&mut phone, "phone-mic", Icon::MicOff, danger));
    assert!(has_icon(
        &mut phone,
        "phone-sound",
        Icon::SpeakerOff,
        danger
    ));
    assert_eq!(texts(&phone, "phone-leave"), ["Leave"]);
    phone.press("phone-leave");
    assert_eq!(phone.sent()[0], Command::GiveUpRoom);
    assert!(phone.exists("phone-no-room") && !phone.exists(NOTICE));
}

// --- Every size ---

/// The states of the way, by name.
fn states() -> Vec<(&'static str, ShellState)> {
    let mut full = going();
    share_music(&mut full, SARA);
    let mut held = going();
    held.me.server_muted = true;
    let mut change = shared();
    change.me.going_into = fixtures::going_in_elsewhere(shared()).me.going_into;
    vec![
        ("nobody shares", fixtures::going_in(quiet())),
        ("streams", going()),
        ("streams and music", full),
        ("held by a moderator", held),
        ("into another party", change),
        ("only the strip", fixtures::going_in_elsewhere(shared())),
    ]
}

#[test]
fn it_fits_every_window_with_and_without_the_line() {
    for size in SIZES {
        for (name, state) in states() {
            for is_long in [false, true] {
                let mut state = state.clone();
                if is_long {
                    state = fixtures::with_long_names(state);
                }
                let what = format!("{name} at {size:?}, long names: {is_long}");
                // The name of another party may end in an ellipsis there.
                let mut phone = lists_at(state.clone(), size);
                let is_far = PARTY_OLD_GUILD == state.me.room_ahead().expect("a room").party_id;
                look(&mut phone, &format!("{what}, the strip"), is_long || is_far);
                if name == "only the strip" {
                    continue;
                }
                let mut phone = at(state, size);
                look(&mut phone, &what, is_long);
                let is_low = size.0 > size.1;
                let line = phone.bounds(NOTICE);
                assert_eq!(line.3, if is_low { 32.0 } else { 44.0 }, "{what}");
                let content = phone.bounds("phone-content");
                assert!(content.1 + content.3 <= line.1 + 0.01, "{what}");
                for id in ["phone-controls", "phone-tabs"] {
                    assert!(is_apart(line, phone.bounds(id)), "{what}: {id}");
                }
                for id in ["phone-mic", "phone-sound", "phone-leave"] {
                    assert!(phone.is_whole(id), "{what}: {id}");
                }
                // In the lowest one the stage has its least height, and the
                // page scrolls.
                if is_low && size != (640, 360) && phone.exists("phone-stills") {
                    let (_, y, _, height) = phone.bounds("phone-stills");
                    assert!(y + height <= content.1 + content.3, "{what}");
                }
            }
        }
    }
}

#[test]
fn a_low_strip_has_room_for_its_words_and_the_tabs_stay_where_they_are() {
    // Turned sideways, with and without a part the device covers at each side.
    for (size, side) in [
        ((640, 360), 47.0),
        ((640, 360), 0.0),
        ((667, 375), 47.0),
        ((667, 375), 0.0),
        ((844, 390), 47.0),
    ] {
        for state in [going(), fixtures::unheard(shared())] {
            let what = format!("{size:?} with {side} at the sides");
            let mut phone = lists_at(state, size);
            let safe = SafeAreaInsets {
                left: side,
                right: side,
                ..safe_area(size)
            };
            phone.safe_area(safe);
            look(&mut phone, &what, false);
            let tabs = phone.bounds("phone-tabs");
            for tab in ["parties", "room", "chat", "you"] {
                assert!(
                    phone.bounds(&format!("phone-tab-{tab}")).2 >= 44.0,
                    "{what}"
                );
            }
            // The controls take the place of the strip, and move no tab.
            phone.press("phone-tab-room");
            assert!(phone.exists("phone-controls"));
            assert_eq!(phone.bounds("phone-tabs"), tabs, "{what}");
        }
    }
}

/// lurq keeps the names only for the tools of a test build.
#[cfg(feature = "mcp")]
#[test]
fn it_is_said_to_who_does_not_see_it() {
    let mut phone = at(going(), SIZE);
    let mut said = |id: &str, what: &str| {
        let element = phone.window.tree.get_element_by_id_mut(id).expect(id);
        element.description(what).unwrap_or_default()
    };
    assert_eq!(said(NOTICE, "a11y_role"), "status");
    assert_eq!(said(NOTICE, "a11y_name"), "Going into General");
    assert_eq!(said("phone-mic", "a11y_role"), "switch");
    assert_eq!(said("phone-mic", "a11y_checked"), "true");
}
