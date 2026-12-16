//! Recovery phrases and the derivation of the identity key from them
//! (`docs/rust-rewrite/04-connection-security.md` section 5.2).
//!
//! | Version | Type | Derivation |
//! |---|---|---|
//! | v2 | [`PhraseV2`] | BIP-39 mnemonic with checksum, then PBKDF2-HMAC-SHA512, then HKDF-SHA256 |
//!
//! The phrases of the 1.x client are not read: 2.0 carries nothing over
//! from 1.x (decision D-37). The derivation keeps its name "v2", which is
//! in its HKDF label and in what the client stores.
//!
//! # The derivation
//!
//! ```text
//! entropy   16 bytes from the random-number generator (12 words)
//! mnemonic  BIP-39, English list, checksum = first bits of SHA-256(entropy)
//! seed      PBKDF2-HMAC-SHA512(password = mnemonic, salt = "mnemonic",
//!                              2048 rounds, 64 bytes)      -- BIP-39, no passphrase
//! key seed  HKDF-SHA256(salt = none, ikm = seed,
//!                       info = "parties/phrase/identity/v2", 32 bytes)
//! ```
//!
//! The mnemonic is the words in lowercase joined by single spaces. New
//! phrases always have twelve words ([`RECOVERY_ENTROPY_LEN`]); the other
//! BIP-39 lengths (15, 18, 21 and 24 words) are accepted when a phrase is
//! read, so the published BIP-39 test vectors apply unchanged.
//!
//! Parties does not use a BIP-39 passphrase: the salt is the plain string
//! `mnemonic`. [`PhraseV2::bip39_seed`] still takes one, because the
//! published vectors are made with the passphrase `TREZOR`.
//!
//! # Secrets
//!
//! Phrases, entropy and the intermediate seeds are wiped when dropped, and
//! the phrase types can be neither printed nor cloned. Errors name the
//! position of a wrong word, never the word.

use sha2::{Digest, Sha256, Sha512};
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

use crate::kdf::hkdf_sha256;
use crate::keys::{SEED_LEN, SigningKey};
use crate::wordlist;

/// Entropy of a new recovery phrase, in bytes: 128 bits, twelve words.
///
/// It is also the length the passkey derivation produces
/// ([`crate::passkey`]).
pub const RECOVERY_ENTROPY_LEN: usize = 16;

/// HKDF `info` of the version 2 derivation.
pub const PHRASE_V2_INFO: &[u8] = b"parties/phrase/identity/v2";

/// PBKDF2 rounds of the BIP-39 seed.
pub const BIP39_ROUNDS: u32 = 2048;

/// Length of the BIP-39 seed in bytes.
pub const BIP39_SEED_LEN: usize = 64;

/// Largest BIP-39 entropy, in bytes (24 words).
const MAX_ENTROPY_LEN: usize = 32;

/// Largest BIP-39 word count.
const MAX_WORD_COUNT: usize = 24;

/// Longest phrase text: 24 words of at most 8 letters, 23 spaces.
const MAX_PHRASE_TEXT_LEN: usize = MAX_WORD_COUNT * 8 + (MAX_WORD_COUNT - 1);

/// Which derivation turns a recovery phrase into the identity key.
///
/// The client stores this next to an identity, so that a later derivation
/// can be told from this one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PhraseVersion {
    /// BIP-39, PBKDF2 and HKDF ([`PhraseV2`]).
    V2,
}

impl PhraseVersion {
    /// The version as a number, for storage: 2.
    #[must_use]
    pub const fn number(self) -> u8 {
        match self {
            Self::V2 => 2,
        }
    }

    /// The version with the given number.
    #[must_use]
    pub const fn from_number(number: u8) -> Option<Self> {
        match number {
            2 => Some(Self::V2),
            _ => None,
        }
    }
}

/// Why a text or entropy was not accepted as a recovery phrase.
///
/// No variant carries any part of the phrase.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum PhraseError {
    /// Not 12, 15, 18, 21 or 24 words.
    #[error("a recovery phrase cannot have {found} words")]
    WordCount {
        /// How many words were given.
        found: usize,
    },
    /// A word is not in the list.
    #[error("word {position} of the recovery phrase is not in the word list")]
    UnknownWord {
        /// Position of the word, counted from 1.
        position: usize,
    },
    /// The words do not carry a valid BIP-39 checksum.
    #[error("the recovery phrase has a wrong checksum")]
    Checksum,
    /// Entropy must be 16, 20, 24, 28 or 32 bytes.
    #[error("recovery entropy cannot have {found} bytes")]
    EntropyLength {
        /// How many bytes were given.
        found: usize,
    },
}

/// Appends the words with the given indices, joined by single spaces.
fn push_words(text: &mut String, indices: &[u16]) {
    for (position, &index) in indices.iter().enumerate() {
        if position > 0 {
            text.push(' ');
        }
        // Every index comes from the list or from an 11-bit mask.
        text.push_str(wordlist::word(index).unwrap_or_default());
    }
}

