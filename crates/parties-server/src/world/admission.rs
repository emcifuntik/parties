//! Admission: whether a verified key gets a session
//! (`docs/rust-rewrite/03-protocol-v2.md` section 4,
//! `docs/rust-rewrite/04-connection-security.md` sections 5.3 and 6).
//!
//! The transport has verified the signature of the login: the key that
//! signed in is the key of the request. Everything else is decided here, in
//! this order:
//!
//! | Check | Refusal |
//! |---|---|
//! | The member has a local session, and this login is not one | `SESSION_LIMIT` |
//! | The key or the address is banned, and the key is not the owner's | `BANNED`, with the end of the ban |
//! | Every session the server allows is taken; for the owner and a local session, one more than that | `SERVER_FULL` |
//! | A new identity, and the server takes no more members | `SERVER_FULL` |
//! | A new identity without what the join policy asks for | `JOIN_REQUIRED`; under the approval policy `PENDING_APPROVAL` when no credential was presented |
//! | The state snapshot would be larger than a client accepts | `SERVER_FULL` |
//! | The database cannot take the login | `SERVER_FULL`; the error is in the outcome, for the log |
//!
//! A member needs no credential: the key is enough. A new identity becomes
//! a member under the open policy by connecting, under the password policy
//! with a valid `password_proof`, and under every policy with a join code
//! that can still be redeemed. A join code is what vouches for a person and
//! the only credential that grants roles, so it is honoured whatever the
//! policy. On a server without an owner, the key the host configured as
//! the owner's is admitted without any of this, becomes the owner, and is
//! never refused for a ban or the member limit. Once the server has an
//! owner the configuration decides nothing more: the recorded owner stands
//! (`World::open`).
//!
//! The owner is known by the key, and the key is looked at before the
//! address: a ban of an address never keeps the owner out, and no ban of
//! an address holds a loopback address (`Ban::covers`). The accept loop
//! therefore lets a banned address through the handshake, and the refusal
//! is made here, once the key is known.
//!
//! The cap on sessions keeps one seat above it for the owner and for a
//! local session ([`RESERVED_SESSIONS`]): a full server must not shut out
//! the one person who can make room.
//!
//! No identity level is asked of anyone: the server refuses to set a
//! minimum above zero until a client can meet one
//! (`UpdateServerSettings`).
//!
//! A join code is good for as long as its creator is a member, and grants
//! the roles its creator can still assign: a role the creator may no
//! longer give is dropped when the code is redeemed, and the code of
//! someone who is no longer a member is no credential.
//!
//! On a server without an owner, the join code its host printed at its
//! start is a join code like any other to whoever presents it, and more
//! (`docs/rust-rewrite/07-server-management.md` section 2, decision D-34):
//! it admits its bearer whatever the policy, makes them the owner and is
//! spent, in the transaction of the login. A member who presents it becomes
//! the owner too. A ban still refuses its bearer. A code that is wrong or
//! spent is no credential, and a new identity that presents one is told
//! `JOIN_REQUIRED`.
//!
//! A login that presented the local token of this run from a loopback
//! address is a local session ([`World::admit_local`], which states what
//! that grants and what it does not): admitted like the key the host
//! configured, and while it lasts its member stands where the owner stands
//! and has no other session.
//!
//! Redeeming a join code and creating the member are one transaction, and
//! the world is one writer: two logins with the same single-use code cannot
//! both succeed.
//!
//! A new member is announced where the server's default channel is: the
//! server writes a message there that says who joined and whose join code
//! they used.
//!
//! A member who is at their session limit is admitted, and their oldest
//! session is closed with `SESSION_REPLACED`, as 1.x does. Refusing instead
//! would lock a member out for as long as a dead connection takes to time
//! out, and the first version has no way to sign another session out.

use parties_identity::JoinCode;
use parties_identity::level::identity_level;
use parties_perm::{RoleId, Timestamp, UserId, check_assign_role};
use parties_proto::codes::CloseCode;
use parties_proto::ids::{JoinCodeId, SessionId};
use parties_proto::snapshot::ReadyFrames;
use parties_proto::text;
use parties_proto::v2::{self, authenticate::JoinCredential};
use parties_transport::Refusal;
use parties_transport::handshake::server::AdmissionRequest;
use sha2::{Digest, Sha256};

