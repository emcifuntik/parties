//! "Adjust your picture" on the phone: a finger that moves it, two that make
//! it larger, the slider, and the ways out.

mod common;

use common::{
    entrance::picture,
    looks::{SIZES, safe_area},
    phone::Phone,
};
use lurq::app::events::TouchPhase;
use parties_ui::Command;

fn zoom(phone: &Phone) -> i32 {
    phone.window.model.crop_zoom_signal().get_untracked()
}

fn center(phone: &Phone) -> (f32, f32) {
    phone.window.model.crop_center_signal().get_untracked()
}

fn middle(phone: &mut Phone, id: &str) -> (f32, f32) {
    let (x, y, width, height) = phone.bounds(id);
    (x + width / 2.0, y + height / 2.0)
}

#[test]
fn one_finger_moves_the_picture() {
    let mut phone = Phone::new(picture());
    let (before, drawn) = (center(&phone), phone.bounds("phone-picture-kept"));
    let at = middle(&mut phone, "phone-picture-square");
    phone.swipe(at, (at.0 - 30.0, at.1 - 20.0));
    let after = center(&phone);
    assert!(
        after.0 > before.0 && after.1 > before.1,
        "{before:?} {after:?}"
    );
    // It follows the finger.
    let moved = phone.bounds("phone-picture-kept");
    assert!(moved.0 < drawn.0 && moved.1 < drawn.1);
    assert!((moved.0 - drawn.0 + 30.0).abs() < 11.0, "but for its start");
    assert_eq!(zoom(&phone), 160);
}

/// The picture begins near the edge of the window, where a finger that comes in
/// leads back: on the picture it moves the picture.
#[test]
fn a_finger_on_the_rim_of_the_picture_does_not_lead_back() {
    let mut phone = Phone::new(picture());
    let (x, y, ..) = phone.bounds("phone-picture-square");
    let before = center(&phone);
    phone.swipe((x + 1.0, y + 100.0), (x + 250.0, y + 100.0));
    assert_eq!(phone.sent(), []);
    assert!(phone.exists("phone-picture-square"));
    assert!(center(&phone).0 < before.0);
}

#[test]
fn the_page_does_not_scroll_under_that_finger() {
    let size = (640, 360);
    let mut phone = Phone::sized(picture(), size, safe_area(size));
    let square = phone.bounds("phone-picture-square");
    let at = (square.0 + square.2 / 2.0, square.1 + 60.0);
    let before = center(&phone);
    phone.swipe(at, (at.0, at.1 - 40.0));
    assert_eq!(phone.bounds("phone-picture-square"), square);
    assert!(center(&phone).1 > before.1);
}

/// Two fingers on the picture that move from `from` to `to` around its middle.
fn pinch(phone: &mut Phone, from: f32, to: f32) {
    let (x, y) = middle(phone, "phone-picture-square");
    let tree = &mut phone.window.tree;
    tree.finger(1, TouchPhase::Start, x - from, y, None);
    tree.finger(2, TouchPhase::Start, x + from, y, None);
    for step in 1..=8 {
        let apart = from + (to - from) * step as f32 / 8.0;
        tree.finger(1, TouchPhase::Move, x - apart, y, None);
        tree.finger(2, TouchPhase::Move, x + apart, y, None);
    }
    tree.finger(1, TouchPhase::End, x - to, y, None);
    tree.finger(2, TouchPhase::End, x + to, y, None);
    phone.settle();
}

#[test]
fn two_fingers_make_it_larger_and_smaller_within_its_bounds() {
    let mut phone = Phone::new(picture());
    assert_eq!(zoom(&phone), 160);
    pinch(&mut phone, 60.0, 90.0);
    let closer = zoom(&phone);
    assert!(
        (200..=245).contains(&closer),
        "half as large again: {closer}"
    );
    // The next pinch goes on from there.
    pinch(&mut phone, 60.0, 72.0);
    assert!(zoom(&phone) > closer);
    pinch(&mut phone, 20.0, 160.0);
    assert_eq!(zoom(&phone), 400);
    pinch(&mut phone, 170.0, 20.0);
    assert_eq!(zoom(&phone), 100);
}

