//! The user's identity: its keys, where each is kept, and where each is
//! linked (`docs/rust-rewrite/13-profiles-access-and-hardware-keys.md`
//! sections 6 and 7).
//!
//! An identity is a set of keys. One is the **primary** key: the one the
//! client signs in with. The others are **linked** keys: a passkey added to
//! an identity that started on the device, a spare hardware key. There is
//! no global account, so a server learns a linked key through `LinkKey`,
//! one server at a time; the store keeps for every key the parties whose
//! server is known to hold it, and the client offers to link the rest.
//!
//! # What is where
//!
//! | Home of a key | In the database | In the keystore |
//! |---|---|---|
//! | [`KeyHome::Device`] | Public key, derivation version, label, times | The seed and the recovery phrase |
//! | [`KeyHome::Passkey`] | The same, and the passkey's credential id. The public key is the "expected fingerprint" a later unlock is checked against | The seed and the recovery phrase, once the passkey has been unlocked on this device |
//! | [`KeyHome::HardwareKey`] | Public key, credential id, label, times. The public key is what a later unlock is checked against | Nothing stored. The seed is held in the memory of the process ([`Keystore::hold`]) from the moment the hardware key gave it until the client ends, without a phrase |
//!
//! The database never holds a seed or a phrase. Operations that need the
//! secret take the [`Keystore`] as an argument and read or write the entry
//! named by [`crate::secret::entry_name`].
//!
//! # A hardware key
//!
//! The key of a hardware key is derived from a secret the hardware key
//! gives when it is touched (`parties_identity::passkey`, document 13
//! section 6.7), like the key of a passkey. What differs is that it is
//! never stored: [`Store::add_key`] and [`Store::restore_secret`] hold it,
//! so it is gone when the client ends, and [`Store::signing_key`] answers
//! [`StoreError::KeyLocked`] until the hardware key was asked again in
//! the new run. It has no recovery phrase on record either: its spare is a
//! second key.
//!
//! # Order of writes
//!
//! Adding a key writes the keystore entry first and the database row
//! second; removing one removes the entry first and the row second. A
//! failure in between leaves either an entry without a row, which the next
//! write of that key replaces, or a row without an entry, which reads as
//! [`StoreError::SecretMissing`] and is repaired with
//! [`Store::restore_secret`] or removed. No order leaves a secret behind
//! that the database says is gone.

use parties_identity::{Fingerprint, PhraseV2, PhraseVersion, PublicKey, SigningKey};
use rusqlite::{Connection, OptionalExtension, Row, params};

use crate::db::Store;
use crate::error::StoreError;
use crate::keystore::Keystore;
use crate::limits::{MAX_CREDENTIAL_ID_LEN, MAX_KEY_LABEL_CHARS, MAX_KEYS, MAX_PUBLIC_KEY_LEN};
use crate::parties::{PartyId, party_exists};
use crate::secret::{IdentitySecret, entry_name};
use crate::text::check_name;
use crate::time::Timestamp;

/// The id of a key record in this database. It is local to the device and
/// is not reused after the key is removed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct KeyId(pub(crate) i64);

impl KeyId {
    /// The id as a number, for a user interface that keys rows by it.
    #[must_use]
    pub const fn get(self) -> i64 {
        self.0
    }
}

/// The algorithm of an identity key. The numbers are those of
/// `KeyAlgorithm` in the protocol.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum KeyAlgorithm {
    /// An Ed25519 key that signs the handshake itself: a software key, a
    /// key derived from a passkey.
    Ed25519,
    /// A FIDO2 credential with an ECDSA P-256 key.
    WebauthnEs256,
    /// A FIDO2 credential with an Ed25519 key.
    WebauthnEd25519,
}

impl KeyAlgorithm {
    /// The number the database and the protocol use.
    #[must_use]
    pub const fn number(self) -> u8 {
        match self {
            Self::Ed25519 => 1,
            Self::WebauthnEs256 => 2,
            Self::WebauthnEd25519 => 3,
        }
    }

