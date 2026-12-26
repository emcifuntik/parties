//! The viewer of the phone after a finger stopped its pages on their way:
//! the next swipe goes one picture on, whatever came between.

mod common;

use common::{
    at_rest::{
        COARSE, Core, REST, agrees, begin_again, finger, in_step, is_seen, leads_one_on, phone_at,
        short_flick, tap_low, throw, turn,
    },
    phone::Phone,
    viewer::{FIRST, NEXT, drag, place, remove, run, run_in_frames_of},
};
use lurq::app::events::TouchPhase;
use parties_ui::model::{ShellState, Toast, ToastKind};

const COUNT: u64 = 10;
/// Milliseconds after the lift at which the tap stops the pages.
const ON_THE_WAY: [u64; 6] = [48, 96, 160, 240, 320, 400];

/// What the tap that stops the pages is on.
#[derive(Clone, Copy, Debug)]
enum On {
    Ground,
    Next,
}

/// What comes between it and the next swipe.
#[derive(Clone, Copy, Debug)]
enum Between {
    Nothing,
    /// The phone is turned on its side.
    Turn,
    /// The first three pictures go.
    Gone,
}

fn rest(phone: &mut Phone) {
    run_in_frames_of(phone, COARSE, REST);
}

/// Every way there is from a throw at `from` to the next swipe.
fn every_way(from: u64, then: Between) {
    std::thread::scope(|scope| {
        for on in [On::Ground, On::Next] {
            for (first, last) in [(true, true), (true, false), (false, true), (false, false)] {
                scope.spawn(move || {
                    let (mut phone, state) = phone_at(COUNT, from, Core::AtOnce);
                    for after in ON_THE_WAY {
                        let what = format!("{from} {first}, {on:?} at {after} ms, {then:?}");
                        begin_again(&mut phone, &state);
                        throw(&mut phone, first);
                        run(&mut phone, after);
                        stopped(&mut phone, on);
                        between(&mut phone, then);
                        leads_one_on(&mut phone, last, &what);
                        leads_one_on(&mut phone, last, &what);
                        agrees(&mut phone, &what);
                    }
                });
            }
        }
    });
}

fn stopped(phone: &mut Phone, on: On) {
    match on {
        On::Ground => tap_low(phone, 195.0),
        On::Next => {
            let (x, y, width, height) = phone.bounds(NEXT);
            phone.touch((x + width / 2.0, y + height / 2.0));
        }
    }
    rest(phone);
}

fn between(phone: &mut Phone, then: Between) {
    match then {
        Between::Nothing => {}
        Between::Turn => turn(phone),
        Between::Gone => (0..3).for_each(|gone| remove(phone, FIRST + gone)),
    }
    rest(phone);
}

#[test]
fn a_swipe_after_a_tap_that_stopped_the_pages_goes_one_on() {
    every_way(5, Between::Nothing);
}

#[test]
fn it_does_after_the_phone_was_turned_too() {
    for from in [2, 5, 7] {
        every_way(from, Between::Turn);
    }
}

#[test]
fn it_does_after_earlier_pictures_went_too() {
    for from in [5, 7] {
        every_way(from, Between::Gone);
    }
}

/// How far one goes, and how much further with its lift.
const FLICKS: [(f32, f32); 6] = [
    (-150.0, 0.0),
    (-150.0, -8.0),
    (-60.0, 0.0),
    (60.0, 0.0),
    (150.0, 0.0),
    (150.0, 8.0),
];

fn short_flicks(phone: &mut Phone, state: &ShellState, by: f32, further: f32) {
    for after in [0, 16, 32, 48, 64] {
        for to_next in [true, false] {
            begin_again(phone, state);
            short_flick(phone, by, further);
            run(phone, after);
            stopped(phone, On::Ground);
            let what = format!("{by} and {further} px, tapped after {after} ms");
            leads_one_on(phone, to_next, &what);
        }
    }
}

#[test]
fn a_swipe_after_a_short_flick_that_was_tapped_at_once_goes_one_on() {
    std::thread::scope(|scope| {
        for (by, further) in FLICKS {
            scope.spawn(move || {
                let (mut phone, state) = phone_at(COUNT, 5, Core::AtOnce);
                short_flicks(&mut phone, &state, by, further);
            });
        }
    });
}

#[test]
fn a_swipe_that_begins_in_any_frame_after_the_tap_leaves_the_next_one_right() {
    std::thread::scope(|scope| {
        for to_next in [true, false] {
            scope.spawn(move || {
                let (mut phone, state) = phone_at(COUNT, 5, Core::AtOnce);
                for after in (0..800).step_by(16) {
                    begin_again(&mut phone, &state);
                    throw(&mut phone, true);
                    run(&mut phone, 96);
                    tap_low(&mut phone, 195.0);
                    run(&mut phone, after);
                    throw(&mut phone, to_next);
                    rest(&mut phone);
                    let what = format!("{to_next}, {after} ms after the tap");
                    leads_one_on(&mut phone, !to_next, &what);
                    agrees(&mut phone, &what);
                }
            });
        }
    });
}

