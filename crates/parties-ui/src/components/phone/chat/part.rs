//! The part of a chat that a list draws, and what it became since it was
//! drawn last.
//!
//! The core holds a bounded part of a chat. It adds what comes at its end,
//! puts older messages before the first and may let the newest go for them,
//! and changes to another part altogether. Own messages stand after all of
//! the party under a number of their own, and get another once the party has
//! them.

use std::{collections::HashSet, sync::Arc};

use super::message::Line;
use crate::model::{ChatItem, Delivery, Message, MessageId};

/// One line with what tells it from the others.
#[derive(Clone)]
pub(super) struct Item {
    pub(super) key: String,
    pub(super) line: Line,
}

/// Two items are the same when they are the same line, whatever it says by
/// now. The list forgets the height of an item that is not, and a line out
/// of view that a reaction or a picture came to would move all that is in
/// view by the difference to a guess. It builds a line from what it says now
/// either way, and measures those it builds.
impl PartialEq for Item {
    fn eq(&self, other: &Self) -> bool {
        self.key == other.key
    }
}

impl Item {
    /// The number the party gave the line. What is drawn between those with
    /// one has none.
    pub(super) fn id(&self) -> Option<MessageId> {
        match &self.line {
            Line::Message(entry, _) => Some(entry.id),
            Line::System(line) => Some(line.id),
            _ => None,
        }
    }

    /// The party has it: it is no own message that is still to be taken.
    fn is_delivered(&self) -> bool {
        match &self.line {
            Line::Message(entry, _) => entry.delivery == Delivery::Sent,
            line => matches!(line, Line::System(_)),
        }
    }

    fn message(&self) -> Option<&Message> {
        match &self.line {
            Line::Message(entry, _) => Some(entry),
            _ => None,
        }
    }
}

pub(super) fn key_of(message: MessageId) -> String {
    format!("message-{}", message.0)
}

/// The lines of a chat. A day or the rule over what is new is known by the
/// line of the party over it, so that it stays the same while others come.
fn lines(chat: Vec<ChatItem>, has_older: bool, lit: Option<MessageId>) -> Vec<Item> {
    let mut after = "start".to_owned();
    let mut since = 0;
    let top = Item {
        key: "top".to_owned(),
        line: if has_older { Line::Older } else { Line::Top },
    };
    let lines = chat.into_iter().map(|item| {
        let (id, line) = match item {
            ChatItem::Message(entry) => {
                let is_lit = lit == Some(entry.id);
                (Some(entry.id), Line::Message(Arc::from(entry), is_lit))
            }
            ChatItem::System(line) => (Some(line.id), Line::System(line)),
            ChatItem::DayDivider(day) => (None, Line::Day(day)),
            ChatItem::NewMessages => (None, Line::New),
        };
        let key = if let Some(id) = id {
            (after, since) = (key_of(id), 0);
            after.clone()
        } else {
            since += 1;
            format!("{after}-{since}")
        };
        Item { key, line }
    });
    std::iter::once(top).chain(lines).collect()
}

/// What of the chat the list draws.
pub(super) struct Listed {
    pub(super) items: Vec<ChatItem>,
    pub(super) has_older: bool,
    pub(super) has_newer: bool,
    pub(super) is_loading: bool,
    pub(super) highlighted: Option<MessageId>,
}

/// The lines of a list, and what is known of the chat around them.
#[derive(Clone)]
pub(super) struct Part {
    pub(super) items: Arc<Vec<Item>>,
    has_newer: bool,
    /// All the chat has is here.
    is_whole: bool,
}

impl Part {
    /// What a list shows that was never drawn: nobody knows of what.
    pub(super) fn none() -> Self {
        Self {
            items: Arc::default(),
            has_newer: false,
            is_whole: false,
        }
    }

    pub(super) fn of(chat: Listed) -> Self {
        Self {
            has_newer: chat.has_newer,
            is_whole: !chat.has_older && !chat.has_newer && !chat.is_loading,
            items: Arc::new(lines(chat.items, chat.has_older, chat.highlighted)),
        }
    }

    fn messages(&self) -> impl Iterator<Item = &Message> {
        self.items.iter().filter_map(Item::message)
    }

    /// The lines the party has.
    fn delivered(&self) -> Vec<&Item> {
        let lines = self.items.iter();
        lines.filter(|item| item.is_delivered()).collect()
    }
}

/// What a part became since it was drawn last.
#[derive(Debug, PartialEq)]
pub(super) enum Change {
    /// Nothing that is new to the user. Lines may have changed or gone, own
    /// messages have been taken by the party, older ones have come, and what
    /// the party says itself.
    None,
    /// These messages came after the last line that the party had. `is_own`
    /// says that the user wrote one of them.
    Newer {
        messages: Vec<MessageId>,
        is_own: bool,
    },
    /// It is another part of the chat, or its first.
    Another,
}

impl Change {
    pub(super) fn of(before: &Part, now: &Part) -> Self {
        // The core adds nothing that comes to an older part: it changes to
        // the end of the chat as a whole.
        if before.has_newer && !now.has_newer {
            return Self::Another;
        }
        let known: HashSet<_> = before.items.iter().filter_map(Item::id).collect();
        let is_known = |item: &&Item| item.id().is_some_and(|id| known.contains(&id));
        let delivered = now.delivered();
        let last = delivered.iter().rposition(is_known);
        let had = before.delivered();
        let came = match last {
            // What an older part grew by at its end was there before.
            Some(_) if before.has_newer => &[],
            Some(last) => &delivered[last + 1..],
            None if had.is_empty() && before.is_whole => &delivered[..],
            None if had.is_empty() && delivered.is_empty() => &[],
            None => return Self::Another,
        };
        let here: HashSet<_> = now.items.iter().filter_map(Item::id).collect();
        let is_unsent = |entry: &&Message| entry.delivery != Delivery::Sent;
        // Each own message that is gone from those on their way may be one
        // that the party has now, under its own number.
        let mut taken = before
            .messages()
            .filter(is_unsent)
            .filter(|entry| !here.contains(&entry.id))
            .count();
        let mut messages: Vec<_> = came.iter().filter_map(|item| item.message()).collect();
        messages.retain(|entry| {
            let is_answer = entry.mine && taken > 0;
            taken -= usize::from(is_answer);
            !is_answer
        });
        let is_sent_now = |entry: &&Message| is_unsent(entry) && !known.contains(&entry.id);
        messages.extend(now.messages().filter(is_sent_now));
        if messages.is_empty() {
            return Self::None;
        }
        Self::Newer {
            is_own: messages.iter().any(|entry| entry.mine),
            messages: messages.into_iter().map(|entry| entry.id).collect(),
        }
    }
}

#[cfg(test)]
#[path = "part_tests.rs"]
mod tests;
