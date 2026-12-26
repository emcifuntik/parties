//! What the Parties 2.0 client keeps between runs.
//!
//! One implementation of `docs/architecture/08-client-design.md` section 3
//! and of the client half of `docs/architecture/04-connection-security.md`
//! section 9. There is no UI and no
//! network here, and no clock: every operation that records a time takes it
//! as an argument.
//!
//! | Module | What it holds |
//! |---|---|
//! | [`Store`] | The client database: a SQLite file with embedded, forward-only migrations |
//! | [`parties`] | The parties the user has added: address, name, picture, pinned server key, order, last place, nickname |
//! | [`member_audio`] | How the user hears single members of a party: volumes and mutes |
//! | [`identity`] | The keys of the user's identity, where each is kept, and the parties each is linked to |
//! | [`settings`] | Typed settings for every page of Settings, with their defaults in [`settings::defaults`] |
//! | [`picture`] | The profile picture and its SHA-512 |
//! | [`window`] | Where each window was |
//! | [`keystore`] | The [`Keystore`] trait: the operating system's credential store, or memory |
//! | [`secret`] | [`IdentitySecret`]: what a keystore entry holds |
//! | [`limits`] | Every bound, as a named constant |
//!
//! # What is stored where
//!
//! | Data | Where | Secret |
//! |---|---|---|
//! | The seed of every software identity key, and the entropy of its recovery phrase | The keystore, one entry per key. Nowhere else | Yes |
//! | The key a hardware key gives | With the hardware key, which gives it again at every start. While the client runs it is held in the memory of the process ([`Keystore::hold`]); it is never stored | Yes |
//! | The secret of a passkey | With the passkey provider. The key derived from it is in the keystore once the passkey has been unlocked on the device | Yes |
//! | Public keys, their labels, derivation version and home; credential ids of passkeys and hardware keys; which parties hold which key | The database | No |
//! | Parties: addresses, names, pinned server keys and when they were pinned, last connection, last channel and voice room, nicknames | The database | No, but see below |
//! | Whom of a party's members the user turned up or down or muted for themselves, by user id | The database | No |
//! | Settings, the profile picture, window state | The database | No |
//! | Join codes, join passwords, session tickets, TLS keys | Not stored at all | |
//!
//! The database never receives a seed, a phrase or entropy: the functions
//! that write it take public keys, and the functions that need a secret take
//! the [`Keystore`] as a separate argument. `tests/secrets.rs` scans the
//! database file, its write-ahead log and its index for every form of the
//! secrets after keys were added, read, restored and removed.
//!
//! # What someone with the user's files gets
//!
//! **A copy of the database** (the `.sqlite` file and its `-wal`): the list
//! of servers the user is a member of, with addresses, names and the name
//! the user goes by on each; the user's public keys and fingerprints, which
//! are what those servers show to their members anyway; which members, by
//! user id, the user turned up or down or muted for themselves; the picture;
//! device names, shortcuts and preferences. Not the identity: there is nothing in
//! the file to sign in with, and nothing to compute a key from. The file is
//! not encrypted, so it should not be put where others can read it.
//!
//! **Write access to the database**: control over which server the client
//! trusts at an address, because a pin is a row. The database is not
//! secret, but its integrity matters; whoever can write it can already run
//! code as the user.
//!
//! **A copy of the whole user profile, without the user's sign-in secret**:
//! still not the identity. On Windows the keystore is Credential Manager,
//! whose entries are encrypted by the system under a key that is itself
//! protected by the user's sign-in password (DPAPI, as Microsoft documents
//! it; this crate does not test that claim). With the password as well, the
//! entries can be decrypted offline. On macOS it is the login keychain,
//! which the same password opens. On iOS it is the Keychain, whose entries
//! are bound to the device they were made on (as Apple documents it).
//!
//! **Code running as the user** (malware without administrator rights): the
//! identity. Credential Manager hands a generic credential to any process
//! of the same user, and the client's own memory holds the key while it
//! runs. (The keychain of macOS asks the user before it hands an entry to
//! another program, and that of iOS keeps the entries of each application
//! apart.) The keystore keeps the key out of files that get copied, backed
//! up, synchronised or left on a discarded disk; it is not a defence
//! against a compromised session. Neither is a key on a hardware key
//! while the client runs: it is in the client's memory then. What the
//! hardware key adds is that nothing on the disk leads to it: its key has
//! no stored entry, and a copy of the whole machine that is taken while
//! the client does not run holds no way to sign in.
//!
//! # Files
//!
//! [`Store::open`] takes the path of the database; the caller chooses the
//! directory (the platform's application-data directory) and the crate
//! suggests the file name, [`DATABASE_FILE_NAME`]. A file that is not a
//! client database of 2.0 is refused and left unchanged ([`StoreError::NotAStore`]); a database of a
//! newer client is refused with [`StoreError::NewerSchema`].
//!
//! # Example
//!
//! ```
//! use parties_identity::{Host, PhraseV2};
//! use parties_store::{
//!     IdentitySecret, MemoryKeystore, NewKey, NewParty, PartyAddress, Store, Timestamp,
//! };
//!
//! let mut store = Store::open_in_memory()?;
//! // The client uses `OsKeystore::open(KEYSTORE_SERVICE)`.
//! let keystore = MemoryKeystore::new();
//! let now = Timestamp::from_unix_millis(1_760_000_000_000);
//!
//! // A new identity: the secret goes to the keystore, the public half to
//! // the database.
//! let phrase = PhraseV2::from_entropy(&[0x5a; 16])?;
//! let secret = IdentitySecret::from_phrase(phrase);
//! let key = store.add_key(
//!     &keystore,
//!     NewKey::Device {
//!         secret: &secret,
//!         label: "This device",
//!     },
//!     now,
//! )?;
//!
//! // A party, and a setting.
//! let address = PartyAddress::new(Host::parse("voice.example.org")?, 7800)?;
//! let party = store.add_party(&NewParty::new(address, "Night Shift"), now)?;
//! let mut voice = store.voice_settings()?;
//! voice.output_volume = 80;
//! store.set_voice_settings(&voice)?;
//!
//! // Next start: the key comes back from the keystore and signs in.
//! let signing_key = store.signing_key(&keystore, key)?;
//! assert_eq!(signing_key.public_key(), secret.public_key());
//! store.set_key_linked(key, party, now)?;
//! store.record_connected(party, now)?;
//! assert_eq!(store.voice_settings()?.output_volume, 80);
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! # Not in this crate
//!
//! - Finding the application-data directory: the platform shell knows
//!   where it is.
//! - Creating or unlocking passkeys and talking to hardware keys: the
//!   platform shell; this crate keeps what comes out.
//! - Normalising a picture, which needs an image decoder.
//! - Asking the operating system for user presence before a recovery
//!   phrase is shown.
//! - Message drafts, which `docs/architecture/08-client-design.md` section 3
//!   also places in the client database: nothing keeps them yet.

