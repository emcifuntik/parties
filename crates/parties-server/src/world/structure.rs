//! The requests of the area "Structure": channels, categories and
//! overwrites (`docs/architecture/03-protocol-v2.md` section 5.4,
//! `docs/architecture/05-permissions-and-roles.md` sections 2 and 5).
//!
//! The shape of the tree: a category is always at the top level; a voice or
//! text channel is at the top level or inside one category. The positions
//! of the channels of one parent are 0, 1, 2 and so on, and every request
//! here keeps them so.
//!
//! An update names the revision of the channel it was based on. When the
//! channel changed in between, the request is refused with `CONFLICT` and
//! the response carries the channel as it is now
//! (`docs/architecture/07-server-management.md` section 5).
//!
//! What a member cannot see, a request cannot reveal: a hidden channel is
//! `NOT_FOUND` like one that does not exist, and `ReorderChannels` names
//! and moves only the channels the member sees; the others keep their
//! places.

use std::collections::BTreeSet;

use parties_perm::{
    ChannelId, Overwrite, OverwriteSubject, OverwriteTarget, Permissions, RoleId, RoleLimits,
    UserId, check_set_overwrite, masks_for, overwrites_synced, require,
};
use parties_proto::text;
use parties_proto::v2::{self, response::Payload};

use super::access::{Authorized, Reject, Reply, channel_view, field};
use super::{Scope, World, mask};
use crate::audit::{AuditAction, AuditChanges, AuditTarget};
use crate::bounds::{MAX_CHANNELS, MAX_OVERWRITES_PER_CHANNEL, MAX_SLOW_MODE_SECONDS};
use crate::model::{ChannelKind, ChannelState, limits_to_json};
use crate::settings::caps_from_wire;

fn name(input: &str) -> Result<String, Reject> {
    field("name", text::channel_name(input))
}

fn topic(input: &str) -> Result<String, Reject> {
    field("topic", text::topic(input))
}

fn slow_mode(seconds: u32) -> Result<u32, Reject> {
    if seconds > MAX_SLOW_MODE_SECONDS {
        return Err(Reject::invalid("slow_mode_seconds: more than six hours"));
    }
    Ok(seconds)
}

/// A category by its id on the wire, where 0 stands for the top level.
fn parent_of(parent_id: u64) -> Option<ChannelId> {
    (parent_id != 0).then_some(ChannelId(parent_id))
}

impl World {
    /// The channel a request names, as it is now. The gate has already
    /// found it and made sure the member sees it.
    fn named_channel(&self, auth: &Authorized) -> Result<ChannelState, Reject> {
        auth.channel()
            .and_then(|channel| self.d.channels.get(&channel))
            .cloned()
            .ok_or_else(Reject::not_found)
    }

    /// Refuses a request that was based on another revision of the
    /// channel, with the channel as it is now.
    fn same_revision(
        &self,
        auth: &Authorized,
        channel: &ChannelState,
        base_revision: u64,
        result: fn(v2::ChannelResult) -> Payload,
    ) -> Result<(), Reject> {
        if base_revision == channel.revision {
            return Ok(());
        }
        let current = v2::ChannelResult {
            channel: self.channel_for(auth.session(), channel.id),
        };
        Err(Reject::conflict("the channel changed in the meantime")
            .with_payload(Some(result(current))))
    }

    /// Writes channels and one audit entry, then puts them into memory and
    /// tells the sessions that see them. With `permissions_changed`, who
    /// sees them is about to change: the telling waits for the views.
    fn store_channels(
        &mut self,
        channels: Vec<ChannelState>,
        entry: &crate::audit::AuditEntry,
        permissions_changed: bool,
    ) -> Result<(), Reject> {
        self.persist(|tx| {
            for channel in &channels {
                tx.put_channel(channel)?;
            }
            tx.audit(entry)
        })?;
        let ids: Vec<ChannelId> = channels.iter().map(|channel| channel.id).collect();
        for channel in channels {
            self.d.channels.insert(channel.id, channel);
        }
        if permissions_changed {
            self.changed_channels.extend(ids);
        } else {
            self.emit_channels_updated(&ids);
        }
        Ok(())
    }

