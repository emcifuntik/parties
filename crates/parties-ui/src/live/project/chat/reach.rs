//! How much of the channel the list reaches, and what the user has not
//! seen of it.

use super::super::super::source::{ChatData, PartyData};
use super::super::super::view::ChatSeen;
use crate::model::Chat;

pub(super) fn reach(chat: &mut Chat, seen: Option<ChatSeen>, window: &ChatData, data: &PartyData) {
    chat.has_older = window.has_older;
    chat.has_newer = window.has_newer;
    if let Some(seen) = seen {
        chat.end = seen.end;
        chat.unseen = seen.unseen(window, data);
    }
}
