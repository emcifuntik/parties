//! The Keys page.

use super::super::source::Sources;
use super::super::view::ViewState;
use crate::model::Keys;

/// The keys of the identity, and which others can be added here.
pub(super) fn keys(sources: &Sources, view: &ViewState, now_ms: i64) -> Keys {
    Keys {
        keys: sources
            .client
            .identity
            .iter()
            .flat_map(|identity| &identity.keys)
            .map(|key| key.entry(now_ms))
            .collect(),
        offer: view.keys.offer,
        removing: view.keys.removing.clone(),
    }
}
