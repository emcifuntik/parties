//! The viewer of the phone when a finger, a key, a removed picture and the turn
//! of the phone come close after each other: which picture is looked at then,
//! what the state was told, and what is seen on the way.

mod common;

use common::{
    at_rest::{
        BACK, COARSE, COUNT, Core, FORTH, REST, across, agrees, begin_again, finger, is_seen,
        let_go, phone, phone_at, turn,
    },
    phone::Phone,
    viewer::{FIRST, LEFT, RIGHT, drag, flick, page, place, remove, run, run_in_frames_of},
};
use lurq::app::events::{ScrollPhase, TouchPhase};
use parties_ui::Command;

/// Milliseconds after the lift at which the page of a swipe was not told yet.
const FIRST_OF_THE_WAY: [u64; 4] = [0, 96, 192, 288];
/// At which it was, and the pages still glide, and a while after.
const LAST_OF_THE_WAY: [u64; 6] = [336, 384, 432, 480, 528, 624];

#[test]
fn a_key_after_a_swipe_goes_on_from_the_page_it_threw_to() {
    let cases = [
        (RIGHT, "ArrowRight", 2, [BACK, FORTH]),
        (RIGHT, "ArrowLeft", 0, [BACK, BACK]),
        (LEFT, "ArrowLeft", 2, [FORTH, BACK]),
        (LEFT, "ArrowRight", 4, [FORTH, FORTH]),
    ];
    std::thread::scope(|scope| {
        for (swipe, key, at, sent) in cases {
            scope.spawn(move || {
                let (mut phone, state) = phone(Core::AtOnce);
                for after in FIRST_OF_THE_WAY.into_iter().chain(LAST_OF_THE_WAY) {
                    begin_again(&mut phone, &state);
                    flick(&mut phone, swipe, after);
                    let what = format!("{key} {after} ms after the lift");
                    phone.window.key(key);
                    run(&mut phone, 400);
                    run_in_frames_of(&mut phone, COARSE, 600);
                    assert_eq!((place(&phone), page(&mut phone)), (at, at), "{what}");
                    assert_eq!(phone.sent(), sent, "{what}");
                    agrees(&mut phone, &what);
                }
            });
        }
    });
}

#[test]
fn a_picture_that_goes_on_the_last_of_a_swipes_way_leaves_the_one_looked_at() {
    let (mut phone, state) = phone(Core::AtOnce);
    for after in LAST_OF_THE_WAY {
        begin_again(&mut phone, &state);
        flick(&mut phone, LEFT, after);
        remove(&mut phone, FIRST);
        run_in_frames_of(&mut phone, COARSE, 1200);
        let what = format!("removed {after} ms after the lift");
        let viewer = phone.window.model.picture_viewer().unwrap();
        assert_eq!(viewer.attachment, FIRST + 3, "{what}");
        assert_eq!(phone.sent(), [FORTH], "{what}");
        agrees(&mut phone, &what);
    }
}

#[test]
fn a_key_after_a_swipe_from_either_end_leads_back() {
    for (place, swipe, key, sent) in [
        (0, LEFT, "ArrowLeft", [FORTH, BACK]),
        (4, RIGHT, "ArrowRight", [BACK, FORTH]),
    ] {
        let (mut phone, _) = phone_at(COUNT, place, Core::AtOnce);
        flick(&mut phone, swipe, 96);
        phone.window.key(key);
        run(&mut phone, 1200);
        assert_eq!(phone.sent(), sent, "{key}");
        agrees(&mut phone, key);
    }
}

/// The picture at `at` is looked at, and since the last call `sent` was told.
fn stays(phone: &mut Phone, at: u64, sent: &[Command], what: &str) {
    run_in_frames_of(phone, COARSE, 1600);
    let viewer = phone.window.model.picture_viewer().expect(what);
    assert_eq!(viewer.attachment, FIRST + at, "{what}");
    assert_eq!(phone.sent(), sent, "{what}");
    is_seen(phone, what);
}

#[test]
fn a_phone_that_is_turned_while_a_page_glides_keeps_the_picture() {
    std::thread::scope(|scope| {
        for place in [2, 7] {
            scope.spawn(move || {
                let (mut phone, state) = phone_at(10, place, Core::AtOnce);
                for after in FIRST_OF_THE_WAY.into_iter().chain(LAST_OF_THE_WAY) {
                    begin_again(&mut phone, &state);
                    flick(&mut phone, LEFT, after);
                    turn(&mut phone);
                    // What was told stays so.
                    let is_told = after >= LAST_OF_THE_WAY[0];
                    let (at, sent) = if is_told {
                        (place + 1, vec![FORTH])
                    } else {
                        (place, vec![])
                    };
                    let what = format!("{place}, turned {after} ms after the lift");
                    stays(&mut phone, at, &sent, &what);
                }
            });
        }
    });
}

