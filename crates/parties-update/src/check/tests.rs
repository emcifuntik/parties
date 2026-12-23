use std::collections::BTreeMap;
use std::io::Read;
use std::sync::Mutex;

use sha2::{Digest as _, Sha256};

use super::*;
use crate::choice::RolloutId;
use crate::key::ReleaseSecret;
use crate::manifest::Package;

/// A feed in memory that counts what is fetched.
#[derive(Default)]
struct Shelf {
    files: BTreeMap<String, Vec<u8>>,
    /// What it answers instead of a file.
    refusals: BTreeMap<String, u16>,
    fetched: Mutex<Vec<String>>,
}

impl Feed for Shelf {
    fn open(&self, file: FeedFile<'_>) -> Result<Box<dyn Read + Send>, FeedError> {
        let name = file.path().ok_or(FeedError::Name)?;
        self.fetched.lock().expect("the list").push(name.clone());
        if let Some(status) = self.refusals.get(&name) {
            return Err(FeedError::Status(*status));
        }
        let bytes = self.files.get(&name).ok_or(FeedError::Status(404))?;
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
    /// The version of the data the next release can open.
    data: u32,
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
                build: Channel::Stable,
                data: 1,
                platform: "windows-x86_64".to_owned(),
                rollout: RolloutId([1; 16]),
            },
            day: 1,
            data: 1,
        }
    }

    /// Publishes `bytes` as the release `version` on `channel`.
    fn publish(&mut self, channel: &str, version: &str, rollout: u8, bytes: &[u8]) {
        let manifest = Manifest {
            channel: Channel::parse(channel).expect("a channel"),
            signed: SignedAt::parse(&format!("2026-12-{:02}T10:20:30Z", self.day))
                .expect("a moment"),
            version: crate::parse_version(version).expect("a version"),
            data: self.data,
            rollout,
            packages: vec![Package {
                platform: "windows-x86_64".to_owned(),
                size: bytes.len() as u64,
                sha256: Sha256::digest(bytes).into(),
                name: format!("setup-{version}.exe"),
            }],
        };
        let file = manifest.seal(&self.secret).expect("sealed");
        self.shelf.files.insert(format!("{channel}/manifest"), file);
        self.shelf
            .files
            .insert(format!("{channel}/setup-{version}.exe"), bytes.to_vec());
    }

    fn check(&self, channel: &str) -> Result<Found, CheckError> {
        self.check_while(channel, &|_| true)
    }

    fn check_while(
        &self,
        channel: &str,
        wanted: &dyn Fn(&Version) -> bool,
    ) -> Result<Found, CheckError> {
        Checker {
            feed: &self.shelf,
            key: &self.secret.public(),
            staging: &self.staging,
            installation: &self.installation,
        }
        .check(&Channel::parse(channel).expect("a channel"), wanted)
    }

    fn fetched(&self) -> Vec<String> {
        core::mem::take(&mut *self.shelf.fetched.lock().expect("the list"))
    }
}