    /// `CreateChannel`: a channel or a category, after its siblings. A
    /// channel created inside a category starts with a copy of the
    /// category's overwrites and the ones the request carries, in one
    /// transaction; a text channel that asks for no slow mode starts with
    /// the server's default.
    pub(super) fn create_channel(
        &mut self,
        auth: &Authorized,
        request: &v2::CreateChannel,
        reason: &str,
    ) -> Result<Reply, Reject> {
        let kind = ChannelKind::from_code(request.kind.into())
            .ok_or_else(|| Reject::invalid("kind: unknown"))?;
        let parent = parent_of(request.parent_id);
        let mut overwrites = Vec::new();
        if let Some(parent) = parent {
            let category = self.d.channels.get(&parent).ok_or_else(Reject::not_found)?;
            if category.kind != ChannelKind::Category {
                return Err(Reject::invalid("parent_id: not a category"));
            }
            if kind == ChannelKind::Category {
                return Err(Reject::invalid("parent_id: a category is at the top level"));
            }
            overwrites.clone_from(&category.overwrites);
        }
        let name = name(&request.name)?;
        let topic = topic(&request.topic)?;
        let slow_mode_seconds = match slow_mode(request.slow_mode_seconds)? {
            0 if kind == ChannelKind::Text => self.d.settings.default_slow_mode_seconds,
            seconds => seconds,
        };
        if self.d.channels.len() >= MAX_CHANNELS {
            return Err(Reject::limit("the server has as many channels as it can"));
        }

        let position = u32::try_from(self.children(parent).len()).unwrap_or(u32::MAX);
        let mut channel = ChannelState {
            id: ChannelId(self.next_id()),
            revision: 1,
            kind,
            parent,
            position,
            name,
            topic,
            overwrites,
            user_limit: request.user_limit,
            limit_caps: request
                .limit_caps
                .as_ref()
                .map_or(RoleLimits::UNLIMITED, caps_from_wire),
            slow_mode_seconds,
            created_at: self.now,
        };
        let id = channel.id;
        let mut changes = AuditChanges::new();
        changes.set("name", &channel.name);
        // In a word: an entry is read by people.
        changes.set("kind", kind.name());
        if let Some(parent) = parent {
            changes.set("parent", parent.0);
        }
        self.overwrites_of_new_channel(auth, &mut channel, &request.overwrites)?;
        for overwrite in &channel.overwrites {
            let field = match overwrite.target() {
                OverwriteTarget::Role(role) => format!("overwrite.role.{}", role.0),
                OverwriteTarget::Member(user) => format!("overwrite.member.{}", user.0),
            };
            changes.set(&format!("{field}.allow"), overwrite.allow().bits());
            changes.set(&format!("{field}.deny"), overwrite.deny().bits());
        }
        let mut entry = self.audit_by(
            auth,
            AuditAction::ChannelCreated,
            AuditTarget::Channel(id),
            changes,
            reason,
        );
        entry.target_name.clone_from(&channel.name);
        self.persist(|tx| {
            tx.put_channel(&channel)?;
            tx.audit(&entry)
        })?;
        self.d.channels.insert(id, channel);
        self.emit_channel_created(id);
        Ok(Reply::Channel(id, Payload::CreateChannel))
    }

