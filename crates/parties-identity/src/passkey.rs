//! The identity key kept in a passkey or behind a hardware key
//! (`docs/rust-rewrite/13-profiles-access-and-hardware-keys.md` sections 6.7
//! and 7.2).
//!
//! A passkey cannot hold an arbitrary key, but through the PRF extension of
//! WebAuthn (CTAP `hmac-secret`) it returns 32 secret bytes that depend only
//! on the credential and on an input the application chooses. Those bytes
//! become the recovery entropy of an ordinary version 2 identity:
//!
//! ```text
//! salt     = SHA-256("WebAuthn PRF" || 0x00 || "parties/passkey/prf-input/v1")
//! prf      = HMAC-SHA256(the credential's secret, salt)    -- in the authenticator
//! entropy  = HKDF-SHA256(salt = none, ikm = prf,
//!                        info = "parties/passkey/identity/v1", 16 bytes)
//! identity = the version 2 derivation over the phrase of that entropy
//! ```
//!
//! So the same credential gives the same phrase, the same key and the same
//! fingerprint on every device, the phrase can still be written down, and a
//! server sees nothing special. A hardware key (a FIDO2 security key) is
//! asked the same way and gives its identity by the same derivation: what
//! differs is where the client keeps the result, which is the platform's
//! and the store's business, not this module's.
//!
//! The first line is what WebAuthn itself defines for a PRF input, and what
//! the system interfaces compute when they are given the input
//! ([`PRF_INPUT`]): Windows (`webauthn.dll`), AuthenticationServices on
//! Apple systems, a browser. A platform that speaks CTAP to a security key
//! itself sends [`hmac_secret_salt`]. Either way the authenticator sees the
//! same 32 bytes, which is what makes one credential one identity on every
//! system.
//!
//! This module holds what must be the same everywhere: the relying-party id,
//! the PRF input, and the way from the PRF output to the key. Creating the
//! credential and asking it for an assertion are the platform's part and are
//! not in this crate.

use hmac::{Hmac, KeyInit, Mac};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::fingerprint::Fingerprint;
use crate::kdf::hkdf_sha256;
use crate::keys::SigningKey;
use crate::phrase::{PhraseV2, RECOVERY_ENTROPY_LEN};

/// The relying-party id every credential of Parties is made for and asked
/// by: passkeys and hardware keys alike.
///
/// An authenticator keeps a credential under this id and answers no other,
/// so the value is part of every identity kept this way: a client with
/// another id finds none of them. It is provisional until the product has
/// a domain (question Q9 of `docs/rust-rewrite/12-decisions.md`): Apple's
/// systems accept only a domain the application is associated with, and
/// `.internal` is reserved for names that are nobody's.
pub const RELYING_PARTY_ID: &str = "parties.internal";

/// The name of the relying party, as the system's dialogs and a passkey
/// manager show it.
pub const RELYING_PARTY_NAME: &str = "Parties";

/// The input of the PRF evaluation: the same for every credential, so that
/// a credential gives one identity.
pub const PRF_INPUT: &[u8] = b"parties/passkey/prf-input/v1";

/// What WebAuthn puts before a PRF input when it makes the salt of
/// `hmac-secret` from it, followed by one zero byte.
pub const WEBAUTHN_PRF_LABEL: &[u8] = b"WebAuthn PRF";

/// HKDF `info` of the passkey derivation.
pub const PASSKEY_INFO: &[u8] = b"parties/passkey/identity/v1";

/// Length of the PRF output a passkey returns, in bytes.
pub const PRF_OUTPUT_LEN: usize = 32;

/// Length of the salt of `hmac-secret`, in bytes.
pub const HMAC_SECRET_SALT_LEN: usize = 32;

/// Length of the user handle of a new credential, in bytes.
pub const USER_HANDLE_LEN: usize = 16;

/// The salt of CTAP `hmac-secret` that [`PRF_INPUT`] stands for:
/// `SHA-256("WebAuthn PRF" || 0x00 || PRF_INPUT)`, as the PRF extension of
/// WebAuthn defines it.
///
/// The system interfaces compute this themselves from the input. It is for
/// a platform that sends `hmac-secret` to a security key itself, and for
/// the tests that pin the value.
///
/// ```
/// use parties_identity::passkey;
///
/// assert_eq!(passkey::hmac_secret_salt().len(), 32);
/// ```
#[must_use]
pub fn hmac_secret_salt() -> [u8; HMAC_SECRET_SALT_LEN] {
    let mut hash = Sha256::new();
    hash.update(WEBAUTHN_PRF_LABEL);
    hash.update([0u8]);
    hash.update(PRF_INPUT);
    hash.finalize().into()
}

/// The 32 bytes an authenticator answered for [`PRF_INPUT`]: the secret
/// the identity key is derived from. Wiped when dropped; `Debug` shows
/// nothing of it.
pub struct PrfOutput(Zeroizing<[u8; PRF_OUTPUT_LEN]>);