    /// The algorithm with that number.
    #[must_use]
    pub const fn from_number(number: i64) -> Option<Self> {
        match number {
            1 => Some(Self::Ed25519),
            2 => Some(Self::WebauthnEs256),
            3 => Some(Self::WebauthnEd25519),
            _ => None,
        }
    }
}

/// Where the secret half of a key is kept
/// (`docs/rust-rewrite/13-profiles-access-and-hardware-keys.md` section 7.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum KeyHome {
    /// In the keystore of this device.
    Device,
    /// In a passkey, and in the keystore of this device once the passkey
    /// has been unlocked here.
    Passkey,
    /// With a hardware key, which gives it again at every start; in the
    /// memory of the process until the client ends, and never stored.
    HardwareKey,
}

impl KeyHome {
    /// The number the database uses.
    #[must_use]
    pub const fn number(self) -> u8 {
        match self {
            Self::Device => 1,
            Self::Passkey => 2,
            Self::HardwareKey => 3,
        }
    }

    /// The home with that number.
    #[must_use]
    pub const fn from_number(number: i64) -> Option<Self> {
        match number {
            1 => Some(Self::Device),
            2 => Some(Self::Passkey),
            3 => Some(Self::HardwareKey),
            _ => None,
        }
    }

    /// Whether a key with this home has its secret stored in this
    /// device's keystore, for the next run to find. The key of a hardware
    /// key is only ever held for one run.
    #[must_use]
    pub const fn has_secret_on_device(self) -> bool {
        matches!(self, Self::Device | Self::Passkey)
    }
}

/// One key of the identity, as the database knows it. Nothing here is
/// secret.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IdentityKey {
    /// The id of the record.
    pub id: KeyId,
    /// Whether this is the key the client signs in with.
    pub primary: bool,
    /// The algorithm.
    pub algorithm: KeyAlgorithm,
    /// The public key in the encoding of its algorithm: 32 bytes for the
    /// two Ed25519 kinds.
    pub public_key: Vec<u8>,
    /// Where the secret half is kept.
    pub home: KeyHome,
    /// The derivation of the key's recovery phrase. `None` for a key
    /// without a phrase on record: one of a hardware key, or one imported
    /// as a bare private key.
    pub derivation: Option<PhraseVersion>,
    /// The id of the passkey or of the hardware-key credential.
    pub credential_id: Option<Vec<u8>>,
    /// The name the Keys page shows: "This device", "YubiKey 5C NFC".
    pub label: String,
    /// When the key was added on this device.
    pub added_at: Timestamp,
    /// When the key last signed in.
    pub last_used_at: Option<Timestamp>,
}

impl IdentityKey {
    /// The key as an Ed25519 public key, for the two Ed25519 kinds.
    #[must_use]
    pub fn ed25519(&self) -> Option<PublicKey> {
        match self.algorithm {
            KeyAlgorithm::Ed25519 | KeyAlgorithm::WebauthnEd25519 => {
                PublicKey::from_slice(&self.public_key).ok()
            }
            KeyAlgorithm::WebauthnEs256 => None,
        }
    }

    /// The fingerprint of an Ed25519 key: what the user compares, and what
    /// the key a passkey or a hardware key gives is checked against
    /// ([`parties_identity::passkey::unlock`]).
    #[must_use]
    pub fn fingerprint(&self) -> Option<Fingerprint> {
        match self.algorithm {
            KeyAlgorithm::Ed25519 => self.ed25519().map(|key| key.fingerprint()),
            // The fingerprint of a WebAuthn key covers its algorithm
            // (document 13 section 6.2) and is not defined yet.
            KeyAlgorithm::WebauthnEs256 | KeyAlgorithm::WebauthnEd25519 => None,
        }
    }
}