    /// The overwrites `CreateChannel` carries, put over the ones the new
    /// channel took from its category. An entry about `ViewChannel` alone,
    /// or about nothing, sets that bit for its target and leaves what the
    /// category says about the others; it needs nothing beyond creating the
    /// channel. An entry with any other bit replaces the category's for the
    /// same target, and needs what `SetOverwrite` needs.
    /// When the result takes `ViewChannel` from the creator (who is then
    /// neither the owner nor an administrator), the creator's highest role
    /// is allowed it, or the creator alone when they have no role: whoever
    /// makes a private channel sees it.
    fn overwrites_of_new_channel(
        &self,
        auth: &Authorized,
        channel: &mut ChannelState,
        requested: &[v2::Overwrite],
    ) -> Result<(), Reject> {
        if requested.is_empty() {
            return Ok(());
        }
        let now = self.now;
        let perm = self
            .perm(auth.user())
            .ok_or_else(|| Reject::precondition("the session has no member"))?;
        let mut targets = BTreeSet::new();
        let mut entries = Vec::with_capacity(requested.len());
        for overwrite in requested {
            let target = match overwrite.target {
                Some(v2::overwrite::Target::RoleId(role)) => OverwriteTarget::Role(RoleId(role)),
                Some(v2::overwrite::Target::UserId(user)) => OverwriteTarget::Member(UserId(user)),
                None => return Err(Reject::invalid("overwrites: no target")),
            };
            if !targets.insert(target) {
                return Err(Reject::invalid("overwrites: two entries for one target"));
            }
            let (allow, deny) = (mask(overwrite.allow)?, mask(overwrite.deny)?);
            let view = channel_view(channel);
            let view_only = (allow | deny)
                .difference(Permissions::VIEW_CHANNEL)
                .is_empty();
            let seen_or_not = || {
                let (kept_allow, kept_deny) = masks_for(&channel.overwrites, target);
                Overwrite::new(
                    target,
                    (kept_allow - Permissions::VIEW_CHANNEL) | allow,
                    (kept_deny - Permissions::VIEW_CHANNEL) | deny,
                )
                .map_err(|error| Reject::invalid(&format!("overwrites: {error}")))
            };
            let entry = match target {
                OverwriteTarget::Role(role) => {
                    let role = self.d.roles.get(&role).ok_or_else(Reject::not_found)?;
                    if view_only {
                        seen_or_not()?
                    } else {
                        check_set_overwrite(
                            &perm.member(),
                            perm.server(),
                            &view,
                            now,
                            OverwriteSubject::Role(&role.role),
                            allow,
                            deny,
                        )?
                    }
                }
                OverwriteTarget::Member(user) => {
                    let subject = self.perm(user).ok_or_else(Reject::not_found)?;
                    if view_only {
                        seen_or_not()?
                    } else {
                        check_set_overwrite(
                            &perm.member(),
                            perm.server(),
                            &view,
                            now,
                            OverwriteSubject::Member(&subject.member()),
                            allow,
                            deny,
                        )?
                    }
                }
            };
            entries.push(entry);
        }
        channel
            .overwrites
            .retain(|overwrite| !targets.contains(&overwrite.target()));
        channel
            .overwrites
            .extend(entries.into_iter().filter(|entry| !entry.is_empty()));

        // The creator sees the channel they made.
        if !perm
            .in_channel(channel, now)
            .contains(Permissions::VIEW_CHANNEL)
        {
            let highest = self
                .d
                .members
                .get(&auth.user())
                .into_iter()
                .flat_map(|member| &member.roles)
                .filter_map(|role| self.d.roles.get(role))
                .max_by_key(|role| role.role.position)
                .map(|role| role.role.id);
            let target =
                highest.map_or(OverwriteTarget::Member(auth.user()), OverwriteTarget::Role);
            let (allow, deny) = masks_for(&channel.overwrites, target);
            let entry = Overwrite::new(
                target,
                allow | Permissions::VIEW_CHANNEL,
                deny - Permissions::VIEW_CHANNEL,
            )
            .map_err(|error| Reject::invalid(&format!("overwrites: {error}")))?;
            channel
                .overwrites
                .retain(|overwrite| overwrite.target() != target);
            channel.overwrites.push(entry);
        }
        if channel.overwrites.len() > MAX_OVERWRITES_PER_CHANNEL {
            return Err(Reject::limit("a channel has as many overwrites as it can"));
        }
        channel.overwrites.sort_by_key(Overwrite::target);
        Ok(())
    }

