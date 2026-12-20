//! The errors of the client database.

use crate::keystore::KeystoreError;
use crate::secret::SecretError;

/// Why a text was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum TextProblem {
    /// Nothing but white space.
    #[error("is empty")]
    Empty,
    /// More characters than the bound of the field.
    #[error("is longer than {max_chars} characters")]
    TooLong {
        /// The bound, in characters.
        max_chars: usize,
    },
    /// A control character, a bidirectional override or an invisible
    /// formatting character.
    #[error("contains a character that is not allowed")]
    Character,
}

/// Why an operation on the client database failed.
///
/// No variant carries key material, a recovery phrase or the content of a
/// keystore entry.
#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    /// The database was written by a newer client. Nothing was changed.
    #[error(
        "the database has schema version {found}, and this client reads up to version {supported}"
    )]
    NewerSchema {
        /// The schema version of the file.
        found: u32,
        /// The newest schema version this code knows.
        supported: u32,
    },
    /// The file is not a client database of Parties 2.0: another
    /// application's database, or not a database at all. Nothing was
    /// changed.
    #[error("the file is not a Parties client database")]
    NotAStore,
    /// A stored value does not have the form this crate writes.
    #[error("the database holds {what} that cannot be read")]
    Corrupt {
        /// What could not be read.
        what: &'static str,
    },
    /// No party has this id.
    #[error("there is no such party")]
    UnknownParty,
    /// No key has this id.
    #[error("there is no such key")]
    UnknownKey,
    /// A bounded list is full.
    #[error("there are already {limit} {what}")]
    Full {
        /// What the list holds.
        what: &'static str,
        /// Its bound.
        limit: usize,
    },
    /// A text does not fit its field.
    #[error("the {field} {problem}")]
    Text {
        /// The field.
        field: &'static str,
        /// What is wrong with the text.
        problem: TextProblem,
    },
    /// A value is outside what its field holds.
    #[error("the {field} is not valid")]
    Value {
        /// The field.
        field: &'static str,
    },
    /// Another party of the list has this address.
    #[error("a party with this address is already in the list")]
    AddressInUse,
    /// Another party of the list is pinned to this server key.
    #[error("a party with this server key is already in the list")]
    ServerKeyInUse,
    /// The party is pinned to another key. Replacing a pin is a deliberate
    /// act: [`Store::repin_party`](crate::Store::repin_party).
    #[error("the party is pinned to another server key")]
    PinnedToAnotherKey,
    /// The key is already one of the identity's keys.
    #[error("the key is already in the list")]
    KeyExists,
    /// The last key of an identity cannot be removed one by one:
    /// [`Store::remove_identity`](crate::Store::remove_identity) removes the
    /// identity as a whole.
    #[error("the last key cannot be removed")]
    LastKey,
    /// The primary key cannot be removed while other keys exist. Make
    /// another key the primary one first.
    #[error("the primary key cannot be removed")]
    PrimaryKey,
    /// The key is a credential that signs inside its hardware key: there is
    /// no secret of it anywhere on this device. This version makes no such
    /// key; the protocol names their algorithms.
    #[error("the key signs inside its hardware key and has no secret on this device")]
    NoSecretOnDevice,
    /// The key is the key of a hardware key, and the hardware key was not
    /// asked in this run of the client: touching it brings the key back
    /// until the client ends.
    #[error("the hardware key was not asked for the key in this run")]
    KeyLocked,
    /// The keystore has no entry for the key. The identity record is still
    /// there; the key has to come back from its recovery phrase or passkey.
    #[error("the keystore holds no secret for the key")]
    SecretMissing,
    /// The secret is not the secret of the key on record.
    #[error("the secret does not belong to the key on record")]
    KeyMismatch,
    /// The keystore failed.
    #[error("keystore: {0}")]
    Keystore(#[from] KeystoreError),
    /// A keystore entry does not hold what this crate writes.
    #[error("keystore entry: {0}")]
    Secret(#[from] SecretError),
    /// SQLite reported an error.
    #[error("database: {0}")]
    Database(#[from] rusqlite::Error),
}
