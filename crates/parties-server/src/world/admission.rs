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
//! | The key or the address is banned | `BANNED`, with the end of the ban |
//! | Every session the server allows is taken | `SERVER_FULL` |
//! | A new identity, and the server takes no more members | `SERVER_FULL` |
//! | A new identity below the minimum identity level | `IDENTITY_LEVEL_TOO_LOW` |
//! | A new identity without what the join policy asks for | `JOIN_REQUIRED`; under the approval policy `PENDING_APPROVAL` when no credential was presented |
//! | The state snapshot would be larger than a client accepts | `SERVER_FULL` |
//! | The database cannot take the login | `SERVER_FULL`; the error is in the outcome, for the log |
//!
//! A member needs no credential: the key is enough. A new identity becomes
//! a member under the open policy by connecting, under the password policy
//! with a valid `password_proof`, and under every policy with a join code
//! that can still be redeemed. A join code is what vouches for a person and
//! the only credential that grants roles, so it is honoured whatever the
//! policy. The key the host configured as the owner's is admitted without
//! any of this and is never refused for a ban, a level or the member limit.
//!
//! On a server without an owner, the open ownership claim's token is a join
//! credential too (`owner_claim_token`, Q22 of
//! `docs/rust-rewrite/12-decisions.md`): it admits its bearer whatever the
//! policy, makes them the owner and is spent, in the transaction of the
//! login. A ban still refuses a claimant. A token that is wrong, spent or
//! expired is no credential, and a new identity that presents one is told
//! `JOIN_REQUIRED`, as for a wrong join code.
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
use parties_perm::Timestamp;
use parties_proto::codes::CloseCode;
use parties_proto::ids::{JoinCodeId, SessionId};
use parties_proto::snapshot::ReadyFrames;
use parties_proto::text;
use parties_proto::v2::{self, authenticate::JoinCredential};
use parties_transport::Refusal;
use parties_transport::handshake::server::AdmissionRequest;
use sha2::{Digest, Sha256};

use super::{Online, Scope, Session, World};
use crate::audit::{AuditAction, AuditChanges, AuditTarget};
use crate::bounds::MAX_MEMBERS;
use crate::model::{
    AccountKey, JoinCodeStatus, KeyAlgorithm, MemberState, PictureHash, canonical_ip,
};
use crate::outcome::{Admitted, Refused};
use crate::settings::JoinPolicy;
use crate::storage::SystemNotice;

/// The domain label of the stored form of a join code.
const JOIN_CODE_HASH_LABEL: &[u8] = b"parties-join-code-v1";