#[test]
fn the_slider_says_its_value_and_is_moved_by_a_finger_on_its_whole_height() {
    let mut phone = Phone::new(picture());
    assert_eq!(phone.window.text("phone-picture-zoom-value"), "160%");
    let (x, y, width, height) = phone.bounds("phone-picture-zoom");
    assert_eq!(height, 44.0);
    let knob = x + width * 0.2;
    phone.swipe((knob, y + 3.0), (knob + width * 0.4, y + 3.0));
    assert!(zoom(&phone) > 220, "{}", zoom(&phone));
    let said = format!("{}%", zoom(&phone));
    assert_eq!(phone.window.text("phone-picture-zoom-value"), said);
}

#[test]
fn the_knob_is_larger_under_a_finger() {
    let mut phone = Phone::new(picture());
    let knobs = |phone: &mut Phone, side: f32| {
        let quads = phone.window.tree.painted_quads();
        let sized = |quad: &&lurq::layout::quad::Quad| (quad.width, quad.height) == (side, side);
        quads.iter().filter(sized).count()
    };
    assert_eq!((knobs(&mut phone, 22.0), knobs(&mut phone, 26.0)), (1, 0));
    let (x, y, width, height) = phone.bounds("phone-picture-zoom");
    let at = (x + width * 0.2, y + height / 2.0);
    phone
        .window
        .tree
        .finger(1, TouchPhase::Start, at.0, at.1, None);
    phone.advance(400);
    assert_eq!((knobs(&mut phone, 22.0), knobs(&mut phone, 26.0)), (0, 1));
    phone
        .window
        .tree
        .finger(1, TouchPhase::End, at.0, at.1, None);
    phone.settle();
    assert_eq!((knobs(&mut phone, 22.0), knobs(&mut phone, 26.0)), (1, 0));
}

#[test]
fn it_is_saved_chosen_anew_or_left() {
    let mut phone = Phone::new(picture());
    phone.press("phone-picture-save");
    assert_eq!(phone.sent()[0], Command::SaveCrop);
    assert!(!phone.exists("phone-picture-square"));

    let mut phone = Phone::new(picture());
    phone.press("phone-picture-another");
    assert_eq!(phone.sent()[0], Command::ChooseAnotherPicture);

    let mut phone = Phone::new(picture());
    assert!(phone.back());
    assert_eq!(phone.sent(), [Command::CancelCrop]);
    assert!(!phone.exists("phone-picture-square") && phone.exists("phone-you"));
}

#[test]
fn the_picture_of_a_party_says_whose_it_is() {
    let mut phone = Phone::new(picture());
    assert_eq!(
        phone.window.text("phone-whole-title"),
        "Adjust your picture"
    );
    phone.change(|state| state.crop.as_mut().expect("a picture").for_party = true);
    assert_eq!(
        phone.window.text("phone-whole-title"),
        "Adjust the party's picture"
    );
}

#[test]
fn the_square_and_its_slider_are_in_an_upright_window_together() {
    for size in SIZES.into_iter().filter(|size| size.0 < size.1) {
        let mut phone = Phone::sized(picture(), size, safe_area(size));
        let square = phone.bounds("phone-picture-square");
        assert_eq!(square.2, square.3);
        assert!(square.2 >= 200.0 && square.2 <= size.0 as f32 - 24.0);
        assert!(phone.is_whole("phone-picture-square"), "at {size:?}");
        assert!(phone.is_whole("phone-whole-panel"), "at {size:?}");
    }
    let mut phone = Phone::new(picture());
    assert_eq!(phone.bounds("phone-picture-square").2, 366.0);
}

/// Whoever has a keyboard moves it with the arrows.
#[test]
fn the_arrows_move_it_too() {
    let mut phone = Phone::new(picture());
    let before = center(&phone);
    phone.window.key("Tab");
    phone.window.key("Tab");
    assert_eq!(
        phone.window.focused().as_deref(),
        Some("phone-picture-square")
    );
    phone.window.key("ArrowLeft");
    assert!(center(&phone).0 > before.0);
}
