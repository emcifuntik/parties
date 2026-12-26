//! What the viewer of the phone draws a finger's pages with, and what the
//! toolkit knows of it, once the finger let them go: they are the elements they
//! were, and where they are new nobody sees or feels it.

mod common;

use common::{
    at_rest::{REST, finger, in_step, short_flick, tap_low, throw},
    phone::{Phone, SIZE},
    viewer::{
        FIRST, LEFT, came_bare, comes, drag, flick, opened, opened_in, painted, picture, pinch,
        place, ready, run, viewer,
    },
};
use lurq::{app::events::TouchPhase, core::NodeId, layout::quad::QuadContent};

const STRIP: &str = "phone-viewer-strip";

fn element(phone: &mut Phone, id: &str) -> NodeId {
    phone.window.tree.get_element_by_id(id).unwrap().node_id()
}

/// The list of the pages, and the picture `attachment` in it.
fn elements(phone: &mut Phone, attachment: u64) -> [NodeId; 2] {
    let picture = format!("phone-viewer-picture-{attachment}");
    [element(phone, STRIP), element(phone, &picture)]
}

/// A finger that throws the pages a little, and one that stops them at once:
/// they go back to where they were, and the list is a new one there.
fn stopped_short(phone: &mut Phone) {
    let was = element(phone, STRIP);
    phone.as_late_as_the_wall();
    short_flick(phone, -60.0, 0.0);
    run(phone, 32);
    in_step(phone);
    tap_low(phone, 195.0);
    let mut frames = 0;
    while element(phone, STRIP) == was {
        run(phone, 16);
        frames += 1;
        assert!(frames < 200, "it is no new list");
    }
}

/// Pulled a little, held, and let go.
fn pulled(phone: &mut Phone) {
    drag(phone, (240.0, 422.0), (200.0, 422.0));
    run(phone, 160);
    finger(phone, (200.0, 422.0), TouchPhase::End);
}

#[test]
fn a_swipe_and_a_pull_that_goes_back_keep_the_elements() {
    let mut phone = ready(4, SIZE);
    phone.with_motion();
    let was = elements(&mut phone, FIRST + 1);
    for (key, at) in [("ArrowRight", 1), ("ArrowLeft", 0)] {
        phone.window.key(key);
        run(&mut phone, REST);
        assert_eq!((place(&phone), elements(&mut phone, FIRST + 1)), (at, was));
    }
    pulled(&mut phone);
    run(&mut phone, REST);
    assert_eq!((place(&phone), elements(&mut phone, FIRST + 1)), (0, was));
    throw(&mut phone, true);
    run(&mut phone, REST);
    assert_eq!((place(&phone), elements(&mut phone, FIRST + 1)), (1, was));
    // Two quick ones: the second finger lands while the pages glide.
    for _ in 0..2 {
        throw(&mut phone, true);
        run(&mut phone, 48);
    }
    run(&mut phone, REST);
    assert_eq!((place(&phone), elements(&mut phone, FIRST + 1)), (3, was));
}

/// Nothing of the picture is drawn anew: it neither jumps nor comes in once
/// more, and is as close as it was.
#[test]
fn the_picture_stands_still_once_a_finger_let_it_go() {
    let mut phone = ready(3, SIZE);
    phone.with_motion();
    let whole = picture(&phone);
    let ways = [(false, false), (false, true), (true, false), (true, true)];
    for (zoomed, is_stopped) in ways {
        let what = format!("closer: {zoomed}, stopped: {is_stopped}");
        if zoomed && !is_stopped {
            pinch(&mut phone, 40.0, 70.0);
            // To its right end: the pages go on from there.
            flick(&mut phone, LEFT, 1200);
        }
        let before = picture(&phone);
        assert_eq!(before.2 > whole.2 + 1.0, zoomed, "{before:?}, {whole:?}");
        if is_stopped {
            stopped_short(&mut phone);
        } else {
            pulled(&mut phone);
        }
        let mut still = 0;
        for frame in 0..80 {
            let now = painted(&phone)[0];
            if (now.0 - before.0).abs() < 0.01 {
                still += 1;
                assert_eq!(now, before, "{what}, frame {frame}");
                let is_moving = phone.window.tree.has_active_timeline();
                assert!(!is_moving, "{what}, frame {frame}");
            } else {
                assert_eq!(still, 0, "{what}, frame {frame}: {now:?}");
            }
            run(&mut phone, 16);
        }
        assert!(still > 20, "{what}");
        assert_eq!(phone.sent(), []);
    }
}