/// The stored form of a join code: SHA-256 over a domain label, a zero byte
/// and the ten symbols of the code in their canonical form.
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
        self.begin(now);
        match self.decide(request) {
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

    /// The join code a text names, when it can be redeemed now.
    fn redeemable_code(&self, text: &str) -> Option<JoinCodeId> {
        let code = JoinCode::parse(text).ok()?;
        let id = *self.codes.get(&join_code_hash(&code))?;
        let record = self.d.join_codes.get(&id)?;
        (record.status(self.now) == JoinCodeStatus::Active).then_some(id)
    }

    fn decide(
        &mut self,
        request: &AdmissionRequest,
    ) -> Result<(v2::AuthOk, ReadyFrames, SessionId), Refusal> {
        let now = self.now;
        let key = request.user_key;
        let address = canonical_ip(request.remote_address.ip());
        let login = &request.authenticate;
        let existing = self.keys.get(&key).copied();
        // The claim token of a server without an owner admits its bearer
        // once and makes them the owner (Q22). A token that is wrong, spent
        // or expired is no credential at all: it costs what a wrong join
        // code costs.
        let claimed = match &login.join_credential {
            Some(JoinCredential::OwnerClaimToken(token)) => self.claim_is_open(token),
            _ => false,
        };
        let configured_owner = self.config.owner_key == Some(key);
        // Whoever the server takes as its owner from now on is not refused
        // for a level or the member limit. A ban still refuses a claimant:
        // only the host's configuration outranks one.
        let becomes_owner = configured_owner || claimed;
        let is_owner = configured_owner || existing.is_some_and(|user| self.d.owner == Some(user));

        if !is_owner && let Some(until) = self.ban_on(&key, address) {
            return Err(Refusal::Banned {
                expires_at_ms: until.map_or(0, |until| until.0),
            });
        }

        let ceiling = self.config.max_sessions;
        let allowed = match self.d.settings.max_sessions {
            0 => ceiling,
            setting => setting.min(ceiling),
        };
        if self.sessions.len() >= usize::try_from(allowed).unwrap_or(usize::MAX) {
            return Err(Refusal::ServerFull);
        }

        // The member as they will be once the login is carried out.
        let mut redeemed = None;
        let stored = existing.and_then(|user| self.d.members.get(&user)).cloned();
        let mut member = match stored {
            Some(member) => member,
            None => {
                let (max_members, min_level, policy) = {
                    let settings = &self.d.settings;
                    (
                        settings.max_members,
                        settings.min_identity_level,
                        settings.join_policy,
                    )
                };
                let room = match max_members {
                    0 => MAX_MEMBERS,
                    _ if becomes_owner => MAX_MEMBERS,
                    limit => usize::try_from(limit)
                        .unwrap_or(MAX_MEMBERS)
                        .min(MAX_MEMBERS),
                };
                if self.d.members.len() >= room {
                    return Err(Refusal::ServerFull);
                }
                let level = identity_level(&key, login.identity_level_counter);
                if !becomes_owner && level < min_level {
                    return Err(Refusal::IdentityLevelTooLow);
                }

                let code = match &login.join_credential {
                    Some(JoinCredential::JoinCode(text)) => self.redeemable_code(text),
                    _ => None,
                };
                let proven = match (&login.join_credential, &self.d.settings.join_password) {
                    (Some(JoinCredential::PasswordProof(proof)), Some(password)) => {
                        password.verifier().verify(&request.exporter, proof).is_ok()
                    }
                    _ => false,
                };
                let admitted = becomes_owner
                    || code.is_some()
                    || match policy {
                        JoinPolicy::Open => true,
                        JoinPolicy::Password => proven,
                        JoinPolicy::JoinCode | JoinPolicy::Approval => false,
                    };
                if !admitted {
                    return Err(
                        if policy == JoinPolicy::Approval && login.join_credential.is_none() {
                            Refusal::PendingApproval
                        } else {
                            Refusal::JoinRequired
                        },
                    );
                }

                let (roles, invited_by) = match code.and_then(|code| self.d.join_codes.get(&code)) {
                    Some(record) => (record.roles.clone(), Some(record.creator)),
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
                    last_address: None,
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
        member.last_address = Some(address);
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
        // The new session is online, so the member is.
        let (ready, view) = match self.build_ready(&member, v2::Presence::Online) {
            Ok(built) => built,
            Err(error) => {
                self.d.owner = old_owner;
                self.storage_error.get_or_insert(error);
                return Err(Refusal::ServerFull);
            }
        };
        let Ok(ready) = ReadyFrames::split(ready) else {
            self.d.owner = old_owner;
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
            // host's configuration (no actor), or by the claimant's token.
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
                // A server with an owner has nothing left to claim.
                tx.put_claim(None)?;
                tx.audit(entry)?;
            }
            if let Some(hash) = &unreferenced {
                tx.delete_picture(hash)?;
            }
            Ok(())
        });
        if written.is_err() {
            self.d.owner = old_owner;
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
            self.d.claim = None;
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
                address,
                connected_at: now,
                presence: v2::Presence::Online,
                seat: None,
                tracks: Default::default(),
                subscriptions: Default::default(),
                wanted_picture: wanted,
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
