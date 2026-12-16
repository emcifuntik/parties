//! The requests of the area "Moderation", and the same actions as calls of
//! the host (`docs/rust-rewrite/03-protocol-v2.md` section 5.4,
//! `docs/rust-rewrite/05-permissions-and-roles.md` sections 5 and 8,
//! `docs/rust-rewrite/04-connection-security.md` section 6.3).
//!
//! Every action exists once, as a function that takes who acts: a member,
//! whose request has passed the gate (permission and rule H5), or nobody,
//! which is the host (the calls of [`World`] the executable makes, tests).
//! The audit entry names the member, or nobody. A local session
//! (`partiesctl --local`, [`World::admit_local`]) is a member's session
//! that passes the gate as the owner does: its entries name the member and
//! carry the mark of a local action. Rule H1 holds for the host and for a
//! local session too: the owner is never kicked, banned, timed out, muted,
//! deafened, moved or renamed by someone else. The member of a live local
//! session is protected in the same way for as long as that session lasts:
//! whoever sits at the server's own machine is not removed from it by a
//! moderator.
//!
//! | Request | What it does |
//! |---|---|
//! | `KickMember` | Removes the member: the account, its keys and roles, the overwrites that name it. Their sessions get `Removed` and are closed with `KICKED`; everyone else gets `MemberLeft`. The join codes they made that are still unused are revoked. They may join again as any new identity may |
//! | `BanMember` | Removes the member as a kick does, closing with `BANNED`, and keeps a ban that refuses every key their account held; with `with_address` also the address they last connected from (its /64 for IPv6). The join codes they made that are still unused are revoked, whatever `revoke_join_codes` says. A ban that names an address range needs the standing of the owner and a range no wider than a /16 of IPv4 or a /32 of IPv6; alone it removes nobody and closes the sessions that come from it. No ban of an address holds a loopback address, the owner or a local session |
//! | `UnbanMember` | Deletes the ban. A ban with an end is deleted when it ends |
//! | `TimeoutMember` | Sets or lifts a timeout of at most 28 days. While it lasts the member can only read, so they leave voice at once |
//! | `SetNickname` | The name on this server; empty restores the display name |
//! | `RemovePicture` | The member has no picture until they choose one again |
//! | `ServerMute`, `ServerDeafen` | A flag on the member; the routing table carries it out |
//! | `MoveMember` | Moves the member's sessions that are in voice, or one of them, to another voice channel the member may be in |
//! | `DisconnectMember` | Takes them out of voice |
//!
//! A removed member's messages stay. They are sent without an author from
//! then on: the account they name no longer exists.

use std::collections::BTreeSet;

use parties_perm::{ChannelId, Permissions, Timestamp, UserId};
use parties_proto::codes::CloseCode;
use parties_proto::ids::{AttachmentId, JoinCodeId, SessionId};
use parties_proto::limits::{MAX_PICTURE_LEN, MAX_TIMEOUT};
use parties_proto::text;
use parties_proto::v2::{self, StatusCode, response::Payload};
use sha2::{Digest, Sha512};
use thiserror::Error;

use super::access::{Authorized, Reject, Reply, field};
use super::{Scope, Seat, World};
use crate::audit::{AuditAction, AuditChanges, AuditEntry, AuditTarget};
use crate::bounds::{JOIN_CODE_RETENTION_MS, MAX_BANS};
use crate::ids::BanId;
use crate::model::{
    Ban, ChannelKind, ChannelState, IpRange, JoinCodeRecord, JoinCodeStatus, MemberState,
    PictureHash, PictureInfo, PictureType,
};
use crate::outcome::Outcome;
use crate::storage::{StorageError, Tx};

/// What to ban: a member, a range of addresses, or both.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BanRequest {
    /// The member to ban. They are removed, and every key of their account
    /// is refused from then on.
    pub user: Option<UserId>,
    /// A range of addresses to ban.
    pub address_range: Option<IpRange>,
    /// Also ban the address the member last connected from.
    pub with_address: bool,
    /// When the ban ends; `None` for a ban that does not end.
    pub expires_at: Option<Timestamp>,
    /// Why, for the audit log and for the list of bans.
    pub reason: String,
    /// What the request carried as `revoke_join_codes`. It decides
    /// nothing any more: a ban of a member always revokes the join codes
    /// of the member that are still unused, so that a banned member does
    /// not come back with a code of their own and a new identity.
    pub revoke_join_codes: bool,
}

/// Why a call of the host was not carried out. The kinds are those of the
/// statuses a member's request would get.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum HostError {
    /// There is no such member, ban, session or channel.
    #[error("there is no such member, ban, session or channel")]
    NotFound,
    /// The owner cannot be the target of a moderation action (rule H1).
    #[error("the owner cannot be the target of a moderation action")]
    OwnerIsTarget,
    /// A value is not acceptable: a ban that names nothing, an end that is
    /// not in the future, a picture that does not have the announced hash.
    #[error("a value is not acceptable")]
    Invalid,
    /// A bound would be exceeded.
    #[error("a bound would be exceeded")]
    LimitExceeded,
    /// The action needs a state that does not hold: a member who is in no
    /// voice channel, a picture the session was not asked for.
    #[error("the action needs a state that does not hold")]
    FailedPrecondition,
    /// The database failed. The error is in the outcome; nothing was
    /// changed.
    #[error("the database failed")]
    Storage,
    /// The operating system gave no random bytes for a token.
    #[error("the operating system gave no random bytes")]
    NoRandomness,
}

