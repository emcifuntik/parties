//! What is made of the answer of a passkey or a security key: the identity
//! of this device, its key brought back, its recovery phrase, or one more
//! key of it.
//!
//! An answer is kept only while its request is under way
//! ([`Shared::may_keep`]): what the user cancelled leaves nothing on this
//! device.

use std::sync::Arc;

use parties_core::PlatformServices;
use parties_identity::passkey;
use parties_store::{IdentitySecret, NewKey, Store, StoreError};

use super::super::authenticator::{Answer as KeyAnswer, KeyFailure};
use super::super::effect::KeyOutcome;
use super::super::text;
use super::key_links::Added;
use super::keys::Request;
use super::{Shared, set_display_name};
use crate::model::{KeyKind, KeyStorage};
use crate::msg;
use crate::view_model::ShellModel;

/// What a request came to, or why it came to nothing.
type Came = Result<KeyOutcome, KeyFailure>;

/// The client is being closed: nothing is stored any more.
fn closing() -> KeyFailure {
    KeyFailure::NotKept(msg::connect_closing().to_owned())
}

/// The database did not do its part.
fn not_kept(error: &StoreError) -> KeyFailure {
    KeyFailure::NotKept(text::store_error_text(error))
}

/// The words of a recovery phrase, one by one.
fn words_of(phrase: &str) -> Vec<String> {
    phrase.split_whitespace().map(str::to_owned).collect()
}

