//! The requests of the area "Server": the runtime settings, join codes,
//! the claim of ownership and the statistics
//! (`docs/architecture/03-protocol-v2.md` section 5.4,
//! `docs/architecture/07-server-management.md`,
//! `docs/architecture/13-profiles-access-and-hardware-keys.md` section 5).
//!
//! Settings are validated one by one and against each other; a refusal
//! names the field (`docs/architecture/07-server-management.md` section 9).
//! What the host fixed is a ceiling no setting passes.
//!
//! A join code is shown once, in the response to `CreateJoinCode`: the
//! whole code, with the address the host configured as the server's public
//! one, the port, the secret and the hash of the server's key. The server
//! keeps a hash of the secret. A server whose host configured no public address makes no
//! join codes, and says why.
//!
//! A server without an owner gets one through a join code too: the host
//! asks the world for one ([`World::issue_owner_code`]) and prints it;
//! whoever joins with it becomes the owner, and the code is spent. The
//! world keeps a hash of its secret. Who owns a server that has an owner is
//! decided on its host (decision D-27).
//!
//! `FetchServerStats` is answered with the figures the world knows. The
//! network part fills in the three it alone knows before it sends the
//! response: `unauthenticated_connections`, `ingress_bps`, `egress_bps`
//! (`gate::completed_by_connection`).

use std::collections::BTreeSet;

use parties_identity::handshake::{PASSWORD_KEY_LEN, PasswordKdfParams};
use parties_identity::level::MAX_IDENTITY_LEVEL;
use parties_identity::{JoinCode, JoinLink};
use parties_perm::{ChannelId, Permissions, RoleId, Timestamp, UserId, check_assign_role, require};
use parties_proto::ids::JoinCodeId;
use parties_proto::limits::{
    DEFAULT_JOIN_CODE_LIFETIME, MAX_JOIN_CODE_USES, MAX_MESSAGE_CHARS_CEILING,
    MIN_AUDIT_RETENTION_DAYS,
};
use parties_proto::text;
use parties_proto::v2::{self, response::Payload};

use super::access::{Authorized, Perm, Reject, Reply, field};
use super::admission::join_code_hash;
use super::moderation::HostError;
use super::{Scope, World};
use crate::audit::{AuditAction, AuditChanges, AuditTarget};
use crate::bounds::{
    MAX_JOIN_CODE_LIFETIME_SECONDS, MAX_JOIN_CODE_ROLES, MAX_JOIN_CODES, MAX_NEW_MEMBER_PERIOD_MS,
    MAX_RETENTION_DAYS, MAX_SLOW_MODE_SECONDS, MIN_JOIN_CODE_LIFETIME_SECONDS,
};
use crate::model::{
    ChannelKind, JoinCodeRecord, JoinCodeStatus, OwnerCode, PictureHash, PictureInfo,
    limits_to_json,
};
use crate::outcome::Outcome;
use crate::routing::TrackKind;
use crate::settings::{
    JoinPassword, JoinPolicy, QueryVisibility, Settings, caps_from_wire, new_members_from_wire,
};
use crate::storage::OwnerKeyMarks;

/// A retention in days: 0 keeps, and nothing is kept longer than ten
/// years by a number.
fn retention(field: &str, days: u32, floor: u32) -> Result<u32, Reject> {
    if days != 0 && days < floor {
        return Err(Reject::invalid(&format!("{field}: less than {floor} days")));
    }
    if days > MAX_RETENTION_DAYS {
        return Err(Reject::invalid(&format!("{field}: more than ten years")));
    }
    Ok(days)
}

/// What a member is told who asks for a join code on a server whose host
/// configured no public address.
pub const NO_PUBLIC_ADDRESS: &str = "the server has no public address configured, so it cannot make join codes: its host sets `address` under `[public]` in server.toml";

/// What a member is told who sets a minimum identity level above zero.
pub const MIN_IDENTITY_LEVEL_UNSUPPORTED: &str =
    "min_identity_level: a level above 0 is not supported yet: no client can meet one";

/// How often the secret of a new join code is drawn again when its hash is
/// taken. With fifty random bits a second draw is already not expected to
/// happen.
const JOIN_CODE_DRAWS: usize = 4;