impl From<Reject> for HostError {
    fn from(reject: Reject) -> Self {
        let status = reject.into_status();
        match StatusCode::try_from(status.code) {
            Ok(StatusCode::NotFound) => Self::NotFound,
            Ok(StatusCode::PermissionDenied) => Self::OwnerIsTarget,
            Ok(StatusCode::LimitExceeded) => Self::LimitExceeded,
            Ok(StatusCode::FailedPrecondition) => Self::FailedPrecondition,
            Ok(StatusCode::Internal) => Self::Storage,
            _ => Self::Invalid,
        }
    }
}

/// What a member is told who acts on the member of a live local session.
const LOCAL_SESSION_IS_TARGET: &str = "the member is signed in at the server's own machine (a local session) and is protected as the owner is while that lasts";

/// What a member who is not the owner is told who names an address range
/// in a ban.
const RANGE_NEEDS_OWNER: &str = "address_range: only the owner bans a range of addresses";

/// What anyone is told who names a range wider than the least prefix.
const RANGE_TOO_WIDE: &str =
    "address_range: wider than a /16 of IPv4 addresses or a /32 of IPv6 addresses";

/// What removing a member takes with it.
struct Removal {
    member: MemberState,
    /// The channels that carried an overwrite for the member, without it.
    channels: Vec<ChannelState>,
    /// The member's picture, when nobody else uses it.
    picture: Option<PictureHash>,
    /// The member's uploads that no message names.
    uploads: Vec<AttachmentId>,
}

impl World {
    // ------------------------------------------------------------------
    // Shared parts
    // ------------------------------------------------------------------

    /// The member a moderation action is about. The gate has applied rule
    /// H5 for a member who acts; rule H1 is applied here, for the host
    /// too. The member of a live local session is protected as the owner
    /// is: they stand where the owner stands while it lasts
    /// (`access::server_view`), and that would be worth little if a
    /// moderator could kick, ban, time out or move them meanwhile.
    fn moderated(&self, user: UserId) -> Result<MemberState, Reject> {
        let member = self.d.members.get(&user).ok_or_else(Reject::not_found)?;
        if self.d.owner == Some(user) {
            return Err(parties_perm::Denied::OwnerIsTarget.into());
        }
        if self.local.contains(&user) {
            return Err(Reject::not_allowed(LOCAL_SESSION_IS_TARGET));
        }
        Ok(member.clone())
    }

    /// The join codes `user` made that can still be redeemed, as they are
    /// once revoked, and the audit entry of each revocation. A member who
    /// is removed takes their unused codes with them.
    fn revoked_codes_of(
        &mut self,
        actor: Option<UserId>,
        user: UserId,
        reason: &str,
    ) -> (Vec<JoinCodeRecord>, Vec<AuditEntry>) {
        let now = self.now;
        let revoked: Vec<JoinCodeRecord> = self
            .d
            .join_codes
            .values()
            .filter(|code| code.creator == user && code.status(now) == JoinCodeStatus::Active)
            .cloned()
            .map(|mut code| {
                code.revoked_at = Some(now);
                code
            })
            .collect();
        let entries = revoked
            .iter()
            .map(|code| {
                self.audit_entry(
                    actor,
                    AuditAction::JoinCodeRevoked,
                    AuditTarget::JoinCode(code.id),
                    AuditChanges::new(),
                    reason,
                )
            })
            .collect();
        (revoked, entries)
    }

    fn removal(&self, user: UserId) -> Result<Removal, Reject> {
        let member = self.moderated(user)?;
        let target = parties_perm::OverwriteTarget::Member(user);
        let channels = self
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
        let picture = member
            .picture
            .filter(|picture| !self.picture_in_use(picture, user));
        let uploads = self
            .d
            .uploads
            .values()
            .filter(|upload| upload.uploader == user)
            .map(|upload| upload.id)
            .collect();
        Ok(Removal {
            member,
            channels,
            picture,
            uploads,
        })
    }

    fn write_removal(tx: &Tx<'_>, removal: &Removal) -> Result<(), StorageError> {
        for channel in &removal.channels {
            tx.put_channel(channel)?;
        }
        tx.delete_member(removal.member.id)?;
        for upload in &removal.uploads {
            tx.delete_attachment(*upload)?;
        }
        if let Some(picture) = &removal.picture {
            tx.delete_picture(picture)?;
        }
        Ok(())
    }

