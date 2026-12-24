//! The rows of the Bans page.

use super::super::super::source::PartyData;
use super::super::super::text;
use super::super::super::view::PartyPages;
use super::{actor_name, made_at};
use crate::model::Ban;
use crate::msg;

pub(super) fn ban_rows(data: &PartyData, pages: &PartyPages) -> Vec<Ban> {
    pages
        .bans
        .iter()
        .filter_map(|ban| {
            let mut reason = if ban.reason.is_empty() {
                msg::ban_no_reason().to_owned()
            } else {
                ban.reason.clone()
            };
            if ban.expires_at_ms != 0 {
                reason = msg::ban_reason_until(
                    &reason,
                    &text::date(i64::try_from(ban.expires_at_ms).unwrap_or(i64::MAX)),
                );
            }
            let by = if ban.actor_id == 0 {
                msg::audit_server().to_owned()
            } else {
                actor_name(data, ban.actor_id)
            };
            Some(Ban {
                id: pages.handles.get(ban.id)?,
                name: Some(ban.display_name.clone()).filter(|name| !name.is_empty()),
                // A ban's record does not carry the key.
                fingerprint: String::new(),
                reason,
                by: match made_at(ban.id) {
                    when if when.is_empty() => by,
                    when => msg::ban_by_when(&by, &when),
                },
            })
        })
        .collect()
}