/// The identity: its primary key and its linked keys.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Identity {
    /// The key the client signs in with.
    pub primary: IdentityKey,
    /// The other keys, oldest first.
    pub linked: Vec<IdentityKey>,
}

impl Identity {
    /// Every key, the primary one first.
    pub fn keys(&self) -> impl Iterator<Item = &IdentityKey> {
        core::iter::once(&self.primary).chain(&self.linked)
    }
}

/// A key to add to the identity.
#[derive(Debug)]
pub enum NewKey<'a> {
    /// A software key kept in this device's keystore.
    Device {
        /// The key and its recovery phrase.
        secret: &'a IdentitySecret,
        /// The name the Keys page shows.
        label: &'a str,
    },
    /// A key derived from a passkey that was just created or unlocked
    /// (`parties_identity::passkey`).
    Passkey {
        /// The key and its recovery phrase, as the passkey gave them.
        secret: &'a IdentitySecret,
        /// The credential id of the passkey.
        credential_id: &'a [u8],
        /// The name the Keys page shows.
        label: &'a str,
    },
    /// A key derived from what a hardware key just gave
    /// (`parties_identity::passkey`). It is held for this run and never
    /// stored; a recovery phrase in `secret` is not kept.
    HardwareKey {
        /// The key, as the hardware key gave it.
        secret: &'a IdentitySecret,
        /// The credential id.
        credential_id: &'a [u8],
        /// The name the Keys page shows.
        label: &'a str,
    },
}

/// A party whose server holds a key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyLink {
    /// The party.
    pub party: PartyId,
    /// When the client first learned that the server holds the key.
    pub linked_at: Timestamp,
}

const COLUMNS: &str = "id, is_primary, algorithm, public_key, home, derivation, credential_id, \
                       label, added_at, last_used_at";

const BAD_KEY: StoreError = StoreError::Corrupt {
    what: "an identity key",
};

/// A row of `identity_keys` as SQLite hands it over, before it is checked.
struct RawKey {
    id: i64,
    is_primary: bool,
    algorithm: i64,
    public_key: Vec<u8>,
    home: i64,
    derivation: Option<i64>,
    credential_id: Option<Vec<u8>>,
    label: String,
    added_at: i64,
    last_used_at: Option<i64>,
}

impl RawKey {
    fn read(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            id: row.get(0)?,
            is_primary: row.get(1)?,
            algorithm: row.get(2)?,
            public_key: row.get(3)?,
            home: row.get(4)?,
            derivation: row.get(5)?,
            credential_id: row.get(6)?,
            label: row.get(7)?,
            added_at: row.get(8)?,
            last_used_at: row.get(9)?,
        })
    }

    fn check(self) -> Result<IdentityKey, StoreError> {
        let algorithm = KeyAlgorithm::from_number(self.algorithm).ok_or(BAD_KEY)?;
        let home = KeyHome::from_number(self.home).ok_or(BAD_KEY)?;
        let derivation = match self.derivation {
            None => None,
            Some(number) => Some(
                u8::try_from(number)
                    .ok()
                    .and_then(PhraseVersion::from_number)
                    .ok_or(BAD_KEY)?,
            ),
        };
        check_public_key(algorithm, &self.public_key).map_err(|_| BAD_KEY)?;
        // A key with its secret on the device signs the handshake itself.
        if home.has_secret_on_device() && algorithm != KeyAlgorithm::Ed25519 {
            return Err(BAD_KEY);
        }
        Ok(IdentityKey {
            id: KeyId(self.id),
            primary: self.is_primary,
            algorithm,
            public_key: self.public_key,
            home,
            derivation,
            credential_id: self.credential_id,
            label: self.label,
            added_at: Timestamp::from_unix_millis(self.added_at),
            last_used_at: self.last_used_at.map(Timestamp::from_unix_millis),
        })
    }
}

