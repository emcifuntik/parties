//! What becomes of the way into a voice room: the user is let in, it fails, or
//! they go elsewhere. And what who writes a message meanwhile reads of it.

mod common;

use common::{
    close,
    looks::{has_icon, ink, painted_in},
    phone::{Phone, SIZE},
    phone_chat::keyboard,
    room::shared,
    voice::{NOTICE, arrives, at, going, lists, painted, said},
};
use parties_ui::{
    Command,
    components::icon::Icon,
    fixtures::{self, ROOM_GENERAL, ROOM_LATE_NIGHT},
    model::{GoingInto, RoomRef, Toast, ToastKind},
    theme::Tokens,
};

fn tokens(phone: &Phone) -> Tokens {
    Tokens::for_light(phone.window.model.light())
}

#[test]
fn who_is_let_in_is_there_with_a_lit_microphone() {
    let mut phone = at(going(), SIZE);
    phone.with_motion();
    let leave = phone.bounds("phone-leave");
    let page = phone.bounds("phone-content");
    phone.begin(arrives);
    assert!(phone.exists("phone-tile-1"));
    let first = phone.bounds("phone-tile-1");
    // It comes with a motion, and who was there does not.
    phone.advance(30);
    let grows = |phone: &mut Phone, id: &str| {
        let quads = painted_in(phone, id);
        quads.iter().any(|quad| quad.transform.a < 1.0)
    };
    assert!(grows(&mut phone, "phone-tile-1"));
    assert!(!grows(&mut phone, "phone-tile-2"));
    // The page has the height of the line at once, which fades where it was.
    let taller = phone.bounds("phone-content");
    assert!(close(taller.3, page.3 + 52.0), "{taller:?} after {page:?}");
    let line = "Going into General";
    assert!(painted(&phone, line).is_some(), "on its way out");
    assert_eq!(phone.bounds("phone-leave"), leave);
    phone.settle();
    assert!(!phone.exists(NOTICE) && painted(&phone, line).is_none());
    assert!(!grows(&mut phone, "phone-tile-1"));
    for other in ["phone-tile-2", "phone-tile-3"] {
        let place = phone.bounds(other);
        assert!((first.1, first.0) < (place.1, place.0), "{other}");
    }
    let tokens = tokens(&phone);
    assert!(has_icon(&mut phone, "phone-mic", Icon::Mic, tokens.accent));
    assert!(phone.exists("phone-stream-watch"));
    assert_eq!(phone.window.text("phone-line"), "Night Shift, 5 people");
}

#[test]
fn a_way_that_failed_leads_back_to_the_rooms_and_says_why() {
    let mut phone = at(going(), SIZE);
    phone.with_motion();
    phone.begin(|state| {
        state.me.going_into = None;
        state.toasts.push(Toast {
            id: 1,
            kind: ToastKind::Failed,
            text: "The room is full.".to_owned(),
        });
    });
    phone.advance(60);
    let line = "You are in no voice room";
    let (from, _) = painted(&phone, line).expect("the page");
    phone.settle();
    let (to, _) = painted(&phone, line).expect("the page");
    assert!(from > to + 1.0, "it rises from {from} to {to}");
    assert_eq!(phone.title(), "Room");
    assert!(phone.exists("phone-no-room"));
    assert!(!phone.exists("phone-voice-strip") && !phone.exists("phone-controls"));

    // Who comes to the tab finds the page there.
    phone.press("phone-tab-parties");
    phone.window.click("phone-tab-room");
    phone.advance(60);
    assert_eq!(painted(&phone, line), Some((to, false)));
}

#[test]
fn from_one_room_into_another_the_new_one_is_shown() {
    let mut phone = lists(shared());
    phone.slow_core();
    phone.press("phone-room-2");
    assert_eq!(phone.sent()[0], Command::JoinRoom(ROOM_LATE_NIGHT));
    let there = || {
        GoingInto::Room(RoomRef::here(
            ROOM_LATE_NIGHT,
            "Late night",
            fixtures::NIGHT_SHIFT,
        ))
    };
    phone.change(|state| state.me.going_into = Some(there()));
    assert_eq!(phone.title(), "Late night");
    assert_eq!(said(&phone), ["Going into Late night"]);
    assert!(!phone.exists("phone-tile-1"));

    // The one they are still in is a room to go into again.
    phone.press("phone-tab-parties");
    phone.press("phone-room-1");
    assert_eq!(phone.sent()[0], Command::JoinRoom(ROOM_GENERAL));

    // Leave ends both.
    let mut phone = at(shared(), SIZE);
    phone.change(|state| state.me.going_into = Some(there()));
    phone.press("phone-leave");
    assert_eq!(phone.sent()[0], Command::GiveUpRoom);
    assert!(phone.exists("phone-no-room"));
}

#[test]
fn the_keyboard_stays_on_the_button_it_is_on() {
    let mut phone = at(going(), SIZE);
    for _ in 0..40 {
        if phone.window.focused().as_deref() == Some("phone-leave") {
            break;
        }
        phone.window.key("Tab");
        assert_ne!(phone.window.focused().as_deref(), Some(NOTICE));
    }
    phone.change(arrives);
    assert_eq!(phone.window.focused().as_deref(), Some("phone-leave"));
}

// --- While a message is written ---

#[test]
fn who_writes_reads_it_in_the_head() {
    let mut phone = common::phone_chat::open(fixtures::going_in(common::phone_chat::kinds()));
    phone.safe_area(keyboard(SIZE));
    let tokens = tokens(&phone);
    assert_eq!(phone.window.text("phone-line"), "Going into General");
    assert_eq!(ink(&mut phone, "phone-line"), [tokens.text_muted]);
    assert!(!phone.exists("phone-open-members"));
    phone.sent();
    phone.press("phone-head-mic");
    assert_eq!(phone.sent(), [Command::ToggleMute]);
    phone.change(|state| *state = common::phone_chat::kinds());
    assert_eq!(phone.window.text("phone-line"), "In voice: General");
    assert_eq!(ink(&mut phone, "phone-line"), [tokens.accent]);
}
