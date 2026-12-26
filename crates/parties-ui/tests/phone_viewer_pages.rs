//! The pictures of a message in the viewer of the phone, one to a page, and
//! how close each is.

mod common;

use common::{
    close,
    looks::{has_icon, restless, texts},
    phone::{Phone, SIZE},
    viewer::{
        FIRST, LEFT, NEXT, PREVIOUS, RIGHT, ZOOM, came_bare, comes, double_tap, drag, flick,
        is_open, opened, opened_at, opened_in, page, painted, picture, pinch, place, ready, remove,
        run, tap_at, viewer,
    },
};
use lurq::app::events::TouchPhase;
use parties_ui::{
    Command,
    components::icon::Icon,
    model::{FullPicture, PictureStep, PictureViewer},
    theme::Tokens,
};

const FORTH: Command = Command::StepPicture(PictureStep::Next);
const BACK: Command = Command::StepPicture(PictureStep::Previous);

/// One step, by the button with this id or by this key.
type Press = fn(&mut Phone, &str, &str);

fn is_at(phone: &mut Phone, at: usize) {
    assert_eq!((place(phone), page(phone)), (at, at));
    let count = phone.window.model.picture_viewer().unwrap().count;
    let said = format!("{} of {count}", at + 1);
    if phone.exists("phone-viewer-count") {
        assert_eq!(texts(phone, "phone-viewer-count"), [said]);
    }
}

#[test]
fn a_swipe_turns_one_page_and_sends_one_step() {
    let mut phone = opened(3, SIZE);
    phone.with_motion();
    is_at(&mut phone, 0);
    let steps = [
        (LEFT, 1, vec![FORTH]),
        (LEFT, 2, vec![FORTH]),
        (LEFT, 2, vec![]),
        (RIGHT, 1, vec![BACK]),
        (RIGHT, 0, vec![BACK]),
        (RIGHT, 0, vec![]),
    ];
    for (number, (way, at, sent)) in steps.into_iter().enumerate() {
        flick(&mut phone, way, 1200);
        assert_eq!(phone.sent(), sent, "swipe {number}");
        is_at(&mut phone, at);
    }
    assert_eq!(restless(&mut phone), 0);
}

#[test]
fn one_picture_alone_is_not_turned() {
    let mut phone = opened(1, SIZE);
    flick(&mut phone, LEFT, 1200);
    flick(&mut phone, RIGHT, 1200);
    phone.window.key("ArrowRight");
    assert_eq!(phone.sent(), []);
    is_at(&mut phone, 0);
    assert!(is_open(&mut phone) && !phone.exists("phone-viewer-steps"));
}

#[test]
fn buttons_and_arrows_step_and_nothing_is_told_twice() {
    let mut phone = opened(3, SIZE);
    phone.with_motion();
    let ways: [(Press, &str); 2] = [
        (|phone, id, _| tap_at(phone, id), "buttons"),
        (|phone, _, key| phone.window.key(key), "arrows"),
    ];
    for (step, what) in ways {
        assert!(phone.window.has_class(PREVIOUS, "dim"), "{what}");
        let steps = [
            (NEXT, "ArrowRight", 1, Some(FORTH)),
            (NEXT, "ArrowRight", 2, Some(FORTH)),
            (NEXT, "ArrowRight", 2, None),
            (PREVIOUS, "ArrowLeft", 1, Some(BACK)),
            (PREVIOUS, "ArrowLeft", 0, Some(BACK)),
            (PREVIOUS, "ArrowLeft", 0, None),
        ];
        for (id, key, at, sent) in steps {
            step(&mut phone, id, key);
            run(&mut phone, 1200);
            assert_eq!(phone.sent(), Vec::from_iter(sent), "{what} to {at}");
            is_at(&mut phone, at);
        }
        assert!(!phone.window.has_class(NEXT, "dim"), "{what}");
    }
}

