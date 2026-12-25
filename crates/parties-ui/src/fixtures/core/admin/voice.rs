//! The mute for everyone.

use super::log;
use crate::model::{AuditCategory, ShellState, UserId};

pub(super) fn set_server_mute(state: &mut ShellState, user: UserId, on: bool) {
    let members = &mut state.party_admin.members;
    members.menu = None;
    let Some(row) = members.rows.iter_mut().find(|row| row.user == user) else {
        return;
    };
    if row.server_muted == on {
        return;
    }
    row.server_muted = on;
    let name = row.name.clone();
    let action = if on { "muted" } else { "unmuted" };
    log(state, &format!("{action} {name}"), AuditCategory::Members);
}