impl World {
    /// A channel a setting may name: a text channel the member who asks can
    /// see. 0 stands for none.
    fn setting_channel(
        &self,
        auth: &Authorized,
        id: u64,
        field: &str,
    ) -> Result<Option<ChannelId>, Reject> {
        if id == 0 {
            return Ok(None);
        }
        let id = ChannelId(id);
        let channel = self
            .d
            .channels
            .get(&id)
            .filter(|_| self.session_sees(auth.session(), id))
            .ok_or_else(Reject::not_found)?;
        if channel.kind != ChannelKind::Text {
            return Err(Reject::invalid(&format!("{field}: not a text channel")));
        }
        Ok(Some(id))
    }

    /// `UpdateServerSettings`: the runtime settings.
    pub(super) fn update_server_settings(
        &mut self,
        auth: &Authorized,
        request: &v2::UpdateServerSettings,
        reason: &str,
    ) -> Result<Reply, Reject> {
        let current = self.d.settings.clone();
        if request.base_revision != current.revision {
            let settings = self.settings_for(auth.session());
            return Err(
                Reject::conflict("the settings changed in the meantime").with_payload(Some(
                    Payload::UpdateServerSettings(v2::UpdateServerSettingsResult {
                        settings,
                        picture_wanted: false,
                    }),
                )),
            );
        }

        let mut next = current.clone();
        let mut changes = AuditChanges::new();
        if let Some(value) = &request.name {
            next.name = field("name", text::server_name(value))?;
        }
        if let Some(value) = &request.description {
            next.description = field("description", text::description(value))?;
        }
        if let Some(value) = request.default_channel_id {
            next.default_channel = self.setting_channel(auth, value, "default_channel_id")?;
        }
        if let Some(value) = request.join_policy {
            next.join_policy = JoinPolicy::from_wire(value)
                .ok_or_else(|| Reject::invalid("join_policy: unknown"))?;
        }
        if let Some(password) = &request.join_password {
            let kdf = password
                .kdf
                .as_ref()
                .ok_or_else(|| Reject::invalid("join_password: no parameters"))?;
            if kdf.algorithm != v2::KdfAlgorithm::Argon2id as i32 {
                return Err(Reject::invalid("join_password: unknown algorithm"));
            }
            // The bounds keep a proof from being cheap to attack and a
            // client from being exhausted
            // (docs/architecture/04-connection-security.md section 5.3).
            let params =
                PasswordKdfParams::new(kdf.memory_kib, kdf.iterations, kdf.parallelism, &kdf.salt)
                    .map_err(|error| Reject::invalid(&format!("join_password: {error}")))?;
            let key = <[u8; PASSWORD_KEY_LEN]>::try_from(password.key.as_ref())
                .map_err(|_| Reject::invalid("join_password: the key does not have 32 bytes"))?;
            next.join_password = Some(JoinPassword::new(params, key));
            changes.secret("join_password");
        }
        if let Some(value) = request.min_identity_level {
            if value > MAX_IDENTITY_LEVEL {
                return Err(Reject::invalid("min_identity_level: more than 256"));
            }
            // No client computes the counter a level needs, so a level
            // above zero would keep every new identity out and tell it
            // nothing it can act on. The setting is refused until one
            // does.
            if value != 0 {
                return Err(Reject::unsupported(MIN_IDENTITY_LEVEL_UNSUPPORTED));
            }
            next.min_identity_level = value;
        }
        if let Some(policy) = &request.new_members {
            let policy = new_members_from_wire(policy)
                .ok_or_else(|| Reject::invalid("new_members: the mask has bit 63 set"))?;
            if policy.period_ms > MAX_NEW_MEMBER_PERIOD_MS {
                return Err(Reject::invalid(
                    "new_members: a period of more than 30 days",
                ));
            }
            next.new_members = policy;
        }
        if let Some(value) = request.max_members {
            next.max_members = value;
        }
        if let Some(value) = request.max_sessions {
            if value > self.config.max_sessions {
                return Err(Reject::invalid(
                    "max_sessions: above the ceiling of the host",
                ));
            }
            next.max_sessions = value;
        }
        if let Some(value) = request.max_sessions_per_member {
            next.max_sessions_per_member = value;
        }
        if let Some(value) = request.query_visibility {
            next.query_visibility = QueryVisibility::from_wire(value)
                .ok_or_else(|| Reject::invalid("query_visibility: unknown"))?;
        }
        if let Some(caps) = &request.limit_caps {
            next.limit_caps = caps_from_wire(caps);
        }
        if let Some(value) = request.speaker_limit {
            next.speaker_limit = value;
        }
        if let Some(value) = request.pictures_enabled {
            next.pictures_enabled = value;
        }
        if let Some(value) = request.show_last_seen {
            next.show_last_seen = value;
        }
        if let Some(value) = request.max_join_code_lifetime_seconds {
            if !(MIN_JOIN_CODE_LIFETIME_SECONDS..=MAX_JOIN_CODE_LIFETIME_SECONDS).contains(&value) {
                return Err(Reject::invalid(
                    "max_join_code_lifetime_seconds: between a minute and a year",
                ));
            }
            next.max_join_code_lifetime_seconds = value;
        }
        if let Some(value) = request.max_unused_join_codes_per_member {
            next.max_unused_join_codes_per_member = value;
        }
        // The picture: a hash the server holds becomes the picture at
        // once. For one it does not hold the session is asked for the
        // bytes, and the picture changes when they arrive
        // (`World::picture_stored`).
        let mut wanted = None;
        if let Some(bytes) = &request.picture_sha512 {
            if bytes.is_empty() {
                next.picture = None;
            } else {
                let hash = PictureHash::from_slice(bytes)
                    .ok_or_else(|| Reject::invalid("picture_sha512: not 64 bytes"))?;
                if self.d.pictures.contains_key(&hash) {
                    next.picture = Some(hash);
                } else {
                    wanted = Some(hash);
                }
            }
            // What an earlier request asked for is no longer wanted.
            if let Some(session) = self.sessions.get_mut(&auth.session()) {
                session.wanted_server_picture = wanted;
            }
        }
        let picture_wanted = wanted.is_some();
        if let Some(value) = request.max_message_chars {
            if value > MAX_MESSAGE_CHARS_CEILING {
                return Err(Reject::invalid("max_message_chars: more than 8000"));
            }
            next.max_message_chars = value;
        }
        if let Some(value) = request.default_slow_mode_seconds {
            if value > MAX_SLOW_MODE_SECONDS {
                return Err(Reject::invalid(
                    "default_slow_mode_seconds: more than six hours",
                ));
            }
            next.default_slow_mode_seconds = value;
        }
        if let Some(value) = request.message_retention_days {
            next.message_retention_days = retention("message_retention_days", value, 0)?;
        }
        if let Some(value) = request.file_retention_days {
            next.file_retention_days = retention("file_retention_days", value, 0)?;
        }
        if let Some(value) = request.file_storage_quota {
            let ceiling = self.config.max_file_storage;
            if ceiling != 0 && value > ceiling {
                return Err(Reject::invalid(
                    "file_storage_quota: above the ceiling of the host",
                ));
            }
            next.file_storage_quota = value;
        }
        if let Some(value) = request.audit_retention_days {
            next.audit_retention_days =
                retention("audit_retention_days", value, MIN_AUDIT_RETENTION_DAYS)?;
        }

        // Settings that depend on each other.
        if next.join_policy == JoinPolicy::Password && next.join_password.is_none() {
            return Err(Reject::invalid(
                "join_policy: the password policy needs a join password",
            ));
        }
        if next == current {
            return Ok(Reply::Settings { picture_wanted });
        }
        next.revision += 1;
        record_settings(&mut changes, &current, &next);
        let entry = self.audit_by(
            auth,
            AuditAction::ServerUpdated,
            AuditTarget::Server,
            changes,
            reason,
        );
        let dropped = self.picture_left_by_server(&current, &next);
        self.persist(|tx| {
            tx.put_settings(&next)?;
            if let Some(hash) = &dropped {
                tx.delete_picture(hash)?;
            }
            tx.audit(&entry)
        })?;
        if let Some(hash) = dropped {
            self.d.pictures.remove(&hash);
        }

        let resolution_changed =
            next.new_members != current.new_members || next.limit_caps != current.limit_caps;
        let routing_changed = next.speaker_limit != current.speaker_limit;
        let retention_changed = (
            next.message_retention_days,
            next.file_retention_days,
            next.file_storage_quota,
            next.audit_retention_days,
        ) != (
            current.message_retention_days,
            current.file_retention_days,
            current.file_storage_quota,
            current.audit_retention_days,
        );
        self.d.settings = next;
        self.emit_settings();
        if retention_changed {
            self.retention_changed();
        }
        if resolution_changed {
            self.touch_perms(Scope::All, Scope::All);
            self.deadline = None;
        }
        if routing_changed {
            self.routing_dirty = true;
        }
        Ok(Reply::Settings { picture_wanted })
    }

