//! Making the entries of the audit log
//! (`docs/architecture/07-server-management.md` section 6).

use parties_perm::UserId;
use parties_proto::ids::AuditEntryId;
use parties_proto::names;

use super::World;
use super::access::Authorized;
use crate::audit::{AuditAction, AuditChanges, AuditEntry, AuditTarget};

impl World {
    /// A new audit entry, with its identifier and the name its target has
    /// now.
    ///
    /// Every entry of the world is made here, and so this is where an
    /// action of a local session gets its mark: an actor who has a local
    /// session has no other session (`World::admit_local`), so what they do
    /// now, they do through it.
    pub(super) fn audit_entry(
        &mut self,
        actor: Option<UserId>,
        action: AuditAction,
        target: AuditTarget,
        changes: AuditChanges,
        reason: &str,
    ) -> AuditEntry {
        let mut entry = AuditEntry {
            id: AuditEntryId(self.next_id()),
            actor,
            action,
            target,
            target_name: self.target_name(target),
            changes: changes.into_vec(),
            reason: reason.to_owned(),
        };
        if actor.is_some_and(|actor| self.local.contains(&actor)) {
            entry.mark_local();
        }
        entry
    }

    /// The audit entry of a request a member made.
    pub(super) fn audit_by(
        &mut self,
        auth: &Authorized,
        action: AuditAction,
        target: AuditTarget,
        changes: AuditChanges,
        reason: &str,
    ) -> AuditEntry {
        self.audit_entry(Some(auth.user()), action, target, changes, reason)
    }

    /// The name a target has now: what an audit entry keeps, so that it
    /// still reads after the target is gone. A handler that creates the
    /// target sets the name itself.
    fn target_name(&self, target: AuditTarget) -> String {
        match target {
            AuditTarget::Server => self.d.settings.name.clone(),
            AuditTarget::Channel(id) => self
                .d
                .channels
                .get(&id)
                .map(|channel| channel.name.clone())
                .unwrap_or_default(),
            AuditTarget::Role(id) => self
                .d
                .roles
                .get(&id)
                .map(|role| role.name.clone())
                .unwrap_or_default(),
            AuditTarget::Member(id) => self
                .d
                .members
                .get(&id)
                .map(|member| names::shown(&member.display_name, &member.nickname).to_owned())
                .unwrap_or_default(),
            AuditTarget::JoinCode(id) => self
                .d
                .join_codes
                .get(&id)
                .map(|code| code.label.clone())
                .unwrap_or_default(),
            AuditTarget::Ban(id) => self
                .d
                .bans
                .get(&id)
                .map(|ban| ban.display_name.clone())
                .unwrap_or_default(),
            AuditTarget::Message(_) => String::new(),
        }
    }
}
