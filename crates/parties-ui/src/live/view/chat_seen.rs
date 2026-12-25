//! How far the user is in the chat on show: what they have read of it, and
//! whether they are at its end. The rules are in `route::reading`.

use crate::live::effect::ChatKey;
use crate::live::source::{ChatData, PartyData};
use crate::model::{ChatEnd, Unseen};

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
    /// The newest message of the channel when its end was last in view:
    /// what came after it was not seen. `None` until the first page is
    /// there.
    pub newest_seen: Option<u64>,
    pub fetching: Fetching,
}

/// The user asked for the newest messages, and the engine's window of the
/// chat does not reach them: the panel goes to the end once it does.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Fetching {
    #[default]
    No,
    /// They are asked of the engine once it is done with another page.
    Wanted,
    Asked,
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
            newest_seen: None,
            fetching: Fetching::No,
        }
    }

    /// Takes the engine's window of the chat as it is now.
    pub fn follow(&mut self, window: &ChatData) {
        if window.has_newer {
            return;
        }
        if core::mem::take(&mut self.fetching) != Fetching::No {
            self.end.go_there();
        }
        if self.end.in_view || self.newest_seen.is_none() {
            self.newest_seen = Some(window.newest_id().unwrap_or(0));
        }
    }

    /// Whether the newest messages are to be asked of the engine now, of
    /// which `window` is the window of the chat. Said once.
    pub fn asks(&mut self, window: &ChatData) -> bool {
        let asks = self.fetching == Fetching::Wanted && window.has_newer && !window.loading;
        if asks {
            self.fetching = Fetching::Asked;
        }
        asks
    }

    /// What of others came since the end of the chat was in view. A
    /// message that was deleted meanwhile is not in the window any more.
    pub fn unseen(&self, window: &ChatData, data: &PartyData) -> Unseen {
        if window.has_newer {
            let marker = data.read_states.get(window.channel_id);
            // What the user wrote elsewhere moves how far they have read.
            let more = marker.is_some_and(|marker| {
                let seen = self.newest_seen.unwrap_or(0).max(marker.last_read_id);
                marker.last_message_id > seen
            });
            return if more {
                Unseen::Unknown
            } else {
                Unseen::Nothing
            };
        }
        let Some(seen) = self.newest_seen else {
            return Unseen::Nothing;
        };
        let count = window
            .newest_first()
            .filter_map(|row| Some((row.key.server_id()?, row)))
            .take_while(|(id, _)| *id > seen)
            .filter(|(_, row)| row.author_id != data.user_id && row.system.is_none())
            .count();
        match u32::try_from(count).unwrap_or(u32::MAX) {
            0 => Unseen::Nothing,
            count => Unseen::Count(count),
        }
    }
}
