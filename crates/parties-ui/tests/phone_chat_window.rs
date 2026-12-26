//! The list of a chat against what the core does to its messages: it holds
//! a bounded part of the chat, which older ones push the newest out of, and
//! own messages go under a number of their own until the party has them.

mod common;

use common::{
    phone::Phone,
    phone_chat::{image, in_view, items, message, messages, open, over_the_end},
};
use lurq::layout::quad::QuadContent;
use parties_ui::{
    Command,
    fixtures::CHANNEL_CLIPS,
    model::{ChatItem, Delivery, Message, MessageId, ShellState},
};

const MIDDLE: (f32, f32) = (195.0, 400.0);

/// What the core numbers an own message by that the party has not taken: it
/// is higher than every number of the party.
const LOCAL: u64 = 1 << 63;

fn mine(id: u64, delivery: Delivery) -> Message {
    Message {
        mine: true,
        delivery,
        ..message(id)
    }
}

fn top_of(phone: &mut Phone, id: u64) -> f32 {
    phone.bounds(&format!("message-{id}")).1
}

fn is_at_end(phone: &mut Phone, id: u64) -> bool {
    over_the_end(phone, id).abs() < 1.0
}

/// How far below its place the text of the message is painted: one that
/// comes in rises into it.
fn below_its_place(phone: &mut Phone, id: u64) -> f32 {
    let place = phone.bounds(&format!("message-{id}-text")).1;
    let words = format!("This is message {id}.");
    let quads = phone.window.tree.painted_quads();
    let painted = quads.iter().find(
        |quad| matches!(&quad.content, QuadContent::Text { text, .. } if text.starts_with(&words)),
    );
    painted.expect("it is in view").y - place
}

/// The core has these messages before the first, some with an image: they
/// are higher than the list guesses. It lets as many go at the end.
fn older_for_newest(state: &mut ShellState, first: u64, last: u64) {
    let kept = state.chat.items.len() - usize::try_from(last - first + 1).unwrap();
    state.chat.items.truncate(kept);
    state.chat.items.splice(0..0, items(first, last));
    state.chat.has_older = first > 1;
    state.chat.has_newer = true;
    for id in (first..=last).step_by(4) {
        let entry = state.chat.message_mut(MessageId(id)).unwrap();
        entry.attachments.push(image(id));
    }
}

#[test]
fn older_messages_that_push_the_newest_out_move_nothing() {
    let mut state = messages(301, 700);
    state.chat.has_older = true;
    let mut phone = open(state);
    // Page after page, as somebody reads on upwards.
    for first in [251, 201] {
        phone.scroll(MIDDLE, -50_000.0);
        assert!(phone.exists("phone-load-older"));
        let seen = in_view(&mut phone);
        assert_eq!(seen[0], first + 50);
        let before = top_of(&mut phone, first + 51);
        phone.begin(|state| older_for_newest(state, first, first + 49));
        // At once, in the frames that follow, and in the end.
        for frame in 0..6 {
            let moved = top_of(&mut phone, first + 51) - before;
            assert!(moved.abs() < 1.0, "from {first}, frame {frame}: {moved}");
            phone.window.pass();
        }
        phone.settle();
        let moved = top_of(&mut phone, first + 51) - before;
        assert!(moved.abs() < 1.0, "from {first}: {moved}");
        assert!(!phone.exists("phone-news"), "an old one is nothing new");
    }
    // The newest are gone, from the list as well.
    phone.scroll(MIDDLE, 100_000.0);
    assert!(is_at_end(&mut phone, 600));
}

#[test]
fn older_and_new_messages_at_once_move_nothing_and_are_told_apart() {
    let mut state = messages(301, 400);
    state.chat.has_older = true;
    let mut phone = open(state);
    phone.scroll(MIDDLE, -50_000.0);
    let before = top_of(&mut phone, 303);
    let both = |state: &mut ShellState| {
        state.chat.items.splice(0..0, items(251, 300));
        state.chat.items.push(message(401).into());
    };
    phone.begin(both);
    assert!((top_of(&mut phone, 303) - before).abs() < 1.0, "at once");
    phone.settle();
    assert!((top_of(&mut phone, 303) - before).abs() < 1.0, "in the end");
    assert!(phone.exists("phone-news"));
}

#[test]
fn an_older_part_of_the_chat_has_the_way_to_the_newest_at_its_end_too() {
    let mut phone = open(messages(200, 260));
    assert!(!phone.exists("phone-to-newest"));
    // An answer led to a message far up: another part takes the place.
    phone.change(|state| {
        state.chat.items = items(20, 69);
        (state.chat.has_older, state.chat.has_newer) = (true, true);
    });
    phone.scroll(MIDDLE, 50_000.0);
    assert!(is_at_end(&mut phone, 69));
    assert!(
        phone.exists("phone-to-newest"),
        "nothing says there is more"
    );
    phone.sent();
    phone.press("phone-to-newest");
    assert_eq!(phone.sent(), [Command::SelectChannel(CHANNEL_CLIPS)]);

    // The core answers with the end of the chat.
    phone.change(|state| {
        state.chat.items = items(211, 260);
        state.chat.has_newer = false;
    });
    assert!(is_at_end(&mut phone, 260));
    assert!(!phone.exists("phone-to-newest"));
}

