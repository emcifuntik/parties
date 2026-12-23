//! A feed of updates in memory, and the releases on it: signed with a key made
//! for the test.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{Cursor, Read};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use parties_desktop::shell::{Setup, Shell};
use parties_desktop::updates::{Pace, UpdateSetup};
use parties_store::SCHEMA_VERSION;
use parties_ui::model::{ShellState, UpdateState};
use parties_update::features::{self, Feature};
use parties_update::feed::{Feed, FeedError, FeedFile};
use parties_update::{
    Channel, FeatureName, Manifest, Package, ReleaseSecret, SignedAt, parse_version,
};
use sha2::{Digest as _, Sha256};

use super::{setup, shows};

pub const PLATFORM: &str = "test-platform";

/// A feed in memory. Without a network it fails every request. It knows which
/// channels were deleted: a file of those is gone, and any other it does not
/// have is not found.
#[derive(Default)]
pub struct Shelf {
    files: Mutex<BTreeMap<String, Vec<u8>>>,
    deleted: Mutex<BTreeSet<String>>,
    fetched: Mutex<Vec<String>>,
    offline: AtomicBool,
}

impl Feed for Shelf {
    fn open(&self, file: FeedFile<'_>) -> Result<Box<dyn Read + Send>, FeedError> {
        let name = file.path().ok_or(FeedError::Name)?;
        self.fetched.lock().expect("the list").push(name.clone());
        if self.offline.load(Ordering::Acquire) {
            return Err(FeedError::Status(503));
        }
        let files = self.files.lock().expect("the files");
        let deleted = self.deleted.lock().expect("the channels");
        let folder = name.split('/').next().unwrap_or_default();
        let missing = if deleted.contains(folder) { 410 } else { 404 };
        let bytes = files.get(&name).ok_or(FeedError::Status(missing))?;
        Ok(Box::new(Cursor::new(bytes.clone())))
    }
}

pub struct Releases {
    shelf: Arc<Shelf>,
    secret: ReleaseSecret,
}

impl Releases {
    pub fn new() -> Self {
        Self {
            shelf: Arc::default(),
            secret: ReleaseSecret::generate().expect("a key"),
        }
    }

    /// Publishes `version` in `channel`, whose client reads the data of
    /// this one.
    pub fn publish(&self, channel: &Channel, version: &str) {
        self.publish_with(channel, version, SCHEMA_VERSION);
    }

    /// The same for a client that reads the data in the version `data`.
    pub fn publish_with(&self, channel: &Channel, version: &str, data: u32) {
        let bytes = format!("the installer of {version}").into_bytes();
        let name = format!("setup-{version}.exe");
        let manifest = Manifest {
            channel: channel.clone(),
            signed: SignedAt::of(SystemTime::now()).expect("a moment"),
            version: parse_version(version).expect("a version"),
            data,
            rollout: 100,
            packages: vec![Package {
                platform: PLATFORM.to_owned(),
                size: bytes.len() as u64,
                sha256: Sha256::digest(&bytes).into(),
                name: name.clone(),
            }],
        };
        let sealed = manifest.seal(&self.secret).expect("sealed");
        self.put(FeedFile::Manifest(channel), sealed);
        self.put(FeedFile::Package(channel, &name), bytes);
    }

    /// Lists features, each with the platforms it has builds for.
    pub fn list(&self, features: &[(&str, &[&str])]) {
        let listed: Vec<Feature> = features
            .iter()
            .map(|(name, platforms)| Feature {
                name: FeatureName::parse(name).expect("a name"),
                version: parse_version("2.1.0").expect("a version"),
                signed: SignedAt::of(SystemTime::now()).expect("a moment"),
                platforms: platforms.iter().map(|&it| it.to_owned()).collect(),
            })
            .collect();
        let list = features::write(&listed).expect("a list");
        self.put(FeedFile::Features, list.into_bytes());
    }

    fn put(&self, file: FeedFile<'_>, bytes: Vec<u8>) {
        let mut files = self.shelf.files.lock().expect("the files");
        files.insert(file.path().expect("a place"), bytes);
    }

    /// Deletes `channel` with everything in it.
    pub fn delete(&self, channel: &Channel) {
        let folder = format!("{channel}/");
        let mut files = self.shelf.files.lock().expect("the files");
        files.retain(|name, _| !name.starts_with(&folder));
        let mut deleted = self.shelf.deleted.lock().expect("the channels");
        deleted.insert(channel.to_string());
    }

    pub fn offline(&self, offline: bool) {
        self.shelf.offline.store(offline, Ordering::Release);
    }

    pub fn fetched(&self) -> usize {
        self.shelf.fetched.lock().expect("the list").len()
    }

    /// How often the file `name` was asked for.
    pub fn asked_for(&self, name: &str) -> usize {
        let fetched = self.shelf.fetched.lock().expect("the list");
        fetched.iter().filter(|asked| *asked == name).count()
    }

    /// A start of version 2.0.0, built for `stable`, with this feed.
    pub fn setup(&self, data: &Path) -> Setup {
        Setup {
            updates: Some(UpdateSetup {
                feed: self.shelf.clone(),
                key: self.secret.public(),
                publisher: None,
                version: parse_version("2.0.0").expect("a version"),
                build: Channel::Stable,
                data: SCHEMA_VERSION,
                platform: PLATFORM.to_owned(),
                // One check at the start; the others are asked for.
                pace: Pace {
                    first: Duration::ZERO,
                    period: Duration::from_secs(3600),
                    retry: Duration::from_secs(3600),
                },
            }),
            ..setup(data, false)
        }
    }
}

pub fn state_of(state: &ShellState) -> Option<&UpdateState> {
    state.app.updates.as_ref().map(|updates| &updates.state)
}

pub async fn shows_update(shell: &Shell, wanted: &UpdateState) {
    shows(&shell.model(), &format!("{wanted:?}"), |state| {
        state_of(state) == Some(wanted)
    })
    .await;
}

pub fn ready(version: &str) -> UpdateState {
    UpdateState::Ready(version.to_owned())
}
