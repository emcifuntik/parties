//! What comes back from the calls of a chat.

use parties_core::{ChatError, ChatMessage, TransferError};

use super::Draft;

/// What a call of the chat led to, where the window has something to do
/// about it. What a call changes in the chat itself arrives as state.
#[derive(Clone, Debug, PartialEq)]
pub enum ChatDone {
    /// The chat was opened; an error when its first page could not be
    /// fetched.
    Opened(Result<(), ChatError>),
    /// A call was refused: "load older messages", and why.
    Refused { failed: String, error: ChatError },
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
    /// A file could not be attached, or an attachment not be fetched: the
    /// transfer never started.
    FileRefused { upload: bool, error: TransferError },
    /// The user chose files for the message being written, and the shell is
    /// getting them. [`Self::FilesHere`] follows, whatever becomes of them.
    FilesChosen,
    /// Nothing the user chose is on its way any more: what came has its row.
    FilesHere,
}
