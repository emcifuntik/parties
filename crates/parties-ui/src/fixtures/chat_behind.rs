//! The chat further up than its newest message.

use super::{Pictures, glass_shell};
use crate::model::{ShellState, Unseen};

/// The window on a chat whose list does not reach the newest message, with
/// what came meanwhile: the button that goes there is on show.
pub fn glass_chat_behind(pictures: &Pictures, unseen: Unseen) -> ShellState {
    let mut state = glass_shell(pictures);
    state.chat.has_newer = true;
    state.chat.unseen = unseen;
    state
}
