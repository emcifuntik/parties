//! A stream that fills the phone: its picture, what lies over it and for how
//! long.

mod common;

use common::{
    close,
    looks::{SIZES, cut, has_icon, ink, is_filled, is_surface, look, restless, texts},
    phone::{Phone, SAFE, SIZE},
    room::{
        IVAN, PARTS, SARA, TROLL, acts, at_once, fill, live, parts, room, seen, surface, tap,
        videos, watched, with_camera,
    },
};
use lurq::{
    app::window::SafeAreaInsets,
    layout::quad::{Quad, QuadContent},
    node::color::Color,
    svg::SvgData,
};
use parties_ui::{
    Command,
    components::icon::Icon,
    fixtures,
    model::{RoomActivity, ShellState, StreamSource, UserId},
    theme::{Tokens, tokens::RADIUS_CONTROL},
};

const WIDE: (u32, u32) = (844, 390);

fn tokens(phone: &Phone) -> Tokens {
    Tokens::for_light(phone.window.model.light())
}

// --- The parts ---

#[test]
fn the_parts_stand_at_the_edges_clear_of_the_device() {
    let sideways = |left, right| SafeAreaInsets {
        top: 0.0,
        bottom: 21.0,
        left,
        right,
        keyboard: 0.0,
    };
    for (size, safe, (side, top, bottom)) in [
        (SIZE, SAFE, (12.0, 55.0, 42.0)),
        (WIDE, sideways(72.0, 72.0), (84.0, 16.0, 29.0)),
        // The device covers one side: both keep as much.
        (WIDE, sideways(47.0, 0.0), (59.0, 16.0, 29.0)),
        (WIDE, SafeAreaInsets::default(), (12.0, 16.0, 24.0)),
    ] {
        let mut state = watched();
        acts(&mut state, SARA, RoomActivity::Speaking);
        let mut phone = fill(state, size);
        phone.window.tree.window().set_safe_area(safe);
        phone.window.pass();
        let (width, height) = (size.0 as f32, size.1 as f32);
        let right = width - side - 44.0;
        let low = height - bottom - 44.0;
        assert_eq!(
            phone.bounds("phone-stream-shrink"),
            (right, top, 44.0, 44.0)
        );
        assert_eq!(phone.bounds("phone-stream-sound"), (right, low, 44.0, 44.0));
        assert_eq!(
            phone.bounds("phone-stream-mic"),
            (right - 52.0, low, 44.0, 44.0)
        );
        let owner = phone.bounds("phone-stream-owner");
        assert_eq!((owner.0, owner.1, owner.3), (side, top, 44.0));
        let speaker = phone.bounds("phone-stream-speaker");
        assert_eq!((speaker.0, speaker.1, speaker.3), (side, low, 44.0));
        // Under the bars of the system too.
        assert_eq!(
            phone.bounds("phone-stream-ground"),
            (0.0, 0.0, width, height)
        );
    }
}

#[test]
fn the_parts_look_as_they_are_drawn() {
    let mut state = watched();
    acts(&mut state, SARA, RoomActivity::Speaking);
    let mut phone = fill(state, SIZE);
    let tokens = tokens(&phone);
    assert!(is_filled(
        &mut phone,
        "phone-stream-ground",
        tokens.behind_video
    ));
    assert_eq!(tokens.behind_video, Color::from_hex("#000000"));
    for id in PARTS.into_iter().chain(["phone-stream-speaker"]) {
        assert!(
            is_surface(&mut phone, id, tokens.overlay_chip, RADIUS_CONTROL),
            "{id}"
        );
    }
    for (id, icon, color) in [
        ("phone-stream-owner", Icon::Sharing, tokens.text),
        ("phone-stream-shrink", Icon::FullscreenExit, tokens.text),
        ("phone-stream-mic", Icon::Mic, tokens.accent),
        ("phone-stream-sound", Icon::Headphones, tokens.text),
        ("phone-stream-speaker", Icon::Speaking, tokens.accent),
    ] {
        assert!(has_icon(&mut phone, id, icon, color), "{id}");
    }
    assert_eq!(ink(&mut phone, "phone-stream-speaker"), [tokens.text; 2]);
    assert_eq!(texts(&phone, "phone-stream-owner"), ["ivan"]);
    assert_eq!(ink(&mut phone, "phone-stream-owner"), [tokens.text]);
    assert!(texts(&phone, "phone-stream-speaker").contains(&"Sara".to_owned()));
    // The bars of the frame and its pages are gone.
    for id in ["phone-tabs", "phone-controls", "phone-head", "phone-stage"] {
        assert!(!phone.exists(id), "{id}");
    }

    phone.window.click("phone-stream-mic");
    phone.window.click("phone-stream-sound");
    phone.advance(500);
    let danger = tokens.danger_label;
    assert_eq!(phone.sent(), [Command::ToggleMute, Command::ToggleDeafen]);
    assert!(has_icon(
        &mut phone,
        "phone-stream-sound",
        Icon::SpeakerOff,
        danger
    ));
    assert!(has_icon(
        &mut phone,
        "phone-stream-mic",
        Icon::MicOff,
        danger
    ));
}

