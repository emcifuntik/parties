//! A stream that fills the phone, brought closer by two fingers and by a
//! double tap.

mod common;

use common::{
    close,
    looks::texts,
    phone::{Phone, SIZE},
    room::{IVAN, SARA, at_once, fill, parts, seen, surface, videos, watched},
};
use lurq::{app::events::TouchPhase, layout::quad::QuadContent};
use parties_ui::model::StreamSource;

/// The one live picture, where it is seen.
fn picture(phone: &Phone) -> (f32, f32, f32, f32) {
    let [video] = &videos(phone)[..] else {
        panic!("one live picture");
    };
    seen(video)
}

fn double_tap(phone: &mut Phone, at: (f32, f32)) {
    phone.touch(at);
    phone.advance(60);
    phone.touch(at);
    phone.advance(400);
    let now = phone.now();
    phone.window.tree.finger_tick(now);
    phone.window.pass();
    phone.window.pass();
}

#[test]
fn a_double_tap_makes_the_live_picture_twice_as_large_and_copies_nothing() {
    let mut phone = fill(watched(), SIZE);
    let given = surface(IVAN, StreamSource::Screen, (320, 180));
    let id = given.image.id();
    phone.window.model.set_stream_surfaces(vec![given]);
    phone.window.pass();
    let whole = picture(&phone);
    let at = (100.0, 420.0);
    let shown = parts(&mut phone);
    double_tap(&mut phone, at);
    let twice = picture(&phone);
    assert!((twice.2 - 780.0).abs() < 0.5, "{twice:?}");
    // The point under the finger stays there.
    let point = |(x, _, width, _): (f32, f32, f32, f32)| (at.0 - x) / width;
    assert!(
        (point(whole) - point(twice)).abs() < 0.01,
        "{whole:?} {twice:?}"
    );
    assert_eq!(parts(&mut phone), shown, "neither of two taps is one");
    // It is the surface the window was given, drawn larger by a transform.
    let [video] = &videos(&phone)[..] else {
        panic!("one live picture");
    };
    let QuadContent::Video { data, .. } = &video.content else {
        unreachable!()
    };
    assert_eq!(data.id(), id);
    assert!(close(video.transform.a, 2.0) && close(video.width, 390.0));
    // One finger moves it, and does not send it away.
    phone.swipe((200.0, 300.0), (100.0, 400.0));
    let moved = picture(&phone);
    assert!(moved.0 < twice.0 - 50.0, "{twice:?} {moved:?}");
    // Not on a straight way down either, which shrinks a whole picture.
    phone.swipe((200.0, 300.0), (200.0, 500.0));
    assert!((picture(&phone).2 - 780.0).abs() < 0.5);
    assert_eq!(phone.sent(), []);
    double_tap(&mut phone, at);
    assert!((picture(&phone).2 - 390.0).abs() < 0.5);
}

#[test]
fn two_fingers_make_the_picture_up_to_four_times_as_large() {
    let mut phone = fill(watched(), SIZE);
    at_once(&mut phone, (320, 180));
    let pinch = |phone: &mut Phone, from: f32, to: f32| {
        let tree = &mut phone.window.tree;
        let (x, y) = (195.0, 420.0);
        tree.finger(1, TouchPhase::Start, x - from, y, None);
        tree.finger(2, TouchPhase::Start, x + from, y, None);
        for step in 1..=10 {
            let apart = from + (to - from) * step as f32 / 10.0;
            tree.finger(1, TouchPhase::Move, x - apart, y, None);
            tree.finger(2, TouchPhase::Move, x + apart, y, None);
        }
        tree.finger(1, TouchPhase::End, x - to, y, None);
        tree.finger(2, TouchPhase::End, x + to, y, None);
        phone.advance(100);
        phone.window.pass();
    };
    pinch(&mut phone, 20.0, 180.0);
    assert!(
        (picture(&phone).2 - 4.0 * 390.0).abs() < 1.0,
        "{:?}",
        picture(&phone)
    );
    pinch(&mut phone, 180.0, 10.0);
    assert!(
        (picture(&phone).2 - 390.0).abs() < 1.0,
        "{:?}",
        picture(&phone)
    );

    // Another stream is whole again.
    pinch(&mut phone, 20.0, 180.0);
    phone.begin(|state| {
        let view = state.stream_view.as_mut().unwrap();
        (view.owner, view.source) = (SARA, StreamSource::Screen);
    });
    let next = surface(SARA, StreamSource::Screen, (320, 180));
    phone.window.model.set_stream_surfaces(vec![next]);
    phone.advance(500);
    assert!((picture(&phone).2 - 390.0).abs() < 0.5);
    assert_eq!(texts(&phone, "phone-stream-owner"), ["Sara"]);
}
