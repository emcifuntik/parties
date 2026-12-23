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
//! | [`key`] | [`ReleaseKey`]: whose signature counts. Pure |
//! | [`channel`] | [`Channel`]: `stable`, `beta` or a feature, and which of them an installation follows. Pure |
//! | [`features`] | The list of features a user chooses from |
//! | [`choice`] | Whether a manifest offers this installation anything: version, change of build, platform, data, staged rollout. Pure |
//! | [`config`] | What a build is given: where the feed is, the channel, whose signature counts. Pure |
//! | [`signed_at`] | When a manifest was signed. Pure |
//! | [`names`] | The rule every file name from outside must keep. Pure |
//! | [`release_files`] | The names of the files of a release. Pure |
//! | [`hex`] | Bytes as text, in the one way a manifest writes them. Pure |
//! | [`bundle`] | The package an installer carries: the files of a release. Pure |
//! | [`feed`] | How the feed is laid out, and fetching from it with a bound on every size |
//! | [`staging`] | The private directory a download is verified in, and the handle it is installed through |
//! | [`check`] | One check for an update, from the manifest to a verified file |
//! | [`desktop`] | What the client and its installer must agree on: names, registry keys, commands, the message that asks a client to close |
//! | [`made_for`] | Which channel a client was made for, readable in its executable and in its package. Pure |
//! | [`mac`] | What the client and the release command must agree on about `Parties.app`, and what a bundle has to meet to take its place. Pure |
//!
//! Depot (`docs/rust-rewrite/17-depot.md`), which lives in another repository,
//! uses the crate too, compiled for WebAssembly: what needs files or a random
//! number ([`staging`], [`check`], a new release key) is not there.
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
//!    refused, whoever signed it, but for a client that goes into a feature
//!    or out of it ([`choice::decide`]).
//!
//!    **What this does not keep from happening.** A client also goes out of
//!    a feature when the feed says that it is gone, and has nothing to
//!    compare with on a channel it never asked. Whoever holds the feed can
//!    end a feature that way and offer an old release that was signed for
//!    `stable` or `beta`. The user still has to restart into it, and it can
//!    open their data.
//! 4. The package is written into a directory only the user can enter,
//!    bounded by the size the manifest gives, and hashed on the way
//!    ([`staging::Staging::receive`]).
//! 5. Right before it is used it is opened and hashed again through that
//!    handle ([`staging::Staged::lock`]). On Windows nobody can write,
//!    rename or remove it while the handle is held; on a Mac nobody else
//!    gets to it.
//! 6. The package has all of its files inside itself: nothing else is
//!    fetched or read from beside it. On Windows it is an installer
//!    ([`bundle`]) that is started while the handle is held; on a Mac it is
//!    a disk image, and the client puts a copy of the bundle in it in its
//!    own place, after it checked that copy ([`mac`]).

pub mod bundle;
pub mod channel;
#[cfg(not(target_family = "wasm"))]
pub mod check;
pub mod choice;
pub mod config;
pub mod desktop;
pub mod features;
pub mod feed;
pub mod hex;
pub mod key;
pub mod mac;
pub mod made_for;
pub mod manifest;
pub mod names;
pub mod release_files;
pub mod signed_at;
#[cfg(not(target_family = "wasm"))]
pub mod staging;

pub use channel::{Channel, FeatureName, Follows};
pub use choice::Decision;
pub use config::UpdateConfig;
pub use key::{ReleaseKey, ReleaseSecret};
pub use made_for::MadeFor;
pub use manifest::{Manifest, Package};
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
