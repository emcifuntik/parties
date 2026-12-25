//! The viewer of the phone at rest, for the tests that look there: a finger,
//! the turn of the phone, a core that answers when it likes, and what is to
//! hold once nothing moves.

use std::time::Instant;

use lurq::app::events::TouchPhase;
use parties_ui::{
    Command,
    model::{PictureStep, ShellState},
};

use super::{
    phone::{Phone, SIZE},
    viewer::{FIRST, SAVE, drag, opened_at, page, parts, run_in_frames_of, tap_at, tap_beside},
};

pub const COUNT: u64 = 5;
pub const FORTH: Command = Command::StepPicture(PictureStep::Next);
pub const BACK: Command = Command::StepPicture(PictureStep::Previous);
/// Longer than a step waits for its answer and the pages travel after it.
pub const REST: u64 = 3000;
/// A frame where nothing depends on when it is drawn: a run is over sooner.
pub const COARSE: u64 = 200;
/// The phone on its side.
pub const ASIDE: (u32, u32) = (844, 390);

/// When the state answers.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Core {
    AtOnce,
    /// One command after the other, each this many milliseconds after the one
    /// before.
    Late(u64),
    /// All of them in one frame, at the end.
    Together,
    Never,
}

/// The viewer in full motion, with a core that answers as `core` does.
pub fn phone(core: Core) -> (Phone, ShellState) {
    phone_at(COUNT, 2, core)
}

/// The same on the picture at `place` of `count`.
pub fn phone_at(count: u64, place: u64, core: Core) -> (Phone, ShellState) {
    let mut phone = opened_at(count, SIZE, FIRST + place);
    phone.with_motion();
    let state = phone.window.model.snapshot();
    if core != Core::AtOnce {
        phone.slow_core();
    }
    (phone, state)
}

/// How large the window is, by the viewer that fills it.
pub fn size(phone: &mut Phone) -> (f32, f32) {
    let (_, _, width, height) = phone.bounds("phone-viewer");
    (width, height)
}

/// The phone is turned on its side, or back. Nothing is drawn yet.
pub fn turn(phone: &mut Phone) {
    let to = if size(phone).0 < 400.0 { ASIDE } else { SIZE };
    phone.window.tree.resize(to.0, to.1);
}

/// A finger goes `from` one place `to` another, low in the window, and stays
/// down. Where it is then.
pub fn across(phone: &mut Phone, from: f32, to: f32) -> (f32, f32) {
    let low = size(phone).1 * 0.735;
    drag(phone, (from, low), (to, low));
    (to, low)
}

/// A finger throws the pages to the next picture, or to the one before.
pub fn throw(phone: &mut Phone, to_next: bool) {
    let (from, to) = if to_next {
        (300.0, 60.0)
    } else {
        (60.0, 300.0)
    };
    let at = across(phone, from, to);
    finger(phone, at, TouchPhase::End);
}

pub fn finger(phone: &mut Phone, (x, y): (f32, f32), how: TouchPhase) {
    phone.window.tree.finger(1, how, x, y, None);
}

/// A finger that was held goes on a little before it lifts: what it does
/// after the pages were laid out anew is heard too.
pub fn let_go(phone: &mut Phone, (x, y): (f32, f32)) {
    for step in 1..=3 {
        let to = (x - 2.0 * step as f32, y);
        phone.advance(20);
        finger(phone, to, TouchPhase::Move);
    }
    finger(phone, (x - 6.0, y), TouchPhase::End);
}

/// The page in the window is the picture of the state.
pub fn is_seen(phone: &mut Phone, what: &str) {
    let viewer = phone.window.model.picture_viewer().expect(what);
    assert_eq!(page(phone), viewer.place, "{what}: the page and the state");
    let id = format!("phone-viewer-picture-{}", viewer.attachment);
    let (left, _, width, _) = phone.bounds(&id);
    let is_in = left > -0.5 && left + width < size(phone).0 + 0.5;
    assert!(is_in, "{what}: {id} is at {left}, {width} wide");
}

/// A finger taps at `x`, low in the window: on the ground, upright.
pub fn tap_low(phone: &mut Phone, x: f32) {
    let low = size(phone).1 * 0.735;
    phone.touch((x, low));
}

/// Waits until the time of the wall is that of the phone. By that one the
/// toolkit starts the way on of a list that a finger stopped and let go of,
/// and in a phone that is ahead the way is over at once.
pub fn in_step(phone: &Phone) {
    std::thread::sleep(phone.now().saturating_duration_since(Instant::now()));
}

/// A finger low in the upright window that goes `by` to the side in 40 ms. It
/// lifts there, or `further` on: a phone may tell of the last way with the lift.
pub fn short_flick(phone: &mut Phone, by: f32, further: f32) {
    finger(phone, (200.0, 620.0), TouchPhase::Start);
    for part in [0.5, 1.0] {
        phone.advance(20);
        finger(phone, (200.0 + by * part, 620.0), TouchPhase::Move);
    }
    finger(phone, (200.0 + by + further, 620.0), TouchPhase::End);
}

/// One more swipe leads to the picture beside this one and to no other, or
/// nowhere from an end. The state is told just that, and what it did not
/// answer before is given up by now.
pub fn leads_one_on(phone: &mut Phone, to_next: bool, what: &str) {
    is_seen(phone, what);
    let before = phone.window.model.picture_viewer().expect(what);
    let there = if to_next {
        (before.place + 1 < before.pages.len()).then_some(before.place + 1)
    } else {
        before.place.checked_sub(1)
    };
    phone.sent();
    phone.forget();
    throw(phone, to_next);
    run_in_frames_of(phone, COARSE, 1600);
    phone.answer_at_once(usize::MAX);
    run_in_frames_of(phone, COARSE, 1600);
    let now = phone.window.model.picture_viewer().expect(what).place;
    let what = format!("{what}, then on: {to_next}, from {}", before.place);
    assert_eq!(now, there.unwrap_or(before.place), "{what}");
    let step = if to_next { FORTH } else { BACK };
    let sent: Vec<Command> = there.map(|_| step).into_iter().collect();
    assert_eq!(phone.sent(), sent, "{what}");
    is_seen(phone, &what);
}

/// It is, the button saves that one, and one swipe down closes it.
pub fn agrees(phone: &mut Phone, what: &str) {
    is_seen(phone, what);
    let viewer = phone.window.model.picture_viewer().expect(what);
    if size(phone).0 > 400.0 {
        // Upright again it is still that one.
        turn(phone);
        run_in_frames_of(phone, COARSE, 400);
        is_seen(phone, what);
    }
    if parts(phone).is_empty() {
        tap_beside(phone);
    }
    phone.sent();
    tap_at(phone, SAVE);
    let saves = Command::DownloadAttachment(viewer.attachment);
    assert_eq!(phone.sent(), [saves], "{what}");
    phone.swipe((195.0, 300.0), (195.0, 600.0));
    assert_eq!(phone.sent(), [Command::ClosePicture], "{what}");
}

/// The viewer is open anew, on the third of five.
pub fn begin_again(phone: &mut Phone, state: &ShellState) {
    phone.forget();
    phone.window.tree.resize(SIZE.0, SIZE.1);
    phone.begin(|now| now.chat.viewer = None);
    run_in_frames_of(phone, COARSE, 400);
    phone.begin(|now| *now = state.clone());
    run_in_frames_of(phone, COARSE, 400);
    phone.sent();
}
