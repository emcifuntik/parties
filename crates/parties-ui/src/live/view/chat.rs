//! What the window remembers of a chat when it turns to another one, and
//! what it forgets.

use super::{MAX_KEPT_DRAFTS, Picked, ViewState};
use crate::live::effect::ChatKey;
use crate::model::ReplyDraft;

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
}

/// What the composer held in a chat that was left: its text, the message
/// it answered, and the mentions taken for the text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeptDraft {
    pub text: String,
    pub replying: Option<ReplyDraft>,
    pub picked: Vec<Picked>,
}

impl ViewState {
    /// What is about one chat is put away: the window turns to another
    /// channel, or to none. A draft belongs to the channel it was typed
    /// in, and so does what hangs from the header of its chat: the draft,
    /// the answer and the mentions are kept for that chat (`kept_drafts`),
    /// what hangs from the header is not. A message being edited is no
    /// draft: its text is not kept.
    pub fn leave_chat(&mut self) {
        if let Some(seen) = self.chat_seen.take() {
            self.kept_drafts.retain(|(chat, _)| *chat != seen.chat);
            let kept = KeptDraft {
                text: if self.editing.is_some() {
                    String::new()
                } else {
                    core::mem::take(&mut self.draft)
                },
                replying: self.replying.take(),
                picked: core::mem::take(&mut self.picked),
            };
            if !kept.text.is_empty() || kept.replying.is_some() {
                if self.kept_drafts.len() == MAX_KEPT_DRAFTS {
                    self.kept_drafts.remove(0);
                }
                self.kept_drafts.push((seen.chat, kept));
            }
        }
        self.draft.clear();
        self.chat_drawer = None;
        self.chat_search.clear();
        self.message_menu = None;
        self.pictures.close();
        self.replying = None;
        self.editing = None;
        self.highlighted = None;
        self.mention = None;
        self.picked.clear();
        self.chat_pins = None;
        self.chat_found = None;
    }

    /// A chat comes on show: its composer holds what was being written in
    /// it when it was left.
    pub fn enter_chat(&mut self, chat: ChatKey) {
        let Some(place) = self.kept_drafts.iter().position(|(kept, _)| *kept == chat) else {
            return;
        };
        let (_, kept) = self.kept_drafts.remove(place);
        self.draft = kept.text;
        self.replying = kept.replying;
        self.picked = kept.picked;
    }
}