    /// The picture the server no longer needs to hold once `next` replaced
    /// `current`: the old picture of the server, when it changed and no
    /// member has the same one.
    fn picture_left_by_server(&self, current: &Settings, next: &Settings) -> Option<PictureHash> {
        current
            .picture
            .filter(|old| next.picture != Some(*old))
            .filter(|old| {
                !self
                    .d
                    .members
                    .values()
                    .any(|member| member.picture.as_ref() == Some(old))
            })
    }

    /// The bytes of the picture a member named for the server arrived
    /// ([`World::picture_stored`]): it becomes the picture of the server,
    /// the change is written to the audit log in the member's name, and
    /// everyone is told. `new` is the picture when the server did not hold
    /// it yet.
    pub(super) fn set_server_picture(
        &mut self,
        user: UserId,
        hash: PictureHash,
        new: Option<(PictureInfo, &[u8])>,
    ) -> Result<(), Reject> {
        let current = self.d.settings.clone();
        let mut next = current.clone();
        next.picture = Some(hash);
        if next == current {
            return Ok(());
        }
        next.revision += 1;
        let mut changes = AuditChanges::new();
        record_settings(&mut changes, &current, &next);
        let entry = self.audit_entry(
            Some(user),
            AuditAction::ServerUpdated,
            AuditTarget::Server,
            changes,
            "",
        );
        let dropped = self.picture_left_by_server(&current, &next);
        self.persist(|tx| {
            if let Some((info, data)) = &new {
                tx.put_picture(&hash, info, data)?;
            }
            tx.put_settings(&next)?;
            if let Some(old) = &dropped {
                tx.delete_picture(old)?;
            }
            tx.audit(&entry)
        })?;
        if let Some((info, _)) = new {
            self.d.pictures.insert(hash, info);
        }
        if let Some(old) = dropped {
            self.d.pictures.remove(&old);
        }
        self.d.settings = next;
        self.emit_settings();
        Ok(())
    }

