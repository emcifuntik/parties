//! The requests of the area "Session": the member's own profile, presence
//! and keys (`docs/architecture/03-protocol-v2.md` section 5.4,
//! `docs/architecture/13-profiles-access-and-hardware-keys.md` sections 2,
//! 3, 4 and 6.4).
//!
//! None of them needs a permission: they act on the member who asks. None
//! of them writes to the audit log either: the log records what members do
//! to the server and to each other, and the wire schema has no action for a
//! member's own profile and keys.
//! `LinkReport` is not here: the connection task answers it from what the
//! transport measures.

use parties_identity::{LinkStatement, PublicKey, Signature};
use parties_proto::codes::CloseCode;
use parties_proto::ids::SessionId;
use parties_proto::text;
use parties_proto::v2::{self, response::Payload};

use super::World;
use super::access::{Authorized, Reject, field};
use super::view::wire_key;
use crate::bounds::MAX_KEYS_PER_ACCOUNT;
use crate::model::{AccountKey, KeyAlgorithm, MemberState, PictureHash};

/// What a member is told who unlinks the key the host's configuration
/// names as the owner's. It names the setting, so that they know what to
/// change.
pub const CONFIGURED_OWNER_KEY: &str = "the key is the one `key` under `[owner]` in the server's server.toml (or PARTIES_OWNER_KEY) names: the host changes or removes that setting first";

/// Reads the key of a request. Only software Ed25519 keys can be linked
/// today.
fn ed25519_key(key: Option<&v2::IdentityKey>) -> Result<PublicKey, Reject> {
    let key = key.ok_or_else(|| Reject::invalid("key: missing"))?;
    match v2::KeyAlgorithm::try_from(key.algorithm) {
        Ok(v2::KeyAlgorithm::Ed25519) => {}
        Ok(v2::KeyAlgorithm::WebauthnEs256 | v2::KeyAlgorithm::WebauthnEd25519) => {
            return Err(Reject::unsupported(
                "hardware keys are not supported by this server yet",
            ));
        }
        Ok(v2::KeyAlgorithm::Unspecified) | Err(_) => {
            return Err(Reject::invalid("key: unknown algorithm"));
        }
    }
    PublicKey::from_slice(&key.public_key).map_err(|_| Reject::invalid("key: not a valid key"))
}

impl World {
    fn member_of(&self, auth: &Authorized) -> Result<MemberState, Reject> {
        self.d
            .members
            .get(&auth.user())
            .cloned()
            .ok_or_else(|| Reject::precondition("the session has no member"))
    }

    /// `UpdateProfile`: the default display name and the picture.
    pub(super) fn update_profile(
        &mut self,
        auth: &Authorized,
        request: &v2::UpdateProfile,
    ) -> Result<Option<Payload>, Reject> {
        let mut member = self.member_of(auth)?;
        let mut changed = false;
        if let Some(name) = &request.display_name {
            let name = field("display_name", text::display_name(name))?;
            changed |= name != member.display_name;
            member.display_name = name;
        }

        // `Some(None)`: the session no longer owes a picture.
        let mut wanted: Option<Option<PictureHash>> = None;
        if let Some(bytes) = &request.picture_sha512 {
            if !self.d.settings.pictures_enabled {
                return Err(Reject::precondition(
                    "profile pictures are switched off on this server",
                ));
            }
            if bytes.is_empty() {
                changed |= member.picture.is_some();
                member.picture = None;
                wanted = Some(None);
            } else {
                let hash = PictureHash::from_slice(bytes)
                    .ok_or_else(|| Reject::invalid("picture_sha512: not 64 bytes"))?;
                if self.d.pictures.contains_key(&hash) {
                    changed |= member.picture != Some(hash);
                    member.picture = Some(hash);
                    wanted = Some(None);
                } else if member.picture == Some(hash) {
                    wanted = Some(None);
                } else {
                    // The member keeps the picture they have until the
                    // bytes of the new one have arrived and been checked.
                    wanted = Some(Some(hash));
                }
            }
        }

        if changed {
            self.replace_profile(member, None, None)?;
        }
        if let Some(wanted) = wanted
            && let Some(session) = self.sessions.get_mut(&auth.session())
        {
            session.wanted_picture = wanted;
        }
        Ok(Some(Payload::UpdateProfile(v2::UpdateProfileResult {
            picture_wanted: matches!(wanted, Some(Some(_))),
        })))
    }