    /// Carries a removal out in memory, after the database has taken it:
    /// the member's sessions are told and closed, everyone else learns
    /// that the member left.
    fn apply_removal(
        &mut self,
        removal: Removal,
        kind: v2::RemovalKind,
        reason: &str,
        ban_expires_at: Option<Timestamp>,
    ) {
        let user = removal.member.id;
        self.emit_removed(user, kind, reason, ban_expires_at);
        self.d.members.remove(&user);
        for key in &removal.member.keys {
            self.keys.remove(&key.key);
        }
        if let Some(picture) = removal.picture {
            self.d.pictures.remove(&picture);
        }
        for upload in removal.uploads {
            self.d.uploads.remove(&upload);
            self.carried.remove(&upload);
            self.removed_attachments.push(upload);
        }
        let code = match kind {
            v2::RemovalKind::Banned => CloseCode::Banned,
            v2::RemovalKind::Kicked | v2::RemovalKind::Unspecified => CloseCode::Kicked,
        };
        for session in self.sessions_of(user) {
            self.close_session(session, code);
        }
        self.online.remove(&user);
        let touched: Vec<ChannelId> = removal.channels.iter().map(|channel| channel.id).collect();
        for channel in removal.channels {
            self.d.channels.insert(channel.id, channel);
        }
        self.emit_channels_updated(&touched);
        self.emit_member_left(user);
        self.deadline = None;
    }

    // ------------------------------------------------------------------
    // Kick
    // ------------------------------------------------------------------

    fn do_kick(&mut self, actor: Option<UserId>, user: UserId, reason: &str) -> Result<(), Reject> {
        let removal = self.removal(user)?;
        let entry = self.audit_entry(
            actor,
            AuditAction::MemberKicked,
            AuditTarget::Member(user),
            AuditChanges::new(),
            reason,
        );
        // A code outlives nobody's membership: what the member made and
        // nobody used goes with them.
        let (revoked, revocations) = self.revoked_codes_of(actor, user, reason);
        self.persist(|tx| {
            Self::write_removal(tx, &removal)?;
            tx.audit(&entry)?;
            for code in &revoked {
                tx.put_join_code(code)?;
            }
            revocations.iter().try_for_each(|entry| tx.audit(entry))
        })?;
        self.apply_removal(removal, v2::RemovalKind::Kicked, reason, None);
        for code in revoked {
            let id = code.id;
            self.d.join_codes.insert(id, code);
            self.emit_join_code(id);
        }
        Ok(())
    }

    /// `KickMember`.
    pub(super) fn kick_member(
        &mut self,
        auth: &Authorized,
        request: v2::KickMember,
        reason: &str,
    ) -> Result<Reply, Reject> {
        self.do_kick(Some(auth.user()), UserId(request.user_id), reason)?;
        Ok(Reply::Empty)
    }

    /// Removes a member from the server, as `KickMember` does, with the
    /// authority of the host.
    pub fn kick(
        &mut self,
        user: UserId,
        reason: &str,
        now: Timestamp,
    ) -> (Result<(), HostError>, Outcome) {
        self.begin(now);
        let result = self
            .host_reason(reason)
            .and_then(|reason| self.do_kick(None, user, &reason));
        (result.map_err(HostError::from), self.finish())
    }

    /// The reason of a call of the host, under the rule of every reason.
    fn host_reason(&self, reason: &str) -> Result<String, Reject> {
        field("reason", text::reason(reason))
    }

    // ------------------------------------------------------------------
    // Bans
    // ------------------------------------------------------------------

