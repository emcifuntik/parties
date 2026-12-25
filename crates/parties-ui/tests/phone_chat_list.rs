//! Where the list of a chat stands on the phone: at its end, up in it, with
//! the keyboard up, with older and with new messages, and how much of a long
//! one is built.

mod common;

use common::{
    close,
    looks::{SIZES, has_icon, is_surface, restless, safe_area},
    phone::Phone,
    phone_chat::{
        built, enter, image, in_view, items, keyboard, message, messages, open, open_at,
        over_the_end,
    },
    room::{lose, watched},
};
use lurq::layout::quad::QuadContent;
use parties_ui::{
    Command,
    components::icon::Icon,
    fixtures::CHANNEL_CLIPS,
    model::{Avatar, ChatItem, Message, MessageId, Reaction, ReplyReference},
    theme::Tokens,
};

const MIDDLE: (f32, f32) = (195.0, 400.0);

/// Has the core answer with these messages before the first, a few of them
/// with an image: the list guesses the height of what it did not build, and
/// those are much higher. How far `seen` moves, at once and in the end.
fn older(phone: &mut Phone, (first, last): (u64, u64), seen: u64) -> [f32; 2] {
    let before = top_of(phone, seen);
    phone.begin(|state| {
        state.chat.items.splice(0..0, items(first, last));
        state.chat.has_older = first > 1;
        for id in (first..=last).step_by(4) {
            let entry = state.chat.message_mut(MessageId(id)).unwrap();
            entry.attachments.push(image(id));
        }
    });
    let at_once = top_of(phone, seen) - before;
    phone.settle();
    [at_once, top_of(phone, seen) - before]
}

fn comes(phone: &mut Phone, entry: Message) {
    phone.change(|state| state.chat.items.push(entry.into()));
}

/// Whether a row is where it was: the toolkit sums the heights of the rows
/// over it, which are no whole pixels.
fn is_there(now: f32, before: f32) -> bool {
    (now - before).abs() < 1.0
}

fn is_at_end(phone: &mut Phone, id: u64) -> bool {
    is_there(over_the_end(phone, id), 0.0)
}

fn top_of(phone: &mut Phone, id: u64) -> f32 {
    phone.bounds(&format!("message-{id}")).1
}

#[test]
fn a_chat_opens_at_its_newest_message_and_builds_only_what_is_near() {
    for size in SIZES {
        let mut phone = open_at(messages(1, 5000), size);
        assert_eq!(in_view(&mut phone).last(), Some(&5000), "{size:?}");
        assert!(is_at_end(&mut phone, 5000), "{size:?}");
        let count = built(&phone).len();
        assert!(count < 60, "{count} of 5000 are built at {size:?}");
        assert!(!phone.exists("phone-to-newest"));
    }
    let mut phone = open(messages(1, 5000));
    phone.scroll(MIDDLE, -20_000.0);
    let seen = in_view(&mut phone);
    assert!(seen.len() > 3 && *seen.last().unwrap() < 4990, "{seen:?}");
    assert!(built(&phone).len() < 60);
    assert_eq!(restless(&mut phone), 0, "a long chat, scrolled");
}

#[test]
fn a_few_messages_stand_at_the_lower_edge() {
    for (count, size) in [(1, SIZES[1]), (2, SIZES[0]), (3, SIZES[2])] {
        let mut phone = open_at(messages(1, count), size);
        assert!(is_at_end(&mut phone, count), "{count} at {size:?}");
        let (x, _, width, _) = phone.bounds("phone-messages");
        let row = phone.bounds("message-1");
        assert_eq!((row.0, row.2), (x + 8.0, width - 16.0));
        comes(&mut phone, message(count + 1));
        assert!(is_at_end(&mut phone, count + 1));
    }
}

#[test]
fn a_new_message_keeps_the_list_at_its_end_only_if_it_was_there() {
    let mut phone = open(messages(1, 100));
    comes(&mut phone, message(101));
    assert!(is_at_end(&mut phone, 101));
    assert!(!phone.exists("phone-to-newest"));

    phone.scroll(MIDDLE, -600.0);
    assert!(phone.exists("phone-to-newest"));
    assert!(!phone.exists("phone-news"), "nothing is new yet");
    let first = in_view(&mut phone)[1];
    let before = top_of(&mut phone, first);
    comes(&mut phone, message(102));
    assert!(
        is_there(top_of(&mut phone, first), before),
        "the list moved"
    );
    assert!(phone.exists("phone-news"));

    // The button leads to the end, and asks for the end of the chat where
    // that is another part of it.
    phone.sent();
    phone.press("phone-to-newest");
    assert!(is_at_end(&mut phone, 102));
    assert_eq!(phone.sent(), [Command::SelectChannel(CHANNEL_CLIPS)]);
    assert!(!phone.exists("phone-to-newest"));
    phone.scroll(MIDDLE, -600.0);
    assert!(!phone.exists("phone-news"), "it was seen");
    // A finger that gets there itself has seen it as well.
    comes(&mut phone, message(103));
    assert!(phone.exists("phone-news"));
    phone.scroll(MIDDLE, 5000.0);
    phone.scroll(MIDDLE, -600.0);
    assert!(phone.exists("phone-to-newest") && !phone.exists("phone-news"));
}