impl PrfOutput {
    /// Takes the bytes an authenticator returned.
    #[must_use]
    pub fn new(bytes: [u8; PRF_OUTPUT_LEN]) -> Self {
        Self(Zeroizing::new(bytes))
    }

    /// Takes the bytes an authenticator returned, when they are as many
    /// as a PRF output has: `None` for any other length.
    #[must_use]
    pub fn from_slice(bytes: &[u8]) -> Option<Self> {
        let mut output = Zeroizing::new([0u8; PRF_OUTPUT_LEN]);
        if bytes.len() != PRF_OUTPUT_LEN {
            return None;
        }
        output.copy_from_slice(bytes);
        Some(Self(output))
    }

    /// The bytes, for [`unlock`] and [`recovery_phrase`].
    #[must_use]
    pub fn expose(&self) -> &[u8; PRF_OUTPUT_LEN] {
        &self.0
    }
}

impl core::fmt::Debug for PrfOutput {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("PrfOutput(..)")
    }
}

/// What an authenticator answers for [`PRF_INPUT`]:
/// `HMAC-SHA256(credential_secret, hmac_secret_salt())`, where
/// `credential_secret` is the secret it keeps with the credential (CTAP
/// calls it `CredRandom`).
///
/// A real authenticator computes this inside itself and the client never
/// sees the secret. This is for a test double that has to behave like one,
/// and for the vectors.
#[must_use]
pub fn prf_output(credential_secret: &[u8; 32]) -> PrfOutput {
    let mut mac = <Hmac<Sha256> as KeyInit>::new_from_slice(credential_secret)
        .expect("HMAC takes a key of any length");
    mac.update(&hmac_secret_salt());
    PrfOutput::new(mac.finalize().into_bytes().into())
}

/// A user handle for a new credential: random, so that it says nothing
/// about the user and a second credential does not replace the first.
#[cfg(feature = "os-rng")]
#[must_use]
pub fn new_user_handle() -> [u8; USER_HANDLE_LEN] {
    let mut handle = [0u8; USER_HANDLE_LEN];
    crate::fill_random(&mut handle);
    handle
}

/// The bytes of the challenge of one request to an authenticator.
pub const CHALLENGE_LEN: usize = 32;

/// A new challenge for one request to an authenticator. Nothing verifies
/// the signature an authenticator makes over it, since the key comes from
/// the PRF and not from the signature; it is random all the same, as the
/// protocol wants.
#[cfg(feature = "os-rng")]
#[must_use]
pub fn new_challenge() -> [u8; CHALLENGE_LEN] {
    let mut challenge = [0u8; CHALLENGE_LEN];
    crate::fill_random(&mut challenge);
    challenge
}

/// The passkey gave a different identity than the one on record.
///
/// The client keeps the expected fingerprint next to its passkey record and
/// refuses the derived key instead of silently becoming someone else
/// (section 7.3 of the document).
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("the passkey gives identity {found}, not the expected {expected}")]
pub struct PasskeyMismatch {
    /// The fingerprint stored with the passkey record.
    pub expected: Fingerprint,
    /// The fingerprint the PRF output leads to.
    pub found: Fingerprint,
}

/// The recovery phrase of the identity a passkey holds.
///
/// `prf_output` is what the passkey returned for the fixed PRF input. It is
/// a secret; the caller wipes its copy.
///
/// ```
/// use parties_identity::passkey;
///
/// let phrase = passkey::recovery_phrase(&[0x42; 32]);
/// assert_eq!(phrase.word_count(), 12);
/// ```
#[must_use]
pub fn recovery_phrase(prf_output: &[u8; PRF_OUTPUT_LEN]) -> PhraseV2 {
    let entropy = hkdf_sha256::<RECOVERY_ENTROPY_LEN>(prf_output, PASSKEY_INFO);
    PhraseV2::from_recovery_entropy(&entropy)
}

/// Derives the identity a passkey holds: its recovery phrase and its key.
///
/// With `expected`, the fingerprint stored when the passkey was created,
/// the result is refused unless it is that identity. Pass `None` only when
/// the passkey is new or is being restored on a device with no record.
///
/// # Errors
///
/// [`PasskeyMismatch`] if the derived fingerprint is not the expected one.
pub fn unlock(
    prf_output: &[u8; PRF_OUTPUT_LEN],
    expected: Option<&Fingerprint>,
) -> Result<(PhraseV2, SigningKey), PasskeyMismatch> {
    let phrase = recovery_phrase(prf_output);
    let signing_key = phrase.signing_key();
    let found = signing_key.fingerprint();
    match expected {
        Some(expected) if *expected != found => Err(PasskeyMismatch {
            expected: *expected,
            found,
        }),
        _ => Ok((phrase, signing_key)),
    }
}