    fn do_ban(&mut self, actor: Option<UserId>, request: &BanRequest) -> Result<Ban, Reject> {
        let now = self.now;
        if request.user.is_none() && request.address_range.is_none() {
            return Err(Reject::invalid(
                "a ban names a member, an address range, or both",
            ));
        }
        if request.user.is_none() && request.with_address {
            return Err(Reject::invalid("user_id: needed for what the ban asks"));
        }
        if request.expires_at.is_some_and(|until| until <= now) {
            return Err(Reject::invalid("the end of the ban is not in the future"));
        }
        // For the host too: a range of everything, or of a whole provider,
        // is a way to lock a server and not a ban.
        if request
            .address_range
            .is_some_and(|range| !range.is_bannable())
        {
            return Err(Reject::invalid(RANGE_TOO_WIDE));
        }
        if self.d.bans.len() >= MAX_BANS {
            return Err(Reject::limit("the server keeps no more bans"));
        }
        let removal = match request.user {
            Some(user) => Some(self.removal(user)?),
            None => None,
        };
        let member = removal.as_ref().map(|removal| &removal.member);
        let mut keys: Vec<_> = member
            .map(|member| member.keys.iter().map(|key| key.key).collect())
            .unwrap_or_default();
        keys.sort_unstable();
        let ban = Ban {
            id: BanId(self.next_id()),
            user: request.user,
            display_name: member
                .map(|member| member.display_name.clone())
                .unwrap_or_default(),
            keys,
            address_range: request.address_range,
            member_address: member
                .filter(|_| request.with_address)
                .and_then(|member| member.last_address)
                .map(IpRange::of_member),
            reason: request.reason.clone(),
            actor,
            created_at: now,
            expires_at: request.expires_at,
        };

        let mut changes = AuditChanges::new();
        if let Some(range) = ban.address_range {
            changes.set("address_range", range);
        }
        if ban.member_address.is_some() {
            changes.set("with_address", true);
        }
        if let Some(until) = ban.expires_at {
            changes.set("expires_at_ms", until.0);
        }
        let target = match request.user {
            Some(user) => AuditTarget::Member(user),
            None => AuditTarget::Ban(ban.id),
        };
        let mut entries = vec![self.audit_entry(
            actor,
            AuditAction::MemberBanned,
            target,
            changes,
            &ban.reason,
        )];
        if request.user.is_none() {
            entries[0].target_name = ban
                .address_range
                .map(|range| range.to_string())
                .unwrap_or_default();
        }
        // The join codes of the member that are still unused: always, not
        // only when the request asks. A banned member must not come back
        // with a code of their own and a new identity.
        let revoked = match request.user {
            Some(user) => {
                let (revoked, revocations) = self.revoked_codes_of(actor, user, &ban.reason);
                entries.extend(revocations);
                revoked
            }
            None => Vec::new(),
        };
        self.persist(|tx| {
            if let Some(removal) = &removal {
                Self::write_removal(tx, removal)?;
            }
            tx.put_ban(&ban)?;
            for code in &revoked {
                tx.put_join_code(code)?;
            }
            entries.iter().try_for_each(|entry| tx.audit(entry))
        })?;

        self.d.bans.insert(ban.id, ban.clone());
        self.deadline = None;
        if ban.ranges().next().is_some() {
            self.address_bans_dirty = true;
        }
        if let Some(removal) = removal {
            self.apply_removal(
                removal,
                v2::RemovalKind::Banned,
                &ban.reason,
                ban.expires_at,
            );
        }
        for code in revoked {
            let id = code.id;
            self.d.join_codes.insert(id, code);
            self.emit_join_code(id);
        }
        // Whoever else comes from a banned address is closed, not removed.
        // Not the owner and not a local session, whom no ban of an address
        // holds, and nobody on a loopback address, which none covers.
        let covered: Vec<SessionId> = self
            .sessions
            .iter()
            .filter(|(_, session)| self.d.owner != Some(session.user) && !session.local)
            .filter(|(_, session)| ban.covers_address(session.address))
            .map(|(id, _)| *id)
            .collect();
        for session in covered {
            self.close_session(session, CloseCode::Banned);
        }
        Ok(ban)
    }

    /// `BanMember`.
    pub(super) fn ban_member(
        &mut self,
        auth: &Authorized,
        request: &v2::BanMember,
        reason: &str,
    ) -> Result<Reply, Reject> {
        let address_range = match &request.address_range {
            Some(range) => Some(
                IpRange::from_bytes(&range.address, range.prefix_len)
                    .ok_or_else(|| Reject::invalid("address_range: not an address range"))?,
            ),
            None => None,
        };
        // A range can hold many people who did nothing. Naming one takes
        // the standing of the owner (the owner, or a local session); the
        // gate has asked for `BanMembers` only, which a moderator holds.
        // The address of the member who is banned (`with_address`) is one
        // address, or one /64, and stays with `BanMembers`.
        if address_range.is_some() && !self.stands_as_owner(auth.user()) {
            return Err(Reject::not_allowed(RANGE_NEEDS_OWNER));
        }
        let expires_at = (request.duration_seconds != 0).then(|| {
            Timestamp(
                self.now
                    .0
                    .saturating_add(u64::from(request.duration_seconds) * 1000),
            )
        });
        let ban = self.do_ban(
            Some(auth.user()),
            &BanRequest {
                user: (request.user_id != 0).then_some(UserId(request.user_id)),
                address_range,
                with_address: request.with_address,
                expires_at,
                reason: reason.to_owned(),
                revoke_join_codes: request.revoke_join_codes,
            },
        )?;
        Ok(Reply::from(Payload::BanMember(v2::BanResult {
            ban: Some(ban.to_wire()),
        })))
    }

    /// Bans a member, a range of addresses, or both, with the authority of
    /// the host. The least prefix of a range holds for the host too.
    pub fn ban(
        &mut self,
        mut request: BanRequest,
        now: Timestamp,
    ) -> (Result<BanId, HostError>, Outcome) {
        self.begin(now);
        let result = self.host_reason(&request.reason).and_then(|reason| {
            request.reason = reason;
            self.do_ban(None, &request)
        });
        (
            result.map(|ban| ban.id).map_err(HostError::from),
            self.finish(),
        )
    }

    fn do_unban(&mut self, actor: Option<UserId>, ban: BanId, reason: &str) -> Result<(), Reject> {
        let known = self.d.bans.get(&ban).ok_or_else(Reject::not_found)?;
        let has_address = known.ranges().next().is_some();
        let entry = self.audit_entry(
            actor,
            AuditAction::MemberUnbanned,
            AuditTarget::Ban(ban),
            AuditChanges::new(),
            reason,
        );
        self.persist(|tx| {
            tx.delete_ban(ban)?;
            tx.audit(&entry)
        })?;
        self.d.bans.remove(&ban);
        if has_address {
            self.address_bans_dirty = true;
        }
        Ok(())
    }

