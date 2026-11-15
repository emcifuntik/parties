//! The requests of the area "Roles": roles and who has them
//! (`docs/rust-rewrite/03-protocol-v2.md` section 5.4,
//! `docs/rust-rewrite/05-permissions-and-roles.md` sections 5 and 6).
//!
//! The positions of the roles are 0 for `@everyone` and 1, 2, 3 and so on
//! for the others, without a gap. A new role goes directly above
//! `@everyone` and the others move up by one; a deleted role closes its
//! gap. Every rule about rank and escalation is a `check_*` function of
//! `parties-perm`, called with the positions as they will be.
//!
//! The flag "requires a hardware key" cannot be set yet: the server does
//! not verify hardware keys, and a flag that promises what is not enforced
//! would be worse than none. A request that sets it is refused with
//! `UNSUPPORTED`.

use std::collections::BTreeSet;

use parties_perm::{
    Denied, MemberView, Role, RoleId, RoleLimits, UserId, check_assign_role, check_create_role,
    check_delete_role, check_edit_role, check_move_role, check_revoke_role,
};
use parties_proto::text;
use parties_proto::v2::{self, response::Payload};

use super::access::{Authorized, Reject, Reply, field, server_view};
use super::view::wire_role;
use super::{Scope, World, mask};
use crate::audit::{AuditAction, AuditChanges, AuditEntry, AuditTarget};
use crate::bounds::{MAX_COLOR, MAX_ROLES};
use crate::model::{ChannelState, JoinCodeRecord, MemberState, RoleState, limits_to_json};
use crate::settings::limits_from_wire;

fn name(input: &str) -> Result<String, Reject> {
    field("name", text::role_name(input))
}

fn color(value: u32) -> Result<u32, Reject> {
    if value > MAX_COLOR {
        return Err(Reject::invalid("color: not 0xRRGGBB"));
    }
    Ok(value)
}

fn no_hardware_keys() -> Reject {
    Reject::unsupported("requires_hardware_key: hardware keys are not verified by this server yet")
}

fn role_result(role: &RoleState) -> v2::RoleResult {
    v2::RoleResult {
        role: Some(wire_role(role)),
    }
}

impl World {
    /// Writes roles and one audit entry, then puts the roles into memory.
    fn store_roles(&mut self, roles: Vec<RoleState>, entry: &AuditEntry) -> Result<(), Reject> {
        self.persist(|tx| {
            let refs: Vec<&RoleState> = roles.iter().collect();
            tx.put_roles(&refs)?;
            tx.audit(entry)
        })?;
        for role in roles {
            self.d.roles.insert(role.role.id, role);
        }
        Ok(())
    }

    /// `CreateRole`: a new role directly above `@everyone`.
    pub(super) fn create_role(
        &mut self,
        auth: &Authorized,
        request: &v2::CreateRole,
        reason: &str,
    ) -> Result<Reply, Reject> {
        if request.requires_hardware_key {
            return Err(no_hardware_keys());
        }
        let name = name(&request.name)?;
        let color = color(request.color)?;
        let permissions = mask(request.permissions)?;
        let limits = request
            .limits
            .as_ref()
            .map_or(RoleLimits::NONE, limits_from_wire);
        if self.d.roles.len() >= MAX_ROLES {
            return Err(Reject::limit("the server has as many roles as it can"));
        }

        // Every other role moves up by one. The rules are checked against
        // the positions after that move: the new role is below every role
        // there is, so whoever has a role may create one (H2), with nothing
        // in it they do not hold themselves (H4).
        let shifted: Vec<RoleState> = self
            .ranked_roles()
            .into_iter()
            .cloned()
            .map(|mut role| {
                role.role.position += 1;
                role.revision += 1;
                role
            })
            .collect();
        let actor = self
            .d
            .members
            .get(&auth.user())
            .ok_or_else(|| Reject::precondition("the session has no member"))?;
        let held: Vec<&Role> = shifted
            .iter()
            .filter(|role| actor.has_role(role.role.id))
            .map(|role| &role.role)
            .collect();
        let actor = MemberView {
            user_id: actor.id,
            roles: &held,
            joined_at: actor.joined_at,
            timeout_until: actor.timeout_until,
            speak_grant: None,
        };
        check_create_role(
            &actor,
            &server_view(&self.d, self.everyone, &self.local, actor.user_id),
            self.now,
            1,
            permissions,
            &limits,
        )?;

        let role = RoleState {
            role: Role {
                id: RoleId(self.next_id()),
                position: 1,
                permissions,
                limits,
            },
            revision: 1,
            name,
            color,
            hoisted: request.hoisted,
            mentionable: request.mentionable,
            requires_hardware_key: false,
            created_at: self.now,
        };
        let id = role.role.id;
        let mut changes = AuditChanges::new();
        changes.set("name", &role.name);
        changes.set("permissions", permissions.bits());
        changes.set("limits", limits_to_json(&limits, 0));
        let mut entry = self.audit_by(
            auth,
            AuditAction::RoleCreated,
            AuditTarget::Role(id),
            changes,
            reason,
        );
        entry.target_name.clone_from(&role.name);
        let moved: Vec<RoleId> = shifted.iter().map(|role| role.role.id).collect();
        let result = role_result(&role);
        let mut roles = shifted;
        roles.push(role);
        self.store_roles(roles, &entry)?;
        self.emit_roles_updated(&moved);
        self.emit_role_created(id);
        Ok(Reply::from(Payload::CreateRole(result)))
    }