/// Checks a public key against its algorithm.
fn check_public_key(algorithm: KeyAlgorithm, public_key: &[u8]) -> Result<(), StoreError> {
    let valid = match algorithm {
        KeyAlgorithm::Ed25519 | KeyAlgorithm::WebauthnEd25519 => {
            PublicKey::from_slice(public_key).is_ok()
        }
        // The encoding of a P-256 key belongs to `parties-identity`, which
        // does not define it yet; the store bounds its length.
        KeyAlgorithm::WebauthnEs256 => (1..=MAX_PUBLIC_KEY_LEN).contains(&public_key.len()),
    };
    if valid {
        Ok(())
    } else {
        Err(StoreError::Value {
            field: "public key",
        })
    }
}

fn check_credential_id(credential_id: &[u8]) -> Result<(), StoreError> {
    if (1..=MAX_CREDENTIAL_ID_LEN).contains(&credential_id.len()) {
        Ok(())
    } else {
        Err(StoreError::Value {
            field: "credential id",
        })
    }
}

/// What goes into a new row of `identity_keys`.
pub(crate) struct KeyRow<'a> {
    pub(crate) algorithm: KeyAlgorithm,
    pub(crate) public_key: &'a [u8],
    pub(crate) home: KeyHome,
    pub(crate) derivation: Option<PhraseVersion>,
    pub(crate) credential_id: Option<&'a [u8]>,
    pub(crate) label: &'a str,
}

impl<'a> KeyRow<'a> {
    /// The row of a software key kept on this device.
    pub(crate) fn device(
        public_key: &'a PublicKey,
        secret: &IdentitySecret,
        label: &'a str,
    ) -> Self {
        Self {
            algorithm: KeyAlgorithm::Ed25519,
            public_key: public_key.as_bytes(),
            home: KeyHome::Device,
            derivation: secret.derivation(),
            credential_id: None,
            label,
        }
    }
}

/// Checks that a key can be added. For use inside a transaction.
pub(crate) fn check_new_key(conn: &Connection, row: &KeyRow<'_>) -> Result<(), StoreError> {
    check_name("key label", row.label, MAX_KEY_LABEL_CHARS)?;
    check_public_key(row.algorithm, row.public_key)?;
    if let Some(credential_id) = row.credential_id {
        check_credential_id(credential_id)?;
    }
    let count: i64 = conn.query_row("SELECT count(*) FROM identity_keys", [], |row| row.get(0))?;
    if usize::try_from(count).is_ok_and(|count| count >= MAX_KEYS) {
        return Err(StoreError::Full {
            what: "keys",
            limit: MAX_KEYS,
        });
    }
    let exists = conn
        .query_row(
            "SELECT 1 FROM identity_keys WHERE public_key = ?1",
            [row.public_key],
            |_| Ok(()),
        )
        .optional()?
        .is_some();
    if exists {
        return Err(StoreError::KeyExists);
    }
    Ok(())
}

/// Inserts a key; the first key of an identity becomes the primary one.
/// For use inside a transaction, after [`check_new_key`].
pub(crate) fn insert_key(
    conn: &Connection,
    row: &KeyRow<'_>,
    now: Timestamp,
) -> Result<KeyId, StoreError> {
    conn.execute(
        "INSERT INTO identity_keys (is_primary, algorithm, public_key, home, derivation, \
                                    credential_id, label, added_at) \
         VALUES (NOT EXISTS (SELECT 1 FROM identity_keys), ?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            row.algorithm.number(),
            row.public_key,
            row.home.number(),
            row.derivation.map(PhraseVersion::number),
            row.credential_id,
            row.label,
            now.unix_millis(),
        ],
    )?;
    Ok(KeyId(conn.last_insert_rowid()))
}

fn find_key(conn: &Connection, id: KeyId) -> Result<Option<IdentityKey>, StoreError> {
    conn.query_row(
        &format!("SELECT {COLUMNS} FROM identity_keys WHERE id = ?1"),
        [id.0],
        RawKey::read,
    )
    .optional()?
    .map(RawKey::check)
    .transpose()
}

