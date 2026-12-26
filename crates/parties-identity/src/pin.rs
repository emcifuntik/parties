//! The PIN of a security key, for the time a client holds it.
//!
//! On a system without a dialog of its own for security keys the client
//! asks for the PIN and passes it to the key, which is the only one that
//! checks it. Nothing derives anything from it and nothing stores it.

use core::fmt;
use core::ops::RangeInclusive;

use zeroize::Zeroizing;

/// What the least length of a PIN can be, in characters: four (CTAP 2), or
/// more where a key asks for more, up to the longest PIN there is.
pub const LEAST_PIN_LENGTHS: RangeInclusive<u32> = 4..=63;

/// The longest PIN a security key takes, in bytes of UTF-8 (CTAP 2).
pub const MAX_PIN_BYTES: usize = 63;

/// A PIN somebody typed. It is wiped when dropped, a copy of it too, and
/// `Debug` shows nothing of it, not even its length.
///
/// ```
/// use parties_identity::pin::Pin;
///
/// let pin = Pin::new("482913".to_owned());
/// assert_eq!(pin.expose(), "482913");
/// assert_eq!(format!("{pin:?}"), "Pin(..)");
/// ```
#[derive(Clone, PartialEq, Eq)]
pub struct Pin(Zeroizing<String>);

impl Pin {
    /// Takes what was typed. The text is moved, not copied: the bytes it
    /// had are the ones that are wiped.
    #[must_use]
    pub fn new(typed: String) -> Self {
        Self(Zeroizing::new(typed))
    }

    /// The PIN, for the key.
    #[must_use]
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Pin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Pin(..)")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pin_says_nothing_of_itself() {
        let pin = Pin::new("sorrel-482913".to_owned());
        for said in [format!("{pin:?}"), format!("{:#?}", Some(pin.clone()))] {
            assert!(!said.contains("sorrel") && !said.contains("13"), "{said}");
        }
        assert_eq!(pin.clone(), pin);
        assert_ne!(pin, Pin::new("sorrel-482914".to_owned()));
        assert_eq!(pin.expose(), "sorrel-482913");
    }
}
