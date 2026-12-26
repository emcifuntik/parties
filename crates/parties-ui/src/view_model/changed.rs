//! Writing to a signal without waking who reads it for nothing.

use lurq::core::Signal;

/// Writes `value` to `signal` only when it differs, so an unchanged slice
/// re-renders nothing.
pub(crate) fn set_if_changed<T: Clone + PartialEq + Send + Sync + 'static>(
    signal: &Signal<T>,
    value: T,
) {
    if signal.with_untracked(|current| *current != value) {
        signal.set(value);
    }
}