fn read_key(conn: &Connection, id: KeyId) -> Result<IdentityKey, StoreError> {
    find_key(conn, id)?.ok_or(StoreError::UnknownKey)
}

/// The public key of a key the client signs with itself: one whose secret
/// the keystore stores or holds. A credential that signs inside its
/// hardware key (the two WebAuthn algorithms) is none.
fn software_key(key: &IdentityKey) -> Result<PublicKey, StoreError> {
    if key.algorithm != KeyAlgorithm::Ed25519 {
        return Err(StoreError::NoSecretOnDevice);
    }
    key.ed25519().ok_or(BAD_KEY)
}

/// Where the keystore keeps the secret of a key with a given home.
#[derive(Clone, Copy)]
enum Keep {
    /// For the next run too.
    Stored,
    /// For this run only.
    Held,
}

impl Keep {
    const fn of(home: KeyHome) -> Self {
        if home.has_secret_on_device() {
            Self::Stored
        } else {
            Self::Held
        }
    }

    /// Gives the keystore the secret, the way the home asks for.
    fn keep(
        self,
        keystore: &dyn Keystore,
        public_key: &PublicKey,
        secret: &IdentitySecret,
    ) -> Result<(), StoreError> {
        let entry = entry_name(public_key);
        match self {
            Self::Stored => keystore.put(&entry, &secret.encode())?,
            // Without the phrase: a hardware key has none on record.
            Self::Held => keystore.hold(&entry, &secret.encode_key_only())?,
        }
        Ok(())
    }
}

impl Store {
    /// Adds a key to the identity. The first key becomes the primary one.
    ///
    /// The secret goes to the keystore first, stored or, for the key of a
    /// hardware key, held for this run; the database gets the public half.
    ///
    /// # Errors
    ///
    /// [`StoreError::Text`] and [`StoreError::Value`] for a label or
    /// credential id that does not fit, [`StoreError::Full`] at
    /// [`MAX_KEYS`], [`StoreError::KeyExists`], [`StoreError::Keystore`]
    /// when the secret cannot be kept (the database is then unchanged).
    pub fn add_key(
        &mut self,
        keystore: &dyn Keystore,
        new: NewKey<'_>,
        now: Timestamp,
    ) -> Result<KeyId, StoreError> {
        let derived_key;
        let (row, secret) = match new {
            NewKey::Device { secret, label } => {
                derived_key = secret.public_key();
                (KeyRow::device(&derived_key, secret, label), secret)
            }
            NewKey::Passkey {
                secret,
                credential_id,
                label,
            } => {
                derived_key = secret.public_key();
                let row = KeyRow {
                    home: KeyHome::Passkey,
                    credential_id: Some(credential_id),
                    ..KeyRow::device(&derived_key, secret, label)
                };
                (row, secret)
            }
            NewKey::HardwareKey {
                secret,
                credential_id,
                label,
            } => {
                derived_key = secret.public_key();
                let row = KeyRow {
                    home: KeyHome::HardwareKey,
                    // No phrase is kept for it.
                    derivation: None,
                    credential_id: Some(credential_id),
                    ..KeyRow::device(&derived_key, secret, label)
                };
                (row, secret)
            }
        };

        let transaction = self.conn.transaction()?;
        check_new_key(&transaction, &row)?;
        Keep::of(row.home).keep(keystore, &derived_key, secret)?;
        let inserted = insert_key(&transaction, &row, now)
            .and_then(|id| transaction.commit().map(|()| id).map_err(StoreError::from));
        if inserted.is_err() {
            // The row did not make it: take the entry back. If that fails
            // too, the entry stays until the key is added again.
            let _ = keystore.remove(&entry_name(&derived_key));
        }
        inserted
    }