    /// `UnbanMember`.
    pub(super) fn unban_member(
        &mut self,
        auth: &Authorized,
        request: v2::UnbanMember,
        reason: &str,
    ) -> Result<Reply, Reject> {
        self.do_unban(Some(auth.user()), BanId(request.ban_id), reason)?;
        Ok(Reply::Empty)
    }

    /// Lifts a ban, with the authority of the host.
    pub fn unban(
        &mut self,
        ban: BanId,
        reason: &str,
        now: Timestamp,
    ) -> (Result<(), HostError>, Outcome) {
        self.begin(now);
        let result = self
            .host_reason(reason)
            .and_then(|reason| self.do_unban(None, ban, &reason));
        (result.map_err(HostError::from), self.finish())
    }

    /// The ban in force on this key or address: `Some` with its end,
    /// `None` inside for a ban that does not end. Of several, the one that
    /// lasts longest.
    pub(super) fn ban_on(
        &self,
        key: &parties_identity::PublicKey,
        address: core::net::IpAddr,
    ) -> Option<Option<Timestamp>> {
        let now = self.now;
        let mut found: Option<Option<Timestamp>> = None;
        for ban in self.d.bans.values().filter(|ban| ban.is_active(now)) {
            if !ban.covers(key, address) {
                continue;
            }
            found = Some(match (found, ban.expires_at) {
                (Some(Some(known)), Some(until)) => Some(known.max(until)),
                (Some(None), _) | (_, None) => None,
                (None, Some(until)) => Some(until),
            });
        }
        found
    }

    /// Removes the bans that ran out, with an audit entry of the server.
    pub(super) fn expire_bans(&mut self) {
        let now = self.now;
        let over: Vec<BanId> = self
            .d
            .bans
            .values()
            .filter(|ban| !ban.is_active(now))
            .map(|ban| ban.id)
            .collect();
        for ban in over {
            // A failure is in the outcome; the ban is over either way and
            // is tried again with the next thing that becomes due.
            let _ = self.do_unban(None, ban, "");
        }
    }

    // ------------------------------------------------------------------
    // Timeout
    // ------------------------------------------------------------------

    fn do_timeout(
        &mut self,
        actor: Option<UserId>,
        user: UserId,
        until: Option<Timestamp>,
        reason: &str,
    ) -> Result<(), Reject> {
        let mut member = self.moderated(user)?;
        if until.is_some_and(|until| until <= self.now) {
            return Err(Reject::invalid(
                "the end of the timeout is not in the future",
            ));
        }
        if member.timeout_until == until {
            return Ok(());
        }
        let mut changes = AuditChanges::new();
        changes.change(
            "timeout_until_ms",
            &member.timeout_until.map_or(0, |until| until.0),
            &until.map_or(0, |until| until.0),
        );
        member.timeout_until = until;
        let action = if until.is_some() {
            AuditAction::MemberTimedOut
        } else {
            AuditAction::MemberTimeoutEnded
        };
        let entry = self.audit_entry(actor, action, AuditTarget::Member(user), changes, reason);
        self.store_member(member, Some(&entry))?;
        self.deadline = None;
        self.emit_member_updated(user);
        self.touch_perms(Scope::one(user), Scope::All);
        Ok(())
    }

    /// `TimeoutMember`.
    pub(super) fn timeout_member(
        &mut self,
        auth: &Authorized,
        request: v2::TimeoutMember,
        reason: &str,
    ) -> Result<Reply, Reject> {
        if u64::from(request.duration_seconds) > MAX_TIMEOUT.as_secs() {
            return Err(Reject::invalid("duration_seconds: more than 28 days"));
        }
        let until = (request.duration_seconds != 0).then(|| {
            Timestamp(
                self.now
                    .0
                    .saturating_add(u64::from(request.duration_seconds) * 1000),
            )
        });
        self.do_timeout(Some(auth.user()), UserId(request.user_id), until, reason)?;
        Ok(Reply::Empty)
    }

    /// Times a member out until `until`, or lifts the timeout with `None`,
    /// with the authority of the host. While it lasts the member keeps
    /// only `ViewChannel` and `ReadMessageHistory`: they leave voice at
    /// once, and their permissions come back by themselves when it ends.
    pub fn set_timeout(
        &mut self,
        user: UserId,
        until: Option<Timestamp>,
        reason: &str,
        now: Timestamp,
    ) -> (Result<(), HostError>, Outcome) {
        self.begin(now);
        let result = self
            .host_reason(reason)
            .and_then(|reason| self.do_timeout(None, user, until, &reason));
        (result.map_err(HostError::from), self.finish())
    }

    /// Clears a timeout that ran out, with an audit entry of the server.
    pub(super) fn end_timeout(&mut self, user: UserId) {
        let Some(mut member) = self.d.members.get(&user).cloned() else {
            return;
        };
        let mut changes = AuditChanges::new();
        changes.removed(
            "timeout_until_ms",
            member.timeout_until.map_or(0, |until| until.0),
        );
        member.timeout_until = None;
        let entry = self.audit_entry(
            None,
            AuditAction::MemberTimeoutEnded,
            AuditTarget::Member(user),
            changes,
            "",
        );
        if self.store_member(member, Some(&entry)).is_ok() {
            self.emit_member_updated(user);
        }
        // The permission engine already treats the timeout as over; the
        // member is told either way.
        self.touch_perms(Scope::one(user), Scope::All);
    }