#[test]
fn a_phone_that_is_turned_under_a_finger_keeps_the_picture() {
    let (mut phone, state) = phone_at(10, 5, Core::AtOnce);
    for how in [TouchPhase::End, TouchPhase::Cancel] {
        for (is_first, later) in [(true, 0), (true, 160), (false, 0)] {
            begin_again(&mut phone, &state);
            let at = across(&mut phone, 200.0, 185.0);
            if is_first {
                turn(&mut phone);
                run(&mut phone, later);
                if how == TouchPhase::End {
                    let_go(&mut phone, at);
                } else {
                    finger(&mut phone, at, how);
                }
            } else {
                finger(&mut phone, at, how);
                turn(&mut phone);
            }
            let what = format!("{how:?}, turned first: {is_first}, {later} ms");
            stays(&mut phone, 5, &[], &what);
            // And a finger turns the page again.
            turn(&mut phone);
            run_in_frames_of(&mut phone, COARSE, 400);
            flick(&mut phone, LEFT, 0);
            stays(&mut phone, 6, &[FORTH], &what);
        }
    }
}

#[test]
fn a_picture_that_goes_under_a_finger_leaves_the_one_looked_at() {
    let (mut phone, state) = phone_at(10, 5, Core::AtOnce);
    for (gone, to) in [(0, 160.0), (0, 240.0), (4, 160.0), (9, 160.0)] {
        begin_again(&mut phone, &state);
        let at = across(&mut phone, 200.0, to);
        remove(&mut phone, FIRST + gone);
        run(&mut phone, 160);
        let_go(&mut phone, at);
        stays(&mut phone, 5, &[], &format!("without {gone}, held at {to}"));
    }
}

#[test]
fn a_step_nobody_answers_is_given_up() {
    let (mut phone, _) = phone(Core::Never);
    flick(&mut phone, LEFT, 1200);
    assert_eq!((place(&phone), page(&mut phone)), (2, 3), "it is awaited");
    run(&mut phone, REST);
    assert_eq!((place(&phone), page(&mut phone)), (2, 2));
    // The answer comes after all, and the page with it.
    phone.answer();
    run(&mut phone, 1200);
    assert_eq!((place(&phone), page(&mut phone)), (3, 3));
    assert_eq!(phone.sent(), [FORTH]);
}

// --- What it looks like on the way there ---

/// Where the picture `attachment` is, from the left edge of the window.
fn left_of(phone: &mut Phone, attachment: u64) -> f32 {
    phone
        .bounds(&format!("phone-viewer-picture-{attachment}"))
        .0
}

#[test]
fn a_picture_that_goes_at_rest_moves_nothing() {
    let (mut phone, _) = phone(Core::AtOnce);
    for gone in [FIRST, FIRST + 4, FIRST + 1] {
        remove(&mut phone, gone);
        for _ in 0..20 {
            assert!(left_of(&mut phone, FIRST + 2).abs() < 0.5, "without {gone}");
            run(&mut phone, 16);
        }
    }
    assert_eq!(phone.sent(), []);
}

#[test]
fn the_pages_stay_under_a_finger_while_the_state_goes_on() {
    let (mut phone, _) = phone(Core::AtOnce);
    drag(&mut phone, LEFT.0, (200.0, 620.0));
    run(&mut phone, 16);
    let held = left_of(&mut phone, FIRST + 2);
    assert!(held < -50.0, "{held}");
    phone.window.key("ArrowLeft");
    for _ in 0..20 {
        run(&mut phone, 16);
        let now = left_of(&mut phone, FIRST + 2);
        assert!((now - held).abs() < 0.5, "from {held} to {now}");
    }
    assert_eq!((place(&phone), phone.sent()), (1, vec![BACK]));
}

#[test]
fn a_finger_that_brings_back_a_page_on_its_way_out_is_heard() {
    let (mut phone, _) = phone(Core::AtOnce);
    phone.window.key("ArrowRight");
    run(&mut phone, 48);
    flick(&mut phone, RIGHT, 1200);
    assert_eq!(phone.sent(), [FORTH, BACK]);
    assert_eq!((place(&phone), page(&mut phone)), (2, 2));
}

#[test]
fn a_picture_that_goes_under_a_page_on_its_way_in_ends_the_turn() {
    let (mut phone, _) = phone(Core::AtOnce);
    flick(&mut phone, LEFT, 96);
    remove(&mut phone, FIRST);
    run(&mut phone, 1200);
    assert_eq!(phone.sent(), []);
    assert_eq!((place(&phone), page(&mut phone)), (1, 1));
    agrees(&mut phone, "removed before it was told");
}

#[test]
fn a_wheel_moves_no_page() {
    let (mut phone, _) = phone(Core::AtOnce);
    let tree = &mut phone.window.tree;
    tree.wheel(195.0, 620.0, -120.0, 0.0, ScrollPhase::Scroll);
    for _ in 0..20 {
        run(&mut phone, 16);
        assert!(left_of(&mut phone, FIRST + 2).abs() < 0.5);
    }
    assert_eq!((place(&phone), phone.sent()), (2, vec![]));
}