/// The recovery phrase of a key that is kept on this device. One of a key
/// that is elsewhere is not read here, and the sentence says so.
pub(super) fn phrase_on_this_device(
    store: &Store,
    platform: &dyn PlatformServices,
) -> Result<Vec<String>, String> {
    let key = store
        .identity()
        .map_err(|error| text::store_error_text(&error))?
        .ok_or_else(|| text::no_phrase_text(KeyStorage::Device).to_owned())?
        .primary;
    // The key a hardware key gives has no phrase on record, and the notice
    // says that, not that one went missing.
    let none = || {
        text::no_phrase_text(match key.home {
            parties_store::KeyHome::HardwareKey => KeyStorage::HardwareKey,
            parties_store::KeyHome::Passkey => KeyStorage::Passkey,
            parties_store::KeyHome::Device => KeyStorage::Device,
        })
        .to_owned()
    };
    // The words of a key in a passkey come from the passkey, once it
    // verified its user, never from the copy on this device alone.
    if key.home == parties_store::KeyHome::Passkey {
        return Err(none());
    }
    // The keystore asks whatever it asks before it hands the secret out.
    let phrase = store
        .recovery_phrase(platform.keystore(), key.id)
        .map_err(|error| match error {
            StoreError::NoSecretOnDevice | StoreError::SecretMissing | StoreError::KeyLocked => {
                none()
            }
            other => text::store_error_text(&other),
        })?
        .ok_or_else(none)?;
    Ok(words_of(&phrase.expose()))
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
    /// Whether the answer of a key that was just made may be kept. When
    /// not, its credential is there all the same: the next try reads it
    /// instead of making one more.
    fn may_keep_new(
        &self,
        kind: KeyKind,
        answer: &KeyAnswer,
        request: &Request,
    ) -> Result<(), KeyFailure> {
        self.may_keep(request).inspect_err(|_| {
            self.keys.remember(kind, answer.credential_id.clone());
        })
    }

    /// The first run with a key in a passkey or on a hardware key: makes
    /// the credential, derives the identity from its secret and stores it.
    pub(super) async fn create_key_identity(
        self: &Arc<Self>,
        model: &ShellModel,
        name: String,
        kind: KeyKind,
        request: &Request,
    ) -> Came {
        let answer = self
            .make_credential(kind, name.clone(), Vec::new(), request)
            .await
            .map_err(KeyFailure::Asked)?;
        self.may_keep_new(kind, &answer, request)?;
        // A key in a passkey has a recovery phrase, which the user writes
        // down next; a key on a hardware key has none (doc 13, 6.7 and
        // 7.2).
        let words = (kind == KeyKind::Passkey)
            .then(|| words_of(&passkey::recovery_phrase(answer.prf.expose()).expose()));
        let (result, seq, rows) = self
            .with_rows(move |store, platform| -> Result<(), String> {
                set_display_name(store, name)?;
                add_derived_key(store, platform, kind, &answer).map(|_| ())
            })
            .await
            .ok_or_else(closing)?;
        self.rows_changed(model, seq, rows, true);
        result.map_err(KeyFailure::NotKept)?;
        Ok(KeyOutcome::Created { words })
    }

    /// "I already have a key", with a passkey or a hardware key: the user
    /// chooses the credential in the system's dialog, and the identity it
    /// gives becomes the identity of this device.
    pub(super) async fn restore_key_identity(
        self: &Arc<Self>,
        model: &ShellModel,
        kind: KeyKind,
        request: &Request,
    ) -> Came {
        let answer = self
            .ask_credential(kind, None, request)
            .await
            .map_err(KeyFailure::Asked)?;
        self.may_keep(request)?;
        let (result, seq, rows) = self
            .with_rows(move |store, platform| {
                add_derived_key(store, platform, kind, &answer).map(|_| ())
            })
            .await
            .ok_or_else(closing)?;
        self.rows_changed(model, seq, rows, false);
        result.map_err(KeyFailure::NotKept)?;
        Ok(KeyOutcome::Restored)
    }

    /// Asks the passkey or the hardware key on record for the key of the
    /// identity, and gives it back to the keystore: stored for a passkey,
    /// held for this run for a hardware key. A key of another identity is
    /// refused, and nothing is written.
    pub(super) async fn unlock_key(
        self: &Arc<Self>,
        model: &ShellModel,
        kind: KeyKind,
        request: &Request,
    ) -> Came {
        let engine = self.engine().ok_or_else(closing)?;
        let record = engine
            .with_store(|store| store.identity())
            .await
            .ok_or_else(closing)?
            .map_err(|error| not_kept(&error))?;
        let primary = record
            .ok_or_else(|| KeyFailure::NotKept(msg::no_identity_here().to_owned()))?
            .primary;
        let answer = self
            .ask_credential(kind, primary.credential_id.clone(), request)
            .await
            .map_err(KeyFailure::Asked)?;
        let expected = primary.fingerprint();
        let (phrase, _) = passkey::unlock(answer.prf.expose(), expected.as_ref())
            .map_err(|_| KeyFailure::WrongKey)?;
        self.may_keep(request)?;
        let (result, seq, rows) = self
            .with_rows(move |store, platform| {
                store.restore_secret(
                    platform.keystore(),
                    primary.id,
                    &IdentitySecret::from_phrase(phrase),
                )
            })
            .await
            .ok_or_else(closing)?;
        self.rows_changed(model, seq, rows, false);
        result.map_err(|error| match error {
            StoreError::KeyMismatch => KeyFailure::WrongKey,
            other => not_kept(&other),
        })?;
        Ok(KeyOutcome::Restored)
    }

    /// "Show recovery phrase" of an identity whose key is in a passkey:
    /// the passkey is asked, as at an unlock, and the words are those of
    /// the key it gives, which must be the key of the identity.
    pub(super) async fn reveal_from_passkey(self: &Arc<Self>, request: &Request) -> Came {
        let engine = self.engine().ok_or_else(closing)?;
        let record = engine
            .with_store(|store| store.identity())
            .await
            .ok_or_else(closing)?
            .map_err(|error| not_kept(&error))?;
        let primary = record
            .ok_or_else(|| KeyFailure::NotKept(msg::no_identity_here().to_owned()))?
            .primary;
        let expected = primary.fingerprint();
        let answer = self
            .ask_credential(KeyKind::Passkey, primary.credential_id, request)
            .await
            .map_err(KeyFailure::Asked)?;
        let (phrase, _) = passkey::unlock(answer.prf.expose(), expected.as_ref())
            .map_err(|_| KeyFailure::WrongKey)?;
        Ok(KeyOutcome::Words(words_of(&phrase.expose())))
    }

    /// "Add a passkey", "Add a hardware key": one more key of the
    /// identity, made and stored. The parties it is to be linked to come
    /// with it.
    pub(super) async fn add_key(
        self: &Arc<Self>,
        model: &ShellModel,
        kind: KeyKind,
        request: &Request,
    ) -> Result<Added, KeyFailure> {
        let engine = self.engine().ok_or_else(closing)?;
        // An authenticator that holds a key of the identity already makes
        // no second one.
        let (name, exclude) = engine
            .with_store(|store| -> Result<(String, Vec<Vec<u8>>), StoreError> {
                let exclude = store
                    .keys()?
                    .into_iter()
                    .filter_map(|key| key.credential_id)
                    .collect();
                Ok((store.account_settings()?.display_name, exclude))
            })
            .await
            .ok_or_else(closing)?
            .map_err(|error| not_kept(&error))?;
        let answer = self
            .make_credential(kind, name, exclude, request)
            .await
            .map_err(KeyFailure::Asked)?;
        self.may_keep_new(kind, &answer, request)?;
        let (result, seq, rows) = self
            .with_rows(move |store, platform| add_derived_key(store, platform, kind, &answer))
            .await
            .ok_or_else(closing)?;
        self.rows_changed(model, seq, rows, false);
        let key = result.map_err(KeyFailure::NotKept)?;
        Ok(Self::to_be_linked(&engine, key).await)
    }
}