#[test]
fn two_quick_steps_are_two_pictures_both_ways() {
    for is_slow in [false, true] {
        let mut phone = opened_at(5, SIZE, FIRST);
        phone.with_motion();
        if is_slow {
            phone.slow_core();
        }
        let answers = |phone: &mut Phone, count: usize| {
            if is_slow {
                (0..count).for_each(|_| phone.answer());
            }
            run(phone, 1200);
        };
        // Two swipes, the second before the first page is at rest.
        flick(&mut phone, LEFT, 48);
        flick(&mut phone, LEFT, 1200);
        assert_eq!(phone.sent(), [FORTH, FORTH], "slow: {is_slow}");
        answers(&mut phone, 2);
        is_at(&mut phone, 2);
        flick(&mut phone, RIGHT, 48);
        flick(&mut phone, RIGHT, 1200);
        assert_eq!(phone.sent(), [BACK, BACK], "slow: {is_slow}");
        answers(&mut phone, 2);
        is_at(&mut phone, 0);
        // Two presses.
        for (key, at, step) in [("ArrowRight", 2, FORTH), ("ArrowLeft", 0, BACK)] {
            phone.window.key(key);
            phone.advance(40);
            phone.window.key(key);
            answers(&mut phone, 2);
            assert_eq!(phone.sent(), [step.clone(), step], "slow: {is_slow}");
            is_at(&mut phone, at);
        }
        // A finger and a button the other way, before the state answered.
        flick(&mut phone, LEFT, 1200);
        flick(&mut phone, LEFT, 1200);
        phone.window.key("ArrowLeft");
        answers(&mut phone, 3);
        assert_eq!(phone.sent(), [FORTH, FORTH, BACK], "slow: {is_slow}");
        is_at(&mut phone, 1);
    }
}

#[test]
fn a_page_that_was_turned_back_stays_while_the_state_catches_up() {
    let mut phone = opened_at(5, SIZE, FIRST + 1);
    phone.with_motion();
    phone.slow_core();
    flick(&mut phone, LEFT, 1200);
    for key in ["ArrowLeft", "ArrowRight", "ArrowLeft"] {
        phone.window.key(key);
        run(&mut phone, 1200);
    }
    assert_eq!(phone.sent(), [FORTH, BACK, FORTH, BACK]);
    for answered in [2, 1, 2, 1] {
        phone.answer();
        assert_eq!(place(&phone), answered);
        for _ in 0..75 {
            assert_eq!(page(&mut phone), 1, "the state is at {answered}");
            run(&mut phone, 16);
        }
    }
    is_at(&mut phone, 1);
    assert_eq!(phone.sent(), []);
    // And the state leads again.
    phone.window.key("ArrowRight");
    phone.answer();
    run(&mut phone, 1200);
    is_at(&mut phone, 2);
}

#[test]
fn a_finger_on_the_card_is_the_pictures() {
    for full in [FullPicture::Failed, FullPicture::NotShown] {
        let on_the_card = |start: (f32, f32), way: fn(&mut Phone, (f32, f32))| {
            let mut phone = opened(2, SIZE);
            viewer(&mut phone, |viewer| viewer.full = full);
            phone.settle();
            let (x, y, width, height) = phone.bounds("phone-viewer-problem");
            assert!((x..x + width).contains(&start.0) && (y..y + height).contains(&start.1));
            way(&mut phone, start);
            phone
        };
        let aside = |phone: &mut Phone, from: (f32, f32)| {
            flick(phone, (from, (60.0, from.1)), 1200);
        };
        let mut phone = on_the_card((300.0, 390.0), aside);
        assert_eq!(phone.sent(), [FORTH], "{full:?}");
        is_at(&mut phone, 1);
        let down = |phone: &mut Phone, from: (f32, f32)| phone.swipe(from, (from.0, 600.0));
        let mut phone = on_the_card((195.0, 370.0), down);
        assert_eq!(phone.sent(), [Command::ClosePicture], "{full:?}");
        assert!(!is_open(&mut phone));
    }
}

#[test]
fn pictures_that_change_leave_the_one_that_is_looked_at() {
    let mut phone = opened_at(4, SIZE, FIRST + 1);
    phone.with_motion();
    let is_on = |phone: &mut Phone, attachment: u64, at: usize| {
        run(phone, 1200);
        let looked_at = phone.window.model.picture_viewer().unwrap().attachment;
        assert_eq!(looked_at, attachment);
        is_at(phone, at);
        let id = format!("phone-viewer-picture-{attachment}");
        assert!(phone.bounds(&id).0.abs() < 0.5, "it is in the window");
    };
    remove(&mut phone, FIRST);
    is_on(&mut phone, FIRST + 1, 0);
    remove(&mut phone, FIRST + 3);
    is_on(&mut phone, FIRST + 1, 0);
    assert_eq!(phone.sent(), []);
    flick(&mut phone, LEFT, 1200);
    assert_eq!(phone.sent(), [FORTH]);
    is_on(&mut phone, FIRST + 2, 1);
    // It is whole again after it left the view, also at its new place.
    let whole = picture(&phone).2;
    double_tap(&mut phone, (195.0, 420.0));
    assert!(picture(&phone).2 > whole + 100.0);
    phone.window.key("ArrowLeft");
    is_on(&mut phone, FIRST + 1, 0);
    phone.window.key("ArrowRight");
    is_on(&mut phone, FIRST + 2, 1);
    assert!(close(picture(&phone).2, whole));
    // The last one goes while it is looked at.
    remove(&mut phone, FIRST + 2);
    assert!(!is_open(&mut phone));
}