#[test]
fn the_parts_go_after_three_seconds_and_come_by_a_tap() {
    let mut phone = fill(watched(), SIZE);
    let picture = (195.0, 420.0);
    assert_eq!(parts(&mut phone), PARTS);
    phone.advance(2400);
    assert_eq!(parts(&mut phone), PARTS, "2.9 s");
    phone.advance(200);
    phone.advance(1000);
    assert_eq!(parts(&mut phone), [""; 0], "3.1 s and the way out");
    assert_eq!(restless(&mut phone), 0);

    tap(&mut phone, picture);
    assert_eq!(parts(&mut phone), PARTS);
    // The same tap sends them away before their time.
    phone.advance(1000);
    tap(&mut phone, picture);
    phone.advance(1000);
    assert_eq!(parts(&mut phone), [""; 0]);
    // And the time of the first tap does not run on into the next.
    tap(&mut phone, picture);
    phone.advance(2000);
    assert_eq!(parts(&mut phone), PARTS);
    phone.advance(1200);
    phone.advance(1000);
    assert_eq!(parts(&mut phone), [""; 0]);
    assert_eq!(phone.sent(), []);
}

#[test]
fn the_parts_fade_out_slowly_and_in() {
    let mut phone = fill(watched(), SIZE);
    phone.window.app.theme().set_reduced_motion(Some(false));
    let sign = SvgData::from_str(Icon::FullscreenExit.svg()).with_fill(tokens(&phone).text);
    let is_sign = |quad: &Quad| match &quad.content {
        QuadContent::Svg { data } => data.id() == sign.id(),
        _ => false,
    };
    let is_drawn = |phone: &Phone| {
        let quads = phone.window.tree.painted_quads();
        quads.iter().any(is_sign)
    };
    phone.advance(100);
    phone.advance(2500);
    phone.advance(300);
    // What leaves is drawn on, and is not pressed any more.
    assert!(is_drawn(&phone), "on their way out");
    assert_eq!(parts(&mut phone), [""; 0]);
    phone.advance(400);
    phone.advance(50);
    assert!(!is_drawn(&phone));

    // In again, where it stands from the first moment, and out: a press on
    // what leaves is one on the picture.
    tap(&mut phone, (195.0, 420.0));
    let quads = phone.window.tree.painted_quads();
    let comes = quads
        .iter()
        .find(|quad| is_sign(quad))
        .expect("it comes in");
    assert_eq!((comes.x, comes.y), (346.0, 67.0));
    assert!(comes.transform.is_identity());
    phone.advance(3000);
    phone.advance(100);
    assert!(is_drawn(&phone));
    phone.window.click_at((356.0, 77.0));
    phone.advance(500);
    assert_eq!(phone.sent(), []);
}

#[test]
fn a_press_on_a_part_keeps_all_of_them() {
    let mut phone = fill(watched(), SIZE);
    for id in [
        "phone-stream-sound",
        "phone-stream-owner",
        "phone-stream-sound",
    ] {
        phone.advance(2000);
        phone.window.click(id);
        assert_eq!(parts(&mut phone), PARTS, "{id}");
    }
    phone.advance(2900);
    assert_eq!(parts(&mut phone), PARTS);
    phone.advance(200);
    phone.advance(1000);
    assert_eq!(parts(&mut phone), [""; 0]);
}

#[test]
fn a_microphone_that_is_off_stays_on_the_picture() {
    let changes: [fn(&mut ShellState); 2] = [
        |state| state.me.muted = true,
        |state| state.me.server_muted = true,
    ];
    for change in changes {
        let mut phone = fill(watched(), SIZE);
        phone.begin(change);
        phone.advance(3000);
        phone.advance(1000);
        assert_eq!(parts(&mut phone), ["phone-stream-mic"]);
        assert_eq!(restless(&mut phone), 0);
        let is_held = phone.window.model.me().server_muted;
        assert_eq!(phone.window.has_class("phone-stream-mic", "dim"), is_held);
        phone.window.click("phone-stream-mic");
        phone.advance(1000);
        if is_held {
            assert_eq!(phone.sent(), []);
            assert_eq!(parts(&mut phone), ["phone-stream-mic"]);
        } else {
            assert_eq!(phone.sent(), [Command::ToggleMute]);
            assert_eq!(parts(&mut phone), [""; 0], "it is on, and goes as the rest");
        }
    }
}