    /// `CreateJoinCode`: a code that admits new identities, single-use
    /// unless the member holds `ManageJoinCodes`, with roles the member
    /// could assign anyway (H3, H4).
    pub(super) fn create_join_code(
        &mut self,
        auth: &Authorized,
        request: &v2::CreateJoinCode,
        reason: &str,
    ) -> Result<Reply, Reject> {
        let now = self.now;
        let user = auth.user();
        // A code says where the server is. A server that was not told
        // makes none, rather than one that works from nowhere or only from
        // where its creator happens to be.
        if self.config.public_address.is_none() {
            return Err(Reject::precondition(NO_PUBLIC_ADDRESS));
        }
        let label = field("label", text::label(&request.label))?;
        let max_uses = request.max_uses.max(1);
        if max_uses > 1 {
            require(auth.held(), Permissions::MANAGE_JOIN_CODES)?;
        }
        if max_uses > MAX_JOIN_CODE_USES {
            return Err(Reject::invalid("max_uses: more than a code can have"));
        }
        let longest = self.d.settings.max_join_code_lifetime_seconds;
        let lifetime = match request.lifetime_seconds {
            0 => u32::try_from(DEFAULT_JOIN_CODE_LIFETIME.as_secs())
                .unwrap_or(longest)
                .min(longest),
            seconds if seconds > longest => {
                return Err(Reject::invalid(
                    "lifetime_seconds: longer than the server allows",
                ));
            }
            seconds => seconds,
        };

        let roles: BTreeSet<RoleId> = request.role_ids.iter().map(|id| RoleId(*id)).collect();
        if roles.len() != request.role_ids.len() {
            return Err(Reject::invalid("role_ids: a role is named twice"));
        }
        if roles.len() > MAX_JOIN_CODE_ROLES {
            return Err(Reject::invalid("role_ids: too many"));
        }
        let actor = self
            .perm(user)
            .ok_or_else(|| Reject::precondition("the session has no member"))?;
        // Whoever redeems the code is a new member without a role.
        let newcomer = Perm::stranger(&self.d, self.everyone);
        for role in &roles {
            let role = self.d.roles.get(role).ok_or_else(Reject::not_found)?;
            check_assign_role(
                &actor.member(),
                &newcomer.member(),
                actor.server(),
                now,
                &role.role,
            )?;
        }

        let cap =
            usize::try_from(self.d.settings.max_unused_join_codes_per_member).unwrap_or(usize::MAX);
        let unused = self
            .d
            .join_codes
            .values()
            .filter(|code| code.creator == user && code.status(now) == JoinCodeStatus::Active)
            .count();
        if cap > 0 && unused >= cap {
            return Err(Reject::limit(
                "the member holds as many unused join codes as the server allows",
            ));
        }
        if self.d.join_codes.len() >= MAX_JOIN_CODES {
            return Err(Reject::limit("the server keeps no more join codes"));
        }

        let Some((code, code_hash)) = self.draw_secret() else {
            return Err(Reject::internal());
        };
        // The public address was there a moment ago.
        let Some(whole) = self.join_link(Some(code)) else {
            return Err(Reject::internal());
        };
        let record = JoinCodeRecord {
            id: JoinCodeId(self.next_id()),
            code_hash,
            label,
            creator: user,
            max_uses,
            expires_at: Timestamp(now.0.saturating_add(u64::from(lifetime) * 1000)),
            revoked_at: None,
            roles: roles.into_iter().collect(),
            redeemed_by: Vec::new(),
        };
        let id = record.id;
        let mut changes = AuditChanges::new();
        changes.set("label", &record.label);
        changes.set("max_uses", max_uses);
        changes.set("expires_at_ms", record.expires_at.0);
        if !record.roles.is_empty() {
            changes.set(
                "roles",
                record
                    .roles
                    .iter()
                    .map(|role| role.0.to_string())
                    .collect::<Vec<_>>()
                    .join(","),
            );
        }
        let mut entry = self.audit_by(
            auth,
            AuditAction::JoinCodeCreated,
            AuditTarget::JoinCode(id),
            changes,
            reason,
        );
        entry.target_name.clone_from(&record.label);
        self.persist(|tx| {
            tx.put_join_code(&record)?;
            tx.audit(&entry)
        })?;
        let join_code = self.wire_join_code(&record);
        self.codes.insert(code_hash, id);
        self.d.join_codes.insert(id, record);
        self.deadline = None;
        self.emit_join_code(id);
        Ok(Reply::from(Payload::CreateJoinCode(
            v2::CreateJoinCodeResult {
                join_code: Some(join_code),
                code: whole.to_code().as_str().to_owned(),
            },
        )))
    }