#![warn(missing_docs)]

mod db;
mod error;
mod migrations;
mod text;
mod time;

#[cfg(feature = "fuzzing")]
#[doc(hidden)]
pub mod fuzzing {
    //! Internals for the harnesses of `parties-fuzz`.
    use crate::secret::{IdentitySecret, SecretError};

    /// Reads an entry of the keystore and gives back how it is written.
    ///
    /// # Errors
    ///
    /// What the client says about an entry it cannot read.
    pub fn secret_entry(entry: &[u8]) -> Result<Vec<u8>, SecretError> {
        IdentitySecret::decode(entry).map(|secret| secret.encode().to_vec())
    }
}
pub mod identity;
pub mod key_links;
pub mod keystore;
pub mod limits;
pub mod member_audio;
pub mod parties;
pub mod picture;
pub mod secret;
pub mod settings;
pub mod window;

pub use db::{APPLICATION_ID, DATABASE_FILE_NAME, Store};
pub use error::{StoreError, TextProblem};
pub use identity::{Identity, IdentityKey, KeyAlgorithm, KeyHome, KeyId, NewKey};
pub use key_links::KeyLink;
pub use keystore::{
    HeldSecrets, KEYSTORE_SERVICE, Keystore, KeystoreError, MemoryKeystore, OsKeystore,
};
pub use member_audio::{Heard, MemberAudio};
pub use migrations::SCHEMA_VERSION;
pub use parties::{NewParty, Party, PartyAddress, PartyIcon, PartyId, Pin};
pub use picture::{PictureInfo, PictureType, ProfilePicture};
pub use secret::{IdentitySecret, SecretError};
pub use settings::Settings;
pub use time::Timestamp;
pub use window::{Window, WindowState};
