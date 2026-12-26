//! The page of the voice room the user is in: its head, the streams on it,
//! and what it shows when something is missing.

mod common;

use common::{
    close,
    looks::{SIZES, has_icon, ids, ink, is_surface, look, restless, safe_area, texts},
    phone::Phone,
    room::{
        IVAN, SARA, acts, crowd, live, lose, quiet, room, seen, share_music, shared, surface,
        videos, watched, with_camera,
    },
};
use lurq::{
    app::events::ScrollPhase,
    layout::quad::{Quad, QuadContent},
};
use parties_ui::{
    Command,
    components::icon::Icon,
    fixtures,
    model::{CameraInset, Corner, RoomActivity, ShellState, StreamSource},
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

/// The stills that are painted.
fn stills(phone: &Phone) -> Vec<Quad> {
    let mut quads = phone.window.tree.painted_quads();
    quads.retain(|quad| matches!(quad.content, QuadContent::Image { .. }));
    quads
}

/// What a press of `id` sends.
fn watches(phone: &mut Phone, id: &str) -> Vec<Command> {
    phone.press(id);
    phone.sent()
}

// --- The page ---

#[test]
fn the_page_is_the_room_the_user_is_in() {
    let mut state = shared();
    share_music(&mut state, SARA);
    let mut phone = open(state);
    assert_eq!(phone.title(), "General");
    assert_eq!(phone.window.text("phone-line"), "Night Shift, 5 people");
    let tops: Vec<f32> = [
        "phone-head",
        "phone-stage",
        "phone-stills",
        "phone-music-3",
        "phone-people",
    ]
    .map(|id| {
        let (_, y, _, height) = phone.bounds(id);
        [y, y + height]
    })
    .concat();
    assert!(tops.is_sorted(), "{tops:?}");
    assert_eq!(ids(&phone, "phone-voice-strip"), [""; 0]);
    assert!(phone.exists("phone-controls"));

    phone.change(|state| room(state).members.truncate(1));
    assert_eq!(phone.window.text("phone-line"), "Night Shift, 1 person");
    phone.press("phone-open-members");
    assert_eq!(phone.title(), "Members");
}

#[test]
fn the_people_start_at_the_top_where_nobody_shares() {
    let mut phone = open(quiet());
    assert!(!phone.exists("phone-stage") && !phone.exists("phone-stills"));
    let (_, head, _, height) = phone.bounds("phone-head");
    assert!(close(phone.bounds("phone-people").1, head + height + 4.0));
}

// --- The stage ---

#[test]
fn a_stream_is_watched_by_a_tap_and_never_by_itself() {
    let mut phone = Phone::new(shared());
    phone.press("phone-tab-room");
    phone.settle();
    let unasked = |command: &Command| matches!(command, Command::WatchStream(..));
    assert!(!phone.sent().iter().any(unasked));
    let screen = Command::WatchStream(IVAN, StreamSource::Screen);
    assert_eq!(watches(&mut phone, "phone-stage-press"), [screen]);

    let mut phone = open(shared());
    let other = Command::WatchStream(SARA, StreamSource::Screen);
    assert_eq!(watches(&mut phone, "phone-still-3-screen"), [other]);
    // What is watched takes the stage, and the first screen its place.
    assert!(texts(&phone, "phone-stage").contains(&"Sara".to_owned()));
    assert_eq!(ids(&phone, "phone-still-"), ["phone-still-4-screen"]);
}

#[test]
fn a_stream_is_left_by_its_button_and_by_back() {
    for by_back in [false, true] {
        let mut phone = open(watched());
        assert!(!phone.exists("phone-stage-press"));
        if by_back {
            assert!(phone.back());
        } else {
            phone.press("phone-stream-close");
        }
        assert_eq!(phone.sent(), [Command::CloseStream]);
        assert!(phone.exists("phone-stage-press"));
        assert!(!phone.exists("phone-stream-close") && !phone.exists("phone-stream-fill"));
        // The tiles stay all along.
        assert!(phone.exists("phone-tile-1"));
    }
}

#[test]
fn the_stage_and_its_parts_stand_where_they_are_drawn() {
    for (width, stage) in [
        (390, (366.0, 206.0)),
        (360, (336.0, 189.0)),
        (430, (406.0, 228.0)),
    ] {
        let mut phone = at_size(shared(), (width, 844));
        let tokens = tokens(&phone);
        let (x, y, w, h) = phone.bounds("phone-stage");
        assert_eq!((w, h), stage);
        assert!(is_surface(
            &mut phone,
            "phone-stage",
            tokens.well,
            RADIUS_BLOCK
        ));
        let owner = phone.bounds("phone-stream-owner");
        assert!(close(owner.0, x + 8.0) && close(owner.1 + owner.3, y + h - 8.0));
        assert!(close(owner.3, 28.0));
        let chip = tokens.overlay_chip;
        assert!(is_surface(
            &mut phone,
            "phone-stream-owner",
            chip,
            RADIUS_CHIP
        ));
        assert!(has_icon(
            &mut phone,
            "phone-stream-owner",
            Icon::Sharing,
            tokens.text
        ));
        let watch = phone.bounds("phone-stream-watch");
        assert!(close(watch.0 + watch.2 / 2.0, x + w / 2.0));
        assert!(close(watch.1 + watch.3 / 2.0, y + h / 2.0) && close(watch.3, 44.0));
        assert!(is_surface(
            &mut phone,
            "phone-stream-watch",
            chip,
            RADIUS_CONTROL
        ));

        phone.press("phone-stage-press");
        let right = x + w - 8.0 - 44.0;
        assert_eq!(
            phone.bounds("phone-stream-close"),
            (right, y + 8.0, 44.0, 44.0)
        );
        let low = y + h - 8.0 - 44.0;
        assert_eq!(phone.bounds("phone-stream-fill"), (right, low, 44.0, 44.0));
        for (id, icon) in [
            ("phone-stream-close", Icon::Close),
            ("phone-stream-fill", Icon::Fullscreen),
        ] {
            assert!(is_surface(&mut phone, id, chip, RADIUS_CONTROL), "{id}");
            assert!(has_icon(&mut phone, id, icon, tokens.text), "{id}");
        }
        assert!(!phone.exists("phone-stream-watch"));
    }
}

#[test]
fn a_long_name_leaves_the_buttons_of_the_stage_alone() {
    let mut phone = open(fixtures::with_long_names(watched()));
    let (_, _, stage, _) = phone.bounds("phone-stage");
    let (_, _, owner, _) = phone.bounds("phone-stream-owner");
    assert!(owner <= stage - 68.0 && owner > stage - 80.0, "{owner}");
}

#[test]
fn the_other_streams_look_as_they_are_drawn() {
    let mut phone = open(shared());
    let tokens = tokens(&phone);
    let still = "phone-still-3-screen";
    let (_, _, width, height) = phone.bounds(still);
    assert_eq!((width, height), (120.0, 68.0));
    assert!(is_surface(&mut phone, still, tokens.well, RADIUS_CONTROL));
    assert_eq!(ink(&mut phone, still), [tokens.text]);
    phone.change(|state| {
        let streams = room(state).streams.iter_mut();
        streams.for_each(|stream| stream.preview = None);
    });
    assert!(has_icon(
        &mut phone,
        still,
        Icon::Sharing,
        tokens.text_faint
    ));
}

#[test]
fn a_stream_without_a_still_shows_its_sign() {
    let mut state = shared();
    for stream in &mut room(&mut state).streams {
        stream.preview = None;
    }
    let mut phone = open(state);
    let tokens = tokens(&phone);
    let mut signs = |id: &str, icon| has_icon(&mut phone, id, icon, tokens.text_faint);
    assert!(signs("phone-stage", Icon::Sharing));
    assert!(signs("phone-still-3-screen", Icon::Sharing));
    assert_eq!(stills(&phone).len(), 0);
}

#[test]
fn the_picture_of_a_watched_stream_is_the_live_one() {
    let mut phone = open(watched());
    let stage = phone.bounds("phone-stage");
    // Until it is there: the last still, half gone, and that it comes.
    assert_eq!(
        phone.window.text("phone-stream-starting"),
        "The picture is on its way."
    );
    let of_stage = |phone: &Phone| {
        let mut all = stills(phone);
        all.retain(|quad| quad.y < stage.1 + stage.3);
        all.len()
    };
    assert_eq!(of_stage(&phone), 1);
    assert!(phone.window.has_class("phone-stream-before", "dim"));

    // Only the picture of the watched stream is drawn live, whatever the
    // window was given.
    live(
        &mut phone,
        vec![
            surface(IVAN, StreamSource::Screen, (320, 100)),
            surface(SARA, StreamSource::Screen, (320, 180)),
        ],
    );
    assert!(!phone.exists("phone-stream-starting"));
    assert_eq!(of_stage(&phone), 0);
    let [video] = &videos(&phone)[..] else {
        panic!("one live picture");
    };
    // All of it, in the middle of the stage.
    let (x, y, width, height) = seen(video);
    assert!(close(x, stage.0) && close(width, stage.2), "{x} {width}");
    assert!((height - stage.2 / 3.2).abs() < 0.5, "{height}");
    assert!((y + height / 2.0 - stage.1 - stage.3 / 2.0).abs() < 0.5);
}

#[test]
fn a_stream_that_is_not_watched_is_a_still_even_with_a_live_picture() {
    let mut phone = open(shared());
    live(
        &mut phone,
        vec![surface(IVAN, StreamSource::Screen, (320, 180))],
    );
    assert_eq!(videos(&phone).len(), 0);
    assert_eq!(stills(&phone).len(), 3, "a stage, a still and a tile");
    assert!(!phone.exists("phone-stream-before"));
}

#[test]
fn a_problem_is_said_over_the_picture_that_was_last_there() {
    let said = "The stream does not arrive. Your connection may be too slow for its quality.";
    let mut phone = open(watched());
    live(
        &mut phone,
        vec![surface(IVAN, StreamSource::Screen, (320, 180))],
    );
    phone.change(|state| state.stream_view.as_mut().unwrap().problem = said.to_owned());
    assert_eq!(texts(&phone, "phone-stream-problem"), [said]);
    assert_eq!(videos(&phone).len(), 1);
    assert!(!phone.exists("phone-stream-starting"));
    let panel = tokens(&phone).overlay_panel;
    assert!(is_surface(
        &mut phone,
        "phone-stream-problem",
        panel,
        panel.radius
    ));
    let stage = phone.bounds("phone-stage");
    let (x, y, width, height) = phone.bounds("phone-stream-problem");
    assert!(width <= 280.0);
    assert!(close(x + width / 2.0, stage.0 + stage.2 / 2.0));
    assert!(close(y + height / 2.0, stage.1 + stage.3 / 2.0));

    // Without a live picture it is the still.
    live(&mut phone, Vec::new());
    assert_eq!(videos(&phone).len(), 0);
    assert!(phone.exists("phone-stream-before"));
    assert!(!phone.exists("phone-stream-starting"));
}

#[test]
fn the_people_move_up_when_the_stream_ends() {
    let mut phone = open(watched());
    let stage = phone.bounds("phone-stage").1;
    phone.change(|state| {
        room(state).streams.clear();
        state.stream_view = None;
    });
    assert!(!phone.exists("phone-stage") && !phone.exists("phone-stills"));
    assert!(close(phone.bounds("phone-people").1, stage));

    // The same when who shares leaves, before the stream is said to be over.
    let mut phone = open(watched());
    phone.change(|state| room(state).members.retain(|person| person.user != IVAN));
    assert!(!phone.exists("phone-stream-close"));
    assert!(texts(&phone, "phone-stage").contains(&"Sara".to_owned()));
}

#[test]
fn a_stream_that_comes_keeps_the_place_the_page_was_scrolled_to() {
    let mut state = quiet();
    crowd(&mut state, 40);
    let mut phone = open(state);
    let tree = &mut phone.window.tree;
    tree.scroll(195.0, 400.0, 0.0, -300.0, ScrollPhase::Scroll);
    phone.settle();
    let before = phone.bounds("phone-people").1;
    assert!(before < 0.0, "the page did not scroll");
    phone.change(|state| room(state).streams = room(&mut shared()).streams.clone());
    let (_, y, _, height) = phone.bounds("phone-stage");
    assert!(y < before + 1.0 && height > 0.0, "the page jumped to {y}");
}

// --- The states of the page ---

#[test]
fn the_keyboard_goes_from_the_head_down_to_the_tabs() {
    let mut phone = open(watched());
    // The tab that was pressed is where it starts, and the last stop.
    phone.window.key("Tab");
    let mut stops = Vec::new();
    for _ in 0..9 {
        phone.window.key("Tab");
        stops.extend(phone.window.focused());
    }
    let expected = [
        "phone-open-members",
        "phone-stream-close",
        "phone-stream-fill",
        "phone-still-3-screen",
        "phone-tile-2",
        "phone-mic",
        "phone-sound",
        "phone-leave",
        "phone-tab-room",
    ];
    assert_eq!(stops, expected);
}

#[test]
fn a_lost_party_shows_its_people_and_nothing_to_watch() {
    let mut phone = open(watched());
    let stage = phone.bounds("phone-stage").1;
    lose(&mut phone);
    phone.sent();
    assert!(!phone.exists("phone-stage") && !phone.exists("phone-stills"));
    let (_, panel, _, height) = phone.bounds("phone-connection-lost");
    assert!(panel <= stage + 8.0);
    assert!(phone.bounds("phone-people").1 >= panel + height);
    assert!(phone.window.has_class("phone-page", "dim"));
    for id in ["phone-tile-2", "phone-mic", "phone-sound"] {
        phone.press(id);
        assert_eq!(phone.sent(), [], "{id}");
    }
    assert!(phone.window.has_class("phone-mic", "dim"));

    // Nobody sees the stage, so "back" does not close it in silence.
    assert!(phone.back());
    assert!(!phone.sent().contains(&Command::CloseStream));
    assert!(phone.exists("phone-parties") || phone.exists("phone-party"));
}

#[test]
fn the_room_of_a_lost_party_can_be_left() {
    let mut phone = open(watched());
    lose(&mut phone);
    phone.sent();
    assert!(!phone.window.has_class("phone-leave", "dim"));
    phone.press("phone-leave");
    assert_eq!(phone.sent().first(), Some(&Command::GiveUpRoom));
    assert!(phone.window.model.me().room.is_none());
}

// --- Every size ---

/// What the page shows, by name.
fn states() -> Vec<(&'static str, ShellState)> {
    let mut full = with_camera();
    share_music(&mut full, SARA);
    full.me.server_muted = true;
    let mut hidden = with_camera();
    hidden.stream_view.as_mut().unwrap().camera = Some(CameraInset {
        hidden: true,
        corner: Corner::default(),
    });
    let mut problem = watched();
    let view = problem.stream_view.as_mut().unwrap();
    view.problem = "The stream does not arrive. Try again in a moment.".to_owned();
    let mut busy = quiet();
    crowd(&mut busy, 30);
    let mut alone = quiet();
    room(&mut alone).members.truncate(1);
    let mut deaf = quiet();
    deaf.me.server_muted = true;
    deaf.me.server_deafened = true;
    vec![
        ("nobody shares", quiet()),
        ("nothing is watched", shared()),
        ("a stream is watched", watched()),
        ("everything", full),
        ("the camera is away", hidden),
        ("a problem", problem),
        ("thirty people", busy),
        ("alone", alone),
        ("held by a moderator", deaf),
    ]
}

#[test]
fn the_page_fits_an_upright_phone_and_the_controls_stay() {
    fits(|size| size.0 < size.1);
}

#[test]
fn the_page_fits_a_turned_phone_and_the_controls_stay() {
    fits(|size| size.0 > size.1);
}

/// Looks at a page whose last person has a name that is cut, and who is seen
/// only when the page is scrolled.
fn look_at_a_long_name_below(size: (u32, u32)) {
    let mut state = watched();
    let last = room(&mut state).members.last_mut().unwrap();
    last.name = "Somebody whose name is far too long to fit".to_owned();
    let mut phone = at_size(state, size);
    let content = phone.bounds("phone-content");
    let (_, y, _, height) = phone.bounds("phone-tile-5");
    if y + height <= content.1 + content.3 {
        return;
    }
    look(&mut phone, "a long name", false);
}

#[test]
#[should_panic(expected = "text cut")]
fn a_cut_name_is_found_below_the_seen_part_of_a_narrow_page() {
    look_at_a_long_name_below((360, 640));
}

#[test]
#[should_panic(expected = "text cut")]
fn a_cut_name_is_found_below_the_seen_part_of_a_low_page() {
    look_at_a_long_name_below((640, 360));
}

fn fits(is_meant: impl Fn(&(u32, u32)) -> bool) {
    for size in SIZES.into_iter().filter(is_meant) {
        for (name, state) in states() {
            for is_long in [false, true] {
                let state = if is_long {
                    fixtures::with_long_names(state.clone())
                } else {
                    state.clone()
                };
                let what = format!("{name} at {size:?}, long names: {is_long}");
                let mut phone = at_size(state, size);
                look(&mut phone, &what, is_long);
                for text in common::looks::cut(&phone) {
                    assert!(text.chars().count() > 20, "{what}: {text:?} is cut");
                }
                let controls = phone.bounds("phone-controls");
                assert!(close(controls.3, 60.0), "{what}");
                let tabs = phone.bounds("phone-tabs");
                if size.0 < size.1 {
                    assert!(close(controls.1 + 60.0 + 8.0, tabs.1), "{what}");
                } else {
                    assert!(close(controls.1, tabs.1), "{what}");
                }
                for id in ["phone-mic", "phone-sound", "phone-leave"] {
                    assert!(phone.is_whole(id), "{what}: {id}");
                }
                if name == "everything" {
                    lose(&mut phone);
                    look(&mut phone, &format!("{what}, lost"), is_long);
                }
            }
        }
    }
}

#[test]
fn wider_texts_have_room_on_the_page() {
    for size in [(360, 640), (640, 360)] {
        for (name, state) in states() {
            let mut phone = at_size(state, size);
            phone.wider_texts();
            look(&mut phone, &format!("{name} at {size:?}"), false);
        }
    }
}

#[test]
fn a_low_window_has_the_people_beside_the_stage() {
    for size in [(844, 390), (640, 360)] {
        for (name, state) in [("one", watched()), ("some", with_camera())] {
            let mut phone = at_size(state, size);
            let stage = phone.bounds("phone-stage");
            let people = phone.bounds("phone-people");
            let what = format!("{name} at {size:?}");
            assert!(close(people.0, stage.0 + stage.2 + 12.0), "{what}");
            assert!(close(people.1, stage.1), "{what}");
            let content = phone.bounds("phone-content");
            assert!(stage.2 <= (content.2 - 24.0) * 0.6 + 0.01, "{what}");
            // All of the streams is seen without a scroll.
            let (_, y, _, height) = phone.bounds("phone-stills");
            assert!(y + height <= content.1 + content.3, "{what}");
            assert!((stage.3 - stage.2 * 9.0 / 16.0).abs() <= 1.0, "{what}");
        }
        // Without a stream the people have all of it.
        let mut phone = at_size(quiet(), size);
        let content = phone.bounds("phone-content");
        assert!(close(phone.bounds("phone-people").2, content.2 - 24.0));
    }
}

#[test]
fn a_page_nobody_touches_rests() {
    for (name, state) in states() {
        let mut phone = open(state);
        phone.with_motion();
        assert_eq!(restless(&mut phone), 0, "{name}");
    }
    let mut phone = open(with_camera());
    phone.with_motion();
    live(
        &mut phone,
        vec![
            surface(IVAN, StreamSource::Screen, (320, 180)),
            surface(IVAN, StreamSource::Camera, (320, 180)),
        ],
    );
    assert_eq!(videos(&phone).len(), 2);
    assert_eq!(restless(&mut phone), 0, "a stream without new pictures");
    phone.change(|state| acts(state, SARA, RoomActivity::Speaking));
    assert_eq!(restless(&mut phone), 0, "somebody speaks");
}