    /// `UpdateRole`: name, colour, permissions, limits and flags of a role
    /// below the actor.
    pub(super) fn update_role(
        &mut self,
        auth: &Authorized,
        request: &v2::UpdateRole,
        reason: &str,
    ) -> Result<Reply, Reject> {
        let id = RoleId(request.role_id);
        let current = self
            .d
            .roles
            .get(&id)
            .cloned()
            .ok_or_else(Reject::not_found)?;
        if request.base_revision != current.revision {
            return Err(Reject::conflict("the role changed in the meantime")
                .with_payload(Some(Payload::UpdateRole(role_result(&current)))));
        }

        let mut next = current.clone();
        if let Some(value) = &request.name {
            next.name = name(value)?;
            if id == self.everyone && next.name != current.name {
                return Err(Reject::invalid("name: @everyone keeps its name"));
            }
        }
        if let Some(value) = request.color {
            next.color = color(value)?;
        }
        if let Some(value) = request.permissions {
            next.role.permissions = mask(value)?;
        }
        if let Some(limits) = &request.limits {
            next.role.limits = limits_from_wire(limits);
        }
        if let Some(value) = request.hoisted {
            next.hoisted = value;
        }
        if let Some(value) = request.mentionable {
            next.mentionable = value;
        }
        if let Some(value) = request.requires_hardware_key {
            if value && !current.requires_hardware_key {
                return Err(no_hardware_keys());
            }
            next.requires_hardware_key = value;
        }

        let perm = self
            .perm(auth.user())
            .ok_or_else(|| Reject::precondition("the session has no member"))?;
        check_edit_role(
            &perm.member(),
            perm.server(),
            self.now,
            &current.role,
            next.role.permissions,
            &next.role.limits,
        )?;
        if next == current {
            return Ok(Reply::from(Payload::UpdateRole(role_result(&current))));
        }
        next.revision += 1;

        let grants_changed = next.role.permissions != current.role.permissions
            || next.role.limits != current.role.limits;
        let mut changes = AuditChanges::new();
        changes.change("name", &current.name, &next.name);
        changes.change("color", &current.color, &next.color);
        changes.change(
            "permissions",
            &current.role.permissions.bits(),
            &next.role.permissions.bits(),
        );
        changes.change(
            "limits",
            &limits_to_json(&current.role.limits, 0),
            &limits_to_json(&next.role.limits, 0),
        );
        changes.change("hoisted", &current.hoisted, &next.hoisted);
        changes.change("mentionable", &current.mentionable, &next.mentionable);
        changes.change(
            "requires_hardware_key",
            &current.requires_hardware_key,
            &next.requires_hardware_key,
        );
        let entry = self.audit_by(
            auth,
            AuditAction::RoleUpdated,
            AuditTarget::Role(id),
            changes,
            reason,
        );
        let result = role_result(&next);
        self.store_roles(vec![next], &entry)?;
        self.emit_roles_updated(&[id]);
        if grants_changed {
            self.touch_perms(self.holders(id), Scope::All);
        }
        Ok(Reply::from(Payload::UpdateRole(result)))
    }

