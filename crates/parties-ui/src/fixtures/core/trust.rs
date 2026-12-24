//! The answers to a question about the key of a party.

use crate::model::{ShellState, TrustDialog, TrustKind, View};

/// "Trust", of a user who was shown `key`: the client enters the party it is
/// connected to. Another key that is asked about by now is not trusted.
pub(super) fn accept(state: &mut ShellState, key: &str) {
    let asked = state
        .trust
        .take_if(|trust| trust.kind.asks_about() == Some(key));
    if asked.is_some()
        && let Some(party) = state.switcher.connected
    {
        state.switcher.view = View::Party(party);
    }
}

/// "Remember this key".
pub(super) const fn set_remember(state: &mut ShellState, remember: bool) {
    if let Some(TrustDialog {
        kind: TrustKind::FirstContact { remember: kept, .. },
        ..
    }) = &mut state.trust
    {
        *kept = remember;
    }
}