#[test]
fn the_state_that_goes_on_while_a_page_is_dragged_is_followed() {
    for (from, dragged, to) in [(FIRST + 1, LEFT, 2), (FIRST + 1, LEFT, 0), (FIRST, LEFT, 3)] {
        let mut phone = opened_at(4, SIZE, from);
        phone.with_motion();
        let half = (dragged.0, ((dragged.0.0 + dragged.1.0) / 2.0, dragged.1.1));
        drag(&mut phone, half.0, half.1);
        phone.begin(|state| {
            let now = PictureViewer::on(&state.chat, FIRST + to);
            state.chat.viewer = now.map(|viewer| PictureViewer {
                full: FullPicture::Coming(0),
                ..viewer
            });
        });
        run(&mut phone, 160);
        let at = half.1;
        phone
            .window
            .tree
            .finger(1, TouchPhase::End, at.0, at.1, None);
        run(&mut phone, 1600);
        // What the finger did after counts too, but the two agree.
        let now = place(&phone);
        is_at(&mut phone, now);
        let sent = phone.sent();
        let moved = now.abs_diff(to as usize);
        assert_eq!(sent.len(), moved, "from {from} to {to}: {sent:?}");
        assert_eq!(restless(&mut phone), 0);
    }
}

#[test]
fn the_page_beside_shows_its_small_copy_where_the_picture_will_be() {
    let mut phone = ready(2, SIZE);
    phone.with_motion();
    drag(&mut phone, LEFT.0, (180.0, 620.0));
    let found = painted(&phone);
    assert_eq!(found.len(), 2, "{found:?}");
    assert!((found[0].1 - found[1].1).abs() < 1.0, "{found:?}");
    assert!((found[0].3 - found[1].3).abs() < 1.0, "{found:?}");
    phone
        .window
        .tree
        .finger(1, TouchPhase::End, 180.0, 620.0, None);
    run(&mut phone, 1200);
    let before = found[1];
    // Its full one comes to the same place.
    let at = place(&phone);
    assert_eq!(at, 1);
    comes(&mut phone, FIRST + 1, (1376, 768));
    phone.settle();
    let now = picture(&phone);
    assert!((now.1 - before.1).abs() < 1.0 && (now.3 - before.3).abs() < 1.0);
}

// --- Larger ---

#[test]
fn two_fingers_bring_it_up_to_four_times_as_close() {
    let mut phone = ready(2, SIZE);
    let whole = picture(&phone);
    pinch(&mut phone, 40.0, 80.0);
    let twice = picture(&phone);
    let closer = twice.2 / whole.2;
    assert!((1.5..=2.05).contains(&closer), "{whole:?} {twice:?}");
    // One finger moves a large picture, and does not send it away.
    phone.swipe((195.0, 300.0), (195.0, 560.0));
    assert!(is_open(&mut phone));
    for _ in 0..4 {
        pinch(&mut phone, 40.0, 160.0);
    }
    assert!((picture(&phone).2 / whole.2 - 4.0).abs() < 0.05);
    for _ in 0..4 {
        pinch(&mut phone, 160.0, 40.0);
    }
    assert!((picture(&phone).2 / whole.2 - 1.0).abs() < 0.01);
    assert_eq!(phone.sent(), []);
}

#[test]
fn a_double_tap_goes_in_at_its_point_and_out_and_is_no_tap() {
    let mut phone = ready(1, SIZE);
    let whole = picture(&phone);
    let at = (100.0, 420.0);
    let shown = common::viewer::parts(&mut phone);
    double_tap(&mut phone, at);
    let twice = picture(&phone);
    assert!(close(twice.2 / whole.2, 2.0), "{twice:?}");
    let point = |(x, _, width, _): (f32, f32, f32, f32)| (at.0 - x) / width;
    assert!((point(whole) - point(twice)).abs() < 0.01, "{twice:?}");
    assert_eq!(common::viewer::parts(&mut phone), shown);
    double_tap(&mut phone, at);
    assert_eq!(picture(&phone), whole);
}

