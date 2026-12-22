//! Updates of the desktop client.
//!
//! The update channel is how an attacker would reach every user at once
//! (finding F17 in `docs/rust-rewrite/04-connection-security.md`), so the
//! rules of `docs/rust-rewrite/11-quality-and-release.md` section 6 are
//! kept in one crate that both ends of an update share:
//!
//! | Module | What it holds |
//! |---|---|
//! | [`manifest`] | [`Manifest`]: what a release is, its signature, and reading it back. Pure |
//! | [`choice`] | Whether a manifest offers this installation anything: channel, version, platform, staged rollout. Pure |
//! | [`config`] | What a build is given: where the feed is, whose signature counts. Pure |
//! | [`signed_at`] | When a manifest was signed. Pure |
//! | [`names`] | The rule every file name from outside must keep. Pure |
//! | [`bundle`] | The package an installer carries: the files of a release. Pure |
//! | [`feed`] | Fetching from the feed, with a bound on every size |
//! | [`staging`] | The private directory a download is verified in, and the handle it is installed through |
//! | [`check`] | One check for an update, from the manifest to a verified file |
//! | [`desktop`] | What the client and its installer must agree on: names, registry keys, commands, the message that asks a client to close |
//!
//! # The chain of trust
//!
//! 1. The public half of the release key is compiled into the client
//!    ([`config::UpdateConfig`]). It has nothing to do with the
//!    certificate the executables are signed with.
//! 2. The manifest is one file: a signature and the text it signs. The
//!    signature is checked over the bytes that arrived, before anything of
//!    them is read ([`Manifest::open`]).
//! 3. A manifest that was signed before the newest one this installation
//!    took from the same channel is refused, so that whoever holds the
//!    feed cannot hand out one that was replaced
//!    ([`staging::Staging::accept`]). A version that is not newer is
//!    refused, whoever signed it.
//! 4. The package is written into a directory of the user, bounded by the
//!    size the manifest gives, and hashed on the way
//!    ([`staging::Staging::receive`]).
//! 5. Before it is started it is opened so that nobody can write, rename
//!    or remove it, hashed again through that handle, and started while the
//!    handle is held ([`staging::Staged::lock`]): the bytes that were
//!    verified are the bytes that run.
//! 6. The package is an installer that carries its files inside itself
//!    ([`bundle`]): nothing else is fetched or read from beside it.

pub mod bundle;
pub mod check;
pub mod choice;
pub mod config;
pub mod desktop;
pub mod feed;
mod hex;
pub mod manifest;
pub mod names;
pub mod signed_at;
pub mod staging;

pub use choice::{Channel, Decision};
pub use config::UpdateConfig;
pub use manifest::{Manifest, Package, ReleaseKey, ReleaseSecret};
pub use semver::Version;
pub use signed_at::SignedAt;

/// The longest version this crate takes, as text.
pub const MAX_VERSION_LEN: usize = 48;

/// Reads a version. One with build metadata (`+...`) is refused: two
/// versions that differ only there have no order the user could see.
#[must_use]
pub fn parse_version(text: &str) -> Option<Version> {
    if text.len() > MAX_VERSION_LEN {
        return None;
    }
    Version::parse(text)
        .ok()
        .filter(|version| version.build.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_version_is_read_strictly() {
        assert_eq!(parse_version("2.0.1"), Some(Version::new(2, 0, 1)));
        assert!(parse_version("2.1.0-beta.2").is_some());
        for text in [
            "",
            "2",
            "2.0",
            "v2.0.1",
            "2.0.1 ",
            "2.0.1+build",
            "02.0.1",
            "../2.0.1",
        ] {
            assert_eq!(parse_version(text), None, "{text:?}");
        }
        assert_eq!(parse_version(&format!("2.0.1-{}", "a".repeat(64))), None);
    }
}
