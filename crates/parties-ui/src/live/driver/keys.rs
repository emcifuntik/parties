//! The keys of the identity that are not on this device: the requests to a
//! passkey or a security key, and what is made of their answers.

use std::sync::{Arc, Mutex};

use parties_core::{Engine, PlatformServices};
use parties_identity::passkey;
use parties_store::{IdentitySecret, NewKey, Store, StoreError};

use super::super::authenticator::{
    Answer as KeyAnswer, AskCredential, Attachment, Authenticator, AuthenticatorError, KeyFailure,
    KeyReply, KeyTalk, NewCredential,
};
use super::super::effect::{Effect, Outcome};
use super::super::text;
use super::{Input, Shared, lock, set_display_name};
use crate::model::{KeyKind, KeyTask};
use crate::msg;
use crate::view_model::ShellModel;

/// The request to a key that is under way, and what is left of the one
/// before.
#[derive(Default)]
pub(super) struct KeyRequests {
    /// A credential that was made for a key of this kind and not read
    /// afterwards: the next try reads it instead of making one more. One at
    /// most; gone once it was read, or found useless.
    made: Mutex<Option<(KeyKind, Vec<u8>)>>,
    /// What the request under way says to the user and hears of them.
    talk: Mutex<Option<Arc<KeyTalk>>>,
    /// Held while an authenticator is called: a request that follows a
    /// cancelled one waits until that has let go of the key.
    calling: Mutex<()>,
}

/// What became of asking a passkey for the recovery phrase.
pub(super) enum Reveal {
    /// The key of the identity is not in one: the words are read from this
    /// device.
    NotInPasskey,
    /// It was asked, and this came of it.
    Asked(Option<Box<Outcome>>),
}

impl KeyRequests {
    /// The user's answer, for the request under way.
    pub(super) fn reply(&self, reply: KeyReply) {
        if let Some(talk) = &*lock(&self.talk) {
            talk.reply(reply);
        }
    }

    /// Ends the request under way, whatever step it is at.
    pub(super) fn end(&self) {
        let talk = lock(&self.talk).take();
        if let Some(talk) = talk {
            talk.end();
        }
    }
}

/// Derives the identity key from what a credential answered and adds it
/// to the keys of this device: stored in the keystore with its recovery
/// phrase for a passkey, held for this run for a hardware key.
fn add_derived_key(
    store: &mut Store,
    platform: &dyn PlatformServices,
    kind: KeyKind,
    answer: &KeyAnswer,
) -> Result<parties_store::KeyId, String> {
    let (phrase, _) = passkey::unlock(answer.prf.expose(), None)
        .map_err(|_| msg::key_not_derived().to_owned())?;
    let secret = IdentitySecret::from_phrase(phrase);
    let label = text::key_label(kind);
    let new = match kind {
        KeyKind::Passkey => NewKey::Passkey {
            secret: &secret,
            credential_id: &answer.credential_id,
            label,
        },
        KeyKind::HardwareKey => NewKey::HardwareKey {
            secret: &secret,
            credential_id: &answer.credential_id,
            label,
        },
    };
    store
        .add_key(platform.keystore(), new, platform.now())
        .map_err(|error| match error {
            StoreError::KeyExists => msg::key_already_added().to_owned(),
            StoreError::Value {
                field: "credential id",
            } => msg::key_bad_credential().to_owned(),
            other => text::store_error_text(&other),
        })
}

impl Shared {
    /// Opens the talk of a new request. The steps the authenticator tells
    /// become turns of the core.
    ///
    /// Called before anything of the request waits, so that a cancel that
    /// was asked for after it always finds the talk.
    pub(super) fn begin_key_talk(self: &Arc<Self>, model: &ShellModel) -> Arc<KeyTalk> {
        let shared = Arc::downgrade(self);
        let model = model.clone();
        let talk = Arc::new(KeyTalk::new(move |step| {
            if let Some(shared) = shared.upgrade() {
                shared.background(&model, Input::Outcome(Outcome::KeyStep(step)));
            }
        }));
        *lock(&self.keys.talk) = Some(Arc::clone(&talk));
        talk
    }

    /// The request of `talk` is over. Its outcome is news, unless it is
    /// that the user ended it: the window knows, and may have asked for
    /// another key since.
    pub(super) fn end_key_talk(&self, talk: &Arc<KeyTalk>, outcome: Outcome) -> Option<Outcome> {
        let mut current = lock(&self.keys.talk);
        if current.as_ref().is_some_and(|open| Arc::ptr_eq(open, talk)) {
            *current = None;
        }
        drop(current);
        let cancelled = matches!(
            outcome,
            Outcome::KeyFailed {
                failure: KeyFailure::Asked(AuthenticatorError::Cancelled),
                ..
            }
        );
        (!cancelled || !talk.ended()).then_some(outcome)
    }