#[test]
fn the_button_to_the_newest_is_a_round_one_in_the_corner() {
    let mut phone = open(messages(1, 100));
    phone.scroll(MIDDLE, -600.0);
    let tokens = Tokens::for_light(phone.window.model.light());
    let panel = phone.bounds("phone-messages");
    let button = phone.bounds("phone-to-newest");
    assert_eq!((button.2, button.3), (44.0, 44.0));
    assert_eq!(button.0 + button.2, panel.0 + panel.2 - 8.0);
    assert_eq!(button.1 + button.3, panel.1 + panel.3 - 8.0);
    let look = tokens.overlay_panel;
    assert!(is_surface(&mut phone, "phone-to-newest", look, 22.0));
    assert!(has_icon(
        &mut phone,
        "phone-to-newest",
        Icon::ArrowDown,
        tokens.text
    ));
    comes(&mut phone, message(101));
    let dot = phone.bounds("phone-news");
    let painted = phone.window.tree.painted_quads();
    assert!(painted.iter().any(|quad| {
        (quad.x, quad.y) == (dot.0, dot.1)
            && matches!(quad.content, QuadContent::Rect { color, .. } if color == tokens.accent)
    }));
}

#[test]
fn an_own_message_leads_to_the_end_from_anywhere() {
    let mut phone = open(messages(1, 100));
    phone.scroll(MIDDLE, -3000.0);
    let mine = Message {
        mine: true,
        ..message(101)
    };
    comes(&mut phone, mine);
    assert!(is_at_end(&mut phone, 101));
}

#[test]
fn older_messages_come_by_the_button_and_move_nothing() {
    let mut state = messages(301, 400);
    state.chat.has_older = true;
    let mut phone = open(state);
    assert!(!phone.exists("phone-load-older"));
    phone.scroll(MIDDLE, -50_000.0);
    let (_, y, _, height) = phone.bounds("phone-load-older");
    let (_, top, ..) = phone.bounds("phone-messages");
    assert_eq!(height, 44.0);
    assert!(
        close(y, top + 12.0),
        "the button is at {y}, the list at {top}"
    );
    phone.slow_core();
    phone.sent();
    phone.press("phone-load-older");
    assert_eq!(phone.sent(), [Command::LoadOlderMessages]);
    let moved = older(&mut phone, (201, 300), 303);
    assert!(moved.iter().all(|by| is_there(*by, 0.0)), "{moved:?}");
    assert!(phone.window.exists("message-300"));
    assert!(!phone.exists("phone-news"), "an old one is nothing new");

    // The last ones take the button with them.
    phone.scroll(MIDDLE, -50_000.0);
    let moved = older(&mut phone, (1, 200), 203);
    assert!(moved.iter().all(|by| is_there(*by, 0.0)), "{moved:?}");
    phone.scroll(MIDDLE, -50_000.0);
    assert!(!phone.exists("phone-load-older"));
    assert_eq!(in_view(&mut phone)[0], 1);
    // The first has its text 12 under the edge, 4 of them in its own ground.
    let (_, top, ..) = phone.bounds("phone-messages");
    assert!(close(top_of(&mut phone, 1), top + 8.0));
}

#[test]
fn a_change_of_a_message_out_of_view_moves_nothing() {
    let mut phone = open(messages(1, 100));
    phone.scroll(MIDDLE, -900.0);
    let seen = in_view(&mut phone)[2];
    let before = top_of(&mut phone, seen);
    phone.change(|state| {
        for id in [2, seen - 20] {
            state.chat.message_mut(MessageId(id)).unwrap().reactions = vec![Reaction {
                emoji: Reaction::FIRE.to_owned(),
                count: 1,
                mine: false,
            }];
        }
    });
    assert!(is_there(top_of(&mut phone, seen), before));
}

#[test]
fn the_newest_message_stays_over_the_composer_while_the_keyboard_comes() {
    for size in SIZES {
        for last in [2, 100] {
            let mut phone = open_at(messages(1, last), size);
            phone.safe_area(keyboard(size));
            let what = format!("{last} messages at {size:?}");
            let over = over_the_end(&mut phone, last);
            assert!(is_there(over, 0.0), "{what}");
            let (_, y, _, height) = phone.bounds("phone-composer");
            let edge = size.1 as f32 - keyboard(size).bottom;
            // The panel ends 8 over the keyboard; the composer is 8 in it.
            let panel = phone.bounds("phone-chat-panel");
            assert!(close(panel.1 + panel.3, edge - 8.0), "{what}");
            assert!(close(y + height, edge - 16.0), "{what}");
            assert_eq!(restless(&mut phone), 0, "{what}, the keyboard up");
            phone.safe_area(safe_area(size));
            assert!(is_at_end(&mut phone, last), "{what}, back");
        }
    }
}

