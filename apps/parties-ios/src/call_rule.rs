//! Whether the client tells iOS of the voice room as of a call.
//!
//! Apple lets no application use CallKit in mainland China. The client goes by
//! the region the user set the phone to, which is what an application can read.
//! That this is what Apple goes by is an assumption
//! (`docs/architecture/18-ios-client.md` section 7).

/// Mainland China, as ISO 3166 calls it. Hong Kong, Macao and Taiwan have
/// codes of their own.
const MAINLAND_CHINA: &str = "CN";

/// Whether a phone in `region` is told. One without a region is: it says
/// nothing of China. A simulator is not, because no telephone calls there and
/// the sound is better begun as it always was.
#[must_use]
pub fn tells_ios(region: Option<&str>, is_simulator: bool) -> bool {
    let in_china = region.is_some_and(|region| region.eq_ignore_ascii_case(MAINLAND_CHINA));
    !in_china && !is_simulator
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_phone_in_mainland_china_is_told_nothing() {
        assert!(!tells_ios(Some("CN"), false));
        assert!(!tells_ios(Some("cn"), false));
    }

    #[test]
    fn every_other_phone_is_told() {
        for region in ["HK", "MO", "TW", "CH", "DE", "US", ""] {
            assert!(tells_ios(Some(region), false), "{region}");
        }
        assert!(tells_ios(None, false));
    }

    #[test]
    fn a_simulator_is_told_nothing() {
        for region in [None, Some("US"), Some("CN")] {
            assert!(!tells_ios(region, true));
        }
    }
}