    /// Carries out an effect that asks a key.
    pub(super) async fn ask_a_key(
        self: &Arc<Self>,
        model: &ShellModel,
        effect: Effect,
    ) -> Option<Outcome> {
        let talk = self.begin_key_talk(model);
        let outcome = match effect {
            Effect::CreateKeyIdentity { name, kind } => {
                self.create_key_identity(model, name, kind, &talk).await
            }
            Effect::RestoreKeyIdentity { kind } => {
                self.restore_key_identity(model, kind, &talk).await
            }
            Effect::UnlockKey { kind } => self.unlock_key(model, kind, &talk).await,
            Effect::AddKey { kind } => self.add_key(model, kind, &talk).await,
            _ => return None,
        };
        self.end_key_talk(&talk, outcome)
    }

    /// Ends the request under way: at whatever step, and in the dialog of
    /// the system where one is open.
    pub(super) fn cancel_key(&self) {
        self.keys.end();
        if let Some(authenticator) = &self.options.authenticator {
            authenticator.cancel();
        }
    }

    /// Runs `call` on a thread that may block, once the authenticator is
    /// free, unless the user ended the request before that.
    async fn with_authenticator<R, F>(
        self: &Arc<Self>,
        talk: &Arc<KeyTalk>,
        call: F,
    ) -> Result<R, AuthenticatorError>
    where
        R: Send + 'static,
        F: FnOnce(&Self, &dyn Authenticator, &KeyTalk) -> Result<R, AuthenticatorError>
            + Send
            + 'static,
    {
        let authenticator = self
            .options
            .authenticator
            .clone()
            .ok_or(AuthenticatorError::Unavailable)?;
        let shared = Arc::clone(self);
        let talk = Arc::clone(talk);
        tokio::task::spawn_blocking(move || {
            let _calling = lock(&shared.keys.calling);
            if talk.ended() {
                return Err(AuthenticatorError::Cancelled);
            }
            call(&shared, authenticator.as_ref(), &talk)
        })
        .await
        .unwrap_or(Err(AuthenticatorError::Cancelled))
    }

    /// Asks for a new credential and reads its secret: two requests, one
    /// after the other. No authenticator hands the secret out with the
    /// credential it has just made, so the second request is what tells
    /// whether the credential can give one at all.
    ///
    /// A credential that was made and then not read (the user ended the
    /// second request) is remembered: the next try reads it instead of
    /// making one more.
    async fn make_credential(
        self: &Arc<Self>,
        kind: KeyKind,
        user_name: String,
        exclude: Vec<Vec<u8>>,
        talk: &Arc<KeyTalk>,
    ) -> Result<KeyAnswer, AuthenticatorError> {
        self.with_authenticator(talk, move |shared, authenticator, talk| {
            let attachment = Attachment::of(kind);
            let remembered = lock(&shared.keys.made)
                .take()
                .filter(|(made_for, _)| *made_for == kind)
                .map(|(_, id)| id);
            let credential_id = match remembered {
                Some(id) => id,
                None => {
                    let made = authenticator.make(
                        &NewCredential {
                            attachment,
                            user_name,
                            user_handle: passkey::new_user_handle(),
                            exclude,
                        },
                        talk,
                    )?;
                    talk.credential_made();
                    made.credential_id
                }
            };
            // "Cancel" in the window between the two requests ended nothing
            // of the authenticator's: the second is not begun. The
            // credential is there for the next try.
            if talk.ended() {
                *lock(&shared.keys.made) = Some((kind, credential_id));
                return Err(AuthenticatorError::Cancelled);
            }
            let request = AskCredential {
                attachment,
                credential: Some(credential_id.clone()),
            };
            match authenticator.ask(&request, talk) {
                // Another credential than the one that was asked is not
                // the one that was made.
                Ok(answer) if answer.credential_id != credential_id => {
                    Err(AuthenticatorError::NoCredential)
                }
                Ok(answer) => Ok(answer),
                Err(error) => {
                    // The credential is still there to be read, unless it
                    // is gone or of no use.
                    if !matches!(
                        error,
                        AuthenticatorError::NoPrf | AuthenticatorError::NoCredential
                    ) {
                        *lock(&shared.keys.made) = Some((kind, credential_id));
                    }
                    Err(error)
                }
            }
        })
        .await
    }