    /// `RevokeJoinCode`: a code that is still active stops admitting
    /// anyone. One's own code needs no permission, someone else's needs
    /// `ManageJoinCodes`.
    pub(super) fn revoke_join_code(
        &mut self,
        auth: &Authorized,
        request: v2::RevokeJoinCode,
        reason: &str,
    ) -> Result<Reply, Reject> {
        let id = JoinCodeId(request.join_code_id);
        let mut record = self
            .d
            .join_codes
            .get(&id)
            .cloned()
            .ok_or_else(Reject::not_found)?;
        if record.creator != auth.user() {
            require(auth.held(), Permissions::MANAGE_JOIN_CODES)?;
        }
        if record.status(self.now) != JoinCodeStatus::Active {
            return Err(Reject::precondition("the join code is no longer active"));
        }
        record.revoked_at = Some(self.now);
        let entry = self.audit_by(
            auth,
            AuditAction::JoinCodeRevoked,
            AuditTarget::JoinCode(id),
            AuditChanges::new(),
            reason,
        );
        self.persist(|tx| {
            tx.put_join_code(&record)?;
            tx.audit(&entry)
        })?;
        self.d.join_codes.insert(id, record);
        self.emit_join_code(id);
        Ok(Reply::Empty)
    }

    // ------------------------------------------------------------------
    // Ownership
    // ------------------------------------------------------------------

