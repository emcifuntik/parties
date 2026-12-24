//! What a view reads of the members and their roles, without a copy of all of
//! them.

use super::ShellModel;
use crate::model::{MemberList, PartyAdmin, RoleId};

impl ShellModel {
    /// What `read` makes of the member list. A large party has thousands, and
    /// a view that shows few of them need not copy all.
    pub(crate) fn with_members<R>(&self, read: impl FnOnce(&MemberList) -> R) -> R {
        self.inner.signals.members.with(read)
    }

    /// What the party in front calls `role`.
    pub(crate) fn role_name(&self, role: RoleId) -> Option<String> {
        self.inner.signals.party_admin.with(|admin: &PartyAdmin| {
            let role = admin.roles.get(role);
            role.map(|role| role.name.clone())
        })
    }
}