#[test]
fn the_keyboard_goes_through_shrink_microphone_and_sound() {
    let mut phone = fill(watched(), SIZE);
    for id in [
        "phone-stream-shrink",
        "phone-stream-mic",
        "phone-stream-sound",
    ] {
        phone.window.key("Tab");
        assert_eq!(phone.window.focused().as_deref(), Some(id));
    }
}

#[test]
fn the_parts_stay_while_the_keyboard_is_in_them() {
    let mut phone = fill(watched(), SIZE);
    phone.window.key("Tab");
    phone.window.key("Tab");
    phone.advance(3000);
    phone.advance(1000);
    assert_eq!(parts(&mut phone), PARTS);
    phone.window.key("Enter");
    assert_eq!(phone.sent(), [Command::ToggleMute]);
    phone.advance(3000);
    phone.advance(1000);
    assert_eq!(parts(&mut phone), PARTS);

    // Their time begins when it leaves, as with a press elsewhere.
    phone.window.click("phone-stream-owner");
    assert_eq!(phone.window.focused(), None);
    phone.advance(2900);
    assert_eq!(parts(&mut phone), PARTS);
    phone.advance(200);
    phone.advance(1000);
    assert_eq!(parts(&mut phone), ["phone-stream-mic"]);
}

#[test]
fn a_tap_that_clears_the_picture_takes_the_keyboard_from_the_parts() {
    let mut phone = fill(watched(), SIZE);
    phone.window.key("Tab");
    phone.window.key("Tab");
    tap(&mut phone, (195.0, 200.0));
    phone.advance(1000);
    assert_eq!(parts(&mut phone), [""; 0]);
    // They hold it again when they are back, and only then.
    phone.window.key("Tab");
    phone.window.pass();
    phone.advance(3000);
    phone.advance(1000);
    assert_eq!(parts(&mut phone), PARTS);
    tap(&mut phone, (195.0, 200.0));
    phone.advance(1000);
    tap(&mut phone, (195.0, 200.0));
    assert_eq!(parts(&mut phone), PARTS);
    phone.advance(2000);
    phone.window.click("phone-stream-owner");
    phone.advance(2000);
    assert_eq!(parts(&mut phone), PARTS, "a press begins their time anew");
    phone.advance(1100);
    phone.advance(1000);
    assert_eq!(parts(&mut phone), [""; 0]);
}

#[test]
fn tab_brings_the_parts_back_and_goes_to_the_first() {
    for state in [watched(), with_camera()] {
        let mut phone = fill(state, SIZE);
        phone.advance(3000);
        phone.advance(1000);
        assert_eq!(parts(&mut phone), [""; 0]);
        phone.window.key("Tab");
        phone.window.pass();
        assert_eq!(parts(&mut phone), PARTS);
        let first = Some("phone-stream-shrink");
        assert_eq!(phone.window.focused().as_deref(), first);
        phone.window.key("Enter");
        assert_eq!(phone.sent(), [Command::SetStreamFullscreen(false)]);
    }
}

// --- Who speaks ---

