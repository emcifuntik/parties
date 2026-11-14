//! What the keystore holds for one identity key.
//!
//! One entry per software key: the Ed25519 seed and, when the key comes from
//! a recovery phrase, what is needed to show that phrase again
//! (`docs/rust-rewrite/04-connection-security.md` section 9: "identity key
//! and recovery entropy"). A key on a hardware key has no entry.
//!
//! # The entry
//!
//! The name is `identity-key.` followed by the public key in its text form
//! ([`entry_name`]). The content:
//!
//! ```text
//! byte 0      format, 1
//! byte 1      recovery: 0 none, 1 version 1 phrase, 2 version 2 phrase
//! bytes 2-33  the Ed25519 seed
//! bytes 34-   version 1: the phrase text, byte for byte as it is hashed
//!             version 2: the entropy of the phrase (16 bytes for twelve words)
//! ```
//!
//! The seed is kept next to the phrase so that signing in does not run the
//! phrase derivation, and so that a key imported without a phrase has the
//! same entry shape. When an entry is read, the phrase is derived once and
//! must give the seed: an [`IdentitySecret`] never holds a phrase that
//! recovers some other key.
//!
//! # Handling
//!
//! [`IdentitySecret`] holds the secret types of `parties-identity`, which
//! wipe themselves when dropped and can be neither printed nor cloned. Its
//! `Debug` shows the fingerprint and the derivation. The encoded entry
//! exists only in a buffer that is wiped when dropped. Wiping is best
//! effort, as it is in `parties-identity`: it covers the values this crate
//! owns, not what the operating system's credential store does with its
//! copy.

use core::fmt;

use parties_identity::phrase::PhraseVersion;
use parties_identity::{PhraseV1, PhraseV2, PublicKey, RecoveryPhrase, SigningKey};
use zeroize::{ZeroizeOnDrop, Zeroizing};

use crate::limits::{MAX_SECRET_LEN, MAX_V1_PHRASE_LEN};

/// The format byte of a keystore entry.
const FORMAT: u8 = 1;

const RECOVERY_NONE: u8 = 0;
const RECOVERY_V1: u8 = 1;
const RECOVERY_V2: u8 = 2;

/// Length of the Ed25519 seed, in bytes.
const SEED_LEN: usize = 32;

/// Format byte, recovery byte and seed.
const HEADER_LEN: usize = 2 + SEED_LEN;

// The longest entry fits a keystore.
const _: () = assert!(HEADER_LEN + MAX_V1_PHRASE_LEN <= MAX_SECRET_LEN);

/// The name of the keystore entry of an identity key. It contains the
/// public key and nothing secret.
#[must_use]
pub fn entry_name(key: &PublicKey) -> String {
    format!("identity-key.{key}")
}

/// Why something was not accepted as the secret of an identity key.
///
/// No variant carries any part of the secret.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum SecretError {
    /// A version 1 phrase longer than [`MAX_V1_PHRASE_LEN`]. Its key can
    /// still be kept without the phrase: [`IdentitySecret::from_key`].
    #[error("the recovery phrase is too long to keep")]
    PhraseTooLong,
    /// The keystore entry is not in a format this version reads.
    #[error("the entry is not an identity secret this version reads")]
    Format,
    /// The recovery phrase in the entry does not give the key in the entry.
    #[error("the recovery phrase of the entry does not give its key")]
    PhraseMismatch,
}

/// The secret half of one identity key: the signing key and, if the key
/// comes from a recovery phrase, the phrase.
///
/// The value wipes itself when dropped. It has no `Clone`, and its `Debug`
/// prints the fingerprint and the derivation only.
pub struct IdentitySecret {
    signing_key: SigningKey,
    recovery: Option<RecoveryPhrase>,
}

impl IdentitySecret {
    /// The secret of the identity a recovery phrase stands for: the key is
    /// derived from the phrase with the phrase's own derivation.
    ///
    /// # Errors
    ///
    /// [`SecretError::PhraseTooLong`] for a version 1 phrase over
    /// [`MAX_V1_PHRASE_LEN`] bytes.
    pub fn from_phrase(phrase: RecoveryPhrase) -> Result<Self, SecretError> {
        if let RecoveryPhrase::V1(text) = &phrase
            && text.expose().len() > MAX_V1_PHRASE_LEN
        {
            return Err(SecretError::PhraseTooLong);
        }
        Ok(Self {
            signing_key: phrase.signing_key(),
            recovery: Some(phrase),
        })
    }

    /// The secret of a key that has no recovery phrase: one imported as a
    /// bare private key.
    #[must_use]
    pub const fn from_key(signing_key: SigningKey) -> Self {
        Self {
            signing_key,
            recovery: None,
        }
    }

