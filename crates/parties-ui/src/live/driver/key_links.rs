//! The parties that know the keys of the identity: linking a key that was
//! added, and unlinking one that is removed.

use std::sync::Arc;

use parties_core::{Engine, RequestError, SessionId};
use parties_identity::key_link::LinkStatement;
use parties_proto::bytes::Bytes;
use parties_proto::v2;
use parties_store::StoreError;

use super::super::effect::{KeyOutcome, Outcome};
use super::super::limits::MAX_LINK_LINES;
use super::super::text;
use super::{Input, Shared};
use crate::model::{KeyLinkState, PartyLinkLine};
use crate::msg;
use crate::view_model::ShellModel;

/// A key of the identity that was just stored, and the parties of the list
/// it is to be linked to.
pub(super) struct Added {
    key: parties_store::KeyId,
    parties: Vec<ToLink>,
}

/// One party of the list, and how far it is with the key.
struct ToLink {
    party: parties_store::PartyId,
    name: String,
    /// Its session, when it is connected.
    session: Option<SessionId>,
    state: KeyLinkState,
}

impl Added {
    /// The key as the window knows it.
    fn row(&self) -> u32 {
        u32::try_from(self.key.get()).unwrap_or(0)
    }

    fn lines(&self) -> Vec<PartyLinkLine> {
        self.parties
            .iter()
            .take(MAX_LINK_LINES)
            .map(|party| PartyLinkLine {
                party: party.name.clone(),
                state: party.state,
            })
            .collect()
    }

    /// What came of the request that made the key.
    pub(super) fn came(&self) -> KeyOutcome {
        KeyOutcome::Added {
            key: self.row(),
            links: self.lines(),
        }
    }
}

/// `LinkKey` for one party, signed, with the party on record as one that
/// may hold the key.
struct Ask {
    request: v2::LinkKey,
    /// Whether nothing was on record before: a refusal then says that the
    /// party does not hold the key. Otherwise an earlier request may have
    /// arrived whose answer did not.
    first: bool,
}

fn identity_key(public_key: &[u8]) -> v2::IdentityKey {
    v2::IdentityKey {
        algorithm: v2::KeyAlgorithm::Ed25519.into(),
        public_key: Bytes::copy_from_slice(public_key),
    }
}

/// Whether a request that failed changed nothing at the party: it was
/// refused, or never sent. After any other failure nobody knows.
const fn changed_nothing(error: &RequestError) -> bool {
    error.is_refusal()
        || matches!(
            error,
            RequestError::NotConnected
                | RequestError::NoSuchSession
                | RequestError::Busy
                | RequestError::TooLarge
        )
}

impl Shared {
    /// The parties a key that was just stored is to be linked to: now
    /// where they are connected, and later where not.
    pub(super) async fn to_be_linked(engine: &Engine, key: parties_store::KeyId) -> Added {
        let parties = engine
            .with_store(|store| store.parties())
            .await
            .and_then(Result::ok)
            .unwrap_or_default();
        let summaries = engine.state().engine();
        let parties = parties
            .into_iter()
            .map(|party| {
                let session = summaries
                    .sessions
                    .iter()
                    .find(|session| session.party == Some(party.id))
                    .filter(|session| session.connection.is_connected())
                    .map(|session| session.id);
                ToLink {
                    party: party.id,
                    name: party.name,
                    session,
                    state: if session.is_some() {
                        KeyLinkState::Linking
                    } else {
                        KeyLinkState::Later
                    },
                }
            })
            .collect();
        Added { key, parties }
    }

    /// Links a key to every party that is connected, one after the other,
    /// and says of each how it went.
    pub(super) async fn link_everywhere(self: &Arc<Self>, model: &ShellModel, mut added: Added) {
        let Some(engine) = self.engine() else {
            return;
        };
        for index in 0..added.parties.len() {
            let to_link = &added.parties[index];
            let Some(session) = to_link.session else {
                continue;
            };
            let linked = self
                .link_key(&engine, session, to_link.party, added.key)
                .await;
            added.parties[index].state = if linked {
                KeyLinkState::Linked
            } else {
                KeyLinkState::Later
            };
            let links = Outcome::KeyLinks {
                key: added.row(),
                links: added.lines(),
            };
            self.background(model, Input::Outcome(links));
        }
        // The rows of "Your keys" follow what was linked.
        self.reload_rows(model, false).await;
    }

