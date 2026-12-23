//! AMF version numbers (`core/Version.h`).

/// A version of AMF: of the runtime a machine has, or of the SDK headers this
/// crate was written from.
///
/// AMF packs the four parts into 64 bits, 16 bits each; [`Version::raw`] and
/// [`Version::from_raw`] convert. Versions compare part by part, which is the
/// order of the packed numbers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Version {
    /// `AMF_VERSION_MAJOR`.
    pub major: u16,
    /// `AMF_VERSION_MINOR`.
    pub minor: u16,
    /// `AMF_VERSION_RELEASE`.
    pub release: u16,
    /// `AMF_VERSION_BUILD_NUM`.
    pub build: u16,
}

impl Version {
    /// A version from its four parts.
    #[must_use]
    pub const fn new(major: u16, minor: u16, release: u16, build: u16) -> Self {
        Self {
            major,
            minor,
            release,
            build,
        }
    }

    /// Unpacks `AMF_FULL_VERSION`, as `AMFQueryVersion` returns it.
    #[must_use]
    pub const fn from_raw(raw: u64) -> Self {
        Self {
            major: (raw >> 48) as u16,
            minor: (raw >> 32) as u16,
            release: (raw >> 16) as u16,
            build: raw as u16,
        }
    }

    /// Packs the version as `AMF_MAKE_FULL_VERSION` does.
    #[must_use]
    pub const fn raw(self) -> u64 {
        ((self.major as u64) << 48)
            | ((self.minor as u64) << 32)
            | ((self.release as u64) << 16)
            | self.build as u64
    }
}

impl core::fmt::Display for Version {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(
            f,
            "{}.{}.{}.{}",
            self.major, self.minor, self.release, self.build
        )
    }
}

/// The SDK whose headers the bindings in [`ffi`](crate::ffi) were written
/// from. It is the version passed to `AMFInit`.
pub const SDK_VERSION: Version = Version::new(1, 5, 0, 0);

/// The oldest runtime [`Runtime::load`](crate::Runtime::load) accepts.
///
/// AMF 1.4 is the generation that introduced the interfaces declared in
/// [`ffi`](crate::ffi); later releases only appended to them. What a newer
/// feature needs (the AV1 encoder, Direct3D 12) is asked of the runtime when
/// it is used and reported as an error then, not here.
pub const MINIMUM_RUNTIME_VERSION: Version = Version::new(1, 4, 0, 0);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packing_matches_the_header_macro() {
        // AMF_MAKE_FULL_VERSION(1, 4, 36, 0)
        let raw = (1u64 << 48) | (4u64 << 32) | (36u64 << 16);
        let version = Version::from_raw(raw);
        assert_eq!(version, Version::new(1, 4, 36, 0));
        assert_eq!(version.raw(), raw);
        assert_eq!(version.to_string(), "1.4.36.0");
    }

    #[test]
    fn versions_order_like_their_packed_numbers() {
        let versions = [
            Version::new(1, 4, 0, 0),
            Version::new(1, 4, 0, 7),
            Version::new(1, 4, 36, 0),
            Version::new(1, 5, 0, 0),
            Version::new(2, 0, 0, 0),
        ];
        for pair in versions.windows(2) {
            assert!(pair[0] < pair[1]);
            assert!(pair[0].raw() < pair[1].raw());
        }
    }

    #[test]
    fn the_sdk_is_not_older_than_the_minimum_runtime() {
        assert!(SDK_VERSION >= MINIMUM_RUNTIME_VERSION);
    }
}