use super::access::Perm;
use super::{Online, Scope, Session, World};
use crate::audit::{AuditAction, AuditChanges, AuditTarget};
use crate::bounds::{MAX_MEMBERS, RESERVED_SESSIONS};
use crate::model::{AccountKey, JoinCodeStatus, KeyAlgorithm, MemberState, PictureHash};
use crate::outcome::{Admitted, Refused};
use crate::settings::JoinPolicy;
use crate::storage::{OwnerKeyMarks, SystemNotice};

/// The domain label of the stored form of a join code.
const JOIN_CODE_HASH_LABEL: &[u8] = b"parties-join-code-v1";

/// The stored form of a join code: SHA-256 over a domain label, a zero byte
/// and the ten symbols of the code's secret in their canonical form.
pub(super) fn join_code_hash(code: &JoinCode) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(JOIN_CODE_HASH_LABEL);
    hasher.update([0]);
    hasher.update(code.expose_compact().as_bytes());
    hasher.finalize().into()
}

/// The name of a member whose client sent none that can be stored: the
/// start of the key's fingerprint, so that two such members can be told
/// apart.
fn fallback_name(key: &parties_identity::PublicKey) -> String {
    let fingerprint = key.fingerprint();
    let bytes = fingerprint.as_bytes();
    format!("Member {:02x}{:02x}", bytes[0], bytes[1])
}