/// The toolkit brings a list that was stopped to its page beside the next
/// gesture. That is over long before the finger lifts, and turns no page.
#[test]
fn a_finger_that_comes_back_after_a_tap_turns_nothing() {
    let (mut phone, state) = phone_at(COUNT, 5, Core::AtOnce);
    for after in ON_THE_WAY {
        begin_again(&mut phone, &state);
        throw(&mut phone, true);
        run(&mut phone, after);
        stopped(&mut phone, On::Ground);
        phone.sent();
        let before = place(&phone);
        drag(&mut phone, (300.0, 620.0), (60.0, 620.0));
        run(&mut phone, 1200);
        for x in [120.0, 180.0, 240.0, 300.0] {
            phone.advance(20);
            finger(&mut phone, (x, 620.0), TouchPhase::Move);
        }
        run(&mut phone, 160);
        finger(&mut phone, (300.0, 620.0), TouchPhase::End);
        rest(&mut phone);
        assert_eq!(phone.sent(), [], "tapped after {after} ms");
        assert_eq!(place(&phone), before, "tapped after {after} ms");
        is_seen(&mut phone, "it came back");
    }
}

/// Where a key leads while a page still glides, the pages travel: no picture
/// jumps into the window.
#[test]
fn the_pages_travel_on_from_where_a_finger_left_them() {
    let (mut phone, _) = phone_at(COUNT, 5, Core::AtOnce);
    throw(&mut phone, true);
    run(&mut phone, 96);
    phone.window.key("ArrowRight");
    let mut on_the_way = 0;
    for _ in 0..100 {
        run(&mut phone, 16);
        let (left, ..) = phone.bounds(&format!("phone-viewer-picture-{}", FIRST + 7));
        on_the_way += usize::from(left > 1.0 && left < 389.0);
    }
    assert!(on_the_way > 5, "{on_the_way} frames");
    agrees(&mut phone, "a key after a throw");
}

/// The first finger lands on the page that comes, holds it, and goes up a
/// little; the second only holds.
#[test]
fn the_pages_follow_the_state_after_two_fingers_held_them() {
    let (mut phone, _) = phone_at(COUNT, 5, Core::AtOnce);
    phone.as_late_as_the_wall();
    throw(&mut phone, true);
    run(&mut phone, 96);
    in_step(&phone);
    let touch = |phone: &mut Phone, id: u64, how: TouchPhase, y: f32| {
        let x = [300.0, 320.0][id as usize - 1];
        phone.window.tree.finger(id, how, x, y, None);
    };
    let goes_up = |phone: &mut Phone, from: f32, by: f32| {
        for step in 1..=4 {
            touch(phone, 1, TouchPhase::Move, from - by * step as f32 / 4.0);
            run(phone, 16);
        }
    };
    touch(&mut phone, 1, TouchPhase::Start, 420.0);
    goes_up(&mut phone, 420.0, 10.0);
    in_step(&phone);
    touch(&mut phone, 2, TouchPhase::Start, 520.0);
    run(&mut phone, 700);
    goes_up(&mut phone, 410.0, 20.0);
    touch(&mut phone, 1, TouchPhase::End, 390.0);
    touch(&mut phone, 2, TouchPhase::End, 520.0);
    run(&mut phone, 1500);
    for _ in 0..2 {
        phone.window.key("ArrowRight");
        run(&mut phone, 2000);
        is_seen(&mut phone, "after a key");
    }
    leads_one_on(&mut phone, true, "after two keys");
}

/// The notices are not the viewer's, and a finger on one stops the pages too.
#[test]
fn a_swipe_after_a_tap_on_a_notice_that_stopped_the_pages_goes_one_on() {
    for after in [32, 96, 240, 320] {
        for to_next in [true, false] {
            let (mut phone, _) = phone_at(COUNT, 5, Core::AtOnce);
            let kind = ToastKind::Done;
            let text = String::from("Saved");
            let notice = Toast {
                id: 900,
                kind,
                text,
            };
            phone.begin(|state| state.toasts.push(notice));
            run(&mut phone, 400);
            let (x, y, width, height) = phone.bounds("phone-notice-900");
            phone.as_late_as_the_wall();
            throw(&mut phone, true);
            run(&mut phone, after);
            in_step(&phone);
            phone.touch((x + width / 2.0, y + height / 2.0));
            run(&mut phone, REST);
            turn(&mut phone);
            run(&mut phone, REST);
            leads_one_on(&mut phone, to_next, &format!("after {after} ms"));
        }
    }
}

/// The page they were going to is the one they are on then, and it is left.
#[test]
fn a_swipe_after_a_tap_that_stopped_the_pages_and_a_key_goes_one_on() {
    for after in [160, 240, 320] {
        for key in ["ArrowLeft", "ArrowRight"] {
            for to_next in [true, false] {
                let (mut phone, _) = phone_at(COUNT, 5, Core::AtOnce);
                phone.as_late_as_the_wall();
                throw(&mut phone, true);
                run(&mut phone, after);
                in_step(&phone);
                tap_low(&mut phone, 195.0);
                run(&mut phone, REST);
                phone.window.key(key);
                run(&mut phone, REST);
                leads_one_on(&mut phone, to_next, &format!("{after} ms, {key}"));
            }
        }
    }
}
