//! The chat panel's data: messages, attachments, reactions, system lines.

use super::{Avatar, ChannelId, MessageId, Picture};

#[derive(Clone, Debug, PartialEq)]
pub struct Chat {
    pub channel: ChannelId,
    pub name: String,
    pub topic: String,
    pub items: Vec<ChatItem>,
    /// There are messages before the first one listed.
    pub has_older: bool,
    /// The message the composer answers, if any.
    pub replying: Option<ReplyDraft>,
    /// The message the composer edits, if any. Its text is the draft.
    pub editing: Option<MessageId>,
    /// Who is typing in the channel right now, the user aside.
    pub typing: Vec<String>,
    /// The user may pin messages here and delete those of others.
    pub can_moderate: bool,
    /// The message whose menu is open. Never together with another menu.
    pub menu: Option<MessageId>,
    /// The files attached to the message being written.
    pub uploads: Vec<Upload>,
    /// The list that hangs from the header, if one is open: the pinned
    /// messages, or the search.
    pub drawer: Option<ChatDrawer>,
    /// The message a list of the header led to. It is lit in the chat.
    pub highlighted: Option<MessageId>,
}

impl Chat {
    /// A chat as it opens: nothing answered, nothing edited, nobody
    /// typing.
    pub fn new(channel: ChannelId, name: &str, topic: &str, items: Vec<ChatItem>) -> Self {
        Self {
            channel,
            name: name.to_owned(),
            topic: topic.to_owned(),
            items,
            has_older: false,
            replying: None,
            editing: None,
            typing: Vec::new(),
            can_moderate: false,
            menu: None,
            uploads: Vec::new(),
            drawer: None,
            highlighted: None,
        }
    }

    /// The most files one message takes.
    pub const MAX_UPLOADS: usize = 10;

    /// Whether what the composer holds can go out: every attached file
    /// has arrived at the party.
    pub fn uploads_ready(&self) -> bool {
        self.uploads
            .iter()
            .all(|upload| upload.state == Transfer::Done)
    }

    pub fn message(&self, id: MessageId) -> Option<&Message> {
        self.items.iter().find_map(|item| match item {
            ChatItem::Message(entry) if entry.id == id => Some(&**entry),
            _ => None,
        })
    }

    pub fn message_mut(&mut self, id: MessageId) -> Option<&mut Message> {
        self.items.iter_mut().find_map(|item| match item {
            ChatItem::Message(entry) if entry.id == id => Some(&mut **entry),
            _ => None,
        })
    }

    /// Who is typing, as the line under the messages says it. `None` when
    /// nobody is.
    pub fn typing_line(&self) -> Option<String> {
        match self.typing.as_slice() {
            [] => None,
            [one] => Some(format!("{one} is typing\u{2026}")),
            [one, other] => Some(format!("{one} and {other} are typing\u{2026}")),
            _ => Some("Several people are typing\u{2026}".to_owned()),
        }
    }

    /// Whether the user may delete the message `id`: their own, or any
    /// where they moderate.
    pub fn can_delete(&self, id: MessageId) -> bool {
        self.message(id)
            .is_some_and(|message| message.mine || self.can_moderate)
    }
}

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

/// The message the composer answers, as the bar above the composer shows
/// it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReplyDraft {
    pub message: MessageId,
    pub author: String,
    /// The start of its text.
    pub excerpt: String,
}

impl ReplyDraft {
    /// The most characters of a message the bar quotes.
    pub const EXCERPT_MAX: usize = 120;

    pub fn of(message: &Message) -> Self {
        Self {
            message: message.id,
            author: message.author.clone(),
            excerpt: message.text.chars().take(Self::EXCERPT_MAX).collect(),
        }
    }
}

/// How far a message of the user got.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Delivery {
    /// The party has it.
    #[default]
    Sent,
    /// On its way.
    Sending,
    /// The party did not take it; the user can try again.
    Failed,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ChatItem {
    /// A rule with the day's name.
    DayDivider(String),
    /// Boxed: a message is several times the size of the other rows.
    Message(Box<Message>),
    System(SystemLine),
    /// The rule above the first unread message.
    NewMessages,
}

impl From<Message> for ChatItem {
    fn from(message: Message) -> Self {
        Self::Message(Box::new(message))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Message {
    pub id: MessageId,
    pub author: String,
    pub avatar: Avatar,
    pub time: String,
    pub text: String,
    pub reply_to: Option<ReplyReference>,
    /// The files that came with it, in the order they were attached.
    pub attachments: Vec<Attachment>,
    pub reactions: Vec<Reaction>,
    /// The user wrote it.
    pub mine: bool,
    /// Its text was changed after it was sent.
    pub edited: bool,
    pub pinned: bool,
    pub delivery: Delivery,
}

/// The message a reply answers, shown as one line above it.
#[derive(Clone, Debug, PartialEq)]
pub struct ReplyReference {
    pub author: String,
    pub avatar: Avatar,
    pub excerpt: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Attachment {
    Image {
        name: String,
        size: String,
        picture: Option<Picture>,
    },
    File {
        /// What a download of it is asked for by.
        id: u64,
        name: String,
        size: String,
        /// How far saving it to this device got.
        download: Transfer,
    },
}

/// How far a file got on its way to the party, or from it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Transfer {
    /// Not asked for.
    #[default]
    Idle,
    /// On its way, this far in percent.
    Running(u8),
    /// All of it arrived.
    Done,
    /// It broke off; it can be asked for again.
    Failed,
}

/// A file attached to the message being written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Upload {
    pub id: u64,
    pub name: String,
    /// "1.2 MB".
    pub size: String,
    /// How far the party has it. A message goes out once all of its files
    /// are there.
    pub state: Transfer,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Reaction {
    pub kind: ReactionKind,
    pub count: u32,
    /// The user reacted with it.
    pub mine: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReactionKind {
    ThumbsUp,
    Fire,
}

/// A line the party wrote itself, such as "Nadia joined with a join code
/// from Sara".
#[derive(Clone, Debug, PartialEq)]
pub struct SystemLine {
    pub parts: Vec<SystemPart>,
    pub time: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum SystemPart {
    /// A name, drawn stronger.
    Name(String),
    Text(String),
}
