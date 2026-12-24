//! What a view reads of the members, their search and their roles.

use lurq::core::Signal;

use super::ShellModel;
use crate::model::{MemberList, PartyAdmin, RoleId};

impl ShellModel {
    pub fn members(&self) -> MemberList {
        self.inner.signals.members.get()
    }

    pub fn member_search(&self) -> String {
        self.inner.signals.member_search.get()
    }

    pub fn members_panel_open(&self) -> bool {
        self.inner.signals.members_panel_open.get()
    }

    /// The member search text. The text input edits it in place.
    pub fn member_search_signal(&self) -> Signal<String> {
        self.inner.signals.member_search.clone()
    }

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
