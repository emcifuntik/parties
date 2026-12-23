//! The release key: the pair a manifest is signed with.
//!
//! The public half is compiled into the client. The secret half is a secret of
//! the release workflow, with a copy that whoever makes releases keeps offline.

use ed25519_dalek::{SigningKey, VerifyingKey};
use zeroize::Zeroizing;

use crate::hex;

/// The public half of the release key: whose manifests a build takes.
#[derive(Clone, PartialEq, Eq)]
pub struct ReleaseKey(pub(crate) VerifyingKey);

impl core::fmt::Debug for ReleaseKey {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "ReleaseKey({self})")
    }
}

/// The key as 64 hexadecimal digits, as a build is given it.
impl core::fmt::Display for ReleaseKey {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(&hex::encode(self.0.as_bytes()))
    }
}

impl ReleaseKey {
    /// Reads the 64 hexadecimal digits of a public key. A key a signature
    /// can be made up for (one of small order) is none.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        VerifyingKey::from_bytes(&hex::decode(text)?)
            .ok()
            .filter(|key| !key.is_weak())
            .map(Self)
    }
}

/// The first line of the file that holds a release key.
const SECRET_MAGIC: &str = "PARTIES-RELEASE-KEY 1";

/// The secret half of the release key. It is never printed: `Debug` shows
/// the public half.
pub struct ReleaseSecret(pub(crate) SigningKey);

impl core::fmt::Debug for ReleaseSecret {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "ReleaseSecret(of {})", self.public())
    }
}

impl ReleaseSecret {
    /// A new key from the random-number generator of the system.
    ///
    /// # Errors
    ///
    /// What the generator reports.
    #[cfg(not(target_family = "wasm"))]
    pub fn generate() -> Result<Self, getrandom::Error> {
        let mut seed = Zeroizing::new([0_u8; 32]);
        getrandom::fill(&mut *seed)?;
        Ok(Self(SigningKey::from_bytes(&seed)))
    }

    /// The public half.
    #[must_use]
    pub fn public(&self) -> ReleaseKey {
        ReleaseKey(self.0.verifying_key())
    }

    /// The text of the file that holds the key.
    #[must_use]
    pub fn to_file(&self) -> Zeroizing<String> {
        let seed = Zeroizing::new(self.0.to_bytes());
        let digits = Zeroizing::new(hex::encode(&*seed));
        Zeroizing::new(format!("{SECRET_MAGIC}\n{}\n", *digits))
    }

    /// Reads the text of such a file.
    #[must_use]
    pub fn from_file(text: &str) -> Option<Self> {
        let mut lines = text.lines();
        if lines.next()? != SECRET_MAGIC {
            return None;
        }
        let seed = Zeroizing::new(hex::decode(lines.next()?)?);
        lines
            .next()
            .is_none()
            .then(|| Self(SigningKey::from_bytes(&seed)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_read_back_and_the_secret_is_not_printed() {
        let secret = ReleaseSecret(SigningKey::from_bytes(&[9; 32]));
        let file = secret.to_file();
        let again = ReleaseSecret::from_file(&file).expect("read");
        assert_eq!(again.public(), secret.public());
        let digits = "09".repeat(32);
        assert!(file.contains(&digits));
        assert!(!format!("{secret:?}").contains(&digits));
        assert_eq!(
            ReleaseKey::parse(&secret.public().to_string()),
            Some(secret.public())
        );
        assert!(ReleaseSecret::from_file("").is_none());
        assert!(ReleaseSecret::from_file(&digits).is_none());
        assert!(ReleaseSecret::from_file(&format!("{SECRET_MAGIC}\n{digits}\nmore\n")).is_none());
        let (one, two) = (ReleaseSecret::generate(), ReleaseSecret::generate());
        assert_ne!(one.expect("a key").public(), two.expect("a key").public());
    }

    #[test]
    fn a_key_everybody_can_sign_for_is_none() {
        // The neutral element: the public key of small order.
        let mut neutral = [0_u8; 32];
        neutral[0] = 1;
        assert_eq!(ReleaseKey::parse(&hex::encode(&neutral)), None);
        assert_eq!(ReleaseKey::parse(&"0".repeat(64)), None);
        assert_eq!(ReleaseKey::parse(""), None);
        assert_eq!(ReleaseKey::parse(&"f".repeat(63)), None);
    }
}
