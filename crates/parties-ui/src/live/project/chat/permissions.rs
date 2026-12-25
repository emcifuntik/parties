//! What the user may do in a channel, as far as the window can tell. A
//! preview: the server's gate is the rule.

use parties_perm::Permissions;

use super::super::super::source::PartyData;
use super::super::party_rules::resolve;
use crate::msg;

/// The user's effective permissions in a channel: the server's values
/// where it sent them, else resolved here from the roles and overrides the
/// session mirrors. A preview: the server's gate is the rule.
pub(in crate::live) fn chat_permissions(
    data: &PartyData,
    channel: u64,
    now_ms: i64,
) -> Permissions {
    data.sent_permissions(channel).unwrap_or_else(|| {
        resolve(
            data,
            data.own(),
            data.channels.get(channel).map(|row| &**row),
            now_ms,
        )
    })
}

/// Whether the user is in a timeout.
pub(super) fn timed_out(data: &PartyData, now_ms: i64) -> bool {
    data.member(data.user_id).is_some_and(|me| {
        me.timeout_until_ms != 0 && u64::try_from(now_ms).unwrap_or(0) < me.timeout_until_ms
    })
}

/// Why the user may not attach a file in `channel_id`; `None` when they may.
/// A preview, as [`chat_permissions`] is.
pub(in crate::live) fn why_not_attach(
    data: &PartyData,
    channel_id: u64,
    now_ms: i64,
) -> Option<&'static str> {
    if chat_permissions(data, channel_id, now_ms).contains(Permissions::ATTACH_FILES) {
        None
    } else if timed_out(data, now_ms) {
        Some(msg::chat_error_timeout())
    } else {
        Some(msg::attach_not_allowed())
    }
}