    /// The signing key.
    #[must_use]
    pub const fn signing_key(&self) -> &SigningKey {
        &self.signing_key
    }

    /// The recovery phrase, if the key has one.
    #[must_use]
    pub const fn recovery_phrase(&self) -> Option<&RecoveryPhrase> {
        self.recovery.as_ref()
    }

    /// The public key.
    #[must_use]
    pub fn public_key(&self) -> PublicKey {
        self.signing_key.public_key()
    }

    /// Which derivation the recovery phrase uses; `None` without a phrase.
    #[must_use]
    pub fn derivation(&self) -> Option<PhraseVersion> {
        self.recovery.as_ref().map(RecoveryPhrase::version)
    }

    /// Takes the secret apart.
    #[must_use]
    pub fn into_parts(self) -> (SigningKey, Option<RecoveryPhrase>) {
        (self.signing_key, self.recovery)
    }

    /// The content of the keystore entry. The buffer is allocated at its
    /// final size, so no partial copy stays behind, and wiped when dropped.
    pub(crate) fn encode(&self) -> Zeroizing<Vec<u8>> {
        let (kind, recovery): (u8, &[u8]) = match &self.recovery {
            None => (RECOVERY_NONE, &[]),
            Some(RecoveryPhrase::V1(phrase)) => (RECOVERY_V1, phrase.expose().as_bytes()),
            Some(RecoveryPhrase::V2(phrase)) => (RECOVERY_V2, phrase.entropy()),
        };
        let mut entry = Zeroizing::new(Vec::with_capacity(HEADER_LEN + recovery.len()));
        entry.push(FORMAT);
        entry.push(kind);
        entry.extend_from_slice(self.signing_key.to_seed().as_slice());
        entry.extend_from_slice(recovery);
        entry
    }

    /// Reads the content of a keystore entry.
    pub(crate) fn decode(entry: &[u8]) -> Result<Self, SecretError> {
        if entry.len() > MAX_SECRET_LEN {
            return Err(SecretError::Format);
        }
        let (header, recovery) = entry
            .split_at_checked(HEADER_LEN)
            .ok_or(SecretError::Format)?;
        let [format, kind, seed @ ..] = header else {
            return Err(SecretError::Format);
        };
        if *format != FORMAT {
            return Err(SecretError::Format);
        }
        let seed: &[u8; SEED_LEN] = seed.try_into().map_err(|_| SecretError::Format)?;
        let signing_key = SigningKey::from_seed(seed);

        let phrase: Option<RecoveryPhrase> = match *kind {
            RECOVERY_NONE if recovery.is_empty() => None,
            RECOVERY_V1 if recovery.len() <= MAX_V1_PHRASE_LEN => {
                let text = core::str::from_utf8(recovery).map_err(|_| SecretError::Format)?;
                Some(
                    PhraseV1::parse(text)
                        .map_err(|_| SecretError::Format)?
                        .into(),
                )
            }
            RECOVERY_V2 => Some(
                PhraseV2::from_entropy(recovery)
                    .map_err(|_| SecretError::Format)?
                    .into(),
            ),
            _ => return Err(SecretError::Format),
        };
        if let Some(phrase) = &phrase
            && phrase.signing_key().public_key() != signing_key.public_key()
        {
            return Err(SecretError::PhraseMismatch);
        }
        Ok(Self {
            signing_key,
            recovery: phrase,
        })
    }
}

/// Both parts wipe themselves when dropped.
impl ZeroizeOnDrop for IdentitySecret {}