    /// The whole join code of this server for `secret`, or the code that
    /// only says where the server is and which key it has: the address the
    /// host configured, the port (the configured public port; without one,
    /// the port the server listens on) and the hash of the server's
    /// identity key. `None` when the host configured no public address.
    #[must_use]
    pub fn join_link(&self, secret: Option<JoinCode>) -> Option<JoinLink> {
        let public = self.config.public_address.as_ref()?;
        let port = public.port.or(self.listen_port).unwrap_or(self.config.port);
        JoinLink::new(
            public.host.clone(),
            port,
            secret,
            self.config.server_identity,
        )
        .ok()
    }

    /// The network part listens on `port`: what a join code names when the
    /// host configured a public address without a port.
    pub const fn listening_on(&mut self, port: u16) {
        self.listen_port = Some(port);
    }

    /// A secret no join code of the server has yet, and its stored form.
    fn draw_secret(&self) -> Option<(JoinCode, [u8; 32])> {
        (0..JOIN_CODE_DRAWS).find_map(|_| {
            let code = JoinCode::generate();
            let hash = join_code_hash(&code);
            let taken = self.codes.contains_key(&hash)
                || self
                    .d
                    .owner_code
                    .is_some_and(|owner| owner.secret_hash == hash);
            (!taken).then_some((code, hash))
        })
    }

    /// Makes the join code of a server that has no owner and returns its
    /// secret: whoever joins with it becomes the owner, whatever the join
    /// policy, and the code is spent by that
    /// (`docs/architecture/07-server-management.md` section 2). It does not
    /// expire: it is good until it is used, until the server gets an owner
    /// another way, or until it is issued again, which replaces it. The
    /// world keeps a hash. [`World::join_link`] makes the code the host
    /// prints.
    ///
    /// It is for a server whose host names no owner key. Where the
    /// configuration names one that is in effect
    /// ([`World::owner_key_in_effect`]), that key becomes the owner when
    /// it signs in (decision D-27), and no code makes an owner.
    ///
    /// # Errors
    ///
    /// [`HostError::FailedPrecondition`] when the server has an owner or
    /// its configuration names one, [`HostError::NoRandomness`] when no
    /// unused secret could be drawn, [`HostError::Storage`] when the
    /// database failed.
    pub fn issue_owner_code(&mut self, now: Timestamp) -> (Result<JoinCode, HostError>, Outcome) {
        self.begin(now);
        let result = self.issue_owner_code_inner();
        (result, self.finish())
    }

    fn issue_owner_code_inner(&mut self) -> Result<JoinCode, HostError> {
        if self.d.owner.is_some() || self.owner_key.is_some() {
            return Err(HostError::FailedPrecondition);
        }
        let (code, secret_hash) = self.draw_secret().ok_or(HostError::NoRandomness)?;
        let owner_code = OwnerCode { secret_hash };
        self.persist(|tx| tx.put_owner_code(Some(&owner_code)))
            .map_err(|_| HostError::Storage)?;
        self.d.owner_code = Some(owner_code);
        Ok(code)
    }

    /// Takes the ownership away, for `parties-server owner reset` on the
    /// host (`docs/architecture/07-server-management.md` section 2): the
    /// server has no owner and no join code that makes one afterwards; the
    /// caller issues one with [`World::issue_owner_code`]. The change is audited as
    /// a change of owner without an actor, with `reason`. Returns the owner
    /// there was.
    ///
    /// A reset is not undone by the configuration. The owner key the
    /// configuration names (the one of this world, or else the one a world
    /// was last opened with) is set aside in the database: for as long as
    /// the configuration goes on naming that key it names nobody, and
    /// every start says so ([`super::StartNotice::OwnerKeySetAside`]). It is in
    /// effect again once the line names another key, and it is forgotten
    /// when the server has an owner again.
    ///
    /// # Errors
    ///
    /// [`HostError::Storage`] when the database failed.
    pub fn reset_owner(
        &mut self,
        reason: &str,
        now: Timestamp,
    ) -> (Result<Option<UserId>, HostError>, Outcome) {
        self.begin(now);
        let result = self.reset_owner_inner(reason);
        (result, self.finish())
    }