#[test]
fn a_message_that_leads_over_the_first_brings_in_the_part_around_it() {
    // The part overlaps with the one that was there: the core changes to it
    // all the same, and lets the newest go.
    let mut state = messages(351, 400);
    state.chat.has_older = true;
    let mut phone = open(state);
    phone.change(|state| {
        state.chat.items = items(315, 364);
        state.chat.has_newer = true;
        state.chat.highlighted = Some(MessageId(330));
    });
    let seen = in_view(&mut phone);
    assert!(seen.contains(&330), "{seen:?}");
    phone.scroll(MIDDLE, 50_000.0);
    assert!(is_at_end(&mut phone, 364));
}

#[test]
fn the_answer_to_an_own_message_does_not_lead_to_the_end_again() {
    let mut phone = open(messages(1, 100));
    phone.change(|state| {
        state
            .chat
            .items
            .push(mine(LOCAL + 1, Delivery::Sending).into())
    });
    assert!(is_at_end(&mut phone, LOCAL + 1), "it was sent");
    phone.scroll(MIDDLE, -900.0);
    let first = in_view(&mut phone)[1];
    let before = top_of(&mut phone, first);
    phone.change(|state| {
        state.chat.items.pop();
        state.chat.items.push(mine(101, Delivery::Sent).into());
    });
    assert!((top_of(&mut phone, first) - before).abs() < 1.0, "it moved");
    assert!(!phone.exists("phone-news"), "it is the user's own");
    // One that the user wrote elsewhere is not the answer to anything.
    phone.change(|state| state.chat.items.push(mine(102, Delivery::Sent).into()));
    assert!(is_at_end(&mut phone, 102));
}

#[test]
fn an_own_message_comes_in_once_and_what_a_chat_opens_with_does_not() {
    let mut phone = Phone::new(messages(1, 100));
    phone.press("phone-tab-chat");
    phone.with_motion();
    phone
        .window
        .click(&format!("phone-chat-{}", CHANNEL_CLIPS.0));
    phone.window.pass();
    assert_eq!(below_its_place(&mut phone, 100), 0.0, "it was there");
    phone.settle();

    phone.begin(|state| {
        state
            .chat
            .items
            .push(mine(LOCAL + 1, Delivery::Sending).into())
    });
    assert!(below_its_place(&mut phone, LOCAL + 1) > 1.0, "it was sent");
    phone.settle();
    phone.begin(|state| {
        state.chat.items.pop();
        state.chat.items.push(mine(101, Delivery::Sent).into());
    });
    assert_eq!(below_its_place(&mut phone, 101), 0.0, "it came twice");
}

#[test]
fn a_message_over_one_that_was_not_sent_is_new() {
    let mut state = messages(1, 100);
    let failed = mine(LOCAL + 1, Delivery::Failed);
    state.chat.items.push(failed.into());
    let mut phone = open(state);

    // At the end the list stays there, and the message moves in.
    phone.with_motion();
    let rest = below_its_place(&mut phone, 100);
    phone.begin(|state| state.chat.items.insert(100, message(101).into()));
    assert!(below_its_place(&mut phone, 101) > rest + 1.0, "no motion");
    phone.settle();
    assert!((below_its_place(&mut phone, 101) - rest).abs() < 0.1);
    assert!(is_at_end(&mut phone, LOCAL + 1));

    phone.scroll(MIDDLE, -900.0);
    let first = in_view(&mut phone)[1];
    let before = top_of(&mut phone, first);
    phone.change(|state| state.chat.items.insert(101, message(102).into()));
    assert!((top_of(&mut phone, first) - before).abs() < 1.0);
    assert!(phone.exists("phone-news"), "nothing says that it came");
}

#[test]
fn a_part_without_messages_offers_the_older_ones_and_does_not_call_the_chat_empty() {
    let mut state = messages(1, 0);
    state.chat.has_older = true;
    let mut phone = open(state);
    assert!(!phone.exists("phone-chat-empty") && !phone.exists("phone-chat-empty-hint"));
    let (_, y, _, height) = phone.bounds("phone-load-older");
    let (_, top, _, room) = phone.bounds("phone-messages");
    let under = top + room - (y + height);
    assert!((0.0..=12.0).contains(&under), "{under} over the composer");
    phone.sent();
    phone.press("phone-load-older");
    assert_eq!(phone.sent(), [Command::LoadOlderMessages]);

    // They come with the last of them in view, and are nothing new.
    phone.change(|state| state.chat.items = items(1, 50));
    assert!(is_at_end(&mut phone, 50));

    // An older part whose messages went is not the whole chat either.
    phone.change(|state| {
        state.chat.items = Vec::<ChatItem>::new();
        (state.chat.has_older, state.chat.has_newer) = (false, true);
    });
    assert!(!phone.exists("phone-chat-empty"));
    assert!(phone.exists("phone-to-newest"));
    phone.change(|state| state.chat.has_newer = false);
    assert!(phone.exists("phone-chat-empty") && !phone.exists("phone-to-newest"));
}