#[test]
fn the_button_brings_it_closer_at_its_middle_and_back() {
    let mut phone = ready(1, SIZE);
    let text = Tokens::for_light(phone.window.model.light()).text;
    let whole = picture(&phone);
    let middle = |(x, y, width, height): (f32, f32, f32, f32)| (x + width / 2.0, y + height / 2.0);
    assert!(has_icon(&mut phone, ZOOM, Icon::ZoomIn, text));
    tap_at(&mut phone, ZOOM);
    let twice = picture(&phone);
    assert!(close(twice.2 / whole.2, 2.0), "{twice:?}");
    let (was, is) = (middle(whole), middle(twice));
    assert!((was.0 - is.0).abs() < 0.5 && (was.1 - is.1).abs() < 0.5);
    assert!(has_icon(&mut phone, ZOOM, Icon::ZoomOut, text));
    // From any larger size back to one, and the sign follows two fingers.
    pinch(&mut phone, 40.0, 60.0);
    assert!(picture(&phone).2 > twice.2 + 10.0);
    tap_at(&mut phone, ZOOM);
    assert_eq!(picture(&phone), whole);
    pinch(&mut phone, 40.0, 80.0);
    assert!(has_icon(&mut phone, ZOOM, Icon::ZoomOut, text));
}

#[test]
fn the_ground_alone_is_not_brought_closer() {
    let mut phone = opened_in(came_bare(1), SIZE, FIRST);
    double_tap(&mut phone, (195.0, 420.0));
    pinch(&mut phone, 40.0, 120.0);
    comes(&mut phone, FIRST, (1376, 768));
    run(&mut phone, 300);
    assert!(close(picture(&phone).2, 390.0));
    // From then on it is.
    double_tap(&mut phone, (195.0, 420.0));
    assert!(close(picture(&phone).2, 780.0));

    let mut phone = opened_in(came_bare(1), SIZE, FIRST);
    double_tap(&mut phone, (195.0, 420.0));
    phone.swipe((195.0, 300.0), (195.0, 560.0));
    assert_eq!(phone.sent(), [Command::ClosePicture]);
}

#[test]
fn an_enlarged_picture_is_moved_to_its_edge_before_the_page_is_turned() {
    let mut phone = ready(2, SIZE);
    phone.with_motion();
    let (from, to) = ((300.0, 420.0), (60.0, 420.0));
    double_tap(&mut phone, (195.0, 420.0));
    flick(&mut phone, (from, to), 1200);
    assert_eq!(phone.sent(), [], "it goes to its edge");
    is_at(&mut phone, 0);
    let (x, _, width, _) = picture(&phone);
    assert!(
        width > 700.0 && (x + width - 390.0).abs() < 1.0,
        "{x} {width}"
    );
    flick(&mut phone, (from, to), 1200);
    assert_eq!(phone.sent(), [FORTH], "and then the page is turned");
    is_at(&mut phone, 1);
}

#[test]
fn a_picture_that_left_the_view_is_whole_again() {
    let leave: [fn(&mut Phone); 2] = [
        |phone| phone.window.key("ArrowRight"),
        |phone| {
            flick(phone, ((300.0, 420.0), (60.0, 420.0)), 1200);
            flick(phone, ((300.0, 420.0), (60.0, 420.0)), 1200);
        },
    ];
    for way in leave {
        let mut phone = ready(3, SIZE);
        phone.with_motion();
        let whole = picture(&phone);
        double_tap(&mut phone, (195.0, 420.0));
        way(&mut phone);
        run(&mut phone, 1200);
        is_at(&mut phone, 1);
        assert!(picture(&phone).2 < 390.5, "the other one is whole");
        phone.window.key("ArrowLeft");
        run(&mut phone, 1200);
        is_at(&mut phone, 0);
        // Its small copy has another shape than the one that was here.
        assert!((picture(&phone).3 - whole.3).abs() < 1.0);
    }
}

#[test]
fn a_phone_that_is_turned_shows_the_picture_whole() {
    let mut phone = ready(2, SIZE);
    double_tap(&mut phone, (195.0, 420.0));
    phone.window.tree.resize(844, 390);
    phone.settle();
    let (x, y, width, height) = picture(&phone);
    assert!((width - 699.0).abs() < 1.0 && (height - 390.0).abs() < 1.0);
    assert!((x + width / 2.0 - 422.0).abs() < 0.5 && y.abs() < 0.5);
    is_at(&mut phone, 0);
    assert_eq!(phone.sent(), []);
}

#[test]
fn a_picture_that_fails_while_it_is_large_is_whole_and_stays_so() {
    let mut phone = opened(1, SIZE);
    let whole = picture(&phone);
    double_tap(&mut phone, (100.0, 420.0));
    assert!(picture(&phone).2 > whole.2 + 100.0);
    viewer(&mut phone, |viewer| viewer.full = FullPicture::Failed);
    assert!(close(picture(&phone).2, whole.2));
    viewer(&mut phone, |viewer| viewer.full = FullPicture::Coming(0));
    phone.settle();
    assert!(close(picture(&phone).2, whole.2));
}