impl fmt::Debug for IdentitySecret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("IdentitySecret")
            .field("fingerprint", &self.signing_key.fingerprint())
            .field("derivation", &self.derivation())
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const V1_PHRASE: &str = "abandon abandon abandon abandon abandon abandon \
                             abandon abandon abandon abandon abandon about";

    fn v1() -> IdentitySecret {
        IdentitySecret::from_phrase(PhraseV1::parse(V1_PHRASE).unwrap().into()).unwrap()
    }

    fn v2() -> IdentitySecret {
        IdentitySecret::from_phrase(PhraseV2::from_entropy(&[0x5a; 16]).unwrap().into()).unwrap()
    }

    fn key_only() -> IdentitySecret {
        IdentitySecret::from_key(SigningKey::from_seed(&[7; 32]))
    }

    #[test]
    fn an_entry_reads_back_as_the_same_secret() {
        for secret in [v1(), v2(), key_only()] {
            let entry = secret.encode();
            assert!(entry.len() <= MAX_SECRET_LEN);
            let read = IdentitySecret::decode(&entry).expect("an entry this crate wrote");
            assert_eq!(read.public_key(), secret.public_key());
            assert_eq!(read.derivation(), secret.derivation());
            assert_eq!(
                read.signing_key().to_seed().as_slice(),
                secret.signing_key().to_seed().as_slice()
            );
            let phrase = |secret: &IdentitySecret| {
                secret
                    .recovery_phrase()
                    .map(|phrase| phrase.expose().as_str().to_owned())
            };
            assert_eq!(phrase(&read), phrase(&secret));
        }
    }

    #[test]
    fn the_entry_has_the_documented_layout() {
        let secret = v1();
        let entry = secret.encode();
        assert_eq!(entry[0], 1);
        assert_eq!(entry[1], 1);
        assert_eq!(&entry[2..34], secret.signing_key().to_seed().as_slice());
        assert_eq!(&entry[34..], V1_PHRASE.as_bytes());

        let entry = v2().encode();
        assert_eq!(&entry[..2], [1, 2]);
        assert_eq!(&entry[34..], [0x5a; 16]);

        let entry = key_only().encode();
        assert_eq!(&entry[..2], [1, 0]);
        assert_eq!(&entry[2..], [7; 32]);
    }

    #[test]
    fn a_version_1_phrase_keeps_its_white_space() {
        // The C++ client hashes the text as typed, so the entry keeps it.
        let typed = V1_PHRASE.replacen(' ', "  ", 1);
        let secret = IdentitySecret::from_phrase(PhraseV1::parse(&typed).unwrap().into()).unwrap();
        assert_ne!(secret.public_key(), v1().public_key());
        let read = IdentitySecret::decode(&secret.encode()).unwrap();
        assert_eq!(read.public_key(), secret.public_key());
        assert_eq!(
            read.recovery_phrase().unwrap().expose().as_str(),
            typed.as_str()
        );
    }

    #[test]
    fn a_phrase_that_is_too_long_is_refused_and_its_key_can_be_kept() {
        let long = V1_PHRASE.replacen(' ', &" ".repeat(MAX_V1_PHRASE_LEN), 1);
        let phrase = PhraseV1::parse(&long).unwrap();
        let key = phrase.signing_key();
        assert_eq!(
            IdentitySecret::from_phrase(phrase.into()).err(),
            Some(SecretError::PhraseTooLong)
        );
        let secret = IdentitySecret::from_key(key);
        assert_eq!(secret.derivation(), None);
        assert_eq!(secret.encode().len(), HEADER_LEN);
    }

    #[test]
    fn what_is_not_an_entry_is_refused_without_a_panic() {
        let good = v2().encode();
        let refuse = |entry: &[u8]| IdentitySecret::decode(entry).err();

        assert_eq!(refuse(&[]), Some(SecretError::Format));
        assert_eq!(refuse(&good[..HEADER_LEN - 1]), Some(SecretError::Format));
        // An unknown format and an unknown kind of recovery.
        let mut entry = good.to_vec();
        entry[0] = 2;
        assert_eq!(refuse(&entry), Some(SecretError::Format));
        let mut entry = good.to_vec();
        entry[1] = 3;
        assert_eq!(refuse(&entry), Some(SecretError::Format));
        // Entropy of a length no phrase has.
        assert_eq!(refuse(&good[..good.len() - 1]), Some(SecretError::Format));
        // A key-only entry with something after the seed.
        let mut entry = key_only().encode().to_vec();
        entry.push(0);
        assert_eq!(refuse(&entry), Some(SecretError::Format));
        // A version 1 phrase that is not text, and one that is not a phrase.
        let mut entry = v1().encode().to_vec();
        entry[40] = 0xff;
        assert_eq!(refuse(&entry), Some(SecretError::Format));
        let mut entry = v1().encode().to_vec();
        entry.truncate(60);
        assert_eq!(refuse(&entry), Some(SecretError::Format));
        // Longer than any entry.
        assert_eq!(
            refuse(&vec![1; MAX_SECRET_LEN + 1]),
            Some(SecretError::Format)
        );
    }

    #[test]
    fn a_phrase_that_gives_another_key_is_refused() {
        // The seed of one identity with the phrase of another.
        let mut entry = v2().encode().to_vec();
        entry[2..34].copy_from_slice(&[7; 32]);
        assert_eq!(
            IdentitySecret::decode(&entry).err(),
            Some(SecretError::PhraseMismatch)
        );
    }

    #[test]
    fn debug_shows_the_fingerprint_and_nothing_secret() {
        let secret = v1();
        let printed = format!("{secret:?}");
        assert!(printed.contains(&secret.public_key().fingerprint().to_string()));
        assert!(printed.contains("V1"));
        assert!(!printed.contains("abandon"));
        assert!(!printed.contains("about"));
    }
}