    /// `UpdateChannel`: name, topic, parent and the channel's settings.
    pub(super) fn update_channel(
        &mut self,
        auth: &Authorized,
        request: &v2::UpdateChannel,
        reason: &str,
    ) -> Result<Reply, Reject> {
        let current = self.named_channel(auth)?;
        let id = current.id;
        self.same_revision(
            auth,
            &current,
            request.base_revision,
            Payload::UpdateChannel,
        )?;

        let mut next = current.clone();
        if let Some(value) = &request.name {
            next.name = name(value)?;
        }
        if let Some(value) = &request.topic {
            next.topic = topic(value)?;
        }
        if let Some(value) = request.user_limit {
            next.user_limit = value;
        }
        if let Some(caps) = &request.limit_caps {
            next.limit_caps = caps_from_wire(caps);
        }
        if let Some(value) = request.slow_mode_seconds {
            next.slow_mode_seconds = slow_mode(value)?;
        }

        // A move to another category: the channel goes after its new
        // siblings, and the ones it leaves close the gap.
        let mut siblings = Vec::new();
        let destination = request.parent_id.map(parent_of);
        if let Some(destination) = destination
            && destination != current.parent
        {
            if current.kind == ChannelKind::Category {
                return Err(Reject::invalid("parent_id: a category is at the top level"));
            }
            let perm = self
                .perm(auth.user())
                .ok_or_else(|| Reject::precondition("the session has no member"))?;
            let held = match destination {
                None => perm.server_wide(self.now),
                Some(category) => {
                    let category = self
                        .d
                        .channels
                        .get(&category)
                        .ok_or_else(Reject::not_found)?;
                    let held = perm.in_channel(category, self.now);
                    if !held.contains(Permissions::VIEW_CHANNEL) {
                        return Err(Reject::not_found());
                    }
                    if category.kind != ChannelKind::Category {
                        return Err(Reject::invalid("parent_id: not a category"));
                    }
                    held
                }
            };
            require(held, Permissions::MANAGE_CHANNELS)?;
            next.parent = destination;
            next.position = u32::try_from(self.children(destination).len()).unwrap_or(u32::MAX);
            for sibling in self.d.children(current.parent) {
                if sibling.position > current.position {
                    let mut sibling = sibling.clone();
                    sibling.position -= 1;
                    sibling.revision += 1;
                    siblings.push(sibling);
                }
            }
        }

        if next == current {
            return Ok(Reply::Channel(id, Payload::UpdateChannel));
        }
        next.revision += 1;
        let mut changes = AuditChanges::new();
        changes.change("name", &current.name, &next.name);
        changes.change("topic", &current.topic, &next.topic);
        changes.change(
            "parent",
            &current.parent.map_or(0, |parent| parent.0),
            &next.parent.map_or(0, |parent| parent.0),
        );
        changes.change("user_limit", &current.user_limit, &next.user_limit);
        changes.change(
            "limit_caps",
            &limits_to_json(&current.limit_caps, u32::MAX),
            &limits_to_json(&next.limit_caps, u32::MAX),
        );
        changes.change(
            "slow_mode_seconds",
            &current.slow_mode_seconds,
            &next.slow_mode_seconds,
        );
        let entry = self.audit_by(
            auth,
            AuditAction::ChannelUpdated,
            AuditTarget::Channel(id),
            changes,
            reason,
        );
        let mut channels = vec![next];
        channels.extend(siblings);
        self.store_channels(channels, &entry, false)?;
        Ok(Reply::Channel(id, Payload::UpdateChannel))
    }