/// How many pictures as wide as the window lie over each other in it.
fn layers(phone: &Phone) -> usize {
    let quads = phone.window.tree.painted_quads();
    let is_layer = |content: &QuadContent| matches!(content, QuadContent::Image { .. });
    (quads.iter())
        .filter(|quad| is_layer(&quad.content) && quad.width > 320.0 && quad.x.abs() < 380.0)
        .count()
}

/// The full picture comes in over the small copy, which is under it for a
/// while: at rest, on a page that glides, and where a finger stops that.
#[test]
fn the_full_picture_fades_in_over_the_small_one() {
    for (is_gliding, is_stopped) in [(false, false), (true, false), (true, true)] {
        let what = format!("gliding: {is_gliding}, stopped: {is_stopped}");
        let mut phone = opened(3, SIZE);
        phone.with_motion();
        let mut attachment = FIRST;
        if is_stopped {
            short_flick(&mut phone, -60.0, 0.0);
        } else if is_gliding {
            throw(&mut phone, true);
            while place(&phone) == 0 {
                run(&mut phone, 16);
            }
            attachment += 1;
        }
        let was = element(&mut phone, STRIP);
        comes(&mut phone, attachment, (1376, 768));
        let mut both = 0;
        for frame in 0..100 {
            if is_stopped && frame == 2 {
                tap_low(&mut phone, 195.0);
            }
            run(&mut phone, 16);
            let now = layers(&phone);
            assert_ne!(now, 0, "{what}, frame {frame}");
            both += usize::from(now > 1);
        }
        let is_new = element(&mut phone, STRIP) != was;
        assert_eq!(is_new, is_stopped, "{what}");
        assert!(!phone.window.tree.has_active_timeline(), "{what}");
        // As long as the small one takes to go; a new list ends it.
        assert!(both > if is_stopped { 0 } else { 25 }, "{what}: {both}");
    }
}

/// Without a small copy that goes from under it, the longest that moves is the
/// fade: it takes 220 ms, and what told of the loading is gone in 120.
#[test]
fn the_full_picture_fades_in_where_only_its_size_was_known() {
    let mut phone = opened_in(came_bare(1), SIZE, FIRST);
    phone.with_motion();
    let size = (1376, 768);
    viewer(&mut phone, |viewer| viewer.pages[0].pixels = Some(size));
    run(&mut phone, REST);
    assert!(!phone.window.tree.has_active_timeline());
    comes(&mut phone, FIRST, size);
    run(&mut phone, 160);
    assert!(phone.window.tree.has_active_timeline(), "it still fades in");
    run(&mut phone, 160);
    assert!(!phone.window.tree.has_active_timeline());
}

// --- Two fingers ---

fn finger_of(phone: &mut Phone, id: u64, how: TouchPhase, x: f32) {
    phone.window.tree.finger(id, how, x, 422.0, None);
}

/// The first finger of a pinch.
#[derive(Clone, Copy, PartialEq, Eq)]
enum First {
    Lands,
    /// It lands, and only the second one moves.
    Stays,
    IsDown,
}

/// Two fingers go apart in 640 ms, with a frame after every move. How wide the
/// picture is then.
fn pinched(phone: &mut Phone, first: First) -> f32 {
    if first != First::IsDown {
        finger_of(phone, 1, TouchPhase::Start, 155.0);
    }
    finger_of(phone, 2, TouchPhase::Start, 235.0);
    let mut apart = [155.0, 235.0];
    for step in 1..=40 {
        let by = 2.0 * step as f32;
        if first != First::Stays {
            apart[0] = 155.0 - by;
            finger_of(phone, 1, TouchPhase::Move, apart[0]);
        }
        apart[1] = 235.0 + by;
        finger_of(phone, 2, TouchPhase::Move, apart[1]);
        run(phone, 16);
    }
    finger_of(phone, 1, TouchPhase::End, apart[0]);
    finger_of(phone, 2, TouchPhase::End, apart[1]);
    run(phone, 600);
    picture(phone).2
}