    /// The identity, or `None` when the device has none yet.
    ///
    /// # Errors
    ///
    /// [`StoreError::Corrupt`] if a row does not hold what this crate
    /// writes, or if there are keys and none is the primary one.
    pub fn identity(&self) -> Result<Option<Identity>, StoreError> {
        let mut keys = self.keys()?.into_iter();
        let Some(primary) = keys.next() else {
            return Ok(None);
        };
        if !primary.primary {
            return Err(BAD_KEY);
        }
        Ok(Some(Identity {
            primary,
            linked: keys.collect(),
        }))
    }

    /// Every key: the primary one first, then the others, oldest first.
    ///
    /// # Errors
    ///
    /// [`StoreError::Corrupt`] if a row does not hold what this crate
    /// writes.
    pub fn keys(&self) -> Result<Vec<IdentityKey>, StoreError> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT {COLUMNS} FROM identity_keys ORDER BY is_primary DESC, id"
        ))?;
        let rows = statement.query_map([], RawKey::read)?;
        rows.map(|row| row?.check()).collect()
    }

    /// One key, or `None` when there is none with this id.
    ///
    /// # Errors
    ///
    /// [`StoreError::Corrupt`].
    pub fn key(&self, id: KeyId) -> Result<Option<IdentityKey>, StoreError> {
        find_key(&self.conn, id)
    }

    /// Makes a key the one the client signs in with.
    ///
    /// # Errors
    ///
    /// [`StoreError::UnknownKey`].
    pub fn set_primary_key(&mut self, id: KeyId) -> Result<(), StoreError> {
        let transaction = self.conn.transaction()?;
        transaction.execute("UPDATE identity_keys SET is_primary = 0", [])?;
        let changed = transaction.execute(
            "UPDATE identity_keys SET is_primary = 1 WHERE id = ?1",
            [id.0],
        )?;
        if changed == 0 {
            return Err(StoreError::UnknownKey);
        }
        transaction.commit()?;
        Ok(())
    }

    /// Changes the name the Keys page shows for a key.
    ///
    /// # Errors
    ///
    /// [`StoreError::Text`], [`StoreError::UnknownKey`].
    pub fn set_key_label(&mut self, id: KeyId, label: &str) -> Result<(), StoreError> {
        check_name("key label", label, MAX_KEY_LABEL_CHARS)?;
        let changed = self.conn.execute(
            "UPDATE identity_keys SET label = ?2 WHERE id = ?1",
            params![id.0, label],
        )?;
        if changed == 0 {
            return Err(StoreError::UnknownKey);
        }
        Ok(())
    }

    /// Records that a key signed in.
    ///
    /// # Errors
    ///
    /// [`StoreError::UnknownKey`].
    pub fn record_key_used(&mut self, id: KeyId, now: Timestamp) -> Result<(), StoreError> {
        let changed = self.conn.execute(
            "UPDATE identity_keys SET last_used_at = ?2 WHERE id = ?1",
            params![id.0, now.unix_millis()],
        )?;
        if changed == 0 {
            return Err(StoreError::UnknownKey);
        }
        Ok(())
    }

    /// Removes a linked key: its keystore entry first, then its record and
    /// the record of where it was linked.
    ///
    /// Removing a key here does not unlink it from any server; that is
    /// `UnlinkKey`, which the client sends while it still holds the key.
    ///
    /// # Errors
    ///
    /// [`StoreError::LastKey`] for the only key ([`Store::remove_identity`]
    /// removes the identity as a whole), [`StoreError::PrimaryKey`] for the
    /// primary key while others exist, [`StoreError::UnknownKey`],
    /// [`StoreError::Keystore`] when the entry cannot be removed (the
    /// database is then unchanged).
    pub fn remove_key(&mut self, keystore: &dyn Keystore, id: KeyId) -> Result<(), StoreError> {
        let transaction = self.conn.transaction()?;
        let key = read_key(&transaction, id)?;
        let count: i64 =
            transaction.query_row("SELECT count(*) FROM identity_keys", [], |row| row.get(0))?;
        if count <= 1 {
            return Err(StoreError::LastKey);
        }
        if key.primary {
            return Err(StoreError::PrimaryKey);
        }
        if let Ok(public_key) = software_key(&key) {
            keystore.remove(&entry_name(&public_key))?;
        }
        transaction.execute("DELETE FROM identity_keys WHERE id = ?1", [id.0])?;
        transaction.commit()?;
        Ok(())
    }

    /// Removes the identity from this device: every keystore entry, stored
    /// or held, then every key record. What remains of the user's identity is the
    /// recovery phrase, the passkey or the hardware key they still have.
    ///
    /// # Errors
    ///
    /// [`StoreError::Keystore`] when an entry cannot be removed; the key
    /// records are then all still there.
    pub fn remove_identity(&mut self, keystore: &dyn Keystore) -> Result<(), StoreError> {
        let transaction = self.conn.transaction()?;
        let public_keys: Vec<Vec<u8>> = {
            // Read without the checks of `keys`: an identity whose records
            // are damaged must still be removable.
            let mut statement =
                transaction.prepare("SELECT public_key FROM identity_keys WHERE algorithm = ?1")?;
            let rows = statement.query_map([KeyAlgorithm::Ed25519.number()], |row| row.get(0))?;
            rows.collect::<Result<_, _>>()?
        };
        for public_key in &public_keys {
            if let Ok(key) = PublicKey::from_slice(public_key) {
                keystore.remove(&entry_name(&key))?;
            }
        }
        transaction.execute("DELETE FROM identity_keys", [])?;
        transaction.commit()?;
        Ok(())
    }

    /// Reads the secret of a key from the keystore and checks that it is
    /// the secret of the key on record.
    ///
    /// # Errors
    ///
    /// [`StoreError::KeyLocked`] for the key of a hardware key that was
    /// not asked in this run, [`StoreError::SecretMissing`] when the
    /// keystore has no entry for another key,
    /// [`StoreError::NoSecretOnDevice`] for a credential that signs inside
    /// its hardware key,
    /// [`StoreError::Secret`] when the entry is not readable,
    /// [`StoreError::KeyMismatch`] when it holds another key,
    /// [`StoreError::UnknownKey`], [`StoreError::Keystore`].
    pub fn secret(&self, keystore: &dyn Keystore, id: KeyId) -> Result<IdentitySecret, StoreError> {
        let key = read_key(&self.conn, id)?;
        let public_key = software_key(&key)?;
        let entry = keystore
            .get(&entry_name(&public_key))?
            .ok_or(match Keep::of(key.home) {
                Keep::Stored => StoreError::SecretMissing,
                Keep::Held => StoreError::KeyLocked,
            })?;
        let secret = IdentitySecret::decode(&entry)?;
        if secret.public_key() != public_key {
            return Err(StoreError::KeyMismatch);
        }
        Ok(secret)
    }

    /// The signing key of a key: what the client signs in with.
    ///
    /// # Errors
    ///
    /// As [`Store::secret`].
    pub fn signing_key(
        &self,
        keystore: &dyn Keystore,
        id: KeyId,
    ) -> Result<SigningKey, StoreError> {
        Ok(self.secret(keystore, id)?.into_parts().0)
    }

    /// The recovery phrase of a key, or `None` when the key has none on
    /// record: the key of a hardware key never has. The caller asks the
    /// operating system for user presence before
    /// it shows the phrase
    /// (`docs/rust-rewrite/04-connection-security.md` section 9).
    ///
    /// # Errors
    ///
    /// As [`Store::secret`].
    pub fn recovery_phrase(
        &self,
        keystore: &dyn Keystore,
        id: KeyId,
    ) -> Result<Option<PhraseV2>, StoreError> {
        Ok(self.secret(keystore, id)?.into_parts().1)
    }

    /// Gives the secret of a key back to the keystore: after the user typed
    /// the recovery phrase again, unlocked the passkey on a device whose
    /// keystore no longer has the entry, or touched the hardware key in a
    /// new run. The secret of a hardware key is held for the run; any
    /// other is stored, and its record's derivation follows the secret, so
    /// a key that was imported bare gains its phrase this way.
    ///
    /// # Errors
    ///
    /// [`StoreError::KeyMismatch`] when the secret is not the secret of the
    /// key on record (nothing is written),
    /// [`StoreError::NoSecretOnDevice`], [`StoreError::UnknownKey`],
    /// [`StoreError::Keystore`].
    pub fn restore_secret(
        &mut self,
        keystore: &dyn Keystore,
        id: KeyId,
        secret: &IdentitySecret,
    ) -> Result<(), StoreError> {
        let transaction = self.conn.transaction()?;
        let key = read_key(&transaction, id)?;
        let public_key = software_key(&key)?;
        if secret.public_key() != public_key {
            return Err(StoreError::KeyMismatch);
        }
        let keep = Keep::of(key.home);
        keep.keep(keystore, &public_key, secret)?;
        if matches!(keep, Keep::Stored) {
            transaction.execute(
                "UPDATE identity_keys SET derivation = ?2 WHERE id = ?1",
                params![id.0, secret.derivation().map(PhraseVersion::number)],
            )?;
        }
        transaction.commit()?;
        Ok(())
    }

    /// Records that the server of a party holds a key: the key joined
    /// there, or `LinkKey` succeeded. Recording it again keeps the first
    /// time.
    ///
    /// # Errors
    ///
    /// [`StoreError::UnknownKey`], [`StoreError::UnknownParty`].
    pub fn set_key_linked(
        &mut self,
        key: KeyId,
        party: PartyId,
        now: Timestamp,
    ) -> Result<(), StoreError> {
        let transaction = self.conn.transaction()?;
        read_key(&transaction, key)?;
        if !party_exists(&transaction, party)? {
            return Err(StoreError::UnknownParty);
        }
        transaction.execute(
            "INSERT OR IGNORE INTO key_links (key_id, party_id, linked_at) VALUES (?1, ?2, ?3)",
            params![key.0, party.0, now.unix_millis()],
        )?;
        transaction.commit()?;
        Ok(())
    }

    /// Records that the server of a party no longer holds a key. Returns
    /// whether it was recorded as holding it.
    ///
    /// # Errors
    ///
    /// [`StoreError::Database`].
    pub fn set_key_unlinked(&mut self, key: KeyId, party: PartyId) -> Result<bool, StoreError> {
        let removed = self.conn.execute(
            "DELETE FROM key_links WHERE key_id = ?1 AND party_id = ?2",
            params![key.0, party.0],
        )?;
        Ok(removed > 0)
    }

    /// The parties whose server holds a key, in the order of the list.
    ///
    /// # Errors
    ///
    /// [`StoreError::Database`].
    pub fn key_links(&self, key: KeyId) -> Result<Vec<KeyLink>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT key_links.party_id, key_links.linked_at \
             FROM key_links JOIN parties ON parties.id = key_links.party_id \
             WHERE key_links.key_id = ?1 \
             ORDER BY parties.position, parties.id",
        )?;
        let rows = statement.query_map([key.0], |row| {
            Ok(KeyLink {
                party: PartyId(row.get(0)?),
                linked_at: Timestamp::from_unix_millis(row.get(1)?),
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The parties whose server is not known to hold a key, in the order of
    /// the list: where the client still offers to link it.
    ///
    /// # Errors
    ///
    /// [`StoreError::Database`].
    pub fn parties_without_key(&self, key: KeyId) -> Result<Vec<PartyId>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT id FROM parties \
             WHERE id NOT IN (SELECT party_id FROM key_links WHERE key_id = ?1) \
             ORDER BY position, id",
        )?;
        let rows = statement.query_map([key.0], |row| row.get(0).map(PartyId))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }
}