#[test]
fn the_last_who_speaks_is_named_for_a_second_more() {
    let mut phone = fill(watched(), SIZE);
    let speaks = |phone: &mut Phone, users: &[UserId]| {
        phone.begin(|state| {
            for user in [UserId(1), TROLL, IVAN, SARA, UserId(5)] {
                let activity = if users.contains(&user) {
                    RoomActivity::Speaking
                } else {
                    RoomActivity::Listening
                };
                acts(state, user, activity);
            }
        });
    };
    let named = |phone: &Phone| texts(phone, "phone-stream-speaker").pop();
    // The user knows of themselves.
    speaks(&mut phone, &[UserId(1)]);
    phone.advance(1100);
    phone.advance(500);
    assert_eq!(named(&phone), None);
    tap(&mut phone, (195.0, 420.0));
    tap(&mut phone, (195.0, 420.0));
    let last = {
        let mut state = phone.window.model.snapshot();
        let members = &room(&mut state).members;
        let two = [IVAN, SARA];
        let speaker = members.iter().rfind(|person| two.contains(&person.user));
        speaker.unwrap().name.clone()
    };
    speaks(&mut phone, &[IVAN, SARA]);
    assert_eq!(named(&phone), Some(last));

    speaks(&mut phone, &[SARA]);
    speaks(&mut phone, &[]);
    phone.advance(900);
    assert_eq!(named(&phone).as_deref(), Some("Sara"));
    // Between two words the second does not run on.
    speaks(&mut phone, &[SARA]);
    speaks(&mut phone, &[]);
    phone.advance(900);
    assert_eq!(named(&phone).as_deref(), Some("Sara"));
    phone.advance(150);
    phone.advance(500);
    assert_eq!(named(&phone), None);
    assert_eq!(restless(&mut phone), 0);

    // Who leaves does not stay for it.
    let mut phone = fill(watched(), SIZE);
    speaks(&mut phone, &[SARA]);
    assert_eq!(named(&phone).as_deref(), Some("Sara"));
    phone.begin(|state| room(state).members.retain(|person| person.user != SARA));
    phone.advance(500);
    assert_eq!(named(&phone), None);
}

// --- The picture ---

#[test]
fn the_picture_is_whole_and_in_the_middle() {
    for (size, picture) in [
        (SIZE, (320, 180)),
        (WIDE, (320, 180)),
        (WIDE, (180, 320)),
        (SIZE, (180, 320)),
    ] {
        let mut phone = fill(watched(), size);
        at_once(&mut phone, picture);
        let (width, height) = (size.0 as f32, size.1 as f32);
        let scale = (width / picture.0 as f32).min(height / picture.1 as f32);
        let shown = (picture.0 as f32 * scale, picture.1 as f32 * scale);
        let [video] = &videos(&phone)[..] else {
            panic!("one live picture");
        };
        let (x, y, w, h) = seen(video);
        assert!(
            (w - shown.0).abs() < 0.1 && (h - shown.1).abs() < 0.1,
            "{size:?}: {w}x{h}"
        );
        assert!((x - (width - shown.0) / 2.0).abs() < 0.1, "{size:?}: {x}");
        assert!((y - (height - shown.1) / 2.0).abs() < 0.1, "{size:?}: {y}");
    }
}

#[test]
fn before_the_first_live_picture_there_is_the_last_still() {
    let mut phone = fill(watched(), SIZE);
    assert!(phone.exists("phone-stream-starting"));
    assert!(phone.window.has_class("phone-stream-before", "dim"));
    let still = |phone: &Phone| {
        let quads = phone.window.tree.painted_quads();
        let mut images = quads
            .iter()
            .filter(|quad| matches!(quad.content, QuadContent::Image { .. }));
        images.next().map(|quad| (quad.width, quad.height))
    };
    let (width, height) = still(&phone).expect("a still");
    assert!(close(width, 390.0) && (height - 390.0 * 9.0 / 16.0).abs() < 0.1);
    at_once(&mut phone, (320, 180));
    assert_eq!(still(&phone), None);
    assert!(!phone.exists("phone-stream-starting"));
}

// --- Every size ---

#[test]
fn a_filled_stream_fits_every_window() {
    for size in SIZES {
        for is_long in [false, true] {
            let mut state = with_camera();
            state.me.muted = true;
            acts(&mut state, SARA, RoomActivity::Speaking);
            state.stream_view.as_mut().unwrap().problem =
                "The stream does not arrive. Try again in a moment.".to_owned();
            if is_long {
                state = fixtures::with_long_names(state);
            }
            let mut phone = fill(state, size);
            let what = format!("{size:?}, long names: {is_long}");
            look(&mut phone, &what, is_long);
            phone.wider_texts();
            look(&mut phone, &format!("{what}, wider"), is_long);
            for text in cut(&phone) {
                assert!(text.chars().count() > 20, "{what}: {text:?} is cut");
            }
        }
    }
}

#[test]
fn a_filled_stream_nobody_touches_rests() {
    let mut phone = fill(with_camera(), SIZE);
    phone.window.app.theme().set_reduced_motion(Some(false));
    live(
        &mut phone,
        vec![
            surface(IVAN, StreamSource::Screen, (320, 180)),
            surface(IVAN, StreamSource::Camera, (320, 180)),
        ],
    );
    assert_eq!(parts(&mut phone), [""; 0], "their time is over");
    assert_eq!(videos(&phone).len(), 2);
    assert_eq!(restless(&mut phone), 0);
}