impl World {
    /// Decides on a login whose signature the transport has verified.
    ///
    /// On success the session exists in the world: it is part of what
    /// others see, and it gets events from now on. The network part sends
    /// `ok` and `ready`, and reports the session as ended if the handshake
    /// fails after all.
    ///
    /// # Errors
    ///
    /// [`Refused`], with the refusal for the client. A refusal changes
    /// nothing.
    #[expect(
        clippy::result_large_err,
        reason = "both outcomes carry what the call caused, and neither is rare"
    )]
    pub fn admit(
        &mut self,
        request: &AdmissionRequest,
        now: Timestamp,
    ) -> Result<Admitted, Refused> {
        self.admit_as(request, false, now)
    }

    /// Admits a login that presented the local token of this run from a
    /// loopback address, as a local session
    /// (`docs/rust-rewrite/07-server-management.md` section 7). The caller
    /// has checked both ([`crate::local::local_login`]); the world cannot,
    /// and takes its word.
    ///
    /// What the token grants, exactly:
    ///
    /// 1. **The login is admitted**, whatever the join policy, the member
    ///    limit or a ban say: the key of the login becomes a member if it
    ///    is none, as the key the host configured as the owner's does. The
    ///    bar is file access to the server, and whoever has it could change
    ///    all of those. The cap on sessions holds, with the one seat above
    ///    it that is kept for the owner and for a local session.
    /// 2. **While the session lasts, its member stands where the owner
    ///    stands**: every permission, limit and hierarchy rule is answered
    ///    for them as for the owner (`access::server_view`), and the state
    ///    snapshot shows them every channel.
    ///
    /// And what it does not grant:
    ///
    /// - It does not make anyone the owner: the owner the server records
    ///   stays, and a server without one gets one through its first join
    ///   code or its configuration (D-27).
    /// - Nobody acts on the recorded owner (rule H1), a local session
    ///   included: no kick, ban, timeout, mute, deafen, move or rename.
    /// - Nothing lasts: no role is given, and when the session ends the
    ///   member is what their roles make them.
    /// - Nothing for another connection: while a member has a local
    ///   session they have no other. Their sessions that are not local are
    ///   closed with `SESSION_REPLACED` when the local one begins, and a
    ///   login of theirs without the token is refused with `SESSION_LIMIT`
    ///   until it has ended. A stolen identity key therefore gains nothing
    ///   from its owner's local session.
    ///
    /// Every administrative request of the session is in the audit log
    /// under the member it signed in as, marked as a local action
    /// ([`crate::audit::AuditEntry::is_local`]).
    ///
    /// # Errors
    ///
    /// [`Refused`]: every session the server allows is taken, the snapshot
    /// is larger than a client accepts, or the database failed.
    #[expect(
        clippy::result_large_err,
        reason = "both outcomes carry what the call caused, and neither is rare"
    )]
    pub fn admit_local(
        &mut self,
        request: &AdmissionRequest,
        now: Timestamp,
    ) -> Result<Admitted, Refused> {
        self.admit_as(request, true, now)
    }

    #[expect(
        clippy::result_large_err,
        reason = "both outcomes carry what the call caused, and neither is rare"
    )]
    fn admit_as(
        &mut self,
        request: &AdmissionRequest,
        local: bool,
        now: Timestamp,
    ) -> Result<Admitted, Refused> {
        self.begin(now);
        match self.decide(request, local) {
            Ok((ok, ready, session)) => Ok(Admitted {
                user: parties_perm::UserId(ok.user_id),
                ok,
                ready,
                session,
                outcome: self.finish(),
            }),
            Err(refusal) => Err(Refused {
                refusal,
                outcome: self.finish(),
            }),
        }
    }

    /// Whether [`World::admit`] would make a new member of this login by the
    /// join policy alone: the server is open to everybody or asks for a
    /// password, and nobody vouches for the key, neither a member with a
    /// join code nor the host. Whether the password is right is not said.
    #[must_use]
    pub fn enrols_by_policy(&self, request: &AdmissionRequest, now: Timestamp) -> bool {
        let vouched = match &request.authenticate.join_credential {
            Some(JoinCredential::JoinCode(text)) => {
                self.is_owner_code(text) || self.redeemable_code(text, now).is_some()
            }
            _ => false,
        };
        let configured_owner = self.d.owner.is_none() && self.owner_key == Some(request.user_key);
        !vouched
            && !configured_owner
            && !self.keys.contains_key(&request.user_key)
            && matches!(
                self.d.settings.join_policy,
                JoinPolicy::Open | JoinPolicy::Password
            )
    }

    /// The join code a text names, when it can be redeemed now. A code
    /// whose creator is no longer a member is none: it vouched with a
    /// standing that is gone. (A kick and a ban revoke the codes of the
    /// member they remove; this holds for whatever else removes one.)
    fn redeemable_code(&self, text: &str, now: Timestamp) -> Option<JoinCodeId> {
        let code = JoinCode::parse(text).ok()?;
        let id = *self.codes.get(&join_code_hash(&code))?;
        let record = self.d.join_codes.get(&id)?;
        (record.status(now) == JoinCodeStatus::Active
            && self.d.members.contains_key(&record.creator))
        .then_some(id)
    }

    /// The roles of a join code that its creator can still assign, in the
    /// order the code names them. The roles were checked when the code was
    /// made (`CreateJoinCode`); a creator who has since lost the standing
    /// to give one, or a role that has since risen above them, no longer
    /// passes it on. A role that was deleted is dropped as well.
    fn grantable_roles(&self, creator: UserId, roles: &[RoleId]) -> Vec<RoleId> {
        let Some(actor) = self.perm(creator) else {
            return Vec::new();
        };
        // Whoever redeems the code is a new member without a role.
        let newcomer = Perm::stranger(&self.d, self.everyone);
        roles
            .iter()
            .copied()
            .filter(|role| {
                self.d.roles.get(role).is_some_and(|role| {
                    check_assign_role(
                        &actor.member(),
                        &newcomer.member(),
                        actor.server(),
                        self.now,
                        &role.role,
                    )
                    .is_ok()
                })
            })
            .collect()
    }

    fn decide(
        &mut self,
        request: &AdmissionRequest,
        local: bool,
    ) -> Result<(v2::AuthOk, ReadyFrames, SessionId), Refusal> {
        let now = self.now;
        let key = request.user_key;
        let login = &request.authenticate;
        let existing = self.keys.get(&key).copied();
        // While a member has a local session they have no other: what the
        // local token grants is granted to that connection and to no
        // other one of the same key.
        if !local && existing.is_some_and(|user| self.local.contains(&user)) {
            return Err(Refusal::SessionLimit);
        }
        // A local login presented the local token, which is its join
        // credential: there is no other one to look at.
        let credential = if local {
            None
        } else {
            login.join_credential.as_ref()
        };
        // The join code a server without an owner printed at its start
        // admits its bearer once and makes them the owner. A code that is
        // wrong or spent is no credential at all.
        let claimed = match credential {
            Some(JoinCredential::JoinCode(text)) => self.is_owner_code(text),
            _ => false,
        };
        // The configuration names the owner once: its key decides only
        // while the server has no owner, and only while `owner reset` has
        // not set it aside.
        let configured_owner = self.d.owner.is_none() && self.owner_key == Some(key);
        // Whoever the server takes as its owner from now on is not refused
        // for the member limit. A ban still refuses a claimant: only the
        // host's configuration outranks one.
        let becomes_owner = configured_owner || claimed;
        // The owner is known by the key, whatever address it comes from.
        let is_owner = configured_owner || existing.is_some_and(|user| self.d.owner == Some(user));
        // The host vouches for the key: by its configuration, by the join
        // code it printed, or by the local token, which only someone with file
        // access to the server holds.
        let vouched = becomes_owner || local;

        if !is_owner
            && !local
            && let Some(until) = self.ban_on(&key)
        {
            return Err(Refusal::Banned {
                expires_at_ms: until.map_or(0, |until| until.0),
            });
        }

        let ceiling = self.config.max_sessions;
        let allowed = match self.d.settings.max_sessions {
            0 => ceiling,
            setting => setting.min(ceiling),
        };
        // One seat above the cap is kept for the owner and for a local
        // session: when the server is full they still get in.
        let reserved = if is_owner || local {
            RESERVED_SESSIONS
        } else {
            0
        };
        let allowed = usize::try_from(allowed)
            .unwrap_or(usize::MAX)
            .saturating_add(reserved);
        if self.sessions.len() >= allowed {
            return Err(Refusal::ServerFull);
        }

        // The member as they will be once the login is carried out.
        let mut redeemed = None;
        let stored = existing.and_then(|user| self.d.members.get(&user)).cloned();
        let mut member = match stored {
            Some(member) => member,
            None => {
                let (max_members, policy) = {
                    let settings = &self.d.settings;
                    (settings.max_members, settings.join_policy)
                };
                let room = match max_members {
                    0 => MAX_MEMBERS,
                    _ if vouched => MAX_MEMBERS,
                    limit => usize::try_from(limit)
                        .unwrap_or(MAX_MEMBERS)
                        .min(MAX_MEMBERS),
                };
                if self.d.members.len() >= room {
                    return Err(Refusal::ServerFull);
                }
                // The level is recorded and asked of nobody: the setting
                // cannot be above zero until a client can meet one.
                let level = identity_level(&key, login.identity_level_counter);

                let code = match credential {
                    Some(JoinCredential::JoinCode(text)) => self.redeemable_code(text, now),
                    _ => None,
                };
                let proven = match (credential, &self.d.settings.join_password) {
                    (Some(JoinCredential::PasswordProof(proof)), Some(password)) => {
                        password.verifier().verify(&request.exporter, proof).is_ok()
                    }
                    _ => false,
                };
                let admitted = vouched
                    || code.is_some()
                    || match policy {
                        JoinPolicy::Open => true,
                        JoinPolicy::Password => proven,
                        JoinPolicy::JoinCode | JoinPolicy::Approval => false,
                    };
                if !admitted {
                    return Err(if policy == JoinPolicy::Approval && credential.is_none() {
                        Refusal::PendingApproval
                    } else {
                        Refusal::JoinRequired
                    });
                }

                let (roles, invited_by) = match code.and_then(|code| self.d.join_codes.get(&code)) {
                    Some(record) => (
                        self.grantable_roles(record.creator, &record.roles),
                        Some(record.creator),
                    ),
                    None => (Vec::new(), None),
                };
                redeemed = code;
                MemberState {
                    id: parties_perm::UserId(self.next_id()),
                    display_name: text::display_name(&login.display_name)
                        .map_or_else(|_| fallback_name(&key), |name| name.into_owned()),
                    nickname: String::new(),
                    roles,
                    picture: None,
                    joined_at: now,
                    last_seen_at: None,
                    timeout_until: None,
                    server_muted: false,
                    server_deafened: false,
                    identity_level: level,
                    joined_with_code: code,
                    invited_by,
                    keys: vec![AccountKey {
                        algorithm: KeyAlgorithm::Ed25519,
                        key,
                        label: String::new(),
                        added_at: now,
                        last_used_at: None,
                    }],
                }
            }
        };
        let user = member.id;
        let is_new = existing.is_none();

        // A member may bring a new default display name. One that cannot
        // be stored is ignored: the login is not refused for it.
        if !is_new && let Ok(name) = text::display_name(&login.display_name) {
            member.display_name = name.into_owned();
        }
        if let Some(held) = member.keys.iter_mut().find(|held| held.key == key) {
            held.last_used_at = Some(now);
        }

        // The picture: the hash is sent on every connect, the bytes only
        // when the server does not hold them
        // (docs/rust-rewrite/13-profiles-access-and-hardware-keys.md
        // section 3.2).
        let mut wanted = None;
        let old_picture = member.picture;
        if self.d.settings.pictures_enabled {
            if login.picture_sha512.is_empty() {
                member.picture = None;
            } else if let Some(hash) = PictureHash::from_slice(&login.picture_sha512) {
                if self.d.pictures.contains_key(&hash) {
                    member.picture = Some(hash);
                } else if member.picture != Some(hash) {
                    wanted = Some(hash);
                }
            }
        }

        // The snapshot, before anything is committed: one that cannot be
        // sent must be noticed while the login can still be refused. The
        // owner's permissions depend on who the owner is, so that is
        // settled first and taken back if the login fails.
        let old_owner = self.d.owner;
        if becomes_owner {
            self.d.owner = Some(user);
        }
        // So does the standing of a local session: the snapshot shows what
        // the session may see and do, and that is what the owner may. It
        // is taken back like the owner if the login fails.
        let newly_local = local && self.local.insert(user);
        // The new session is online, so the member is.
        let (ready, view) = match self.build_ready(&member, v2::Presence::Online) {
            Ok(built) => built,
            Err(error) => {
                self.d.owner = old_owner;
                if newly_local {
                    self.local.remove(&user);
                }
                self.storage_error.get_or_insert(error);
                return Err(Refusal::ServerFull);
            }
        };
        // The cache key goes to a session that signed in, here and nowhere
        // else: a refusal, the server query and [`World::snapshot`] do not
        // carry it.
        let ready = v2::Ready {
            picture_cache_key: self.cache_key.expose().to_vec().into(),
            ..ready
        };
        let Ok(ready) = ReadyFrames::split(ready) else {
            self.d.owner = old_owner;
            if newly_local {
                self.local.remove(&user);
            }
            return Err(Refusal::ServerFull);
        };

        // Persist: the member, the redeemed code, the owner, the entries.
        let code = redeemed
            .and_then(|code| self.d.join_codes.get(&code))
            .cloned()
            .map(|mut code| {
                code.redeemed_by.push(user);
                code
            });
        // The audit log records a join that used a join code: who came in
        // on whose word.
        let join_entry = code.as_ref().map(|code| {
            let mut changes = AuditChanges::new();
            changes.set("user_id", user.0);
            changes.set("creator_id", code.creator.0);
            self.audit_entry(
                Some(user),
                AuditAction::JoinCodeRedeemed,
                AuditTarget::JoinCode(code.id),
                changes,
                "",
            )
        });
        let owner_changed = self.d.owner != old_owner;
        let owner_entry = owner_changed.then(|| {
            // The entry records the change from the owner before: by the
            // host's configuration (no actor), or by the join code of the
            // member who presented it.
            let new_owner = self.d.owner;
            self.d.owner = old_owner;
            let actor = (claimed && !configured_owner).then_some(user);
            let entry = self.owner_entry(actor, new_owner);
            self.d.owner = new_owner;
            entry
        });
        let unreferenced = old_picture
            .filter(|old| member.picture != Some(*old))
            .filter(|old| !self.picture_in_use(old, user));
        let new_owner = self.d.owner;
        let marks = OwnerKeyMarks {
            set_aside: None,
            ..self.owner_key_marks
        };
        let written = self.persist(|tx| {
            tx.put_member(&member)?;
            if let Some(code) = &code {
                tx.put_join_code(code)?;
            }
            if let Some(entry) = &join_entry {
                tx.audit(entry)?;
            }
            if let Some(entry) = &owner_entry {
                tx.put_owner(new_owner)?;
                // A server with an owner has no join code that makes one:
                // the code is spent.
                tx.put_owner_code(None)?;
                // And nothing is set aside any more: the server has the
                // owner the reset made room for.
                tx.put_owner_key_marks(&marks)?;
                tx.audit(entry)?;
            }
            if let Some(hash) = &unreferenced {
                tx.delete_picture(hash)?;
            }
            Ok(())
        });
        if written.is_err() {
            self.d.owner = old_owner;
            if newly_local {
                self.local.remove(&user);
            }
            // The client can try again; nothing was changed.
            return Err(Refusal::ServerFull);
        }

        // Apply.
        let changed = self.d.members.get(&user).is_some_and(|stored| {
            stored.display_name != member.display_name || stored.picture != member.picture
        });
        self.d.members.insert(user, member);
        self.keys.insert(key, user);
        if let Some(code) = code {
            let id = code.id;
            self.d.join_codes.insert(id, code);
            self.emit_join_code(id);
        }
        if let Some(hash) = unreferenced {
            self.d.pictures.remove(&hash);
        }
        if is_new {
            self.deadline = None;
        }
        if owner_changed {
            self.d.owner_code = None;
            self.owner_key_marks = marks;
            self.touch_perms(Scope::All, Scope::All);
        }

        // The session. The others hear of the login; the new session does
        // not hear of itself: its snapshot already says so.
        let session = SessionId(self.next_id());
        let online = self.online.entry(user).or_insert_with(|| Online {
            sessions: Vec::new(),
            shown: v2::Presence::Offline,
            offline_at: None,
        });
        online.sessions.push(session);
        online.offline_at = None;
        self.sessions.insert(
            session,
            Session {
                user,
                key,
                exporter: request.exporter,
                connected_at: now,
                presence: v2::Presence::Online,
                seat: None,
                tracks: Default::default(),
                subscriptions: Default::default(),
                wanted_picture: wanted,
                wanted_server_picture: None,
                local,
                view,
            },
        );
        let mark = self.outbox.mark();
        if is_new {
            if let Some(online) = self.online.get_mut(&user) {
                online.shown = v2::Presence::Online;
            }
            self.emit_member_joined(user);
        } else {
            if changed {
                self.emit_member_updated(user);
            }
            self.refresh_presence(user);
        }
        if owner_changed {
            self.emit_owner();
        }
        self.outbox.exclude_since(mark, session);

        // The server says who joined, where new members land. The new
        // session hears it too: its snapshot was made before the message.
        if is_new
            && let Some(channel) = self.d.settings.default_channel
            && self.d.channels.contains_key(&channel)
        {
            let code_creator = self
                .d
                .members
                .get(&user)
                .and_then(|member| member.invited_by);
            self.post_notice(channel, SystemNotice::MemberJoined { user, code_creator });
        }

        // A member with a local session has no other: the sessions of this
        // key that did not present the token end here, so that what the
        // token grants stays with the connection that presented it.
        if local {
            for other in self.sessions_of(user) {
                if other != session && self.sessions.get(&other).is_some_and(|other| !other.local) {
                    self.close_session(other, CloseCode::SessionReplaced);
                }
            }
        }

        // The session limit of the member: the oldest sessions make room.
        let limit = usize::try_from(self.d.settings.max_sessions_per_member).unwrap_or(usize::MAX);
        if limit > 0 {
            let mut held = self.sessions_of(user);
            held.sort_by_key(|id| {
                self.sessions
                    .get(id)
                    .map_or((Timestamp(0), *id), |session| (session.connected_at, *id))
            });
            let excess = held.len().saturating_sub(limit);
            for old in held.into_iter().filter(|id| *id != session).take(excess) {
                self.close_session(old, CloseCode::SessionReplaced);
            }
        }

        Ok((
            v2::AuthOk {
                user_id: user.0,
                session_id: session.0,
                picture_wanted: wanted.is_some(),
            },
            ready,
            session,
        ))
    }
}
