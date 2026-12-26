//! What is in view of a chat stays where it is while rows over it come and
//! go, in every frame: also in a chat of as many messages as the core holds,
//! most of which were never built.

mod common;

use common::{
    phone::Phone,
    phone_chat::{
        holds_still, image, in_view, items, join, message, messages, open, over_the_end, painted,
    },
};
use lurq::app::events::ScrollPhase;
use parties_ui::model::{ChatItem, MessageId, ShellState};

const MIDDLE: (f32, f32) = (195.0, 400.0);

/// As many as the core holds.
const FULL: u64 = 400;

/// A full chat that the user went up in, by less than a few screens. Every
/// fifth message has an image: the list guesses its height wrong.
fn read_on(last: u64) -> Phone {
    let mut state = messages(last - FULL + 1, last);
    state.chat.has_older = true;
    for id in (last - FULL + 1..=last).filter(|id| id.is_multiple_of(5)) {
        let entry = state.chat.message_mut(MessageId(id)).unwrap();
        entry.attachments.push(image(id));
    }
    let mut phone = open(state);
    phone.scroll(MIDDLE, -1500.0);
    phone
}

fn delete(state: &mut ShellState, id: u64) {
    let is_it = |item: &ChatItem| matches!(item, ChatItem::Message(entry) if entry.id.0 == id);
    let at = state.chat.items.iter().position(is_it).expect("it is here");
    state.chat.items.remove(at);
}

/// Each of `ids` is painted in the frame of `change` and in those after it.
fn shows_in_every_frame(phone: &mut Phone, ids: &[u64], change: impl FnOnce(&mut ShellState)) {
    phone.begin(change);
    for frame in 0..6 {
        let now = painted(phone);
        for id in ids {
            assert!(
                now.iter().any(|(seen, _)| seen == id),
                "frame {frame}: no {id} in {now:?}"
            );
        }
        phone.window.pass();
    }
    phone.settle();
}

fn day(name: &str) -> ChatItem {
    ChatItem::DayDivider(name.to_owned())
}

#[test]
fn a_new_message_that_pushes_the_oldest_out_moves_nothing() {
    let mut phone = read_on(500);
    for id in [501, 502] {
        holds_still(&mut phone, |state| {
            state.chat.items.remove(0);
            state.chat.items.push(message(id).into());
        });
        assert!(phone.exists("phone-news"));
    }
    // So does a join, which is no news.
    phone.scroll(MIDDLE, 50_000.0);
    phone.scroll(MIDDLE, -1500.0);
    holds_still(&mut phone, |state| {
        state.chat.items.remove(0);
        state.chat.items.push(join(503));
    });
    assert!(!phone.exists("phone-news"));
}

#[test]
fn two_changes_before_one_frame_move_nothing() {
    let mut phone = read_on(500);
    let (line, place) = painted(&mut phone)[1];
    let mut state = phone.window.model.snapshot();
    for id in [120, 200] {
        delete(&mut state, id);
        phone.window.model.apply(state.clone());
        // Whatever asks for an element has the tree built.
        assert!(phone.exists("phone-messages"));
    }
    for frame in 0..4 {
        phone.window.pass();
        let now = painted(&mut phone);
        let (_, y) = now.iter().find(|(id, _)| *id == line).expect("in view");
        assert!((y - place).abs() < 1.0, "frame {frame}: {}", y - place);
    }
}

#[test]
fn messages_that_go_over_the_view_move_nothing() {
    let mut phone = read_on(500);
    let first = in_view(&mut phone)[0];
    // Far over it, which was never built, and right over it.
    for id in [120, 200, first - 1, first - 3] {
        holds_still(&mut phone, |state| delete(state, id));
    }
    // With the first of all, which has the day over it.
    holds_still(&mut phone, |state| {
        state.chat.items.insert(0, day("Monday"))
    });
    holds_still(&mut phone, |state| delete(state, 101));
    // The one that the upper edge cuts, and one in the middle: what is under
    // it moves up, what is over it stays.
    let seen = painted(&mut phone);
    holds_still(&mut phone, |state| delete(state, first));
    let (gone, _) = seen[4];
    holds_still(&mut phone, |state| delete(state, gone));
}

#[test]
fn rows_that_were_built_and_left_go_with_the_height_they_had() {
    let mut phone = read_on(500);
    phone.scroll(MIDDLE, -100_000.0);
    phone.scroll(MIDDLE, 9000.0);
    for id in [101, 105, 110] {
        holds_still(&mut phone, |state| delete(state, id));
    }
}

#[test]
fn lines_between_the_messages_that_come_and_go_move_nothing() {
    let mut phone = read_on(500);
    // Midnight, and where the user had read to: over the view.
    holds_still(&mut phone, |state| {
        state.chat.items.insert(300, day("Today"))
    });
    holds_still(&mut phone, |state| {
        state.chat.items[300] = day("Yesterday");
        state.chat.items.insert(301, ChatItem::NewMessages);
    });
    holds_still(&mut phone, |state| {
        state.chat.items.remove(301);
    });
}

