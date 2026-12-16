//! The hash by which a join code names the key of its server
//! (`docs/rust-rewrite/13-profiles-access-and-hardware-keys.md` section
//! 5.5, `docs/rust-rewrite/04-connection-security.md` section 4).
//!
//! ```text
//! key hash = first 16 bytes of SHA-256("parties-join-key-hash-v1" || 0x00 || public key)
//! ```
//!
//! A join code is typed and read aloud, so it carries these 128 bits and
//! not the 256 of the key. A client that holds a code accepts, inside the
//! TLS handshake, exactly a server whose key has this hash, and pins the
//! whole key once the server has admitted it. From then on the hash plays
//! no part: the pin is the key.
//!
//! # What 128 bits are worth
//!
//! To take the place of a party, somebody needs a key of their own with
//! the hash of the party's key: a second preimage, about 2^128 key
//! generations and hashes for one party, and that much divided by the
//! number of parties when any of them will do. Two keys with one hash, a
//! collision, cost about 2^64 and gain nothing: both keys are the
//! attacker's own, and neither is the key of a party somebody else was
//! invited to.
//!
//! # Why it is not the fingerprint
//!
//! [`Fingerprint`](crate::Fingerprint) is `SHA-256(public key)` without a
//! label, in the form the 1.x client showed, and its first 66 bits are the
//! six words people compare. The key hash is a value of its own, with a
//! label of its own, so that neither format is bound to the other: the
//! code can move to another hash without touching what users and servers
//! know as fingerprints, and a value shown in one place is never the
//! value another place expects.

use core::fmt;
use core::str::FromStr;

use base64::Engine as _;
use base64::display::Base64Display;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use sha2::{Digest, Sha256};

use crate::encoding::LengthError;
use crate::keys::{KeyError, PublicKey};

/// Length of a key hash in bytes: 128 bits.
pub const KEY_HASH_LEN: usize = 16;

/// Length of the text form of a key hash: unpadded base64url of 16 bytes.
pub const KEY_HASH_TEXT_LEN: usize = 22;

/// Domain label of the key hash.
pub const KEY_HASH_LABEL: &[u8] = b"parties-join-key-hash-v1";

/// The 128-bit hash by which a join code names its server's key.
///
/// The text form (`Display`, `FromStr`) is unpadded base64url, 22
/// characters: what a join link carries after `h=`.
///
/// ```
/// use parties_identity::{KeyHash, SigningKey};
///
/// let key = SigningKey::from_seed(&[7; 32]).public_key();
/// let hash = KeyHash::of(&key);
/// assert!(hash.matches(&key));
/// assert!(!hash.matches(&SigningKey::from_seed(&[8; 32]).public_key()));
/// assert_eq!(hash.to_string().len(), 22);
/// assert_eq!(hash.to_string().parse::<KeyHash>(), Ok(hash));
/// ```
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct KeyHash([u8; KEY_HASH_LEN]);

impl KeyHash {
    /// The hash of a public key.
    #[must_use]
    pub fn of(key: &PublicKey) -> Self {
        let mut hasher = Sha256::new();
        hasher.update(KEY_HASH_LABEL);
        hasher.update([0]);
        hasher.update(key.as_bytes());
        let digest: [u8; 32] = hasher.finalize().into();
        let mut hash = [0; KEY_HASH_LEN];
        hash.copy_from_slice(&digest[..KEY_HASH_LEN]);
        Self(hash)
    }

    /// Whether `key` is a key with this hash: the check a client makes on
    /// the key a server presents. Both sides of the comparison are public.
    #[must_use]
    pub fn matches(&self, key: &PublicKey) -> bool {
        Self::of(key) == *self
    }

    /// Wraps 16 bytes that are already a key hash: the bytes of a join
    /// code.
    #[must_use]
    pub const fn from_bytes(bytes: [u8; KEY_HASH_LEN]) -> Self {
        Self(bytes)
    }

    /// The 16 bytes of the hash.
    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; KEY_HASH_LEN] {
        &self.0
    }
}

impl fmt::Display for KeyHash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&Base64Display::new(&self.0, &URL_SAFE_NO_PAD), f)
    }
}

impl fmt::Debug for KeyHash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "KeyHash({self})")
    }
}

impl FromStr for KeyHash {
    type Err = KeyError;

    /// Reads the 22-character unpadded base64url form.
    ///
    /// Padding, white space, the standard alphabet (`+`, `/`) and unused
    /// bits that are not zero are all refused, so a hash has one text form.
    fn from_str(text: &str) -> Result<Self, KeyError> {
        if text.len() != KEY_HASH_TEXT_LEN {
            return Err(KeyError::Length(LengthError {
                expected: KEY_HASH_TEXT_LEN,
                found: text.len(),
            }));
        }
        // Room for the decoder's estimate, which rounds up to whole groups.
        let mut buffer = [0u8; KEY_HASH_LEN + 4];
        let written = URL_SAFE_NO_PAD
            .decode_slice(text, &mut buffer)
            .map_err(|_| KeyError::Encoding)?;
        buffer
            .get(..written)
            .and_then(|decoded| <[u8; KEY_HASH_LEN]>::try_from(decoded).ok())
            .map(Self)
            .ok_or(KeyError::Encoding)
    }
}