    /// `SetPresence`: online, idle or do not disturb. Offline is the
    /// server's to set.
    pub(super) fn set_presence(
        &mut self,
        auth: &Authorized,
        request: v2::SetPresence,
    ) -> Result<Option<Payload>, Reject> {
        let presence = match v2::Presence::try_from(request.presence) {
            Ok(
                presence @ (v2::Presence::Online | v2::Presence::Idle | v2::Presence::DoNotDisturb),
            ) => presence,
            Ok(v2::Presence::Offline | v2::Presence::Unspecified) | Err(_) => {
                return Err(Reject::invalid("presence: online, idle or do not disturb"));
            }
        };
        if let Some(session) = self.sessions.get_mut(&auth.session()) {
            session.presence = presence;
        }
        self.refresh_presence(auth.user());
        Ok(None)
    }

    /// `ListKeys`: the keys of the member's account.
    pub(super) fn list_keys(&self, auth: &Authorized) -> Option<Payload> {
        let current = self
            .sessions
            .get(&auth.session())
            .map(|session| session.key);
        let keys = self
            .d
            .members
            .get(&auth.user())
            .into_iter()
            .flat_map(|member| &member.keys)
            .map(|key| v2::AccountKey {
                key: Some(wire_key(key.algorithm, &key.key)),
                label: key.label.clone(),
                added_at_ms: key.added_at.0,
                last_used_at_ms: key.last_used_at.map_or(0, |used| used.0),
                current: current == Some(key.key),
            })
            .collect();
        Some(Payload::ListKeys(v2::ListKeysResult { keys }))
    }

    /// `LinkKey`: adds a key to the account, proven with the new key over
    /// this connection.
    pub(super) fn link_key(
        &mut self,
        auth: &Authorized,
        request: &v2::LinkKey,
    ) -> Result<Option<Payload>, Reject> {
        let user = auth.user();
        let new_key = ed25519_key(request.key.as_ref())?;
        let label = field("label", text::label(&request.label))?;
        let session = self
            .sessions
            .get(&auth.session())
            .ok_or_else(|| Reject::precondition("the session is not connected"))?;
        let proof = Signature::from_slice(&request.proof)
            .map_err(|_| Reject::invalid("proof: not a signature"))?;
        if self.keys.contains_key(&new_key) {
            return Err(Reject::conflict("the key already belongs to an account"));
        }
        // The statement names this connection, this server, the key the
        // connection signed in with and the new key; a proof made for
        // anything else does not verify.
        LinkStatement::new(
            &session.exporter,
            &self.config.server_identity,
            &session.key,
            &new_key,
        )
        .and_then(|statement| statement.verify_new_key(&proof))
        .map_err(|_| Reject::invalid("proof: does not verify"))?;

        let mut member = self.member_of(auth)?;
        if member.keys.len() >= MAX_KEYS_PER_ACCOUNT {
            return Err(Reject::limit("the account holds as many keys as it can"));
        }
        member.keys.push(AccountKey {
            algorithm: KeyAlgorithm::Ed25519,
            key: new_key,
            label,
            added_at: self.now,
            last_used_at: None,
        });
        self.store_member(member, None)?;
        self.keys.insert(new_key, user);
        Ok(None)
    }

    /// `UnlinkKey`: removes a key from the account. The last key stays, and
    /// so does the key the host's configuration names as the owner's
    /// (`[owner] key`): that line would go on naming a key no account
    /// holds, and whoever still has the key could present it as the
    /// owner's wherever the configuration is believed again. The host
    /// changes or removes the line first. Other sessions that signed in
    /// with the key are closed: whoever holds a key that was removed is no
    /// longer the member.
    pub(super) fn unlink_key(
        &mut self,
        auth: &Authorized,
        request: &v2::UnlinkKey,
    ) -> Result<Option<Payload>, Reject> {
        let key = ed25519_key(request.key.as_ref())?;
        let mut member = self.member_of(auth)?;
        if member.key(&key).is_none() {
            return Err(Reject::not_found());
        }
        if member.keys.len() <= 1 {
            return Err(Reject::precondition(
                "the last key of an account cannot be removed",
            ));
        }
        if self.config.owner_key == Some(key) {
            return Err(Reject::precondition(CONFIGURED_OWNER_KEY));
        }
        member.keys.retain(|held| held.key != key);
        self.store_member(member, None)?;
        self.keys.remove(&key);

        let others: Vec<SessionId> = self
            .sessions
            .iter()
            .filter(|(id, session)| **id != auth.session() && session.key == key)
            .map(|(id, _)| *id)
            .collect();
        for session in others {
            self.close_session(session, CloseCode::SessionReplaced);
        }
        Ok(None)
    }
}