/// An empty string that never reallocates while a phrase is written to it,
/// so no stale copy of the phrase stays behind on the heap.
fn phrase_buffer() -> Zeroizing<String> {
    Zeroizing::new(String::with_capacity(MAX_PHRASE_TEXT_LEN))
}

/// A version 2 recovery phrase: a BIP-39 mnemonic of the English list.
///
/// The value holds the entropy; the words are computed from it on demand.
///
/// ```
/// use parties_identity::PhraseV2;
///
/// let phrase = PhraseV2::from_entropy(&[0x7f; 16])?;
/// assert_eq!(
///     phrase.expose().as_str(),
///     "legal winner thank year wave sausage worth useful legal winner thank yellow",
/// );
///
/// // Reading is forgiving about case and spacing, strict about the checksum.
/// let typed = "Legal winner  thank year\twave sausage worth useful legal winner thank yellow\n";
/// let again = PhraseV2::parse(typed)?;
/// assert_eq!(again.entropy(), phrase.entropy());
/// assert_eq!(
///     again.signing_key().public_key(),
///     phrase.signing_key().public_key(),
/// );
/// # Ok::<(), parties_identity::PhraseError>(())
/// ```
pub struct PhraseV2 {
    /// The first `entropy_len` bytes are the entropy; the rest is zero.
    entropy: Zeroizing<[u8; MAX_ENTROPY_LEN]>,
    entropy_len: usize,
}

impl PhraseV2 {
    /// Makes the phrase of the given entropy.
    ///
    /// New identities use [`RECOVERY_ENTROPY_LEN`] bytes from a
    /// cryptographic random-number generator. The caller owns the entropy
    /// and should wipe its copy.
    ///
    /// # Errors
    ///
    /// [`PhraseError::EntropyLength`] unless the entropy has 16, 20, 24, 28
    /// or 32 bytes.
    pub fn from_entropy(entropy: &[u8]) -> Result<Self, PhraseError> {
        if !matches!(entropy.len(), 16 | 20 | 24 | 28 | 32) {
            return Err(PhraseError::EntropyLength {
                found: entropy.len(),
            });
        }
        let mut stored = Zeroizing::new([0u8; MAX_ENTROPY_LEN]);
        stored[..entropy.len()].copy_from_slice(entropy);
        Ok(Self {
            entropy: stored,
            entropy_len: entropy.len(),
        })
    }

    /// Generates a new twelve-word phrase from the operating system's
    /// random-number generator.
    ///
    /// # Panics
    ///
    /// If the operating system cannot provide random bytes
    /// (`docs/rust-rewrite/04-connection-security.md`, finding F21).
    #[cfg(feature = "os-rng")]
    #[must_use]
    pub fn generate() -> Self {
        let mut entropy = Zeroizing::new([0u8; RECOVERY_ENTROPY_LEN]);
        crate::fill_random(entropy.as_mut_slice());
        Self::from_recovery_entropy(&entropy)
    }

    /// The twelve-word phrase of entropy of the standard length.
    pub(crate) fn from_recovery_entropy(entropy: &[u8; RECOVERY_ENTROPY_LEN]) -> Self {
        let mut stored = Zeroizing::new([0u8; MAX_ENTROPY_LEN]);
        stored[..RECOVERY_ENTROPY_LEN].copy_from_slice(entropy);
        Self {
            entropy: stored,
            entropy_len: RECOVERY_ENTROPY_LEN,
        }
    }

    /// Reads a phrase a person typed.
    ///
    /// Words may be separated by any white space and written in any case;
    /// the BIP-39 checksum must be right.
    ///
    /// # Errors
    ///
    /// [`PhraseError::UnknownWord`], [`PhraseError::WordCount`] or
    /// [`PhraseError::Checksum`].
    pub fn parse(text: &str) -> Result<Self, PhraseError> {
        let words = Words::read(text)?;
        Self::from_words(&words).ok_or(PhraseError::Checksum)
    }

    /// The phrase of these words, if their checksum is right.
    fn from_words(words: &Words) -> Option<Self> {
        // 11 bits per word, most significant first, packed into bytes. A
        // last partial byte is padded with zero bits, so the checksum bits
        // always start at the top of the byte after the entropy.
        let mut packed = Zeroizing::new([0u8; MAX_ENTROPY_LEN + 1]);
        let mut written = 0usize;
        let mut window = 0u32;
        let mut bits = 0u32;
        for &index in words.indices() {
            window = (window << 11) | u32::from(index);
            bits += 11;
            while bits >= 8 {
                bits -= 8;
                packed[written] = (window >> bits) as u8;
                written += 1;
                window &= (1 << bits) - 1;
            }
        }
        if bits > 0 {
            packed[written] = (window << (8 - bits)) as u8;
        }
        window.zeroize();

        let entropy_len = words.len() / 3 * 4;
        let checksum_bits = entropy_len / 4;
        let digest = Sha256::digest(&packed[..entropy_len]);
        let shift = 8 - checksum_bits;
        if packed[entropy_len] >> shift != digest[0] >> shift {
            return None;
        }
        let mut entropy = Zeroizing::new([0u8; MAX_ENTROPY_LEN]);
        entropy[..entropy_len].copy_from_slice(&packed[..entropy_len]);
        Some(Self {
            entropy,
            entropy_len,
        })
    }

