//! The notice that a share of the user falls behind: once when the engine
//! asks for it (`parties_core::KeepingUp`), in the window. The line under
//! the stream stands for as long as it lasts
//! (`share_note` of the projection), and the notification of the system is
//! the shell's.

use super::super::source::{SessionSource, Sources};
use super::super::view::ViewState;
use crate::msg;

/// Tells of the shares that fell behind since `before`.
pub(super) fn tell_shares_behind(
    view: &mut ViewState,
    before: &[SessionSource],
    after: &Sources,
    now_ms: i64,
) {
    for session in &after.sessions {
        let old = before.iter().find(|old| old.key == session.key);
        let news = session.data.shares.values().any(|share| {
            let seen = old.and_then(|old| old.data.shares.get(share.kind));
            share
                .keeping_up
                .is_news_since(seen.map(|seen| &seen.keeping_up))
        });
        if news {
            view.failed(msg::share_behind(), now_ms);
        }
    }
}

#[cfg(test)]
mod tests;