    /// `DeleteChannel`: deletes a channel or a category. The channels of a
    /// deleted category move to the top level, after the channels there,
    /// and keep their overwrites. Whoever is in a deleted voice channel
    /// leaves it. The chat of the channel goes with it: its messages, its
    /// attachments, the unread markers and the uploads announced for it.
    pub(super) fn delete_channel(
        &mut self,
        auth: &Authorized,
        _request: v2::DeleteChannel,
        reason: &str,
    ) -> Result<Reply, Reject> {
        let current = self.named_channel(auth)?;
        let id = current.id;

        // The order of the parent's channels once this one is gone.
        let mut order: Vec<ChannelId> = self
            .children(current.parent)
            .into_iter()
            .filter(|channel| *channel != id)
            .collect();
        if current.kind == ChannelKind::Category {
            order.extend(self.children(Some(id)));
        }
        let mut moved = Vec::new();
        for (index, channel) in order.iter().enumerate() {
            let Some(channel) = self.d.channels.get(channel) else {
                continue;
            };
            let position = u32::try_from(index).unwrap_or(u32::MAX);
            if channel.position != position || channel.parent != current.parent {
                let mut channel = channel.clone();
                channel.position = position;
                channel.parent = current.parent;
                channel.revision += 1;
                moved.push(channel);
            }
        }

        let mut settings = self.d.settings.clone();
        if settings.default_channel == Some(id) {
            settings.default_channel = None;
        }
        let settings_changed = settings != self.d.settings;
        if settings_changed {
            settings.revision += 1;
        }

        let files = self.channel_files(id)?;
        let mut changes = AuditChanges::new();
        changes.removed("name", &current.name);
        let entry = self.audit_by(
            auth,
            AuditAction::ChannelDeleted,
            AuditTarget::Channel(id),
            changes,
            reason,
        );
        self.persist(|tx| {
            for channel in &moved {
                tx.put_channel(channel)?;
            }
            tx.delete_channel(id)?;
            if settings_changed {
                tx.put_settings(&settings)?;
            }
            tx.audit(&entry)
        })?;

        // An orderly end for the receivers: tracks and voice states first,
        // then the channel.
        let inside: Vec<_> = self.rooms.get(&id).into_iter().flatten().copied().collect();
        for session in inside {
            self.leave_voice(session);
        }
        self.d.channels.remove(&id);
        self.rooms.remove(&id);
        self.forget_chat(id, files);
        self.emit_channel_deleted(id);
        let ids: Vec<ChannelId> = moved.iter().map(|channel| channel.id).collect();
        for channel in moved {
            self.d.channels.insert(channel.id, channel);
        }
        self.emit_channels_updated(&ids);
        if settings_changed {
            self.d.settings = settings;
            self.emit_settings();
        }
        Ok(Reply::Empty)
    }