    fn reset_owner_inner(&mut self, reason: &str) -> Result<Option<UserId>, HostError> {
        let previous = self.d.owner;
        let mut entry = self.owner_entry(None, None);
        reason.clone_into(&mut entry.reason);
        // The key a start would read from the configuration: the one this
        // world was given, or the one the server last ran with when the
        // command was run without that configuration.
        let marks = OwnerKeyMarks {
            set_aside: self
                .config
                .owner_key
                .or(self.owner_key_marks.seen)
                .or(self.owner_key_marks.set_aside),
            ..self.owner_key_marks
        };
        self.persist(|tx| {
            tx.put_owner(None)?;
            tx.put_owner_code(None)?;
            tx.put_owner_key_marks(&marks)?;
            tx.audit(&entry)
        })
        .map_err(|_| HostError::Storage)?;
        self.owner_key_marks = marks;
        self.owner_key = None;
        self.d.owner = None;
        self.d.owner_code = None;
        self.emit_owner();
        self.touch_perms(Scope::All, Scope::All);
        Ok(previous)
    }

    /// The network part locked logins with a join credential out, after a
    /// burst of wrong ones (`docs/architecture/04-connection-security.md`
    /// section 6.1): writes the audit entry. `source` names what was locked
    /// out (an address range, or "all" for the global lockout), `failures`
    /// how many wrong credentials it counted, `until` when the lockout
    /// ends. The network part decides and enforces the lockout; the world
    /// only records it.
    pub fn record_join_lockout(
        &mut self,
        source: &str,
        failures: u32,
        until: Timestamp,
        now: Timestamp,
    ) -> Outcome {
        self.begin(now);
        let mut changes = AuditChanges::new();
        changes.set("source", source);
        changes.set("failures", failures);
        changes.set("until_ms", until.0);
        let entry = self.audit_entry(
            None,
            AuditAction::JoinLockout,
            AuditTarget::Server,
            changes,
            "",
        );
        // A failure is in the outcome, for the log; the lockout holds
        // either way.
        let _ = self.persist(|tx| tx.audit(&entry));
        self.finish()
    }

    /// Whether `secret` is the secret of the join code that makes its
    /// bearer the owner: the server has no owner, its configuration names
    /// none that is in effect, and the host issued this code and no other
    /// since. The executable asks before it prints the code it kept from
    /// its last start again.
    #[must_use]
    pub fn owner_code_is_open(&self, secret: &JoinCode) -> bool {
        self.d.owner.is_none()
            && self.owner_key.is_none()
            && self
                .d
                .owner_code
                .is_some_and(|code| code.secret_hash == join_code_hash(secret))
    }

    /// Whether the text a login presented as its join code is the secret
    /// of the owner's join code. A text that is no secret, a spent code
    /// and a wrong one give the same answer.
    pub(super) fn is_owner_code(&self, text: &str) -> bool {
        JoinCode::parse(text).is_ok_and(|secret| self.owner_code_is_open(&secret))
    }

    // ------------------------------------------------------------------
    // Statistics
    // ------------------------------------------------------------------

    /// `FetchServerStats`: the figures the world knows. The three the
    /// network part knows are left 0 for it to fill in.
    pub(super) fn fetch_server_stats(&mut self) -> Result<Reply, Reject> {
        let count = |count: usize| u32::try_from(count).unwrap_or(u32::MAX);
        let message_count = self.read(|storage| storage.message_count())?;
        let database_bytes = self.read(|storage| storage.database_bytes())?;
        let (attachment_count, attachment_bytes) =
            self.read(|storage| storage.attachment_stats())?;
        let audio = |kind: TrackKind| {
            matches!(
                kind,
                TrackKind::Voice | TrackKind::AuxAudio | TrackKind::ScreenAudio
            )
        };
        let audio_tracks = self
            .tracks
            .values()
            .filter(|track| audio(track.kind))
            .count();
        Ok(Reply::from(Payload::FetchServerStats(
            v2::FetchServerStatsResult {
                server_version: env!("CARGO_PKG_VERSION").to_owned(),
                started_at_ms: self.started_at.0,
                sessions: count(self.sessions.len()),
                unauthenticated_connections: 0,
                members: count(self.d.members.len()),
                members_online: count(
                    self.online
                        .values()
                        .filter(|online| !online.sessions.is_empty())
                        .count(),
                ),
                active_voice_channels: count(self.rooms.len()),
                voice_participants: count(self.rooms.values().map(BTreeSet::len).sum()),
                audio_tracks: count(audio_tracks),
                video_tracks: count(self.tracks.len() - audio_tracks),
                ingress_bps: 0,
                egress_bps: 0,
                message_count,
                database_bytes,
                attachment_count,
                attachment_bytes,
                host: Some({
                    let mut host = self.config.to_wire();
                    // The port the server was given, when the host left the
                    // public port to it.
                    if let Some(link) = self.join_link(None) {
                        host.public_port = u32::from(link.port());
                    }
                    host
                }),
            },
        )))
    }
}

