//! The camera of the one whose screen is watched: a small picture over the
//! large one, on the stage and on a stream that fills the phone.

mod common;

use common::{
    close,
    looks::{SIZES, has_icon, is_surface},
    phone::{Phone, SIZE},
    room::{
        IVAN, PARTS, SARA, acts, crowd, fill, is_apart, live, surface, tap, videos, with_camera,
    },
};
use lurq::app::events::MouseButton;
use parties_ui::{
    Command,
    components::icon::Icon,
    model::{CameraInset, Corner, RoomActivity, ShellState, StreamSource},
    theme::{Surface, Tokens, tokens::RADIUS_CONTROL},
};

fn open(state: ShellState) -> Phone {
    let mut phone = Phone::new(state);
    phone.press("phone-tab-room");
    phone.sent();
    phone
}

// --- On the stage ---

/// Where it is.
fn inset(phone: &mut Phone) -> (f32, f32, f32, f32) {
    phone.bounds("phone-camera-inset")
}

#[test]
fn the_camera_of_who_shares_lies_in_its_corner() {
    let mut phone = open(with_camera());
    let stage = phone.bounds("phone-stage");
    for corner in Corner::ALL {
        phone.change(|state| {
            state.stream_view.as_mut().unwrap().camera = Some(CameraInset {
                hidden: false,
                corner,
            });
        });
        let small = inset(&mut phone);
        assert_eq!((small.2, small.3), ((366.0_f32 * 0.27).round(), 56.0));
        for part in [
            "phone-stream-close",
            "phone-stream-fill",
            "phone-stream-owner",
        ] {
            let part = phone.bounds(part);
            let apart = is_apart(small, part);
            assert!(apart, "{corner:?}: {small:?} over {part:?}");
        }
        assert!(small.0 >= stage.0 + 8.0 && small.1 >= stage.1 + 8.0);
        let is_left = small.0 < stage.0 + stage.2 / 3.0;
        let is_high = small.1 < stage.1 + stage.3 / 3.0;
        assert_eq!(is_left, corner.slug().contains("left"), "{corner:?}");
        assert_eq!(is_high, corner.slug().contains("top"), "{corner:?}");
    }
    let small = inset(&mut phone);
    live(
        &mut phone,
        vec![surface(IVAN, StreamSource::Camera, (320, 180))],
    );
    let video = videos(&phone).pop().expect("the camera is live");
    assert_eq!((video.x, video.y, video.width, video.height), small);
    // It is seen there and nowhere else, until it is put away.
    assert!(!phone.exists("phone-still-4-camera") && !phone.exists("phone-tile-4-chip"));
    phone.long_press("phone-camera-inset");
    assert!(phone.exists("phone-tile-4-chip"));
}

#[test]
fn a_camera_without_a_picture_is_a_dark_one_with_its_sign() {
    let mut phone = open(with_camera());
    let tokens = Tokens::for_light(phone.window.model.light());
    let look = Surface {
        fill: tokens.behind_video,
        ..tokens.overlay_panel
    };
    let id = "phone-camera-inset";
    assert!(is_surface(&mut phone, id, look, RADIUS_CONTROL));
    assert!(has_icon(&mut phone, id, Icon::Camera, tokens.text_muted));
    live(
        &mut phone,
        vec![surface(IVAN, StreamSource::Camera, (320, 180))],
    );
    assert!(!has_icon(&mut phone, id, Icon::Camera, tokens.text_muted));
}

#[test]
fn a_finger_takes_the_camera_to_another_corner() {
    let mut phone = open(with_camera());
    let (x, y, width, height) = inset(&mut phone);
    let from = (x + width / 2.0, y + height / 2.0);
    let stage = phone.bounds("phone-stage");
    // Back to where it was: nothing changed.
    phone.swipe(from, (from.0 + 20.0, from.1 + 5.0));
    assert_eq!(phone.sent(), []);
    assert_eq!(inset(&mut phone), (x, y, width, height));

    let to = (stage.0 + 40.0, stage.1 + 40.0);
    phone.swipe(from, to);
    assert_eq!(phone.sent(), [Command::MoveStreamCamera(Corner::TopLeft)]);
    let (x, y, ..) = inset(&mut phone);
    assert_eq!((x, y), (stage.0 + 8.0, stage.1 + 8.0));
    assert!(
        close(phone.bounds("phone-stage").1, stage.1),
        "the page moved"
    );
}