#[test]
fn an_update_is_fetched_once() {
    let mut world = World::new();
    world.publish("stable", "2.0.1", 100, &[7; 200_000]);
    let told = Mutex::new(Vec::new());
    let found = world
        .check_while("stable", &|version| {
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
    assert_eq!(
        world.fetched(),
        ["stable/manifest", "stable/setup-2.0.1.exe"]
    );
    // The next check finds it on the disk.
    assert_eq!(
        world.check("stable").expect("checked"),
        Found::Ready(staged.clone())
    );
    assert_eq!(world.fetched(), ["stable/manifest"]);
    // Changed on the disk meanwhile: fetched again.
    std::fs::write(staged.path(), b"evil").expect("written");
    assert_eq!(
        world.check("stable").expect("checked"),
        Found::Ready(staged)
    );
    assert_eq!(world.fetched().len(), 2);
}

#[test]
fn nothing_is_fetched_for_an_older_version() {
    let mut world = World::new();
    for version in ["1.9.9", "2.0.0", "2.0.0-beta.4"] {
        world.publish("stable", version, 100, b"old");
        assert_eq!(world.check("stable").expect("checked"), Found::UpToDate);
    }
    assert_eq!(world.fetched(), ["stable/manifest"; 3]);
}

#[test]
fn a_release_that_is_taken_back_leaves_the_disk() {
    let mut world = World::new();
    world.publish("stable", "2.0.1", 100, b"bad release");
    let Ok(Found::Ready(staged)) = world.check("stable") else {
        panic!("it is offered");
    };
    // The rollout is stopped.
    world.publish("stable", "2.0.1", 0, b"bad release");
    assert_eq!(
        world.check("stable").expect("checked"),
        Found::HeldBack(Version::new(2, 0, 1))
    );
    assert!(!staged.path().exists());
    // The next one replaces it.
    world.publish("stable", "2.0.1", 100, b"bad release");
    world.check("stable").expect("checked");
    world.publish("stable", "2.0.2", 100, b"good release");
    let Ok(Found::Ready(next)) = world.check("stable") else {
        panic!("it is offered");
    };
    assert_eq!(next.version, Version::new(2, 0, 2));
    assert!(!staged.path().exists() && next.path().exists());
}

#[test]
fn a_manifest_that_was_replaced_is_refused() {
    let mut world = World::new();
    world.day = 5;
    world.publish("stable", "2.0.1", 100, b"has a hole");
    let replaced = world.shelf.files["stable/manifest"].clone();
    world.check("stable").expect("checked");
    // The release is taken back, and a check sees that.
    world.day = 7;
    world.publish("stable", "2.0.1", 0, b"has a hole");
    let newest = world.shelf.files["stable/manifest"].clone();
    for _ in 0..2 {
        // The same one again is no older one.
        assert!(matches!(world.check("stable"), Ok(Found::HeldBack(_))));
    }
    // Whoever holds the feed puts the old one back.
    world.fetched();
    world
        .shelf
        .files
        .insert("stable/manifest".to_owned(), replaced);
    let refused = world.check("stable");
    assert!(
        matches!(refused, Err(CheckError::Replayed { offered, newest }) if offered < newest),
        "{refused:?}"
    );
    assert_eq!(world.fetched(), ["stable/manifest"], "no package");
    // It is remembered on the disk: another run knows it too.
    world.staging = Staging::new(world.staging.root().to_owned());
    assert!(world.check("stable").is_err());
    world
        .shelf
        .files
        .insert("stable/manifest".to_owned(), newest);
    assert!(world.check("stable").is_ok());
    // Every channel has its own.
    world.day = 2;
    world.publish("beta", "2.1.0-beta.1", 100, b"beta");
    assert!(matches!(world.check("beta"), Ok(Found::Ready(_))));
}

#[test]
fn what_was_refused_is_not_remembered() {
    let mut world = World::new();
    world.day = 28;
    world.publish("beta", "2.1.0-beta.1", 100, b"beta");
    let beta = world.shelf.files["beta/manifest"].clone();
    world.shelf.files.insert("stable/manifest".to_owned(), beta);
    assert!(world.check("stable").is_err());
    // One of another key: the installation expects the key of today.
    world.publish("stable", "2.0.1", 100, b"of a stranger");
    world.secret = ReleaseSecret::generate().expect("a key");
    assert!(world.check("stable").is_err());
    assert_eq!(world.staging.newest(&Channel::default()), None);
    world.day = 3;
    world.publish("stable", "2.0.1", 100, b"stable");
    assert!(matches!(world.check("stable"), Ok(Found::Ready(_))));
}

#[test]
fn what_the_feed_swaps_is_refused() {
    let mut world = World::new();
    world.publish("beta", "2.1.0-beta.1", 100, b"beta");
    world.publish("stable", "2.0.1", 100, b"stable");
    // The signed manifest of the other channel.
    let beta = world.shelf.files["beta/manifest"].clone();
    let stable = world
        .shelf
        .files
        .insert("stable/manifest".to_owned(), beta)
        .expect("it was there");
    assert!(matches!(
        world.check("stable"),
        Err(CheckError::WrongChannel)
    ));
    world
        .shelf
        .files
        .insert("stable/manifest".to_owned(), stable);
    // Another file under the name of the package: same length, longer.
    for (bytes, longer) in [(&b"stablf"[..], false), (b"stable and more", true)] {
        world
            .shelf
            .files
            .insert("stable/setup-2.0.1.exe".to_owned(), bytes.to_vec());
        let refused = world.check("stable");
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
        world.check("stable"),
        Err(CheckError::Manifest(ManifestError::BadSignature))
    ));
    // A manifest without an end.
    world
        .shelf
        .files
        .insert("stable/manifest".to_owned(), vec![b'P'; 10_000_000]);
    assert!(matches!(
        world.check("stable"),
        Err(CheckError::Feed(FeedError::TooLong(MAX_MANIFEST_LEN)))
    ));
}

#[test]
fn a_failed_check_keeps_what_was_staged() {
    let mut world = World::new();
    world.publish("stable", "2.0.1", 100, b"stable");
    let Ok(Found::Ready(staged)) = world.check("stable") else {
        panic!("it is offered");
    };
    world.shelf.files.clear();
    assert!(matches!(
        world.check("stable"),
        Err(CheckError::Feed(FeedError::Status(404)))
    ));
    assert!(staged.lock().is_ok());
}

#[test]
fn a_check_that_is_stopped_ends() {
    let mut world = World::new();
    world.publish("stable", "2.0.1", 100, &[1; 500_000]);
    let asked = Mutex::new(0);
    let stopped = world.check_while("stable", &|_| {
        let mut asked = asked.lock().expect("the count");
        *asked += 1;
        *asked < 3
    });
    assert!(matches!(
        stopped,
        Err(CheckError::Stage(StageError::Stopped))
    ));
}

#[test]
fn a_feature_goes_its_way_and_a_client_asks_only_there() {
    let mut world = World::new();
    world.publish("stable", "2.0.1", 100, b"of everybody");
    world.publish("mixer", "1.9.0", 100, b"of a few");
    let Ok(Found::Ready(staged)) = world.check("mixer") else {
        panic!("another build is offered whatever its version");
    };
    assert_eq!(staged.version, Version::new(1, 9, 0));
    assert_eq!(std::fs::read(staged.path()).expect("there"), b"of a few");
    assert_eq!(world.fetched(), ["mixer/manifest", "mixer/setup-1.9.0.exe"]);
    // It runs now: there is nothing newer, and the way back is offered.
    world.installation.version = Version::new(1, 9, 0);
    world.installation.build = Channel::parse("mixer").expect("a channel");
    assert_eq!(world.check("mixer").expect("checked"), Found::UpToDate);
    world.publish("stable", "1.8.0", 100, b"of everybody");
    assert!(matches!(world.check("stable"), Ok(Found::Ready(_))));
}

#[test]
fn a_feature_does_not_get_past_the_signature_its_name_or_the_newest_one() {
    let mut world = World::new();
    world.day = 5;
    world.publish("mixer", "2.0.1", 100, b"has a hole");
    let replaced = world.shelf.files["mixer/manifest"].clone();
    assert!(matches!(world.check("mixer"), Ok(Found::Ready(_))));
    world.day = 6;
    world.publish("mixer", "2.0.2", 100, b"has none");
    assert!(matches!(world.check("mixer"), Ok(Found::Ready(_))));
    // An old one of its own, with a change of build all the same.
    let good = world.shelf.files["mixer/manifest"].clone();
    let put = |world: &mut World, file: Vec<u8>| {
        world.shelf.files.insert("mixer/manifest".to_owned(), file);
    };
    put(&mut world, replaced);
    assert!(matches!(
        world.check("mixer"),
        Err(CheckError::Replayed { .. })
    ));
    // The signed one of another feature, and of `stable`.
    world.day = 7;
    for other in ["tabs", "stable"] {
        world.publish(other, "2.0.3", 100, b"another");
        let file = world.shelf.files[&format!("{other}/manifest")].clone();
        put(&mut world, file);
        assert!(matches!(
            world.check("mixer"),
            Err(CheckError::WrongChannel)
        ));
    }
    // One of another key.
    put(&mut world, good);
    assert!(world.check("mixer").is_ok());
    world.secret = ReleaseSecret::generate().expect("a key");
    assert!(matches!(
        world.check("mixer"),
        Err(CheckError::Manifest(ManifestError::BadSignature))
    ));
}

#[test]
fn a_release_that_cannot_open_the_data_is_not_fetched() {
    let mut world = World::new();
    world.installation.data = 2;
    world.installation.build = Channel::parse("mixer").expect("a channel");
    world.publish("stable", "1.9.0", 100, b"older");
    assert_eq!(
        world.check("stable").expect("checked"),
        Found::DataTooNew(Version::new(1, 9, 0))
    );
    assert_eq!(world.fetched(), ["stable/manifest"]);
    world.data = 2;
    world.publish("stable", "1.9.1", 100, b"opens it");
    assert!(matches!(world.check("stable"), Ok(Found::Ready(_))));
}

#[test]
fn only_a_feature_the_feed_calls_gone_is_gone() {
    let mut world = World::new();
    world.publish("mixer", "2.0.1", 100, b"of a few");
    let refuse = |world: &mut World, status: Option<u16>| {
        world.shelf.refusals.clear();
        for channel in ["mixer", "stable", "beta"] {
            if let Some(status) = status {
                let name = format!("{channel}/manifest");
                world.shelf.refusals.insert(name, status);
            }
        }
    };
    refuse(&mut world, Some(410));
    assert!(matches!(
        world.check("mixer"),
        Err(CheckError::FeatureGone(name)) if name.as_str() == "mixer"
    ));
    // The other two are never gone.
    for channel in ["stable", "beta"] {
        assert!(matches!(
            world.check(channel),
            Err(CheckError::Feed(FeedError::Status(410)))
        ));
    }
    for status in [301, 302, 400, 401, 403, 404, 405, 429, 500, 502, 503] {
        refuse(&mut world, Some(status));
        assert!(matches!(
            world.check("mixer"),
            Err(CheckError::Feed(FeedError::Status(said))) if said == status
        ));
    }
    // A manifest that is there and is no good, and a package that is not
    // there, say nothing about the feature either.
    refuse(&mut world, None);
    let good = world
        .shelf
        .files
        .insert("mixer/manifest".to_owned(), b"nonsense".to_vec())
        .expect("it was there");
    assert!(matches!(
        world.check("mixer"),
        Err(CheckError::Manifest(ManifestError::NotAManifest))
    ));
    world.shelf.files.insert("mixer/manifest".to_owned(), good);
    world.shelf.files.remove("mixer/setup-2.0.1.exe");
    assert!(matches!(
        world.check("mixer"),
        Err(CheckError::Feed(FeedError::Status(404)))
    ));
}

/// The accepted limit of decision D-17, and where it ends.
#[test]
fn a_feed_that_lies_can_end_a_feature_and_offer_an_old_release() {
    let mut world = World::new();
    world.installation.version = crate::parse_version("2.1.0-video.3").expect("a version");
    world.installation.build = Channel::parse("video").expect("a channel");
    world.publish("stable", "2.0.0", 100, b"has a hole");
    let old = world.shelf.files["stable/manifest"].clone();
    let lie = |world: &mut World| {
        world
            .shelf
            .files
            .insert("stable/manifest".to_owned(), old.clone());
    };
    world.day = 9;
    world.publish("stable", "2.0.5", 100, b"has none");
    world
        .shelf
        .refusals
        .insert("video/manifest".to_owned(), 410);
    assert!(matches!(
        world.check("video"),
        Err(CheckError::FeatureGone(_))
    ));
    // This client never asked `stable`: it cannot know that there is a newer
    // one than what it is given.
    lie(&mut world);
    assert!(matches!(
        world.check("stable"),
        Ok(Found::Ready(staged)) if staged.version == Version::new(2, 0, 0)
    ));
    // One whose data is newer is not offered it.
    world.installation.data = 2;
    assert_eq!(
        world.check("stable").expect("checked"),
        Found::DataTooNew(Version::new(2, 0, 0))
    );
    world.installation.data = 1;
    // Nor one that saw the newer release, once.
    world.publish("stable", "2.0.5", 100, b"has none");
    assert!(matches!(world.check("stable"), Ok(Found::Ready(_))));
    lie(&mut world);
    assert!(matches!(
        world.check("stable"),
        Err(CheckError::Replayed { .. })
    ));
    // And one the release key did not sign is offered to nobody.
    world.secret = ReleaseSecret::generate().expect("a key");
    assert!(matches!(
        world.check("stable"),
        Err(CheckError::Manifest(ManifestError::BadSignature))
    ));
}