#[test]
fn the_keyboard_leaves_a_list_that_is_not_at_its_end_where_it_is() {
    let mut phone = open(messages(1, 100));
    phone.scroll(MIDDLE, -900.0);
    let first = in_view(&mut phone)[1];
    let before = top_of(&mut phone, first);
    phone.safe_area(keyboard(SIZES[1]));
    assert!(is_there(top_of(&mut phone, first), before));
}

#[test]
fn a_message_that_leads_to_another_brings_it_into_view_each_time() {
    let mut state = messages(1, 100);
    let answer = Message {
        reply_to: Some(ReplyReference {
            message: Some(MessageId(20)),
            author: "Sara".to_owned(),
            avatar: Avatar::monogram("S"),
            excerpt: "Long ago".to_owned(),
        }),
        ..message(101)
    };
    state.chat.items.push(answer.into());
    let mut phone = open(state);
    for _ in 0..2 {
        phone.press("message-101-answers");
        assert!(
            phone
                .sent()
                .contains(&Command::JumpToMessage(MessageId(20)))
        );
        assert!(in_view(&mut phone).contains(&20));
        assert!(phone.window.has_class("message-20", "highlighted"));
        phone.press("phone-to-newest");
        assert!(is_at_end(&mut phone, 101));
    }
}

#[test]
fn the_place_in_a_chat_is_kept_while_another_page_is_in_front() {
    let mut phone = open(messages(1, 100));
    phone.scroll(MIDDLE, -900.0);
    let first = in_view(&mut phone)[1];
    let before = top_of(&mut phone, first);
    phone.press("phone-tab-room");
    phone.press("phone-tab-chat");
    assert!(is_there(top_of(&mut phone, first), before), "another tab");
    phone.press("phone-open-members");
    assert!(phone.back());
    assert!(
        is_there(top_of(&mut phone, first), before),
        "a page over it"
    );
    // Turned to its side and back the text wraps anew: what is in view is
    // the same.
    phone.window.tree.resize(844, 390);
    phone.safe_area(safe_area((844, 390)));
    let turned = in_view(&mut phone);
    assert!(turned[0].abs_diff(first) <= 2, "{first} and {turned:?}");
}

#[test]
fn the_place_and_the_draft_outlast_a_stream_that_fills_the_phone() {
    let mut state = watched();
    (state.draft, state.chat) = ("Half a thought".to_owned(), messages(1, 100).chat);
    let mut phone = open(state);
    phone.scroll(MIDDLE, -900.0);
    let first = in_view(&mut phone)[1];
    let before = top_of(&mut phone, first);
    phone.press("phone-tab-room");
    phone.press("phone-stream-fill");
    assert!(phone.exists("phone-stream-picture"));
    assert!(phone.back());
    phone.press("phone-tab-chat");
    assert!(is_there(top_of(&mut phone, first), before));
    let draft = phone.window.model.draft_signal().get_untracked();
    assert_eq!(draft, "Half a thought");
}

#[test]
fn deleted_messages_leave_the_others_and_the_end_in_place() {
    let mut phone = open(messages(1, 100));
    let delete = |phone: &mut Phone, id: u64| {
        phone.change(|state| {
            let is_it =
                |item: &ChatItem| matches!(item, ChatItem::Message(entry) if entry.id.0 == id);
            state.chat.items.retain(|item| !is_it(item));
        });
    };
    delete(&mut phone, 100);
    assert!(is_at_end(&mut phone, 99));
    delete(&mut phone, 95);
    assert!(is_at_end(&mut phone, 99));
    assert_eq!(restless(&mut phone), 0);
}

#[test]
fn the_messages_of_a_lost_party_scroll_and_are_read() {
    let mut phone = open(messages(1, 100));
    lose(&mut phone);
    assert!(is_at_end(&mut phone, 100), "the panel over them");
    assert!(!phone.window.has_class("phone-page", "dim"));
    phone.scroll(MIDDLE, -900.0);
    assert!(!in_view(&mut phone).contains(&100));
    assert_eq!(restless(&mut phone), 0);
}

#[test]
fn another_channel_has_a_list_of_its_own() {
    let mut phone = open(messages(1, 100));
    phone.scroll(MIDDLE, -900.0);
    phone.press("phone-back");
    enter(&mut phone);
    assert!(is_at_end(&mut phone, 100), "opened anew");
}
