//! What the Parties 2.0 client keeps between runs.
//!
//! One implementation of `docs/rust-rewrite/08-client-design.md` section 3
//! and of the client half of `docs/rust-rewrite/04-connection-security.md`
//! section 9. It replaces `client/src/settings.cpp`. There is no UI and no
//! network here, and no clock: every operation that records a time takes it
//! as an argument.
//!
//! | Module | What it holds |
//! |---|---|
//! | [`Store`] | The client database: a SQLite file with embedded, forward-only migrations |
//! | [`parties`] | The parties the user has added: address, name, picture, pinned server key, order, last place, nickname |
//! | [`identity`] | The keys of the user's identity, where each is kept, and the parties each is linked to |
//! | [`settings`] | Typed settings for every page of Settings, with their defaults in [`settings::defaults`] |
//! | [`picture`] | The profile picture and its SHA-512 |
//! | [`window`] | Where each window was |
//! | [`keystore`] | The [`Keystore`] trait: the operating system's credential store, or memory |
//! | [`secret`] | [`IdentitySecret`]: what a keystore entry holds |
//! | [`v1`] | Import from the 1.x client, with a report |
//! | [`limits`] | Every bound, as a named constant |
//!
//! # What is stored where
//!
//! | Data | Where | Secret |
//! |---|---|---|
//! | The seed of every software identity key, and its recovery phrase (version 1) or recovery entropy (version 2) | The keystore, one entry per key. Nowhere else | Yes |
//! | The key of a hardware key | Inside the hardware key | Yes, and it cannot be read |
//! | The secret of a passkey | With the passkey provider. The key derived from it is in the keystore once the passkey has been unlocked on the device | Yes |
//! | Public keys, their labels, derivation version and home; credential ids of passkeys and hardware keys; which parties hold which key | The database | No |
//! | Parties: addresses, names, pinned server keys and when they were pinned, last connection, last channel and voice room, nicknames | The database | No, but see below |
//! | Settings, the profile picture, window state | The database | No |
//! | Join codes, join passwords, session tickets, TLS keys | Not stored at all | |
//!
//! The database never receives a seed, a phrase or entropy: the functions
//! that write it take public keys, and the functions that need a secret take
//! the [`Keystore`] as a separate argument. `tests/secrets.rs` scans the
//! database file, its write-ahead log and its index for every form of the
//! secrets after keys were added, read, restored and removed, and
//! `tests/import_v1.rs` does the same after an import.
//!
//! # What someone with the user's files gets
//!
//! **A copy of the database** (the `.sqlite` file and its `-wal`): the list
//! of servers the user is a member of, with addresses, names and the name
//! the user goes by on each; the user's public keys and fingerprints, which
//! are what those servers show to their members anyway; the picture; device
//! names, shortcuts and preferences. Not the identity: there is nothing in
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
//! entries can be decrypted offline.
//!
//! **Code running as the user** (malware without administrator rights): the
//! identity. Credential Manager hands a generic credential to any process
//! of the same user, and the client's own memory holds the key while it
//! runs. The keystore keeps the key out of files that get copied, backed
//! up, synchronised or left on a discarded disk; it is not a defence
//! against a compromised session. A key on a hardware key is: it has no
//! keystore entry at all.
//!
//! **The database of a 1.x client that is still on the disk**: the
//! identity, in plain text, as before. The import leaves that file as it
//! is, because the 1.x client may still be needed; [`v1::erase_secrets`]
//! removes the secrets from it, and the import report says that they are
//! there until then.
//!
//! # Files
//!
//! [`Store::open`] takes the path of the database; the caller chooses the
//! directory (the platform's application-data directory) and the crate
//! suggests the file name, [`DATABASE_FILE_NAME`]. A file that is not a
//! client database of 2.0, the database of a 1.x client included, is
//! refused and left unchanged ([`StoreError::NotAStore`]); a database of a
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
//! let secret = IdentitySecret::from_phrase(phrase.into())?;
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
//! - Finding the application-data directory and the 1.x database: the
//!   platform shell knows where they are.
//! - Creating or unlocking passkeys and talking to hardware keys: the
//!   platform shell; this crate keeps what comes out.
//! - Normalising a picture, which needs an image decoder.
//! - Asking the operating system for user presence before a recovery
//!   phrase is shown.
//! - Per-member volumes, local mutes and message drafts, which
//!   `docs/rust-rewrite/08-client-design.md` section 3 also places in the
//!   client database: they are keyed by identifiers the client core
//!   defines and come with it.

#![warn(missing_docs)]

mod db;
mod error;
mod migrations;
mod text;
mod time;

pub mod identity;
pub mod keystore;
pub mod limits;
pub mod parties;
pub mod picture;
pub mod secret;
pub mod settings;
pub mod v1;
pub mod window;

pub use db::{APPLICATION_ID, DATABASE_FILE_NAME, Store};
pub use error::{StoreError, TextProblem};
pub use identity::{Identity, IdentityKey, KeyAlgorithm, KeyHome, KeyId, KeyLink, NewKey};
pub use keystore::{KEYSTORE_SERVICE, Keystore, KeystoreError, MemoryKeystore, OsKeystore};
pub use migrations::SCHEMA_VERSION;
pub use parties::{NewParty, Party, PartyAddress, PartyIcon, PartyId, Pin};
pub use picture::{PictureInfo, PictureType, ProfilePicture};
pub use secret::{IdentitySecret, SecretError};
pub use settings::Settings;
pub use time::Timestamp;
pub use window::{Window, WindowState};