    // ------------------------------------------------------------------
    // Server mute and deafen
    // ------------------------------------------------------------------

    fn do_voice_flag(
        &mut self,
        actor: Option<UserId>,
        user: UserId,
        action: AuditAction,
        value: bool,
        reason: &str,
    ) -> Result<(), Reject> {
        let mut member = self.moderated(user)?;
        let (name, flag) = match action {
            AuditAction::MemberServerDeafened => ("server_deafened", &mut member.server_deafened),
            _ => ("server_muted", &mut member.server_muted),
        };
        if *flag == value {
            return Ok(());
        }
        let mut changes = AuditChanges::new();
        changes.change(name, &*flag, &value);
        *flag = value;
        let entry = self.audit_entry(actor, action, AuditTarget::Member(user), changes, reason);
        self.store_member(member, Some(&entry))?;
        self.emit_member_updated(user);
        self.routing_dirty = true;
        Ok(())
    }

    /// `ServerMute`.
    pub(super) fn server_mute(
        &mut self,
        auth: &Authorized,
        request: v2::ServerMute,
        reason: &str,
    ) -> Result<Reply, Reject> {
        self.do_voice_flag(
            Some(auth.user()),
            UserId(request.user_id),
            AuditAction::MemberServerMuted,
            request.muted,
            reason,
        )?;
        Ok(Reply::Empty)
    }

    /// `ServerDeafen`.
    pub(super) fn server_deafen(
        &mut self,
        auth: &Authorized,
        request: v2::ServerDeafen,
        reason: &str,
    ) -> Result<Reply, Reject> {
        self.do_voice_flag(
            Some(auth.user()),
            UserId(request.user_id),
            AuditAction::MemberServerDeafened,
            request.deafened,
            reason,
        )?;
        Ok(Reply::Empty)
    }

    /// Server-mutes a member, or lifts the mute, with the authority of the
    /// host: none of their audio is forwarded, in any channel, until it is
    /// lifted.
    pub fn set_server_mute(
        &mut self,
        user: UserId,
        muted: bool,
        reason: &str,
        now: Timestamp,
    ) -> (Result<(), HostError>, Outcome) {
        self.begin(now);
        let result = self.host_reason(reason).and_then(|reason| {
            self.do_voice_flag(None, user, AuditAction::MemberServerMuted, muted, &reason)
        });
        (result.map_err(HostError::from), self.finish())
    }

    /// Server-deafens a member, or lifts it, with the authority of the
    /// host: they receive no audio.
    pub fn set_server_deafen(
        &mut self,
        user: UserId,
        deafened: bool,
        reason: &str,
        now: Timestamp,
    ) -> (Result<(), HostError>, Outcome) {
        self.begin(now);
        let result = self.host_reason(reason).and_then(|reason| {
            self.do_voice_flag(
                None,
                user,
                AuditAction::MemberServerDeafened,
                deafened,
                &reason,
            )
        });
        (result.map_err(HostError::from), self.finish())
    }

    // ------------------------------------------------------------------
    // Nickname and picture
    // ------------------------------------------------------------------

    /// `SetNickname`: one's own name on this server, or someone else's.
    /// Only the second is recorded in the audit log.
    pub(super) fn set_nickname(
        &mut self,
        auth: &Authorized,
        request: &v2::SetNickname,
        reason: &str,
    ) -> Result<Reply, Reject> {
        let own = request.user_id == 0;
        let user = if own {
            auth.user()
        } else {
            UserId(request.user_id)
        };
        let nickname = text::nickname(&request.nickname)
            .map_err(|error| Reject::invalid(&format!("nickname: {error}")))?
            .map(|nickname| nickname.into_owned())
            .unwrap_or_default();
        let mut member = if own {
            self.d
                .members
                .get(&user)
                .cloned()
                .ok_or_else(Reject::not_found)?
        } else {
            self.moderated(user)?
        };
        if member.nickname == nickname {
            return Ok(Reply::Empty);
        }
        let entry = (!own).then(|| {
            let mut changes = AuditChanges::new();
            changes.change("nickname", &member.nickname, &nickname);
            self.audit_entry(
                Some(auth.user()),
                AuditAction::NicknameChanged,
                AuditTarget::Member(user),
                changes,
                reason,
            )
        });
        member.nickname = nickname;
        self.store_member(member, entry.as_ref())?;
        self.emit_member_updated(user);
        Ok(Reply::Empty)
    }