/// The viewer on the first of three small copies, and how wide that pinch makes
/// one at rest.
fn before_a_pinch(first: First) -> (Phone, f32) {
    let open = || {
        let mut phone = opened(3, SIZE);
        phone.with_motion();
        phone
    };
    let mut plain = open();
    let was = picture(&plain).2;
    let wide = pinched(&mut plain, first);
    assert!(wide > was * 1.5, "from {was} to {wide}");
    (open(), wide)
}

#[test]
fn a_pinch_goes_on_whose_first_finger_slid_before() {
    for by in [8.0, 12.0, 16.0, 24.0, 40.0] {
        let (mut phone, wide) = before_a_pinch(First::Lands);
        let was = element(&mut phone, STRIP);
        finger_of(&mut phone, 1, TouchPhase::Start, 155.0 + by);
        for step in 1..=5 {
            let at = 155.0 + by * (1.0 - step as f32 / 5.0);
            finger_of(&mut phone, 1, TouchPhase::Move, at);
            run(&mut phone, 16);
        }
        let now = pinched(&mut phone, First::IsDown);
        assert!((now / wide - 1.0).abs() < 0.01, "{by} px: {now} of {wide}");
        assert_eq!(element(&mut phone, STRIP), was, "{by} px");
    }
}

#[test]
fn a_pinch_goes_on_that_begins_as_a_page_comes_to_rest() {
    for after in [320, 400, 432, 464, 496, 528] {
        let (mut phone, wide) = before_a_pinch(First::Lands);
        throw(&mut phone, true);
        run(&mut phone, after);
        let now = pinched(&mut phone, First::Lands);
        let what = format!("{after} ms after the lift: {now} of {wide}");
        assert!((now / wide - 1.0).abs() < 0.01, "{what}");
    }
}

/// Its first finger stopped the pages and moves no more, so the list is to be a
/// new one. It is once a finger lifted.
#[test]
fn a_pinch_that_stopped_the_pages_goes_on_and_the_list_is_new_after_it() {
    for after in [16, 32, 64] {
        let (mut phone, wide) = before_a_pinch(First::Stays);
        phone.as_late_as_the_wall();
        let was = element(&mut phone, STRIP);
        short_flick(&mut phone, -60.0, 0.0);
        run(&mut phone, after);
        in_step(&phone);
        let now = pinched(&mut phone, First::Stays);
        let what = format!("{after} ms after the lift: {now} of {wide}");
        assert!((now / wide - 1.0).abs() < 0.01, "{what}");
        assert_ne!(element(&mut phone, STRIP), was, "{what}");
        assert_eq!(place(&phone), 0, "{what}");
    }
}

#[test]
fn a_double_tap_whose_first_tap_stopped_the_pages_brings_the_picture_closer() {
    let mut phone = ready(3, SIZE);
    phone.with_motion();
    let whole = picture(&phone).2;
    let was = element(&mut phone, STRIP);
    short_flick(&mut phone, -60.0, 0.0);
    for after in [32, 320] {
        run(&mut phone, after);
        phone.touch((195.0, 422.0));
    }
    assert_ne!(element(&mut phone, STRIP), was, "it is a new list by then");
    run(&mut phone, 600);
    assert!(picture(&phone).2 > whole * 1.5);
}

// --- One finger in a closer picture ---

/// The viewer on the first of three pictures, higher than wide and closer, at
/// its right end.
fn closer() -> Phone {
    let mut phone = opened(3, SIZE);
    comes(&mut phone, FIRST, (768, 1376));
    run(&mut phone, 300);
    phone.with_motion();
    pinch(&mut phone, 40.0, 80.0);
    run(&mut phone, 600);
    slides(&mut phone, (350.0, 420.0), (-310.0, 0.0), 12);
    run(&mut phone, 100);
    finger(&mut phone, (40.0, 420.0), TouchPhase::End);
    run(&mut phone, 1000);
    assert_eq!(place(&phone), 0);
    phone.as_late_as_the_wall();
    phone
}