    /// Links one key of the identity to the account of a session:
    /// `LinkKey`, with the proof the new key makes over this connection
    /// (document 13, section 6.4). Whether the party holds the key now.
    ///
    /// The party is on record before it is asked. An answer that never
    /// comes (the connection breaks, the client ends) leaves it there as
    /// one that may hold the key: a removal tells it, and the next
    /// connection asks it again.
    async fn link_key(
        self: &Arc<Self>,
        engine: &Engine,
        session: SessionId,
        party: parties_store::PartyId,
        key: parties_store::KeyId,
    ) -> bool {
        // A removal waits for the answer, and what it removed is not
        // linked any more.
        let _linking = self.keys.linking.lock().await;
        let Some(handle) = engine.session(session) else {
            return false;
        };
        let server_key = handle.reader().snapshot().server_key;
        // The connection the proof is made for. One that was replaced by
        // the time the request arrives makes a proof the party refuses,
        // and the key is linked the next time.
        let Some(exporter) = handle.channel_binding() else {
            return false;
        };
        let platform = Arc::clone(&self.platform);
        let ask = engine
            .with_store(move |store| -> Option<Ask> {
                let identity = store.identity().ok()??;
                let record = store.key(key).ok()??;
                let new_key = store.signing_key(platform.keystore(), key).ok()?;
                let account_key = identity.primary.ed25519()?;
                let statement =
                    LinkStatement::new(&exporter, &server_key, &account_key, &new_key.public_key())
                        .ok()?;
                let proof = statement.sign_with_new_key(&new_key).ok()?;
                let request = v2::LinkKey {
                    key: Some(identity_key(new_key.public_key().as_bytes())),
                    proof: Bytes::copy_from_slice(proof.as_bytes()),
                    webauthn: None,
                    label: record.label,
                };
                let first = store.set_key_asked(key, party).ok()?;
                Some(Ask { request, first })
            })
            .await
            .flatten();
        let Some(Ask { request, first }) = ask else {
            return false;
        };
        let asked_for = request.key.clone();
        let holds = match engine.request(session, request).await {
            Ok(()) => Some(true),
            // Some account has the key already. It is this one when an
            // earlier answer was lost.
            Err(RequestError::Conflict { .. }) => engine
                .request(session, v2::ListKeys {})
                .await
                .ok()
                .map(|list| list.keys.iter().any(|held| held.key == asked_for)),
            Err(error) => (first && changed_nothing(&error)).then_some(false),
        };
        let platform = Arc::clone(&self.platform);
        let _ = engine
            .with_store(move |store| match holds {
                Some(true) => store.set_key_linked(key, party, platform.now()),
                Some(false) => store.set_key_unlinked(key, party).map(|_| ()),
                None => Ok(()),
            })
            .await;
        holds == Some(true)
    }

    /// A party connected: the keys of the identity it does not hold yet
    /// are linked to it, those whose secret is at hand. Mostly there is
    /// none, and this reads two rows.
    pub(super) async fn link_pending(self: &Arc<Self>, engine: &Engine, session: SessionId) {
        let Some(party) = engine
            .state()
            .engine()
            .session(session)
            .and_then(|summary| summary.party)
        else {
            return;
        };
        let pending = engine
            .with_store(move |store| -> Option<Vec<parties_store::KeyId>> {
                let identity = store.identity().ok()??;
                Some(
                    identity
                        .linked
                        .iter()
                        // A credential that signs inside its hardware key
                        // has no proof this client could make.
                        .filter(|key| key.ed25519().is_some())
                        .filter(|key| {
                            store
                                .key_links(key.id)
                                .is_ok_and(|links| links.iter().all(|link| link.party != party))
                        })
                        .map(|key| key.id)
                        .collect(),
                )
            })
            .await
            .flatten()
            .unwrap_or_default();
        for key in pending {
            self.link_key(engine, session, party, key).await;
        }
    }

    /// "Remove" of a key: every party that holds it, or may hold it, is
    /// told to stop taking it, then this device forgets it. Such a party
    /// that is not connected keeps the key from being removed: the client
    /// could never tell it afterwards. A party that is just being asked to
    /// take a key answers first.
    pub(super) async fn remove_key(
        self: &Arc<Self>,
        model: &ShellModel,
        key: u32,
    ) -> Result<(), String> {
        let closing = || msg::connect_closing().to_owned();
        let engine = self.engine().ok_or_else(closing)?;
        let _linking = self.keys.linking.lock().await;
        type Held = (
            parties_store::IdentityKey,
            Vec<(parties_store::PartyId, String)>,
        );
        let held = engine
            .with_store(move |store| -> Result<Held, StoreError> {
                let record = store
                    .keys()?
                    .into_iter()
                    .find(|record| u32::try_from(record.id.get()) == Ok(key))
                    .ok_or(StoreError::UnknownKey)?;
                if record.primary {
                    return Err(if store.keys()?.len() == 1 {
                        StoreError::LastKey
                    } else {
                        StoreError::PrimaryKey
                    });
                }
                let parties = store.parties()?;
                let links = store
                    .parties_that_may_hold(record.id)?
                    .into_iter()
                    .map(|holder| {
                        let name = parties
                            .iter()
                            .find(|party| party.id == holder)
                            .map(|party| party.name.clone())
                            .unwrap_or_default();
                        (holder, name)
                    })
                    .collect();
                Ok((record, links))
            })
            .await
            .ok_or_else(closing)?
            .map_err(|error| text::remove_key_error_text(&error))?;
        let (record, links) = held;
        let summaries = engine.state().engine();
        let session_of = |party: parties_store::PartyId| {
            summaries
                .sessions
                .iter()
                .find(|session| session.party == Some(party))
                .filter(|session| session.connection.is_connected())
                .map(|session| session.id)
        };
        // Nothing is unlinked anywhere unless it can be unlinked
        // everywhere.
        if let Some((_, name)) = links.iter().find(|(party, _)| session_of(*party).is_none()) {
            return Err(msg::remove_key_connect_first(name));
        }
        for (party, name) in &links {
            let Some(session) = session_of(*party) else {
                continue;
            };
            let request = v2::UnlinkKey {
                key: Some(identity_key(&record.public_key)),
            };
            match engine.request(session, request).await {
                // A party that does not know the key holds it no longer.
                Ok(()) | Err(RequestError::NotFound { .. }) => {}
                Err(error) => {
                    self.reload_rows(model, false).await;
                    return Err(text::refused(&msg::failed_remove_key(name), &error));
                }
            }
            let party = *party;
            let id = record.id;
            let _ = engine
                .with_store(move |store| store.set_key_unlinked(id, party))
                .await;
        }
        let id = record.id;
        let removed = self
            .with_rows(move |store, platform| store.remove_key(platform.keystore(), id))
            .await
            .ok_or_else(closing)?;
        let (result, seq, rows) = removed;
        self.rows_changed(model, seq, rows, false);
        result.map_err(|error| text::remove_key_error_text(&error))
    }
}