    /// Asks a credential that exists for its secret: the one on record, or
    /// with `None` whichever the user chooses.
    async fn ask_credential(
        self: &Arc<Self>,
        kind: KeyKind,
        credential: Option<Vec<u8>>,
        talk: &Arc<KeyTalk>,
    ) -> Result<KeyAnswer, AuthenticatorError> {
        self.with_authenticator(talk, move |_, authenticator, talk| {
            authenticator.ask(
                &AskCredential {
                    attachment: Attachment::of(kind),
                    credential,
                },
                talk,
            )
        })
        .await
    }

    /// The first run with a key in a passkey or on a hardware key: makes
    /// the credential, derives the identity from its secret and stores it.
    async fn create_key_identity(
        self: &Arc<Self>,
        model: &ShellModel,
        name: String,
        kind: KeyKind,
        talk: &Arc<KeyTalk>,
    ) -> Outcome {
        let failed = |failure| Outcome::KeyFailed {
            kind,
            task: KeyTask::Create,
            failure,
        };
        let answer = match self
            .make_credential(kind, name.clone(), Vec::new(), talk)
            .await
        {
            Ok(answer) => answer,
            Err(error) => return failed(KeyFailure::Asked(error)),
        };
        // A key in a passkey has a recovery phrase, which the user writes
        // down next; a key on a hardware key has none (doc 13, 6.7 and
        // 7.2).
        let words = (kind == KeyKind::Passkey).then(|| {
            passkey::recovery_phrase(answer.prf.expose())
                .expose()
                .split(' ')
                .map(str::to_owned)
                .collect()
        });
        let stored = self
            .with_rows(move |store, platform| -> Result<(), String> {
                set_display_name(store, name)?;
                add_derived_key(store, platform, kind, &answer).map(|_| ())
            })
            .await;
        let Some((result, seq, rows)) = stored else {
            return failed(KeyFailure::NotKept(msg::connect_closing().to_owned()));
        };
        self.rows_changed(model, seq, rows, true);
        match result {
            Ok(()) => {
                // It was read and kept: there is nothing to read again.
                *lock(&self.keys.made) = None;
                Outcome::KeyIdentityCreated { words }
            }
            Err(text) => failed(KeyFailure::NotKept(text)),
        }
    }

    /// "I already have a key", with a passkey or a hardware key: the user
    /// chooses the credential in the system's dialog, and the identity it
    /// gives becomes the identity of this device.
    async fn restore_key_identity(
        self: &Arc<Self>,
        model: &ShellModel,
        kind: KeyKind,
        talk: &Arc<KeyTalk>,
    ) -> Outcome {
        let failed = |failure| Outcome::KeyFailed {
            kind,
            task: KeyTask::Restore,
            failure,
        };
        let answer = match self.ask_credential(kind, None, talk).await {
            Ok(answer) => answer,
            Err(error) => return failed(KeyFailure::Asked(error)),
        };
        let stored = self
            .with_rows(move |store, platform| {
                add_derived_key(store, platform, kind, &answer).map(|_| ())
            })
            .await;
        let Some((result, seq, rows)) = stored else {
            return failed(KeyFailure::NotKept(msg::connect_closing().to_owned()));
        };
        self.rows_changed(model, seq, rows, false);
        match result {
            Ok(()) => Outcome::IdentityRestored,
            Err(text) => failed(KeyFailure::NotKept(text)),
        }
    }

    /// Asks the passkey or the hardware key on record for the key of the
    /// identity, and gives it back to the keystore: stored for a passkey,
    /// held for this run for a hardware key. A key of another identity is
    /// refused, and nothing is written.
    async fn unlock_key(
        self: &Arc<Self>,
        model: &ShellModel,
        kind: KeyKind,
        talk: &Arc<KeyTalk>,
    ) -> Outcome {
        let failed = |failure| Outcome::KeyFailed {
            kind,
            task: KeyTask::Unlock,
            failure,
        };
        let closing = || KeyFailure::NotKept(msg::connect_closing().to_owned());
        let Some(engine) = self.engine() else {
            return failed(closing());
        };
        let Some(record) = engine.with_store(|store| store.identity()).await else {
            return failed(closing());
        };
        let primary = match record {
            Ok(Some(identity)) => identity.primary,
            Ok(None) => {
                return failed(KeyFailure::NotKept(msg::no_identity_here().to_owned()));
            }
            Err(error) => return failed(KeyFailure::NotKept(text::store_error_text(&error))),
        };
        let answer = match self
            .ask_credential(kind, primary.credential_id.clone(), talk)
            .await
        {
            Ok(answer) => answer,
            Err(error) => return failed(KeyFailure::Asked(error)),
        };
        let expected = primary.fingerprint();
        let Ok((phrase, _)) = passkey::unlock(answer.prf.expose(), expected.as_ref()) else {
            return failed(KeyFailure::WrongKey);
        };
        let stored = self
            .with_rows(move |store, platform| {
                store.restore_secret(
                    platform.keystore(),
                    primary.id,
                    &IdentitySecret::from_phrase(phrase),
                )
            })
            .await;
        let Some((result, seq, rows)) = stored else {
            return failed(closing());
        };
        self.rows_changed(model, seq, rows, false);
        match result {
            Ok(()) => Outcome::IdentityRestored,
            Err(StoreError::KeyMismatch) => failed(KeyFailure::WrongKey),
            Err(error) => failed(KeyFailure::NotKept(text::store_error_text(&error))),
        }
    }

