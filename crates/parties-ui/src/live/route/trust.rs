//! The questions about the key of a party: how one is put, and what the
//! user's answer does.
//!
//! "Trust" names the key the user was shown, and is taken only for that key:
//! turns nobody pressed anything for change the question on show, and the
//! window draws them later than they happen. A press for another key does
//! nothing, and the question that is there stays.
//!
//! The question about a party of the list and the join dialog have nothing
//! to do with each other: neither answer touches the connect of the dialog
//! ([`ViewState::joining`]).

use parties_core::KeyChange;

use super::super::effect::Effect;
use super::super::source::Sources;
use super::super::text;
use super::super::view::ViewState;
use super::{copy, join};
use crate::model::{TrustDialog, TrustKind};
use crate::msg;

/// "Trust and join", or "Trust the new key", of a user who was shown `key`
/// ([`TrustKind::asks_about`]).
///
/// A changed key has no "trust it anyway": a new join code from the party's
/// owner is the way back.
pub(super) fn accept(view: &mut ViewState, sources: &Sources, key: &str) -> Vec<Effect> {
    let Some(asked) = view
        .trust
        .take_if(|trust| trust.kind.asks_about() == Some(key))
    else {
        return Vec::new();
    };
    match asked.kind {
        TrustKind::FirstContact {
            fingerprint,
            remember,
            ..
        } => vec![Effect::AnswerTrust {
            words: fingerprint,
            accept: true,
            remember,
        }],
        // The code is joined with again, and the pin gives way to its key
        // once the server proved it.
        TrustKind::NewKeyInCode { named, .. } => join::with_new_key(view, sources, &named),
        TrustKind::KeyChanged { .. } => Vec::new(),
    }
}

/// "Cancel", "Stay out" and "Close".
pub(super) fn turn_down(view: &mut ViewState) -> Vec<Effect> {
    match view.trust.take() {
        Some(TrustDialog {
            kind: TrustKind::FirstContact { fingerprint, .. },
            ..
        }) => vec![reject(fingerprint)],
        // The engine waits with no other question.
        _ => Vec::new(),
    }
}

/// The engine is told that the key with these words is not trusted.
pub(super) const fn reject(words: String) -> Effect {
    Effect::AnswerTrust {
        words,
        accept: false,
        remember: false,
    }
}

/// "Remember this key".
pub(super) fn set_remember(view: &mut ViewState, remember: bool) {
    if let Some(TrustDialog {
        kind: TrustKind::FirstContact { remember: kept, .. },
        ..
    }) = &mut view.trust
    {
        *kept = remember;
    }
}

/// Copies the key the party presents, or the one the code names.
pub(super) fn copy_key(view: &ViewState) -> Vec<Effect> {
    let Some(trust) = &view.trust else {
        return Vec::new();
    };
    let key = match &trust.kind {
        TrustKind::FirstContact { fingerprint, .. } => fingerprint,
        TrustKind::KeyChanged { presented, .. } => presented,
        TrustKind::NewKeyInCode { named, .. } => named,
    };
    copy(key.clone(), msg::copied_party_key())
}

/// The dialog of a party whose key is not the one the client trusts.
pub(super) fn key_changed(name: String, address: String, change: &KeyChange) -> TrustDialog {
    TrustDialog {
        party_name: name,
        address,
        kind: TrustKind::KeyChanged {
            // A pin on record is a whole key, and has its words. The key
            // of a join code is known by its hash and has none here: that
            // case is told in the join dialog, without this one.
            known: change
                .pinned_words()
                .map(|words| words.to_string())
                .unwrap_or_default(),
            trusted_since: change
                .pinned_at
                .map(|pinned| text::date(pinned.unix_millis()))
                .unwrap_or_default(),
            presented: change.presented_words().to_string(),
        },
    }
}