    /// `ReorderChannels`: a new order of the channels of one parent, in
    /// one step. The request names exactly the channels of that parent the
    /// member sees; they are permuted among the places they hold, and a
    /// channel the member does not see stays where it is.
    pub(super) fn reorder_channels(
        &mut self,
        auth: &Authorized,
        request: &v2::ReorderChannels,
        reason: &str,
    ) -> Result<Reply, Reject> {
        let parent = parent_of(request.parent_id);
        if let Some(parent) = parent
            && self
                .d
                .channels
                .get(&parent)
                .is_none_or(|category| category.kind != ChannelKind::Category)
        {
            return Err(Reject::invalid("parent_id: not a category"));
        }
        let requested: Vec<ChannelId> = request
            .channel_ids
            .iter()
            .map(|id| ChannelId(*id))
            .collect();
        let distinct: BTreeSet<ChannelId> = requested.iter().copied().collect();
        if distinct.len() != requested.len() {
            return Err(Reject::invalid("channel_ids: a channel is named twice"));
        }
        let seen: Vec<&ChannelState> = self
            .d
            .children(parent)
            .into_iter()
            .filter(|channel| self.session_sees(auth.session(), channel.id))
            .collect();
        if seen
            .iter()
            .map(|channel| channel.id)
            .collect::<BTreeSet<_>>()
            != distinct
        {
            return Err(Reject::conflict(
                "channel_ids: not the channels of this parent",
            ));
        }

        // The places the seen channels hold, in ascending order, go to the
        // requested channels in the requested order.
        let mut moved = Vec::new();
        for (slot, channel) in seen.iter().zip(&requested) {
            let Some(channel) = self.d.channels.get(channel) else {
                continue;
            };
            if channel.position != slot.position {
                let mut channel = channel.clone();
                channel.position = slot.position;
                channel.revision += 1;
                moved.push(channel);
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
                .map(|channel| channel.0.to_string())
                .collect::<Vec<_>>()
                .join(","),
        );
        let entry = self.audit_by(
            auth,
            AuditAction::ChannelsReordered,
            parent.map_or(AuditTarget::Server, AuditTarget::Channel),
            changes,
            reason,
        );
        self.store_channels(moved, &entry, false)?;
        Ok(Reply::Empty)
    }

    /// Sets the masks of one overwrite of a channel, under rules H1, H4,
    /// H6 and H7. Two empty masks delete the overwrite. When the channel is
    /// a category, the channels inside it whose overwrites equal the
    /// category's ("synced") get the same change.
    fn change_overwrite(
        &mut self,
        auth: &Authorized,
        current: &ChannelState,
        target: OverwriteTarget,
        (allow, deny): (Permissions, Permissions),
        action: AuditAction,
        reason: &str,
    ) -> Result<(), Reject> {
        let now = self.now;
        let id = current.id;
        let perm = self
            .perm(auth.user())
            .ok_or_else(|| Reject::precondition("the session has no member"))?;
        let view = channel_view(current);
        let checked = match target {
            OverwriteTarget::Role(role) => {
                let role = self.d.roles.get(&role).ok_or_else(Reject::not_found)?;
                check_set_overwrite(
                    &perm.member(),
                    perm.server(),
                    &view,
                    now,
                    OverwriteSubject::Role(&role.role),
                    allow,
                    deny,
                )?
            }
            OverwriteTarget::Member(user) => {
                let subject = self.perm(user).ok_or_else(Reject::not_found)?;
                check_set_overwrite(
                    &perm.member(),
                    perm.server(),
                    &view,
                    now,
                    OverwriteSubject::Member(&subject.member()),
                    allow,
                    deny,
                )?
            }
        };
        let (old_allow, old_deny) = masks_for(&current.overwrites, target);
        if (old_allow, old_deny) == (allow, deny) {
            return Ok(());
        }

        let mut next = current.clone();
        next.overwrites
            .retain(|overwrite| overwrite.target() != target);
        if !checked.is_empty() {
            if next.overwrites.len() >= MAX_OVERWRITES_PER_CHANNEL {
                return Err(Reject::limit(
                    "the channel has as many overwrites as it can",
                ));
            }
            next.overwrites.push(checked);
            next.overwrites.sort_by_key(parties_perm::Overwrite::target);
        }
        next.revision += 1;
        let mut channels = Vec::new();
        if current.kind == ChannelKind::Category {
            for child in self.d.children(Some(id)) {
                if overwrites_synced(&child.overwrites, &current.overwrites) {
                    let mut child = child.clone();
                    child.overwrites.clone_from(&next.overwrites);
                    child.revision += 1;
                    channels.push(child);
                }
            }
        }
        channels.insert(0, next);

        let field = match target {
            OverwriteTarget::Role(role) => format!("overwrite.role.{}", role.0),
            OverwriteTarget::Member(user) => format!("overwrite.member.{}", user.0),
        };
        let mut changes = AuditChanges::new();
        changes.change(&format!("{field}.allow"), &old_allow.bits(), &allow.bits());
        changes.change(&format!("{field}.deny"), &old_deny.bits(), &deny.bits());
        let entry = self.audit_by(auth, action, AuditTarget::Channel(id), changes, reason);
        let touched: BTreeSet<ChannelId> = channels.iter().map(|channel| channel.id).collect();
        self.store_channels(channels, &entry, true)?;
        self.touch_perms(Scope::All, Scope::Some(touched));
        Ok(())
    }

    /// `SetOverwrite`: both masks of the overwrite for one target.
    pub(super) fn set_overwrite(
        &mut self,
        auth: &Authorized,
        request: v2::SetOverwrite,
        reason: &str,
    ) -> Result<Reply, Reject> {
        let current = self.named_channel(auth)?;
        self.same_revision(auth, &current, request.base_revision, Payload::SetOverwrite)?;
        let overwrite = request
            .overwrite
            .ok_or_else(|| Reject::invalid("overwrite: missing"))?;
        let target = match overwrite.target {
            Some(v2::overwrite::Target::RoleId(role)) => OverwriteTarget::Role(RoleId(role)),
            Some(v2::overwrite::Target::UserId(user)) => OverwriteTarget::Member(UserId(user)),
            None => return Err(Reject::invalid("overwrite: no target")),
        };
        let masks = (mask(overwrite.allow)?, mask(overwrite.deny)?);
        self.change_overwrite(
            auth,
            &current,
            target,
            masks,
            AuditAction::OverwriteSet,
            reason,
        )?;
        Ok(Reply::Channel(current.id, Payload::SetOverwrite))
    }

    /// `DeleteOverwrite`: the overwrite for one target goes. Deleting is
    /// setting both masks to empty, under the same rules.
    pub(super) fn delete_overwrite(
        &mut self,
        auth: &Authorized,
        request: v2::DeleteOverwrite,
        reason: &str,
    ) -> Result<Reply, Reject> {
        let current = self.named_channel(auth)?;
        self.same_revision(
            auth,
            &current,
            request.base_revision,
            Payload::DeleteOverwrite,
        )?;
        let target = match request.target {
            Some(v2::delete_overwrite::Target::RoleId(role)) => OverwriteTarget::Role(RoleId(role)),
            Some(v2::delete_overwrite::Target::UserId(user)) => {
                OverwriteTarget::Member(UserId(user))
            }
            None => return Err(Reject::invalid("no target")),
        };
        self.change_overwrite(
            auth,
            &current,
            target,
            (Permissions::EMPTY, Permissions::EMPTY),
            AuditAction::OverwriteDeleted,
            reason,
        )?;
        Ok(Reply::Channel(current.id, Payload::DeleteOverwrite))
    }

    /// `SyncChannelPermissions`: the channel's overwrites become a copy of
    /// its category's. That is one overwrite edit per target that differs,
    /// and every one of them has to pass rules H1, H4, H6 and H7 against
    /// the channel as it is before the sync.
    pub(super) fn sync_channel_permissions(
        &mut self,
        auth: &Authorized,
        request: v2::SyncChannelPermissions,
        reason: &str,
    ) -> Result<Reply, Reject> {
        let now = self.now;
        let current = self.named_channel(auth)?;
        let id = current.id;
        self.same_revision(
            auth,
            &current,
            request.base_revision,
            Payload::SyncChannelPermissions,
        )?;
        let category = current
            .parent
            .and_then(|parent| self.d.channels.get(&parent))
            .ok_or_else(|| Reject::precondition("the channel is in no category"))?;
        // The copy shows the category's overwrites to whoever sees the
        // channel, so the member has to see the category.
        if !self.session_sees(auth.session(), category.id) {
            return Err(Reject::not_found());
        }

        let perm = self
            .perm(auth.user())
            .ok_or_else(|| Reject::precondition("the session has no member"))?;
        let view = channel_view(&current);
        let targets: BTreeSet<OverwriteTarget> = current
            .overwrites
            .iter()
            .chain(&category.overwrites)
            .map(parties_perm::Overwrite::target)
            .collect();
        for target in targets {
            let (allow, deny) = masks_for(&category.overwrites, target);
            if masks_for(&current.overwrites, target) == (allow, deny) {
                continue;
            }
            match target {
                OverwriteTarget::Role(role) => {
                    let role = self.d.roles.get(&role).ok_or_else(Reject::not_found)?;
                    check_set_overwrite(
                        &perm.member(),
                        perm.server(),
                        &view,
                        now,
                        OverwriteSubject::Role(&role.role),
                        allow,
                        deny,
                    )?;
                }
                OverwriteTarget::Member(user) => {
                    let subject = self.perm(user).ok_or_else(Reject::not_found)?;
                    check_set_overwrite(
                        &perm.member(),
                        perm.server(),
                        &view,
                        now,
                        OverwriteSubject::Member(&subject.member()),
                        allow,
                        deny,
                    )?;
                }
            }
        }

        let mut next = current.clone();
        next.overwrites.clone_from(&category.overwrites);
        if next == current {
            return Ok(Reply::Channel(id, Payload::SyncChannelPermissions));
        }
        next.revision += 1;
        let mut changes = AuditChanges::new();
        changes.set("category", category.id.0);
        let entry = self.audit_by(
            auth,
            AuditAction::ChannelPermissionsSynced,
            AuditTarget::Channel(id),
            changes,
            reason,
        );
        self.store_channels(vec![next], &entry, true)?;
        self.touch_perms(Scope::All, Scope::one(id));
        Ok(Reply::Channel(id, Payload::SyncChannelPermissions))
    }
}
