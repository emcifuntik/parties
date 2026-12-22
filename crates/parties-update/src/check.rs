//! One check for an update, from the manifest to a verified file. Blocks:
//! the client runs it on a thread that may.

use semver::Version;

use crate::choice::{Channel, Decision, Installation, decide};
use crate::feed::{Feed, FeedError, read_small};
use crate::manifest::{MAX_MANIFEST_LEN, Manifest, ManifestError, ReleaseKey};
use crate::signed_at::SignedAt;
use crate::staging::{StageError, Staged, Staging};

/// Why a check came to no answer. What was staged before stays.
#[derive(Debug, thiserror::Error)]
pub enum CheckError {
    /// The feed.
    #[error(transparent)]
    Feed(#[from] FeedError),
    /// The manifest.
    #[error(transparent)]
    Manifest(#[from] ManifestError),
    /// The manifest is the one of another channel.
    #[error("the update manifest is of another channel")]
    WrongChannel,
    /// It was signed before one this installation took already: the feed
    /// hands out what was replaced.
    #[error("the update manifest of {offered} is older than the one of {newest} seen before")]
    Replayed {
        /// When the refused one was signed.
        offered: SignedAt,
        /// When the newest one that was taken was signed.
        newest: SignedAt,
    },
    /// The package.
    #[error(transparent)]
    Stage(#[from] StageError),
}

/// What a check found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Found {
    /// Nothing newer for this platform.
    UpToDate,
    /// A newer version whose rollout has not reached this installation.
    HeldBack(Version),
    /// A newer version, verified and on the disk.
    Ready(Staged),
}

/// Who checks, and where.
pub struct Checker<'a> {
    /// The feed.
    pub feed: &'a dyn Feed,
    /// Whose manifests count.
    pub key: &'a ReleaseKey,
    /// Where a download goes.
    pub staging: &'a Staging,
    /// The installation the check is for.
    pub installation: &'a Installation,
}

impl Checker<'_> {
    /// Looks at the manifest of `channel` and fetches what it offers.
    /// `downloading` is told the version that is being fetched, again and
    /// again while its bytes arrive; when it says `false` the check stops.
    ///
    /// A version that was offered before and is no longer (the release was
    /// taken back) leaves the disk.
    ///
    /// # Errors
    ///
    /// A [`CheckError`]; what an earlier check staged is still there then.
    pub fn check(
        &self,
        channel: Channel,
        downloading: &dyn Fn(&Version) -> bool,
    ) -> Result<Found, CheckError> {
        let file = read_small(self.feed, &channel.manifest_name(), MAX_MANIFEST_LEN)?;
        let manifest = Manifest::open(&file, self.key)?;
        if manifest.channel != channel {
            return Err(CheckError::WrongChannel);
        }
        // Not after the decision: one that offers nothing (a release that
        // was taken back) counts as well.
        self.staging
            .accept(channel, manifest.signed)
            .map_err(StageError::Disk)?
            .map_err(|newest| CheckError::Replayed {
                offered: manifest.signed,
                newest,
            })?;
        let package = match decide(&manifest, self.installation) {
            Decision::Update(package) => package,
            Decision::HeldBack => {
                self.staging.keep_only(None);
                return Ok(Found::HeldBack(manifest.version));
            }
            Decision::NotNewer | Decision::NoPackage => {
                self.staging.keep_only(None);
                return Ok(Found::UpToDate);
            }
        };
        self.staging.keep_only(Some(&manifest.version));
        if let Some(staged) = self.staging.find(&manifest.version, package) {
            return Ok(Found::Ready(staged));
        }
        let mut source = self.feed.open(&package.name)?;
        let staged = self
            .staging
            .receive(&manifest.version, package, &mut *source, &|| {
                downloading(&manifest.version)
            })?;
        Ok(Found::Ready(staged))
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::io::Read;
    use std::sync::Mutex;

    use sha2::{Digest as _, Sha256};

    use super::*;
    use crate::choice::RolloutId;
    use crate::manifest::{Package, ReleaseSecret};

    /// A feed in memory that counts what is fetched.
    #[derive(Default)]
    struct Shelf {
        files: BTreeMap<String, Vec<u8>>,
        fetched: Mutex<Vec<String>>,
    }

    impl Feed for Shelf {
        fn open(&self, name: &str) -> Result<Box<dyn Read + Send>, FeedError> {
            self.fetched.lock().expect("the list").push(name.to_owned());
            let bytes = self.files.get(name).ok_or(FeedError::Status(404))?;
            Ok(Box::new(std::io::Cursor::new(bytes.clone())))
        }
    }

    struct World {
        _temp: tempfile::TempDir,
        shelf: Shelf,
        secret: ReleaseSecret,
        staging: Staging,
        installation: Installation,
        /// The day the next manifest is signed on.
        day: u8,
    }

    impl World {
        fn new() -> Self {
            let temp = tempfile::tempdir().expect("a directory");
            Self {
                staging: Staging::new(temp.path().join("updates")),
                _temp: temp,
                shelf: Shelf::default(),
                secret: ReleaseSecret::generate().expect("a key"),
                installation: Installation {
                    version: Version::new(2, 0, 0),
                    platform: "windows-x86_64".to_owned(),
                    rollout: RolloutId([1; 16]),
                },
                day: 1,
            }
        }

        /// Publishes `bytes` as the release `version` on `channel`.
        fn publish(&mut self, channel: Channel, version: &str, rollout: u8, bytes: &[u8]) {
            let manifest = Manifest {
                channel,
                signed: SignedAt::parse(&format!("2026-12-{:02}T10:20:30Z", self.day))
                    .expect("a moment"),
                version: crate::parse_version(version).expect("a version"),
                rollout,
                packages: vec![Package {
                    platform: "windows-x86_64".to_owned(),
                    size: bytes.len() as u64,
                    sha256: Sha256::digest(bytes).into(),
                    name: format!("setup-{version}.exe"),
                }],
            };
            let file = manifest.seal(&self.secret).expect("sealed");
            self.shelf.files.insert(channel.manifest_name(), file);
            self.shelf
                .files
                .insert(format!("setup-{version}.exe"), bytes.to_vec());
        }

        fn check(&self, channel: Channel) -> Result<Found, CheckError> {
            self.check_while(channel, &|_| true)
        }

        fn check_while(
            &self,
            channel: Channel,
            wanted: &dyn Fn(&Version) -> bool,
        ) -> Result<Found, CheckError> {
            Checker {
                feed: &self.shelf,
                key: &self.secret.public(),
                staging: &self.staging,
                installation: &self.installation,
            }
            .check(channel, wanted)
        }

        fn fetched(&self) -> Vec<String> {
            core::mem::take(&mut *self.shelf.fetched.lock().expect("the list"))
        }
    }

    #[test]
    fn an_update_is_fetched_once() {
        let mut world = World::new();
        world.publish(Channel::Stable, "2.0.1", 100, &[7; 200_000]);
        let told = Mutex::new(Vec::new());
        let found = world
            .check_while(Channel::Stable, &|version| {
                told.lock().expect("the list").push(version.to_string());
                true
            })
            .expect("checked");
        let Found::Ready(staged) = found else {
            panic!("{found:?}");
        };
        assert_eq!(staged.version, Version::new(2, 0, 1));
        assert_eq!(std::fs::read(staged.path()).expect("there"), [7; 200_000]);
        let told = told.into_inner().expect("the list");
        assert!(told.len() > 1 && told.iter().all(|version| version == "2.0.1"));
        assert_eq!(world.fetched(), ["stable.manifest", "setup-2.0.1.exe"]);
        // The next check finds it on the disk.
        assert_eq!(
            world.check(Channel::Stable).expect("checked"),
            Found::Ready(staged.clone())
        );
        assert_eq!(world.fetched(), ["stable.manifest"]);
        // Changed on the disk meanwhile: fetched again.
        std::fs::write(staged.path(), b"evil").expect("written");
        assert_eq!(
            world.check(Channel::Stable).expect("checked"),
            Found::Ready(staged)
        );
        assert_eq!(world.fetched().len(), 2);
    }

    #[test]
    fn nothing_is_fetched_for_an_older_version() {
        let mut world = World::new();
        for version in ["1.9.9", "2.0.0", "2.0.0-beta.4"] {
            world.publish(Channel::Stable, version, 100, b"old");
            assert_eq!(
                world.check(Channel::Stable).expect("checked"),
                Found::UpToDate
            );
        }
        assert_eq!(world.fetched(), ["stable.manifest"; 3]);
    }

    #[test]
    fn a_release_that_is_taken_back_leaves_the_disk() {
        let mut world = World::new();
        world.publish(Channel::Stable, "2.0.1", 100, b"bad release");
        let Ok(Found::Ready(staged)) = world.check(Channel::Stable) else {
            panic!("it is offered");
        };
        // The rollout is stopped.
        world.publish(Channel::Stable, "2.0.1", 0, b"bad release");
        assert_eq!(
            world.check(Channel::Stable).expect("checked"),
            Found::HeldBack(Version::new(2, 0, 1))
        );
        assert!(!staged.path().exists());
        // The next one replaces it.
        world.publish(Channel::Stable, "2.0.1", 100, b"bad release");
        world.check(Channel::Stable).expect("checked");
        world.publish(Channel::Stable, "2.0.2", 100, b"good release");
        let Ok(Found::Ready(next)) = world.check(Channel::Stable) else {
            panic!("it is offered");
        };
        assert_eq!(next.version, Version::new(2, 0, 2));
        assert!(!staged.path().exists() && next.path().exists());
    }

    #[test]
    fn a_manifest_that_was_replaced_is_refused() {
        let mut world = World::new();
        world.day = 5;
        world.publish(Channel::Stable, "2.0.1", 100, b"has a hole");
        let replaced = world.shelf.files["stable.manifest"].clone();
        world.check(Channel::Stable).expect("checked");
        // The release is taken back, and a check sees that.
        world.day = 7;
        world.publish(Channel::Stable, "2.0.1", 0, b"has a hole");
        let newest = world.shelf.files["stable.manifest"].clone();
        for _ in 0..2 {
            // The same one again is no older one.
            assert!(matches!(
                world.check(Channel::Stable),
                Ok(Found::HeldBack(_))
            ));
        }
        // Whoever holds the feed puts the old one back.
        world.fetched();
        world
            .shelf
            .files
            .insert("stable.manifest".to_owned(), replaced);
        let refused = world.check(Channel::Stable);
        assert!(
            matches!(refused, Err(CheckError::Replayed { offered, newest }) if offered < newest),
            "{refused:?}"
        );
        assert_eq!(world.fetched(), ["stable.manifest"], "no package");
        // It is remembered on the disk: another run knows it too.
        world.staging = Staging::new(world.staging.root().to_owned());
        assert!(world.check(Channel::Stable).is_err());
        world
            .shelf
            .files
            .insert("stable.manifest".to_owned(), newest);
        assert!(world.check(Channel::Stable).is_ok());
        // Every channel has its own.
        world.day = 2;
        world.publish(Channel::Beta, "2.1.0-beta.1", 100, b"beta");
        assert!(matches!(world.check(Channel::Beta), Ok(Found::Ready(_))));
    }

    #[test]
    fn what_was_refused_is_not_remembered() {
        let mut world = World::new();
        world.day = 28;
        world.publish(Channel::Beta, "2.1.0-beta.1", 100, b"beta");
        let beta = world.shelf.files["beta.manifest"].clone();
        world.shelf.files.insert("stable.manifest".to_owned(), beta);
        assert!(world.check(Channel::Stable).is_err());
        // One of another key: the installation expects the key of today.
        world.publish(Channel::Stable, "2.0.1", 100, b"of a stranger");
        world.secret = ReleaseSecret::generate().expect("a key");
        assert!(world.check(Channel::Stable).is_err());
        assert_eq!(world.staging.newest(Channel::Stable), None);
        world.day = 3;
        world.publish(Channel::Stable, "2.0.1", 100, b"stable");
        assert!(matches!(world.check(Channel::Stable), Ok(Found::Ready(_))));
    }

    #[test]
    fn what_the_feed_swaps_is_refused() {
        let mut world = World::new();
        world.publish(Channel::Beta, "2.1.0-beta.1", 100, b"beta");
        world.publish(Channel::Stable, "2.0.1", 100, b"stable");
        // The signed manifest of the other channel.
        let beta = world.shelf.files["beta.manifest"].clone();
        let stable = world
            .shelf
            .files
            .insert("stable.manifest".to_owned(), beta)
            .expect("it was there");
        assert!(matches!(
            world.check(Channel::Stable),
            Err(CheckError::WrongChannel)
        ));
        world
            .shelf
            .files
            .insert("stable.manifest".to_owned(), stable);
        // Another file under the name of the package: same length, longer.
        for (bytes, longer) in [(&b"stablf"[..], false), (b"stable and more", true)] {
            world
                .shelf
                .files
                .insert("setup-2.0.1.exe".to_owned(), bytes.to_vec());
            let refused = world.check(Channel::Stable);
            assert!(
                match refused {
                    Err(CheckError::Stage(StageError::Hash)) => !longer,
                    Err(CheckError::Stage(StageError::Size)) => longer,
                    _ => false,
                },
                "{refused:?}"
            );
        }
        // Another key.
        world.secret = ReleaseSecret::generate().expect("a key");
        assert!(matches!(
            world.check(Channel::Stable),
            Err(CheckError::Manifest(ManifestError::BadSignature))
        ));
        // A manifest without an end.
        world
            .shelf
            .files
            .insert("stable.manifest".to_owned(), vec![b'P'; 10_000_000]);
        assert!(matches!(
            world.check(Channel::Stable),
            Err(CheckError::Feed(FeedError::TooLong(MAX_MANIFEST_LEN)))
        ));
    }

    #[test]
    fn a_failed_check_keeps_what_was_staged() {
        let mut world = World::new();
        world.publish(Channel::Stable, "2.0.1", 100, b"stable");
        let Ok(Found::Ready(staged)) = world.check(Channel::Stable) else {
            panic!("it is offered");
        };
        world.shelf.files.clear();
        assert!(matches!(
            world.check(Channel::Stable),
            Err(CheckError::Feed(FeedError::Status(404)))
        ));
        assert!(staged.lock().is_ok());
    }

    #[test]
    fn a_check_that_is_stopped_ends() {
        let mut world = World::new();
        world.publish(Channel::Stable, "2.0.1", 100, &[1; 500_000]);
        let asked = Mutex::new(0);
        let stopped = world.check_while(Channel::Stable, &|_| {
            let mut asked = asked.lock().expect("the count");
            *asked += 1;
            *asked < 3
        });
        assert!(matches!(
            stopped,
            Err(CheckError::Stage(StageError::Stopped))
        ));
    }
}
