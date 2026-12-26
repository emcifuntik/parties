//! What the window asks of the chat of one channel, and what comes back.

use std::path::PathBuf;

use parties_core::{ChatError, ChatMessage, TransferError};
use parties_proto::v2;

use super::{ChatKey, Outcome};
use crate::live::view::Picked;
use crate::model::PastedPicture;

/// A call of the chat of one channel.
#[derive(Clone, Debug, PartialEq)]
pub struct ChatAsk {
    pub chat: ChatKey,
    pub call: ChatCall,
}

/// What the window asks of a chat. A message is named by the number of its
/// key (`MessageKey::get`), or by its id on the server where only a
/// delivered message will do; a transfer by its number.
#[derive(Clone, Debug, PartialEq)]
pub enum ChatCall {
    /// Fetch the page before the first message of the window.
    LoadOlder,
    /// Move the window to a message that it does not hold.
    JumpTo(u64),
    /// Move the window back to the newest messages.
    JumpToLatest,
    /// The user read the channel up to this message.
    MarkRead(u64),
    /// Send a message. `text` is what goes out, with the place of each
    /// mention as the protocol writes it; `mentions` lists who it names.
    /// `latest_first` moves the window back to the newest messages before
    /// it: the user sent while reading older ones.
    Send {
        text: String,
        mentions: v2::Mentions,
        /// What the composer held, for when the party does not take it.
        draft: Draft,
        reply_to: Option<u64>,
        uploads: Vec<u64>,
        latest_first: bool,
    },
    /// Replace the text of one of the user's messages. The mentions are
    /// those that were taken from the list, and those the message had
    /// whose place is still in the text.
    Edit {
        message: u64,
        text: String,
        mentions: v2::Mentions,
        /// What the composer held, for when the party does not take it.
        draft: Draft,
    },
    /// Send a failed message again, by its key.
    Retry(u64),
    /// Drop a message that was not delivered, by its key.
    Discard(u64),
    /// Delete a message for everyone.
    Delete(u64),
    /// Add the user's reaction with an emoji, or take it back.
    React {
        message: u64,
        emoji: String,
        add: bool,
    },
    /// Pin a message in its channel, or remove the pin.
    Pin { message: u64, pinned: bool },
    /// Fetch the pinned messages of the channel.
    Pinned,
    /// Search the channel for these words.
    Search(String),
    /// Ask the shell for files to add to the message being written, which
    /// takes `room` more.
    Attach { room: usize },
    /// Add files the user chose or pasted to the message being written;
    /// `room` is how many more the message takes. `number` is their row in
    /// [`ViewState::attaching`](crate::live::view::ViewState::attaching).
    AttachFiles {
        number: u64,
        files: Vec<PathBuf>,
        room: usize,
    },
    /// Make a file of a picture the user pasted and add it to the message
    /// being written as `name`. `number` is its row, as for the files.
    AttachPicture {
        number: u64,
        name: String,
        picture: PastedPicture,
    },
    /// Cancel a transfer, or take the row of one that ended away.
    CancelTransfer(u64),
    /// Ask the shell where to save an attachment and fetch it there.
    /// `again` is the transfer of an earlier attempt, whose row goes
    /// first.
    Download {
        attachment: Box<v2::Attachment>,
        again: Option<u64>,
    },
}

impl ChatCall {
    /// The row of what it attaches, when it attaches something.
    pub const fn row(&self) -> Option<u64> {
        match self {
            Self::AttachFiles { number, .. } | Self::AttachPicture { number, .. } => Some(*number),
            _ => None,
        }
    }

    /// Whether the call runs in its turn, in the order it was asked for:
    /// what the engine takes at once and where the order is what the user
    /// meant. Two messages sent one after the other arrive in that order.
    /// The calls that wait for the server, or for the user in a dialog of
    /// the shell, run beside each other.
    pub const fn in_order(&self) -> bool {
        matches!(
            self,
            Self::Send { .. }
                | Self::Retry(_)
                | Self::Discard(_)
                | Self::MarkRead(_)
                | Self::CancelTransfer(_)
        )
    }
}

/// What the composer held when a message went out: its text as the user
/// saw it, and the mentions that were taken from the list for it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Draft {
    pub text: String,
    pub picked: Vec<Picked>,
}

/// What a call of the chat led to, where the window has something to do
/// about it. What a call changes in the chat itself arrives as state.
#[derive(Clone, Debug, PartialEq)]
pub enum ChatDone {
    /// The chat was opened; an error when its first page could not be
    /// fetched.
    Opened(Result<(), ChatError>),
    /// A call was refused: "load older messages", and why.
    Refused { failed: String, error: ChatError },
    /// The newest messages could not be fetched: the window of the chat
    /// stays where it was.
    NotAtNewest(ChatError),
    /// A message was not taken: nothing was queued, and no row was made.
    /// What the composer held goes back to it.
    NotSent {
        draft: Draft,
        reply_to: Option<u64>,
        error: ChatError,
    },
    /// The new text of a message was not taken.
    NotEdited {
        message: u64,
        draft: Draft,
        error: ChatError,
    },
    /// The window was moved to a message, or could not be.
    Jumped {
        message: u64,
        result: Result<(), ChatError>,
    },
    /// The pinned messages of the channel, newest first.
    Pins(Result<Vec<ChatMessage>, ChatError>),
    /// What a search found, newest first.
    Found {
        query: String,
        result: Result<Vec<ChatMessage>, ChatError>,
    },
    /// A message was pinned, or its pin removed.
    PinSet { pinned: bool },
    /// The user chose files for the message being written, and the shell is
    /// getting them. [`Self::FilesHere`] follows, whatever becomes of them.
    FilesChosen,
    /// The files the user chose in the dialog of the shell; none when they
    /// closed it.
    Chosen(Vec<PathBuf>),
    /// Nothing the user chose is on its way any more: what came was
    /// [`Self::Chosen`].
    FilesHere,
    /// A row of what is being attached came to its end.
    Attached(Attached),
    /// An attachment could not be fetched: the transfer never started.
    NotSaved(TransferError),
}

impl Outcome {
    /// Whether it says that something was attached.
    pub const fn has_attached(&self) -> bool {
        matches!(
            self,
            Self::Chat {
                done: ChatDone::Attached(_),
                ..
            }
        )
    }
}

/// What became of a row of what is being attached.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Attached {
    /// The number of the row.
    pub number: u64,
    /// The transfers it became.
    pub uploads: Vec<u64>,
    /// Why something is not among them, each reason once.
    pub refused: Vec<NotAttached>,
}

/// Why something was not attached to the message being written: no
/// transfer of it started.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NotAttached {
    /// It is a folder, or something else that is not a file.
    NoFile,
    /// The system could not say what it is: a drive or a share that does not
    /// answer.
    Unreadable,
    /// The message has as many files as it takes.
    NoRoom,
    /// No file could be made of the pasted picture.
    Picture,
    /// The engine took no transfer of it.
    Refused(TransferError),
}