    /// "Show recovery phrase" of an identity whose key is in a passkey:
    /// the passkey is asked, as at an unlock, and the words are those of
    /// the key it gives, which must be the key of the identity.
    pub(super) async fn reveal_from_passkey(
        self: &Arc<Self>,
        model: &ShellModel,
        engine: &Engine,
    ) -> Reveal {
        let failed = |failure| Outcome::KeyFailed {
            kind: KeyKind::Passkey,
            task: KeyTask::Reveal,
            failure,
        };
        let primary = match engine.with_store(|store| store.identity()).await {
            Some(Ok(Some(identity))) => identity.primary,
            Some(Ok(None)) => return Reveal::NotInPasskey,
            Some(Err(error)) => {
                let text = text::store_error_text(&error);
                return Reveal::Asked(Some(Box::new(failed(KeyFailure::NotKept(text)))));
            }
            None => return Reveal::Asked(None),
        };
        if primary.home != parties_store::KeyHome::Passkey {
            return Reveal::NotInPasskey;
        }
        let expected = primary.fingerprint();
        let talk = self.begin_key_talk(model);
        let answer = self
            .ask_credential(KeyKind::Passkey, primary.credential_id, &talk)
            .await;
        let outcome = match answer {
            Ok(answer) => match passkey::unlock(answer.prf.expose(), expected.as_ref()) {
                Ok((phrase, _)) => {
                    let words = phrase.expose().split(' ').map(str::to_owned).collect();
                    Outcome::RecoveryPhrase(Ok(words))
                }
                Err(_) => failed(KeyFailure::WrongKey),
            },
            Err(error) => failed(KeyFailure::Asked(error)),
        };
        Reveal::Asked(self.end_key_talk(&talk, outcome).map(Box::new))
    }

    /// "Add a passkey", "Add a hardware key": one more key of the
    /// identity. It is made, stored, and linked to every party that is
    /// connected; the others are linked when they connect.
    async fn add_key(
        self: &Arc<Self>,
        model: &ShellModel,
        kind: KeyKind,
        talk: &Arc<KeyTalk>,
    ) -> Outcome {
        let failed = |failure| Outcome::KeyFailed {
            kind,
            task: KeyTask::Add,
            failure,
        };
        let closing = || KeyFailure::NotKept(msg::connect_closing().to_owned());
        let Some(engine) = self.engine() else {
            return failed(closing());
        };
        // An authenticator that holds a key of the identity already makes
        // no second one.
        let read = engine
            .with_store(|store| -> Result<(String, Vec<Vec<u8>>), StoreError> {
                let exclude = store
                    .keys()?
                    .into_iter()
                    .filter_map(|key| key.credential_id)
                    .collect();
                Ok((store.account_settings()?.display_name, exclude))
            })
            .await;
        let (name, exclude) = match read {
            Some(Ok(read)) => read,
            Some(Err(error)) => {
                return failed(KeyFailure::NotKept(text::store_error_text(&error)));
            }
            None => return failed(closing()),
        };
        let answer = match self.make_credential(kind, name, exclude, talk).await {
            Ok(answer) => answer,
            Err(error) => return failed(KeyFailure::Asked(error)),
        };
        let stored = self
            .with_rows(move |store, platform| add_derived_key(store, platform, kind, &answer))
            .await;
        let Some((result, seq, rows)) = stored else {
            return failed(closing());
        };
        self.rows_changed(model, seq, rows, false);
        let key = match result {
            Ok(key) => key,
            Err(text) => return failed(KeyFailure::NotKept(text)),
        };
        *lock(&self.keys.made) = None;
        let links = self.link_everywhere(&engine, key).await;
        // The rows of "Your keys" follow what was linked.
        self.reload_rows(model, false).await;
        Outcome::KeyAdded {
            kind,
            key: u32::try_from(key.get()).unwrap_or(0),
            links,
        }
    }
}