#[test]
fn older_messages_move_nothing_whatever_was_never_built() {
    let mut phone = read_on(500);
    phone.scroll(MIDDLE, -100_000.0);
    // The end of the chat goes, as the core has no place for it.
    let older = |state: &mut ShellState| {
        state.chat.items.truncate(350);
        state.chat.items.splice(0..0, items(51, 100));
        state.chat.has_newer = true;
        for id in (55..=100).step_by(5) {
            let entry = state.chat.message_mut(MessageId(id)).unwrap();
            entry.attachments.push(image(id));
        }
    };
    holds_still(&mut phone, older);
}

#[test]
fn older_messages_that_come_late_move_nothing_either() {
    let mut phone = read_on(500);
    phone.scroll(MIDDLE, -100_000.0);
    // The user asked for them and went down again.
    phone.scroll(MIDDLE, 2500.0);
    holds_still(&mut phone, |state| {
        state.chat.items.truncate(350);
        state.chat.items.splice(0..0, items(51, 100));
        (state.chat.has_older, state.chat.has_newer) = (false, true);
    });
}

#[test]
fn a_list_at_its_end_stays_there_whatever_goes_over_it() {
    let mut state = messages(101, 500);
    state.chat.has_older = true;
    let mut phone = open(state);
    for id in [101, 300, 490] {
        holds_still(&mut phone, |state| delete(state, id));
    }
    // The last one itself.
    phone.change(|state| delete(state, 500));
    let last = painted(&mut phone).last().unwrap().0;
    assert_eq!(last, 499);
    let end = over_the_end(&mut phone, 499);
    assert!(end.abs() < 1.0, "{end}");
}

#[test]
fn a_led_to_message_is_in_view_at_once() {
    let mut phone = read_on(500);
    shows_in_every_frame(&mut phone, &[80], |state| {
        state.chat.items = items(60, 109);
        state.chat.has_newer = true;
        state.chat.highlighted = Some(MessageId(80));
    });
}

#[test]
fn what_is_left_of_a_chat_is_shown_at_once() {
    let mut phone = read_on(500);
    // All that is in view goes: what is over it takes the place.
    let seen: Vec<u64> = painted(&mut phone).iter().map(|(id, _)| *id).collect();
    let (first, last) = (seen[0] - 1, *seen.last().unwrap() + 1);
    shows_in_every_frame(&mut phone, &[first], |state| {
        for id in first + 1..last {
            delete(state, id);
        }
    });
    // Then all but three, which do not fill the view and stand at its end.
    shows_in_every_frame(&mut phone, &[102, 103, 104], |state| {
        state.chat.items = items(102, 104);
    });
    assert!(over_the_end(&mut phone, 104).abs() < 1.0);
    // The last one, and nothing: older ones may be there still.
    shows_in_every_frame(&mut phone, &[103], |state| {
        state.chat.items = items(103, 103);
    });
    phone.change(|state| state.chat.items.clear());
    assert!(phone.exists("phone-load-older"));
    phone.change(|state| state.chat.has_older = false);
    assert!(phone.exists("phone-chat-empty"));
    shows_in_every_frame(&mut phone, &[501], |state| {
        state.chat.items.push(message(501).into());
    });
    assert!(over_the_end(&mut phone, 501).abs() < 1.0);
}

#[test]
fn a_finger_that_goes_on_is_not_taken_back() {
    let mut phone = read_on(500);
    let (line, place) = painted(&mut phone)[1];
    phone.begin(|state| {
        state.chat.items.remove(0);
        state.chat.items.push(message(501).into());
    });
    phone.scroll(MIDDLE, -40.0);
    let now = painted(&mut phone);
    let (_, y) = now.iter().find(|(id, _)| *id == line).expect("in view");
    assert!((y - place - 40.0).abs() < 1.0, "{} of 40", y - place);
}

#[test]
fn a_finger_that_leaves_the_end_is_not_taken_back_by_what_comes_in_that_frame() {
    let mut phone = open(messages(101, 500));
    let (line, place) = painted(&mut phone)[1];
    // It moves the list, and the message is there before the next layout.
    let tree = &mut phone.window.tree;
    tree.scroll(MIDDLE.0, MIDDLE.1, 0.0, 60.0, ScrollPhase::Scroll);
    phone.begin(|state| state.chat.items.push(message(501).into()));
    phone.settle();
    let now = painted(&mut phone);
    let (_, y) = now.iter().find(|(id, _)| *id == line).expect("in view");
    assert!((y - place - 60.0).abs() < 1.0, "{} of 60", y - place);
    assert!(phone.exists("phone-news"));
}
