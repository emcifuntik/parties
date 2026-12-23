//! A phone that is turned: when the watched stream takes all of it, and when
//! it goes back to its room.

mod common;

use common::{
    looks::safe_area,
    phone::Phone,
    room::{IVAN, lose, quiet, shared, watched},
};
use parties_ui::{Command, model::ShellState, model::StreamSource};

const UPRIGHT: (u32, u32) = (390, 844);
const SIDEWAYS: (u32, u32) = (844, 390);
const FILL: Command = Command::SetStreamFullscreen(true);
const SHRINK: Command = Command::SetStreamFullscreen(false);

/// A phone held upright on the page of the room.
fn room(state: ShellState) -> Phone {
    held(state, UPRIGHT)
}

fn held(state: ShellState, size: (u32, u32)) -> Phone {
    let mut phone = Phone::sized(state, size, safe_area(size));
    phone.press("phone-tab-room");
    phone.sent();
    phone
}

/// Turns the phone and answers what that sent.
fn turn(phone: &mut Phone, size: (u32, u32)) -> Vec<Command> {
    phone.window.tree.resize(size.0, size.1);
    phone.safe_area(safe_area(size));
    phone.sent()
}

fn is_filled(phone: &mut Phone) -> bool {
    phone.exists("phone-stream-ground")
}

#[test]
fn sideways_a_watched_stream_fills_the_phone_and_upright_it_goes_back() {
    let mut phone = room(watched());
    for _ in 0..2 {
        assert_eq!(turn(&mut phone, SIDEWAYS), [FILL]);
        assert!(is_filled(&mut phone));
        assert_eq!(turn(&mut phone, UPRIGHT), [SHRINK]);
        assert!(!is_filled(&mut phone) && phone.exists("phone-stream-close"));
    }
}

#[test]
fn a_turn_is_said_once() {
    let mut phone = room(watched());
    assert_eq!(turn(&mut phone, SIDEWAYS), [FILL]);
    // Windows of other sizes are held the same way.
    assert_eq!(turn(&mut phone, (840, 380)), []);
    assert_eq!(turn(&mut phone, (932, 430)), []);
    phone.change(|state| state.me.muted = true);
    assert_eq!(phone.sent(), []);
}

#[test]
fn a_stream_filled_by_the_button_stays_filled_until_the_phone_is_turned_back() {
    let mut phone = room(watched());
    phone.press("phone-stream-fill");
    assert_eq!(phone.sent(), [FILL]);
    phone.settle();
    assert!(is_filled(&mut phone), "it stays filled upright");
    assert_eq!(turn(&mut phone, SIDEWAYS), []);
    assert!(is_filled(&mut phone));
    assert_eq!(turn(&mut phone, UPRIGHT), [SHRINK]);
    assert!(!is_filled(&mut phone));
}

#[test]
fn a_stream_shrunk_sideways_is_filled_again_only_by_another_turn() {
    let mut phone = room(watched());
    turn(&mut phone, SIDEWAYS);
    assert!(phone.back());
    assert_eq!(phone.sent(), [SHRINK]);
    phone.settle();
    phone.change(|state| state.me.muted = true);
    assert_eq!(phone.sent(), []);
    assert!(phone.exists("phone-stage"));
    assert_eq!(turn(&mut phone, UPRIGHT), []);
    assert_eq!(turn(&mut phone, SIDEWAYS), [FILL]);
}

#[test]
fn nothing_fills_a_phone_that_watches_nothing() {
    for state in [quiet(), shared()] {
        let mut phone = room(state);
        assert_eq!(turn(&mut phone, SIDEWAYS), []);
        assert!(!is_filled(&mut phone));
    }
    // Watched from there on, it stays where it is until the next turn.
    let mut phone = room(shared());
    turn(&mut phone, SIDEWAYS);
    phone.press("phone-stage-press");
    let watch = Command::WatchStream(IVAN, StreamSource::Screen);
    assert_eq!(phone.sent(), [watch]);
    assert!(!is_filled(&mut phone));
    assert_eq!(turn(&mut phone, UPRIGHT), []);
    assert_eq!(turn(&mut phone, SIDEWAYS), [FILL]);
}

#[test]
fn a_phone_that_starts_sideways_was_not_turned() {
    let mut phone = held(watched(), SIDEWAYS);
    assert!(!is_filled(&mut phone));
    assert_eq!(turn(&mut phone, UPRIGHT), []);
    assert_eq!(turn(&mut phone, SIDEWAYS), [FILL]);
}

#[test]
fn only_the_tab_of_the_room_turns_its_stream() {
    let mut phone = room(watched());
    phone.press("phone-tab-chat");
    phone.sent();
    assert_eq!(turn(&mut phone, SIDEWAYS), []);
    phone.press("phone-tab-room");
    assert!(!phone.sent().contains(&FILL));
    assert!(!is_filled(&mut phone));
    turn(&mut phone, UPRIGHT);
    assert_eq!(turn(&mut phone, SIDEWAYS), [FILL]);
}

#[test]
fn a_lost_party_has_nothing_to_fill_the_phone_with() {
    let mut phone = room(watched());
    lose(&mut phone);
    phone.sent();
    assert_eq!(turn(&mut phone, SIDEWAYS), []);
    assert!(phone.exists("phone-connection-lost"));
}

#[test]
fn a_phone_turned_back_before_the_core_answers_is_upright_in_the_end() {
    let mut phone = room(watched());
    phone.slow_core();
    assert_eq!(turn(&mut phone, SIDEWAYS), [FILL]);
    assert_eq!(turn(&mut phone, UPRIGHT), [SHRINK]);
    phone.answer();
    assert!(is_filled(&mut phone), "the first answer");
    assert_eq!(phone.sent(), []);
    phone.answer();
    phone.settle();
    assert!(!is_filled(&mut phone));
    assert_eq!(phone.sent(), []);

    // And turned once more in between.
    assert_eq!(turn(&mut phone, SIDEWAYS), [FILL]);
    assert_eq!(turn(&mut phone, UPRIGHT), [SHRINK]);
    assert_eq!(turn(&mut phone, SIDEWAYS), [FILL]);
    for _ in 0..3 {
        phone.answer();
    }
    assert!(is_filled(&mut phone));
    assert_eq!(phone.sent(), []);
}

#[test]
fn a_lost_party_gives_its_stream_up_once_however_late_the_core_answers() {
    let mut phone = room(watched());
    turn(&mut phone, SIDEWAYS);
    phone.slow_core();
    lose(&mut phone);
    phone.change(|state| state.me.muted = true);
    assert_eq!(phone.sent(), [SHRINK]);
    phone.answer();
    assert_eq!(turn(&mut phone, UPRIGHT), []);
}