    /// The members a change to a role affects: everyone for `@everyone`,
    /// the members who have the role otherwise.
    fn holders(&self, role: RoleId) -> Scope<UserId> {
        if role == self.everyone {
            return Scope::All;
        }
        Scope::Some(
            self.d
                .members
                .values()
                .filter(|member| member.has_role(role))
                .map(|member| member.id)
                .collect(),
        )
    }

    /// `DeleteRole`: the role goes, with every trace of it: members no
    /// longer have it, overwrites for it are removed, join codes no longer
    /// grant it, and the roles above it move down by one.
    pub(super) fn delete_role(
        &mut self,
        auth: &Authorized,
        request: v2::DeleteRole,
        reason: &str,
    ) -> Result<Reply, Reject> {
        let id = RoleId(request.role_id);
        let current = self
            .d
            .roles
            .get(&id)
            .cloned()
            .ok_or_else(Reject::not_found)?;
        let perm = self
            .perm(auth.user())
            .ok_or_else(|| Reject::precondition("the session has no member"))?;
        check_delete_role(&perm.member(), perm.server(), &current.role)?;

        let shifted: Vec<RoleState> = self
            .ranked_roles()
            .into_iter()
            .filter(|role| role.role.position > current.role.position)
            .cloned()
            .map(|mut role| {
                role.role.position -= 1;
                role.revision += 1;
                role
            })
            .collect();
        let target = parties_perm::OverwriteTarget::Role(id);
        let channels: Vec<ChannelState> = self
            .d
            .channels
            .values()
            .filter(|channel| channel.overwrite_for(target).is_some())
            .cloned()
            .map(|mut channel| {
                channel
                    .overwrites
                    .retain(|overwrite| overwrite.target() != target);
                channel.revision += 1;
                channel
            })
            .collect();
        let members: Vec<MemberState> = self
            .d
            .members
            .values()
            .filter(|member| member.has_role(id))
            .cloned()
            .map(|mut member| {
                member.roles.retain(|held| *held != id);
                member
            })
            .collect();
        let codes: Vec<JoinCodeRecord> = self
            .d
            .join_codes
            .values()
            .filter(|code| code.roles.contains(&id))
            .cloned()
            .map(|mut code| {
                code.roles.retain(|granted| *granted != id);
                code
            })
            .collect();

        let mut changes = AuditChanges::new();
        changes.removed("name", &current.name);
        changes.removed("permissions", current.role.permissions.bits());
        let entry = self.audit_by(
            auth,
            AuditAction::RoleDeleted,
            AuditTarget::Role(id),
            changes,
            reason,
        );
        self.persist(|tx| {
            // The rows that say who has the role and which code grants it
            // go with the role.
            tx.delete_role(id)?;
            let refs: Vec<&RoleState> = shifted.iter().collect();
            tx.put_roles(&refs)?;
            for channel in &channels {
                tx.put_channel(channel)?;
            }
            tx.audit(&entry)
        })?;

        self.d.roles.remove(&id);
        let moved: Vec<RoleId> = shifted.iter().map(|role| role.role.id).collect();
        for role in shifted {
            self.d.roles.insert(role.role.id, role);
        }
        let touched: Vec<_> = channels.iter().map(|channel| channel.id).collect();
        for channel in channels {
            self.d.channels.insert(channel.id, channel);
        }
        let holders: BTreeSet<UserId> = members.iter().map(|member| member.id).collect();
        for member in members {
            self.d.members.insert(member.id, member);
        }
        for code in codes {
            self.d.join_codes.insert(code.id, code);
        }

        self.emit_role_deleted(id);
        self.emit_roles_updated(&moved);
        // The channels lost an overwrite: who still sees them is settled
        // with the views.
        self.changed_channels.extend(touched);
        self.touch_perms(Scope::Some(holders), Scope::All);
        Ok(Reply::Empty)
    }

