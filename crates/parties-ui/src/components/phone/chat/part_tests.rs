//! What a list is told of a change of its chat.

use super::*;
use crate::model::{Avatar, SystemLine, UserId};

/// What the core numbers an own message by that the party has not taken.
const LOCAL: u64 = 1 << 63;

fn message(id: u64) -> Message {
    Message {
        id: MessageId(id),
        author_id: UserId(2),
        author: "Oleg".to_owned(),
        avatar: Avatar::monogram("O"),
        time: "18:41".to_owned(),
        text: String::new(),
        reply_to: None,
        attachments: Vec::new(),
        reactions: Vec::new(),
        mine: false,
        edited: false,
        pinned: false,
        delivery: Delivery::Sent,
        failure: String::new(),
        mentions_me: false,
    }
}

fn own(id: u64, delivery: Delivery) -> Message {
    Message {
        mine: true,
        delivery,
        ..message(id)
    }
}

fn part(messages: impl IntoIterator<Item = Message>) -> Part {
    Part::of(Listed {
        items: messages.into_iter().map(ChatItem::from).collect(),
        has_older: false,
        has_newer: false,
        is_loading: false,
        highlighted: None,
    })
}

fn of(ids: impl IntoIterator<Item = u64>) -> Part {
    part(ids.into_iter().map(message))
}

fn with(ids: impl IntoIterator<Item = u64>, own: impl IntoIterator<Item = Message>) -> Part {
    part(ids.into_iter().map(message).chain(own))
}

fn newer(ids: impl IntoIterator<Item = u64>, is_own: bool) -> Change {
    Change::Newer {
        messages: ids.into_iter().map(MessageId).collect(),
        is_own,
    }
}

#[test]
fn a_change_of_a_chat_is_told_from_its_messages() {
    let before = of(10..15);
    let to = |now: Part| Change::of(&before, &now);
    assert_eq!(to(of(10..15)), Change::None);
    assert_eq!(to(of(8..15)), Change::None, "older ones");
    assert_eq!(to(of(10..17)), newer(15..17, false));
    assert_eq!(to(of(30..33)), Change::Another);
    assert_eq!(to(of([])), Change::Another);
    // Deleted ones are neither, wherever they were.
    assert_eq!(to(of(10..14)), Change::None);
    assert_eq!(to(of(11..15)), Change::None);
    // A long chat lets its end go while older ones come, and its first ones
    // while new ones do.
    assert_eq!(to(of(7..13)), Change::None);
    assert_eq!(to(of(7..17)), newer(15..17, false));
    assert_eq!(to(of(12..17)), newer(15..17, false));
    assert_eq!(to(of([10, 11, 12, 15])), newer([15], false));
}

#[test]
fn an_own_message_is_new_once() {
    let written = |delivery| with(10..15, [own(LOCAL, delivery)]);
    let (sending, failed) = (written(Delivery::Sending), written(Delivery::Failed));
    assert_eq!(Change::of(&of(10..15), &sending), newer([LOCAL], true));
    assert_eq!(Change::of(&sending, &failed), Change::None);
    assert_eq!(Change::of(&failed, &sending), Change::None);
    // The party has it, under its own number.
    let taken = with(10..15, [own(15, Delivery::Sent)]);
    assert_eq!(Change::of(&sending, &taken), Change::None);
    // The one of somebody else that came with the answer is new.
    let both = part((10..16).map(message).chain([own(16, Delivery::Sent)]));
    assert_eq!(Change::of(&sending, &both), newer([15], false));
    // One that was written on another device is new, and own.
    assert_eq!(Change::of(&of(10..15), &taken), newer([15], true));
    let more = with(
        10..15,
        [own(15, Delivery::Sent), own(LOCAL, Delivery::Sending)],
    );
    assert_eq!(Change::of(&sending, &more), newer([15], true));
}

#[test]
fn an_own_message_that_waits_does_not_hide_what_comes_over_it() {
    for delivery in [Delivery::Sending, Delivery::Failed] {
        let waiting = |last| with(10..last, [own(LOCAL, delivery)]);
        let change = Change::of(&waiting(15), &waiting(17));
        assert_eq!(change, newer(15..17, false), "{delivery:?}");
        let first = Change::of(&waiting(10), &waiting(11));
        assert_eq!(first, newer([10], false), "{delivery:?}, the first");
    }
}

#[test]
fn only_the_first_message_of_a_whole_chat_is_a_new_one() {
    let nothing = |change: fn(&mut Listed)| {
        let mut chat = Listed {
            items: Vec::new(),
            has_older: false,
            has_newer: false,
            is_loading: false,
            highlighted: None,
        };
        change(&mut chat);
        Part::of(chat)
    };
    let now = of([1]);
    assert_eq!(Change::of(&nothing(|_| ()), &now), newer([1], false));
    let partial: [fn(&mut Listed); 3] = [
        |chat| chat.is_loading = true,
        |chat| chat.has_older = true,
        |chat| chat.has_newer = true,
    ];
    for change in partial {
        assert_eq!(Change::of(&nothing(change), &now), Change::Another);
    }
    assert_eq!(Change::of(&Part::none(), &now), Change::Another);
}

#[test]
fn an_older_part_gets_no_new_messages() {
    let older = |ids| Part {
        has_newer: true,
        ..of(ids)
    };
    // More of it, and then the end of the chat, which overlaps with it.
    assert_eq!(Change::of(&older(10..15), &older(10..20)), Change::None);
    assert_eq!(Change::of(&older(10..15), &of(10..20)), Change::Another);
    let mut writes = with(10..15, [own(LOCAL, Delivery::Sending)]);
    writes.has_newer = true;
    assert_eq!(
        Change::of(&older(10..15), &writes),
        newer([LOCAL], true),
        "the user wrote"
    );
}

#[test]
fn what_the_party_says_itself_is_known_and_no_news() {
    let line = |id| {
        ChatItem::System(SystemLine {
            id: MessageId(id),
            parts: Vec::new(),
            time: String::new(),
        })
    };
    for has_older in [true, false] {
        let part = |items: Vec<ChatItem>| {
            Part::of(Listed {
                items,
                has_older,
                has_newer: false,
                is_loading: false,
                highlighted: None,
            })
        };
        let lines = |ids: std::ops::Range<u64>| part(ids.map(line).collect());
        let written = |ids: std::ops::Range<u64>, id| {
            let written = ChatItem::from(message(id));
            part(ids.map(line).chain([written]).collect())
        };
        let before = lines(10..15);
        let to = |now: Part| Change::of(&before, &now);
        assert_eq!(to(lines(10..15)), Change::None, "nothing changed");
        assert_eq!(to(lines(10..16)), Change::None, "one more");
        assert_eq!(to(lines(5..15)), Change::None, "older ones");
        assert_eq!(to(lines(30..35)), Change::Another);
        assert_eq!(to(written(10..16, 16)), newer([16], false));
        assert_eq!(Change::of(&lines(0..0), &lines(0..0)), Change::None);
    }
}

#[test]
fn a_line_keeps_its_name_while_messages_come() {
    let day = |name: &str| ChatItem::DayDivider(name.to_owned());
    let days = vec![day("Monday"), day("Tuesday"), ChatItem::NewMessages];
    let lines = lines(days, true, None);
    let names: Vec<_> = lines.iter().map(|line| line.key.as_str()).collect();
    assert_eq!(names, ["top", "start-1", "start-2", "start-3"]);
}