    /// `RemovePicture`.
    pub(super) fn remove_picture(
        &mut self,
        auth: &Authorized,
        request: v2::RemovePicture,
        reason: &str,
    ) -> Result<Reply, Reject> {
        let user = UserId(request.user_id);
        let mut member = self.moderated(user)?;
        if member.picture.is_none() {
            return Ok(Reply::Empty);
        }
        member.picture = None;
        let entry = self.audit_entry(
            Some(auth.user()),
            AuditAction::PictureRemoved,
            AuditTarget::Member(user),
            AuditChanges::new(),
            reason,
        );
        self.replace_profile(member, None, Some(&entry))?;
        // The sessions of the member no longer owe a picture either.
        for session in self.sessions_of(user) {
            if let Some(session) = self.sessions.get_mut(&session) {
                session.wanted_picture = None;
            }
        }
        Ok(Reply::Empty)
    }

    // ------------------------------------------------------------------
    // Voice: move and disconnect
    // ------------------------------------------------------------------

    /// The sessions of a member that are in voice: the one named, or all
    /// of them.
    fn seated(&self, user: UserId, session: u64) -> Result<Vec<SessionId>, Reject> {
        let seated: Vec<SessionId> = self
            .sessions_of(user)
            .into_iter()
            .filter(|id| {
                self.sessions
                    .get(id)
                    .is_some_and(|session| session.seat.is_some())
            })
            .collect();
        if session != 0 {
            let named = SessionId(session);
            return if seated.contains(&named) {
                Ok(vec![named])
            } else {
                Err(Reject::not_found())
            };
        }
        if seated.is_empty() {
            return Err(Reject::precondition("the member is in no voice channel"));
        }
        Ok(seated)
    }

    /// Writes the audit entry of an action that changes nothing the
    /// database holds: who sits in which voice channel.
    fn log_only(&mut self, entry: &AuditEntry) -> Result<(), Reject> {
        self.persist(|tx| tx.audit(entry))
    }

    /// `MoveMember`: to another voice channel, one the actor may connect
    /// to and the member may be in.
    pub(super) fn move_member(
        &mut self,
        auth: &Authorized,
        request: v2::MoveMember,
        reason: &str,
    ) -> Result<Reply, Reject> {
        let user = UserId(request.user_id);
        let destination = ChannelId(request.channel_id);
        self.moderated(user)?;
        let needed = Permissions::VIEW_CHANNEL | Permissions::CONNECT;
        let channel = self
            .d
            .channels
            .get(&destination)
            .ok_or_else(Reject::not_found)?;
        let actor = self
            .perm(auth.user())
            .ok_or_else(|| Reject::precondition("the session has no member"))?
            .in_channel(channel, self.now);
        if !actor.contains(Permissions::VIEW_CHANNEL) {
            return Err(Reject::not_found());
        }
        if channel.kind != ChannelKind::Voice {
            return Err(Reject::invalid("channel_id: not a voice channel"));
        }
        parties_perm::require(actor, needed)?;
        // Everyone in a voice channel may be there: the member is not
        // moved to where their own permissions would take them out again.
        let target = self
            .perm(user)
            .ok_or_else(Reject::not_found)?
            .in_channel(channel, self.now);
        if !target.contains(needed) {
            return Err(Reject::precondition(
                "the member may not be in that voice channel",
            ));
        }

        let sessions = self.seated(user, request.session_id)?;
        let moving: Vec<SessionId> = sessions
            .into_iter()
            .filter(|session| self.session_voice_channel(*session) != Some(destination))
            .collect();
        if moving.is_empty() {
            return Ok(Reply::Empty);
        }
        let mut changes = AuditChanges::new();
        changes.set("channel_id", destination.0);
        let entry = self.audit_entry(
            Some(auth.user()),
            AuditAction::MemberMoved,
            AuditTarget::Member(user),
            changes,
            reason,
        );
        self.log_only(&entry)?;
        for session in moving {
            let Some(seat) = self
                .sessions
                .get(&session)
                .and_then(|session| session.seat.clone())
            else {
                continue;
            };
            let from = self.vacate(session);
            if let Some(live) = self.sessions.get_mut(&session) {
                live.seat = Some(Seat {
                    channel: destination,
                    ..seat
                });
            }
            self.rooms.entry(destination).or_default().insert(session);
            self.routing_dirty = true;
            self.emit_voice(session, from, Some(destination));
        }
        Ok(Reply::Empty)
    }

    /// `DisconnectMember`: out of voice.
    pub(super) fn disconnect_member(
        &mut self,
        auth: &Authorized,
        request: v2::DisconnectMember,
        reason: &str,
    ) -> Result<Reply, Reject> {
        let user = UserId(request.user_id);
        self.moderated(user)?;
        let sessions = self.seated(user, request.session_id)?;
        let entry = self.audit_entry(
            Some(auth.user()),
            AuditAction::MemberDisconnected,
            AuditTarget::Member(user),
            AuditChanges::new(),
            reason,
        );
        self.log_only(&entry)?;
        for session in sessions {
            self.leave_voice(session);
        }
        Ok(Reply::Empty)
    }

    // ------------------------------------------------------------------
    // Pictures
    // ------------------------------------------------------------------

    /// The picture the server asked a session to upload: the hash the
    /// session announced and the server does not hold. The network part
    /// accepts a picture upload from the session only for this hash.
    #[must_use]
    pub fn picture_wanted(&self, session: SessionId) -> Option<PictureHash> {
        self.sessions.get(&session)?.wanted_picture
    }