/// A finger lands and goes `by`, with a frame after every step.
fn slides(phone: &mut Phone, (x, y): (f32, f32), by: (f32, f32), steps: u32) {
    finger(phone, (x, y), TouchPhase::Start);
    for step in 1..=steps {
        let part = step as f32 / steps as f32;
        let to = (x + by.0 * part, y + by.1 * part);
        finger(phone, to, TouchPhase::Move);
        run(phone, 16);
    }
}

/// The picture is pulled over its end, so that the pages give, and let go.
fn overshoots(phone: &mut Phone) {
    slides(phone, (300.0, 420.0), (-100.0, 0.0), 8);
    run(phone, 120);
    finger(phone, (200.0, 420.0), TouchPhase::End);
}

/// The pages are thrown on from there, and a tap stops them: they go back.
fn throws_and_taps(phone: &mut Phone) {
    slides(phone, (300.0, 620.0), (-90.0, 0.0), 3);
    finger(phone, (210.0, 620.0), TouchPhase::End);
    run(phone, 32);
    in_step(phone);
    tap_low(phone, 195.0);
}

/// Where a finger that goes `by` in so many frames brings the picture, by the
/// time it lifts and once nothing moves.
fn moved_by(phone: &mut Phone, by: (f32, f32), steps: u32) -> [(f32, f32); 2] {
    let from = (195.0 - by.0 / 2.0, 420.0 - by.1 / 2.0);
    slides(phone, from, by, steps);
    let mut at = || {
        let (left, top, ..) = painted(phone)[0];
        let of = phone.bounds("phone-viewer-strip-page-0").0;
        (left - of, top)
    };
    let held = at();
    finger(phone, (from.0 + by.0, from.1 + by.1), TouchPhase::End);
    run(phone, 2000);
    let (left, top, ..) = picture(phone);
    [held, (left, top)]
}

/// How far a finger goes at rest before what is under it follows. Pages that
/// it stops follow at once, and so does the picture then.
const SLOP: f32 = 10.0;

/// Slow ways of a finger down, up and to the side, and two that are thrown.
const WAYS: [((f32, f32), u32); 5] = [
    ((0.0, 300.0), 60),
    ((0.0, -300.0), 60),
    ((200.0, 0.0), 60),
    ((0.0, -90.0), 8),
    ((0.0, 150.0), 6),
];

/// The picture follows a finger to its end and runs on after it as it does at
/// rest, some time after the pages were let go of, or stopped, by `before`.
/// The list stays the one it was.
fn goes_on(before: fn(&mut Phone), afters: &[u64]) {
    std::thread::scope(|scope| {
        for (by, steps) in WAYS {
            scope.spawn(move || {
                let plain = moved_by(&mut closer(), by, steps);
                for after in afters {
                    let mut phone = closer();
                    let was = element(&mut phone, STRIP);
                    before(&mut phone);
                    run(&mut phone, *after);
                    let now = moved_by(&mut phone, by, steps);
                    let what = format!("{by:?} in {steps}, {after} ms after");
                    for (now, plain) in now.into_iter().zip(plain) {
                        let off = (now.0 - plain.0).abs().max((now.1 - plain.1).abs());
                        assert!(off < SLOP + 0.1, "{what}: {now:?} for {plain:?}");
                    }
                    assert_eq!(element(&mut phone, STRIP), was, "{what}");
                }
            });
        }
    });
}

#[test]
fn a_finger_goes_on_in_the_picture_while_the_pages_go_back() {
    goes_on(overshoots, &[16, 240, 400]);
}

/// The list would be a new one, had the finger not come.
#[test]
fn a_finger_goes_on_in_the_picture_of_pages_that_were_stopped() {
    goes_on(throws_and_taps, &[16, 160]);
}
