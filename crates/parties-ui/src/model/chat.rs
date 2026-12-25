//! The chat panel's data: messages, attachments, reactions, system lines.

use super::{Avatar, ChannelId, FileKind, MessageId, Picture, PictureViewer, UserId};
use crate::msg;

#[derive(Clone, Debug, PartialEq)]
pub struct Chat {
    pub channel: ChannelId,
    pub name: String,
    pub topic: String,
    pub items: Vec<ChatItem>,
    /// The first messages are on their way, and [`items`](Self::items) says
    /// nothing yet: without this it would read as a channel nobody wrote in.
    pub loading: bool,
    /// The user may write here, as far as this device knows: the party
    /// decides when the message arrives.
    pub may_write: bool,
    /// There are messages before the first one listed.
    pub has_older: bool,
    /// There are messages after the last one the party has listed here: this
    /// is an older part of the chat, and what comes is not added to it.
    pub has_newer: bool,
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
    /// Whether files the user chose are not here yet. They come to
    /// [`uploads`](Self::uploads) once they are.
    pub files_coming: FilesComing,
    /// The list that hangs from the header, if one is open: the pinned
    /// messages, or the search.
    pub drawer: Option<ChatDrawer>,
    /// The message a list of the header led to. It is lit in the chat.
    pub highlighted: Option<MessageId>,
    /// The picture whose menu is open, by the id of its attachment: the
    /// one in the viewer while that is open, otherwise the one of a
    /// message. Never together with another menu.
    pub picture_menu: Option<u64>,
    /// The picture of a message that is looked at at its full size.
    pub viewer: Option<PictureViewer>,
}

/// Whether files the user chose are on their way to a message, seen from one
/// chat. A phone gets them one after another, some from far away. One choice is
/// open at a time, so meanwhile nothing more is attached in any chat.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FilesComing {
    #[default]
    No,
    /// They were chosen for a message of this chat.
    Here,
    /// They were chosen for one of another chat, or of another party.
    Elsewhere,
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
            loading: false,
            may_write: true,
            has_older: false,
            has_newer: false,
            replying: None,
            editing: None,
            typing: Vec::new(),
            can_moderate: false,
            menu: None,
            uploads: Vec::new(),
            files_coming: FilesComing::No,
            drawer: None,
            highlighted: None,
            picture_menu: None,
            viewer: None,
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
            [one] => Some(msg::chat_typing_one(one)),
            [one, other] => Some(msg::chat_typing_two(one, other)),
            _ => Some(msg::chat_typing_many().to_owned()),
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
    /// Who wrote it, whatever name they go by now.
    pub author_id: UserId,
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
    /// Why the party did not take it, in a sentence, while it is
    /// [`Delivery::Failed`]: "You are sending too fast. Try again in 3
    /// seconds." Empty otherwise.
    pub failure: String,
    /// It mentions the user: by name, through a role, or as everyone. The
    /// list marks such a message.
    pub mentions_me: bool,
}

/// The message a reply answers, shown as one line above it.
#[derive(Clone, Debug, PartialEq)]
pub struct ReplyReference {
    /// The message it answers. `None` once that one was deleted.
    pub message: Option<MessageId>,
    pub author: String,
    pub avatar: Avatar,
    pub excerpt: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Attachment {
    /// A file that is a picture, shown as one where its message is.
    Image {
        /// What a download of it is asked for by.
        id: u64,
        name: String,
        size: String,
        /// The picture, once it is there: a small copy made for the
        /// message, never the file itself. Until then the frame is empty.
        picture: Option<Picture>,
        /// How far saving the file to this device got.
        download: Transfer,
    },
    File {
        /// What a download of it is asked for by.
        id: u64,
        name: String,
        size: String,
        /// How far saving it to this device got.
        download: Transfer,
        /// What the file is, for the sign beside its name.
        kind: FileKind,
        /// It is an image the window shows where its message is once the
        /// user asks for it ([`Command::ShowImage`](crate::Command)): the
        /// card has the action that does. Images are not shown by
        /// themselves then.
        can_show: bool,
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
#[derive(Clone, Debug, PartialEq)]
pub struct Upload {
    pub id: u64,
    pub name: String,
    /// "1.2 MB".
    pub size: String,
    /// How far the party has it. A message goes out once all of its files
    /// are there.
    pub state: Transfer,
    /// What the file is, for the sign beside its name.
    pub kind: FileKind,
    /// An image: a small copy of it, once one was made of the file on this
    /// device. It stands in the place of the sign.
    pub picture: Option<Picture>,
}

impl Upload {
    /// A file of that name, with the sign its name gives it and no
    /// picture.
    pub fn named(id: u64, name: &str, size: &str, state: Transfer) -> Self {
        Self {
            id,
            name: name.to_owned(),
            size: size.to_owned(),
            state,
            kind: FileKind::of(name, ""),
            picture: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Reaction {
    /// The emoji it is: any one emoji.
    pub emoji: String,
    pub count: u32,
    /// The user reacted with it.
    pub mine: bool,
}

impl Reaction {
    /// The two reactions the menu of a message offers without the picker.
    pub const THUMBS_UP: &'static str = "\u{1f44d}";
    pub const FIRE: &'static str = "\u{1f525}";
}

/// A line the party wrote itself, such as "Nadia joined with a join code
/// from Sara".
#[derive(Clone, Debug, PartialEq)]
pub struct SystemLine {
    /// The party numbers its lines and the messages in one row.
    pub id: MessageId,
    /// The sentence in pieces, which carry the spaces between them.
    pub parts: Vec<SystemPart>,
    pub time: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum SystemPart {
    /// A name, drawn stronger.
    Name(String),
    Text(String),
}
