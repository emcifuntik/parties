//! The lists that hang from the header of a chat: the pinned messages and
//! the search.

use super::{Avatar, Message, MessageId, ReplyDraft};

/// A list that hangs from the header of a chat.
#[derive(Clone, Debug, PartialEq)]
pub enum ChatDrawer {
    /// The pinned messages of the channel, newest first.
    Pinned(Vec<MessageSummary>),
    Search(ChatSearch),
}

/// The search of a channel: what was asked, and what was found.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ChatSearch {
    /// The text in the search field.
    pub query: String,
    /// What the last search found, newest first. `None` before the first
    /// search.
    pub results: Option<Vec<MessageSummary>>,
}

/// A message as a list of the header shows it.
#[derive(Clone, Debug, PartialEq)]
pub struct MessageSummary {
    pub message: MessageId,
    pub author: String,
    pub avatar: Avatar,
    pub time: String,
    /// The start of its text.
    pub excerpt: String,
}

impl MessageSummary {
    pub fn of(message: &Message) -> Self {
        Self {
            message: message.id,
            author: message.author.clone(),
            avatar: message.avatar.clone(),
            time: message.time.clone(),
            excerpt: message.text.chars().take(ReplyDraft::EXCERPT_MAX).collect(),
        }
    }
}