#[test]
fn a_finger_on_the_camera_does_not_scroll_the_page() {
    let mut state = with_camera();
    crowd(&mut state, 40);
    let mut phone = open(state);
    let (x, y, width, height) = inset(&mut phone);
    let people = phone.bounds("phone-people");
    let from = (x + width / 2.0, y + height / 2.0);
    phone.swipe(from, (from.0, from.1 - 100.0));
    assert_eq!(phone.sent(), [Command::MoveStreamCamera(Corner::TopRight)]);
    assert_eq!(phone.bounds("phone-people"), people);
}

#[test]
fn a_finger_that_rests_on_the_camera_puts_it_away_and_a_button_brings_it_back() {
    let mut phone = open(with_camera());
    assert!(!phone.exists("phone-stream-camera"));
    phone.long_press("phone-camera-inset");
    assert_eq!(phone.sent(), [Command::SetStreamCameraShown(false)]);
    assert!(!phone.exists("phone-camera-inset"));
    let owner = phone.bounds("phone-stream-owner");
    let button = phone.bounds("phone-stream-camera");
    assert_eq!((button.2, button.3), (44.0, 44.0));
    assert!(close(button.0, owner.0 + owner.2 + 8.0));
    assert!(close(button.1 + button.3, owner.1 + owner.3));
    phone.press("phone-stream-camera");
    assert_eq!(phone.sent(), [Command::SetStreamCameraShown(true)]);
    assert!(phone.exists("phone-camera-inset"));
}

// --- On a stream that fills the phone ---

#[test]
fn the_camera_lies_clear_of_the_parts() {
    for size in SIZES {
        for corner in Corner::ALL {
            let mut state = with_camera();
            acts(&mut state, SARA, RoomActivity::Speaking);
            let camera = state.stream_view.as_mut().unwrap().camera.as_mut();
            camera.unwrap().corner = corner;
            let mut phone = fill(state, size);
            let small = phone.bounds("phone-camera-inset");
            let share = size.0 as f32 * 0.22;
            assert!(small.2 >= share.round() && small.2 <= share.round().max(79.0));
            assert!(small.3 >= 44.0, "{size:?}: a finger has to hold it");
            for id in PARTS.into_iter().chain(["phone-stream-speaker"]) {
                let part = phone.bounds(id);
                assert!(is_apart(small, part), "{size:?} {corner:?}: over {id}");
            }
        }
    }
}

#[test]
fn the_camera_is_moved_put_away_and_brought_back() {
    let mut phone = fill(with_camera(), SIZE);
    let (x, y, width, height) = phone.bounds("phone-camera-inset");
    phone.swipe((x + width / 2.0, y + height / 2.0), (60.0, 200.0));
    // The picture under it did not take the swipe as its own.
    assert_eq!(phone.sent(), [Command::MoveStreamCamera(Corner::TopLeft)]);
    phone.long_press("phone-camera-inset");
    assert_eq!(phone.sent(), [Command::SetStreamCameraShown(false)]);
    assert!(!phone.exists("phone-camera-inset"));
    tap(&mut phone, (195.0, 420.0));
    phone.window.click("phone-stream-camera");
    assert_eq!(phone.sent(), [Command::SetStreamCameraShown(true)]);
    assert!(phone.exists("phone-camera-inset"));
}

#[test]
fn a_camera_taken_away_in_a_drag_comes_back_in_its_corner() {
    let mut phone = fill(with_camera(), SIZE);
    let (x, y, width, height) = phone.bounds("phone-camera-inset");
    let at = (x + width / 2.0, y + height / 2.0);
    let tree = &mut phone.window.tree;
    tree.mouse_move(at.0, at.1);
    tree.mouse_down(at.0, at.1, MouseButton::Left);
    tree.mouse_move(at.0 - 80.0, at.1 - 80.0);
    phone.window.pass();
    assert_ne!(phone.bounds("phone-camera-inset").0, x);
    let camera = |phone: &mut Phone, is_there: bool| {
        phone.begin(|state| {
            let kept = with_camera().stream_view.unwrap().camera;
            state.stream_view.as_mut().unwrap().camera = kept.filter(|_| is_there);
        });
    };
    camera(&mut phone, false);
    camera(&mut phone, true);
    assert_eq!(phone.bounds("phone-camera-inset"), (x, y, width, height));
}
