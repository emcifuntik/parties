//! The list of a chat with the lines the party writes itself: it says every
//! join in one channel, where many of them follow each other.

mod common;

use common::{
    phone::Phone,
    phone_chat::{chat_of, holds_still, items, join, message, open, painted},
};
use parties_ui::{
    Command,
    model::{ChatItem, ShellState},
};

const MIDDLE: (f32, f32) = (195.0, 400.0);

fn joins(first: u64, last: u64) -> Vec<ChatItem> {
    (first..=last).map(join).collect()
}

fn last(phone: &mut Phone) -> u64 {
    painted(phone).last().expect("something is in view").0
}

fn with_older(items: Vec<ChatItem>) -> ShellState {
    let mut state = chat_of(items);
    state.chat.has_older = true;
    state
}

#[test]
fn a_part_of_only_joins_is_scrolled_to_its_older_messages() {
    let mut phone = open(with_older(joins(51, 100)));
    assert_eq!(last(&mut phone), 100);
    let mut place = painted(&mut phone)[5];
    for by in [30.0, 300.0] {
        phone.scroll(MIDDLE, -by);
        let now = painted(&mut phone);
        let line = now.iter().find(|(number, _)| *number == place.0);
        let moved = line.expect("still in view").1 - place.1;
        assert!((moved - by).abs() < 1.0, "{moved} of {by}");
        place = now[0];
    }
    phone.scroll(MIDDLE, -50_000.0);
    assert_eq!(painted(&mut phone)[0].0, 51);
    phone.sent();
    phone.press("phone-load-older");
    assert_eq!(phone.sent(), [Command::LoadOlderMessages]);
}

#[test]
fn older_joins_come_over_what_is_in_view() {
    // Joins, under them so many messages, and older joins over all of them.
    for messages in [0, 1, 20, 35] {
        let mut chat = joins(51, 100 - messages);
        chat.extend(items(101 - messages, 100));
        let mut phone = open(with_older(chat));
        phone.scroll(MIDDLE, -50_000.0);
        assert_eq!(painted(&mut phone)[0].0, 51, "{messages} messages");
        holds_still(&mut phone, |state| {
            state.chat.items.splice(0..0, joins(1, 50));
            state.chat.has_older = false;
        });
        assert!(!phone.exists("phone-news"), "{messages} messages");
    }
}

#[test]
fn a_join_is_no_news_and_leaves_the_list_at_its_end() {
    for has_older in [true, false] {
        let mut state = chat_of(joins(51, 100));
        state.chat.has_older = has_older;
        let mut phone = open(state);
        phone.change(|state| state.chat.items.push(join(101)));
        assert_eq!(last(&mut phone), 101, "it was at its end");

        // A little over its end, and farther.
        phone.scroll(MIDDLE, -30.0);
        holds_still(&mut phone, |state| state.chat.items.push(join(102)));
        phone.scroll(MIDDLE, -300.0);
        holds_still(&mut phone, |state| state.chat.items.push(join(103)));
        assert!(!phone.exists("phone-news"), "nobody wrote");
        // Somebody did, under the joins.
        holds_still(&mut phone, |state| {
            state.chat.items.push(message(104).into())
        });
        assert!(phone.exists("phone-news"));
        phone.scroll(MIDDLE, 50_000.0);
        assert_eq!(last(&mut phone), 104);
        assert!(!phone.exists("phone-news"));
    }
}

#[test]
fn a_part_of_one_join_grows_from_its_end() {
    let mut phone = open(with_older(vec![join(100)]));
    phone.change(|state| state.chat.items.push(join(101)));
    assert_eq!(last(&mut phone), 101);
    phone.change(|state| {
        state.chat.items.splice(0..0, joins(50, 99));
    });
    assert_eq!(last(&mut phone), 101);
    // And becomes one of nothing at all, and of one again.
    phone.change(|state| state.chat.items.clear());
    assert!(phone.exists("phone-load-older"));
    phone.change(|state| state.chat.items.push(join(102)));
    assert_eq!(last(&mut phone), 102);
}