    /// `ReorderRoles`: a new order of all roles except `@everyone`, lowest
    /// first, in one step. Every role that moves has to be below the actor
    /// before and after (H2).
    pub(super) fn reorder_roles(
        &mut self,
        auth: &Authorized,
        request: &v2::ReorderRoles,
        reason: &str,
    ) -> Result<Reply, Reject> {
        let requested: Vec<RoleId> = request.role_ids.iter().map(|id| RoleId(*id)).collect();
        let distinct: BTreeSet<RoleId> = requested.iter().copied().collect();
        if distinct.len() != requested.len() {
            return Err(Reject::invalid("role_ids: a role is named twice"));
        }
        if distinct.contains(&self.everyone) {
            return Err(Denied::EveryoneRole.into());
        }
        let known: BTreeSet<RoleId> = self
            .ranked_roles()
            .into_iter()
            .map(|role| role.role.id)
            .collect();
        if known != distinct {
            return Err(Reject::conflict("role_ids: not the roles of this server"));
        }

        let perm = self
            .perm(auth.user())
            .ok_or_else(|| Reject::precondition("the session has no member"))?;
        let mut moved = Vec::new();
        for (index, role) in requested.iter().enumerate() {
            let Some(role) = self.d.roles.get(role) else {
                continue;
            };
            let position = u32::try_from(index + 1).unwrap_or(u32::MAX);
            if role.role.position != position {
                check_move_role(&perm.member(), perm.server(), &role.role, position)?;
                let mut role = role.clone();
                role.role.position = position;
                role.revision += 1;
                moved.push(role);
            }
        }
        if moved.is_empty() {
            return Ok(Reply::Empty);
        }
        let mut changes = AuditChanges::new();
        changes.set(
            "order",
            requested
                .iter()
                .map(|role| role.0.to_string())
                .collect::<Vec<_>>()
                .join(","),
        );
        let entry = self.audit_by(
            auth,
            AuditAction::RolesReordered,
            AuditTarget::Server,
            changes,
            reason,
        );
        let ids: Vec<RoleId> = moved.iter().map(|role| role.role.id).collect();
        self.store_roles(moved, &entry)?;
        self.emit_roles_updated(&ids);
        Ok(Reply::Empty)
    }

    /// `AssignRole`: gives a role to a member (H1, H3, H4, H7, H8).
    pub(super) fn assign_role(
        &mut self,
        auth: &Authorized,
        request: v2::AssignRole,
        reason: &str,
    ) -> Result<Reply, Reject> {
        self.change_membership(auth, request.user_id, request.role_id, true, reason)
    }

    /// `RevokeRole`: takes a role from a member (H1, H3, H7, H8).
    pub(super) fn revoke_role(
        &mut self,
        auth: &Authorized,
        request: v2::RevokeRole,
        reason: &str,
    ) -> Result<Reply, Reject> {
        self.change_membership(auth, request.user_id, request.role_id, false, reason)
    }

    fn change_membership(
        &mut self,
        auth: &Authorized,
        user: u64,
        role: u64,
        assign: bool,
        reason: &str,
    ) -> Result<Reply, Reject> {
        let (user, role) = (UserId(user), RoleId(role));
        let granted = self.d.roles.get(&role).ok_or_else(Reject::not_found)?;
        let mut member = self
            .d
            .members
            .get(&user)
            .cloned()
            .ok_or_else(Reject::not_found)?;
        let actor = self
            .perm(auth.user())
            .ok_or_else(|| Reject::precondition("the session has no member"))?;
        let target = self.perm(user).ok_or_else(Reject::not_found)?;
        if assign {
            check_assign_role(
                &actor.member(),
                &target.member(),
                actor.server(),
                self.now,
                &granted.role,
            )?;
        } else {
            check_revoke_role(
                &actor.member(),
                &target.member(),
                actor.server(),
                &granted.role,
            )?;
        }
        if member.has_role(role) == assign {
            return Ok(Reply::Empty);
        }

        let mut changes = AuditChanges::new();
        let action = if assign {
            member.roles.push(role);
            member.roles.sort_unstable();
            changes.set("role", role.0);
            AuditAction::RoleAssigned
        } else {
            member.roles.retain(|held| *held != role);
            changes.removed("role", role.0);
            AuditAction::RoleRevoked
        };
        let entry = self.audit_by(auth, action, AuditTarget::Member(user), changes, reason);
        self.store_member(member, Some(&entry))?;
        self.emit_member_updated(user);
        self.touch_perms(Scope::one(user), Scope::All);
        Ok(Reply::Empty)
    }
}