/// The changed settings, for the audit entry. The join password is a
/// secret and was recorded as "changed" where it was read.
fn record_settings(changes: &mut AuditChanges, before: &Settings, after: &Settings) {
    let channel = |channel: Option<ChannelId>| channel.map_or(0, |channel| channel.0);
    changes.change("name", &before.name, &after.name);
    changes.change("description", &before.description, &after.description);
    changes.change(
        "default_channel_id",
        &channel(before.default_channel),
        &channel(after.default_channel),
    );
    changes.change(
        "join_policy",
        &format!("{:?}", before.join_policy),
        &format!("{:?}", after.join_policy),
    );
    changes.change(
        "min_identity_level",
        &before.min_identity_level,
        &after.min_identity_level,
    );
    changes.change(
        "new_members.period_ms",
        &before.new_members.period_ms,
        &after.new_members.period_ms,
    );
    changes.change(
        "new_members.require_role",
        &before.new_members.require_role,
        &after.new_members.require_role,
    );
    changes.change(
        "new_members.restricted",
        &before.new_members.restricted.bits(),
        &after.new_members.restricted.bits(),
    );
    changes.change("max_members", &before.max_members, &after.max_members);
    changes.change("max_sessions", &before.max_sessions, &after.max_sessions);
    changes.change(
        "max_sessions_per_member",
        &before.max_sessions_per_member,
        &after.max_sessions_per_member,
    );
    changes.change(
        "query_visibility",
        &format!("{:?}", before.query_visibility),
        &format!("{:?}", after.query_visibility),
    );
    changes.change(
        "limit_caps",
        &limits_to_json(&before.limit_caps, u32::MAX),
        &limits_to_json(&after.limit_caps, u32::MAX),
    );
    changes.change("speaker_limit", &before.speaker_limit, &after.speaker_limit);
    changes.change(
        "pictures_enabled",
        &before.pictures_enabled,
        &after.pictures_enabled,
    );
    // A picture is named by the start of its hash; the log holds no bytes.
    let picture = |picture: Option<PictureHash>| {
        picture.map_or_else(String::new, |hash| {
            hash.as_bytes()[..8]
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect()
        })
    };
    changes.change("picture", &picture(before.picture), &picture(after.picture));
    changes.change(
        "show_last_seen",
        &before.show_last_seen,
        &after.show_last_seen,
    );
    changes.change(
        "max_join_code_lifetime_seconds",
        &before.max_join_code_lifetime_seconds,
        &after.max_join_code_lifetime_seconds,
    );
    changes.change(
        "max_unused_join_codes_per_member",
        &before.max_unused_join_codes_per_member,
        &after.max_unused_join_codes_per_member,
    );
    changes.change(
        "max_message_chars",
        &before.max_message_chars,
        &after.max_message_chars,
    );
    changes.change(
        "default_slow_mode_seconds",
        &before.default_slow_mode_seconds,
        &after.default_slow_mode_seconds,
    );
    changes.change(
        "message_retention_days",
        &before.message_retention_days,
        &after.message_retention_days,
    );
    changes.change(
        "file_retention_days",
        &before.file_retention_days,
        &after.file_retention_days,
    );
    changes.change(
        "file_storage_quota",
        &before.file_storage_quota,
        &after.file_storage_quota,
    );
    changes.change(
        "audit_retention_days",
        &before.audit_retention_days,
        &after.audit_retention_days,
    );
}