    /// Stores a picture the network part received from `session` on a
    /// picture upload stream. The network part has checked what needs a
    /// decoder: that the bytes are an image of the format given, with the
    /// dimensions of a profile picture
    /// (`docs/rust-rewrite/13-profiles-access-and-hardware-keys.md`
    /// section 3.4). The world checks the rest: the session was asked for
    /// this picture, it is not larger than a picture may be, and its bytes
    /// have the hash. The picture becomes the member's, and everyone is
    /// told.
    ///
    /// The bytes are kept in the database, one row per distinct hash, and
    /// handed out by `FetchPicture`.
    pub fn picture_stored(
        &mut self,
        session: SessionId,
        hash: PictureHash,
        format: PictureType,
        data: &[u8],
        now: Timestamp,
    ) -> (Result<(), HostError>, Outcome) {
        self.begin(now);
        let result = self.picture_stored_inner(session, hash, format, data);
        (result.map_err(HostError::from), self.finish())
    }

    fn picture_stored_inner(
        &mut self,
        session: SessionId,
        hash: PictureHash,
        format: PictureType,
        data: &[u8],
    ) -> Result<(), Reject> {
        let live = self.sessions.get(&session).ok_or_else(Reject::not_found)?;
        let user = live.user;
        if live.wanted_picture != Some(hash) || !self.d.settings.pictures_enabled {
            return Err(Reject::precondition(
                "the session was not asked for this picture",
            ));
        }
        if data.is_empty() || data.len() > MAX_PICTURE_LEN {
            return Err(Reject::invalid("a picture has 1 byte to 128 KiB"));
        }
        if Sha512::digest(data).as_slice() != hash.as_bytes() {
            return Err(Reject::invalid("the picture does not have the hash"));
        }
        let mut member = self
            .d
            .members
            .get(&user)
            .cloned()
            .ok_or_else(Reject::not_found)?;
        member.picture = Some(hash);
        let info = PictureInfo {
            size: u32::try_from(data.len()).unwrap_or(u32::MAX),
            media_type: format,
            added_at: self.now,
        };
        self.replace_profile(member, Some((hash, info, data)), None)?;
        if let Some(live) = self.sessions.get_mut(&session) {
            live.wanted_picture = None;
        }
        Ok(())
    }

    /// Whether a member other than `except` refers to a picture.
    pub(super) fn picture_in_use(&self, hash: &PictureHash, except: UserId) -> bool {
        self.d
            .members
            .values()
            .any(|member| member.id != except && member.picture.as_ref() == Some(hash))
    }

    /// Stores a member whose name or picture changed, drops a picture
    /// nobody refers to any more, and tells everyone.
    pub(super) fn replace_profile(
        &mut self,
        member: MemberState,
        new_picture: Option<(PictureHash, PictureInfo, &[u8])>,
        entry: Option<&AuditEntry>,
    ) -> Result<(), Reject> {
        let user = member.id;
        let old = self.d.members.get(&user).and_then(|stored| stored.picture);
        let unreferenced = old
            .filter(|old| member.picture != Some(*old))
            .filter(|old| !self.picture_in_use(old, user));
        self.persist(|tx| {
            if let Some((hash, info, data)) = &new_picture {
                tx.put_picture(hash, info, data)?;
            }
            tx.put_member(&member)?;
            if let Some(hash) = &unreferenced {
                tx.delete_picture(hash)?;
            }
            entry.map_or(Ok(()), |entry| tx.audit(entry))
        })?;
        if let Some((hash, info, _)) = new_picture {
            self.d.pictures.insert(hash, info);
        }
        self.d.members.insert(user, member);
        if let Some(hash) = unreferenced {
            self.d.pictures.remove(&hash);
        }
        self.emit_member_updated(user);
        Ok(())
    }

    // ------------------------------------------------------------------
    // Join codes over time
    // ------------------------------------------------------------------

    /// Announces the join codes that expired, and forgets the ones that
    /// expired long ago.
    pub(super) fn expire_join_codes(&mut self) {
        let now = self.now;
        let due: Vec<JoinCodeId> = self
            .d
            .join_codes
            .values()
            .filter(|code| code.expires_at <= now && !self.expiry_announced.contains(&code.id))
            .map(|code| code.id)
            .collect();
        for id in due {
            self.expiry_announced.insert(id);
            let expired = self
                .d
                .join_codes
                .get(&id)
                .is_some_and(|code| code.status(now) == JoinCodeStatus::Expired);
            if expired {
                self.emit_join_code(id);
            }
        }

        let forgotten: BTreeSet<JoinCodeId> = self
            .d
            .join_codes
            .values()
            .filter(|code| code.expires_at.0.saturating_add(JOIN_CODE_RETENTION_MS) <= now.0)
            .map(|code| code.id)
            .collect();
        for id in forgotten {
            if self.persist(|tx| tx.delete_join_code(id)).is_ok()
                && let Some(code) = self.d.join_codes.remove(&id)
            {
                self.codes.remove(&code.code_hash);
                self.expiry_announced.remove(&id);
            }
        }
    }
}
