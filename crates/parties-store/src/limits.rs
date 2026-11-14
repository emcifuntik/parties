//! Every bound of the store, as a named constant.
//!
//! The database and the keystore are written by this crate only, but they
//! are files: a value read back is checked against the same bounds as a value
//! about to be written, and what does not fit is a typed error or a default,
//! never a panic.

/// How many parties the list holds.
pub const MAX_PARTIES: usize = 256;

/// The longest name of a party, in characters. The limit of a channel or
/// role name (`docs/rust-rewrite/04-connection-security.md` section 7).
pub const MAX_PARTY_NAME_CHARS: usize = 64;

/// The longest display name or nickname, in characters
/// (`docs/rust-rewrite/04-connection-security.md` section 7).
pub const MAX_DISPLAY_NAME_CHARS: usize = 32;

/// How many keys an identity holds on this device.
pub const MAX_KEYS: usize = 16;

/// The longest label of a key, in characters.
pub const MAX_KEY_LABEL_CHARS: usize = 64;

/// The longest public key of a hardware key, in bytes. An uncompressed
/// P-256 point has 65; the bound leaves room for an encoding around it.
pub const MAX_PUBLIC_KEY_LEN: usize = 256;

/// The longest id of a passkey or hardware-key credential, in bytes: the
/// maximum WebAuthn allows.
pub const MAX_CREDENTIAL_ID_LEN: usize = 1023;

/// The largest profile picture, in bytes
/// (`docs/rust-rewrite/13-profiles-access-and-hardware-keys.md` section 3.1).
pub const MAX_PICTURE_LEN: usize = 128 * 1024;

/// The length of a picture hash, SHA-512, in bytes.
pub const PICTURE_HASH_LEN: usize = 64;

/// The longest text a setting holds (a device name, a sound, a language),
/// in characters.
pub const MAX_SETTING_TEXT_CHARS: usize = 256;

/// The highest number of a mouse button in a shortcut.
pub const MAX_MOUSE_BUTTON: u8 = 16;

/// How many keys and mouse buttons a shortcut holds besides its modifiers.
pub const MAX_CHORD_KEYS: usize = 4;

/// The largest secret the keystore takes, in bytes. Windows Credential
/// Manager stops at 2560; this stays under it on every platform.
pub const MAX_SECRET_LEN: usize = 2048;

/// The longest name of a keystore entry, in bytes.
pub const MAX_ENTRY_NAME_LEN: usize = 128;

/// The longest version 1 recovery phrase that is kept, in bytes. A phrase
/// the C++ client generated has at most 107; one typed with extra white
/// space can be longer, and past this bound only its key is kept.
pub const MAX_V1_PHRASE_LEN: usize = 1024;

/// The largest width or height of a window that is remembered, in the unit
/// the shell reports.
pub const MAX_WINDOW_SIDE: u32 = 65_535;

/// The farthest a remembered window position is from the origin, on either
/// axis.
pub const MAX_WINDOW_OFFSET: i32 = 1_000_000;

/// How many saved servers are read from a 1.x database.
pub const MAX_V1_SERVERS: usize = MAX_PARTIES;

/// How many preference rows are read from a 1.x database. The C++ client
/// writes about forty, plus four per user whose volume was changed.
pub const MAX_V1_PREFERENCES: usize = 4096;

/// The longest text read from one column of a 1.x database, in bytes.
pub const MAX_V1_TEXT_LEN: usize = 4096;