    /// The entropy the phrase encodes: 16 bytes for a phrase made by this
    /// crate. This reveals the secret; it is what the OS keystore holds.
    #[must_use]
    pub fn entropy(&self) -> &[u8] {
        &self.entropy[..self.entropy_len]
    }

    /// Number of words: 12 for a phrase made by this crate.
    #[must_use]
    pub const fn word_count(&self) -> usize {
        self.entropy_len / 4 * 3
    }

    /// The word indices: entropy followed by the checksum, 11 bits a word.
    fn words(&self) -> Words {
        let entropy = self.entropy();
        let checksum = Sha256::digest(entropy)[0];
        let mut words = Words::empty();
        let mut window = 0u32;
        let mut bits = 0u32;
        for &byte in entropy.iter().chain(core::iter::once(&checksum)) {
            window = (window << 8) | u32::from(byte);
            bits += 8;
            while bits >= 11 {
                bits -= 11;
                // An 11-bit value; entropy plus one checksum byte never
                // yields more words than the phrase has.
                words.push(((window >> bits) & 0x7FF) as u16);
                window &= (1 << bits) - 1;
            }
        }
        window.zeroize();
        words
    }

    /// The phrase: the words in lowercase, joined by single spaces. This
    /// reveals the secret; the copy is wiped when dropped.
    #[must_use]
    pub fn expose(&self) -> Zeroizing<String> {
        let mut text = phrase_buffer();
        push_words(&mut text, self.words().indices());
        text
    }

    /// The BIP-39 seed: `PBKDF2-HMAC-SHA512(phrase, "mnemonic" || passphrase,
    /// 2048 rounds, 64 bytes)`.
    ///
    /// Parties derives identities with the empty passphrase
    /// ([`PhraseV2::signing_key`]). The parameter exists so that the
    /// published BIP-39 vectors, which use `TREZOR`, can be checked. The
    /// passphrase is used as given: BIP-39 asks for NFKD normalisation, which
    /// is the caller's job for anything that is not ASCII.
    #[must_use]
    pub fn bip39_seed(&self, passphrase: &str) -> Zeroizing<[u8; BIP39_SEED_LEN]> {
        const SALT_PREFIX: &[u8] = b"mnemonic";

        let phrase = self.expose();
        let mut salt = Zeroizing::new(Vec::with_capacity(SALT_PREFIX.len() + passphrase.len()));
        salt.extend_from_slice(SALT_PREFIX);
        salt.extend_from_slice(passphrase.as_bytes());
        let mut seed = Zeroizing::new([0u8; BIP39_SEED_LEN]);
        pbkdf2::pbkdf2_hmac::<Sha512>(phrase.as_bytes(), &salt, BIP39_ROUNDS, seed.as_mut_slice());
        seed
    }

    /// Derives the identity key: `HKDF-SHA256` over the BIP-39 seed (empty
    /// passphrase) with the label [`PHRASE_V2_INFO`] gives the Ed25519 seed.
    #[must_use]
    pub fn signing_key(&self) -> SigningKey {
        let seed = self.bip39_seed("");
        let key_seed = hkdf_sha256::<SEED_LEN>(seed.as_slice(), PHRASE_V2_INFO);
        SigningKey::from_seed(&key_seed)
    }
}

/// The entropy is wiped when the phrase is dropped.
impl ZeroizeOnDrop for PhraseV2 {}

/// Up to 24 word indices of a phrase being read or written. Wiped on drop.
struct Words {
    indices: Zeroizing<[u16; MAX_WORD_COUNT]>,
    len: usize,
}

impl Words {
    fn empty() -> Self {
        Self {
            indices: Zeroizing::new([0u16; MAX_WORD_COUNT]),
            len: 0,
        }
    }

    /// Adds a word. A 25th word is dropped; no caller produces one.
    fn push(&mut self, index: u16) {
        if let Some(slot) = self.indices.get_mut(self.len) {
            *slot = index;
            self.len += 1;
        }
    }

    const fn len(&self) -> usize {
        self.len
    }

    fn indices(&self) -> &[u16] {
        &self.indices[..self.len]
    }

    /// Reads the words of a typed phrase: split at any white space, compared
    /// without regard to ASCII case. The count must be one BIP-39 allows.
    fn read(text: &str) -> Result<Self, PhraseError> {
        let mut words = Self::empty();
        let mut found = 0usize;
        for word in text.split_whitespace() {
            found += 1;
            let index =
                wordlist::index_of(word).ok_or(PhraseError::UnknownWord { position: found })?;
            words.push(index);
        }
        if matches!(found, 12 | 15 | 18 | 21 | 24) {
            Ok(words)
        } else {
            Err(PhraseError::WordCount { found })
        }
    }
}
