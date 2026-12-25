//! How far the user is in the chat on show: what they have read of it, and
//! whether they are at its end. The rules are in `route::reading`.

use crate::live::effect::ChatKey;
use crate::model::ChatEnd;

/// What the window remembers of the chat it shows, for as long as it
/// shows that chat.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChatSeen {
    /// The chat.
    pub chat: ChatKey,
    /// The chat has come into view since it was last out of it, with its
    /// first page there: where the "new messages" rule goes was decided
    /// then.
    pub arrived: bool,
    /// The newest message the user had read when the chat came into view:
    /// the rule lies under it. `None` when there was nothing new, and once
    /// the user has written.
    pub read_line: Option<u64>,
    /// The newest message the engine was told the user read.
    pub marked: u64,
    /// Whether the end of the chat is in view, and what took the user
    /// there.
    pub end: ChatEnd,
}

impl ChatSeen {
    /// A chat that was just turned to: it opens at its end.
    pub fn new(chat: ChatKey) -> Self {
        Self {
            chat,
            arrived: false,
            read_line: None,
            marked: 0,
            end: ChatEnd::default(),
        }
    }
}
