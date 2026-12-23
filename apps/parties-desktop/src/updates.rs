//! The updater of the client: it looks for a newer version, fetches it in
//! the background, and has it installed when the user says so.
//!
//! What makes an update trustworthy is in `parties-update`, which this
//! drives; here is when it happens and what the window is told.
//!
//! # When
//!
//! A check runs a moment after the start and every few hours from then on,
//! when the user asks for one, and when they follow another channel. It
//! runs on the blocking pool: the feed is plain blocking HTTPS. A check
//! that fails is repeated sooner than the next one is due.
//!
//! # A feature that was removed
//!
//! The feed says that the feature the client follows is gone: the client
//! follows `stable` or `beta` again, tells the window, which says so and keeps
//! it, and looks there at once. A feed that fails in any other way, or does
//! not know the feature, changes nothing of what is followed.
//!
//! # It never restarts by itself
//!
//! An update that is ready waits, for days if need be. The one way to its
//! installation is [`Updater::install`], and the one caller of that is the
//! button in the window, which asks a second time while the user is in a
//! voice room (`parties_ui::live`, `RestartToUpdate`). What comes then
//! waits until this client has ended; it does not end it. On Windows that is
//! an installer, a program of its own; on a Mac this client puts the new one
//! in its own place first ([`Installer`]). That takes seconds, in which the
//! user may join a voice room: nobody asked them about that call, so the
//! installation stops, the client goes on, and the update stays ready.
//!
//! # Who has one
//!
//! [`UpdateSetup::of_this_build`]: a client that is where an update can
//! replace it ([`crate::os::is_installed`]), on the user's own data
//! directory, built with the address of a feed and a release key. Any other
//! has no updater, and its window says nothing about updates.

use core::fmt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime};

use parties_ui::model::UpdateState;
use parties_update::check::{CheckError, Checker, Found};
use parties_update::choice::Installation;
use parties_update::features::{self, Feature};
use parties_update::feed::{Feed, HttpsFeed};
use parties_update::made_for::{MARK_LEN, mark};
use parties_update::manifest::PLATFORM;
use parties_update::staging::{StageError, Staged, Staging};
use parties_update::{Channel, FeatureName, Follows, ReleaseKey, UpdateConfig, Version};
use tokio::sync::Notify;

use crate::l10n::msg;
use crate::os::is_installed;

pub mod fake;
mod installer;

pub use installer::{Installer, MayEnd, StartError, Update};

/// The file the installer writes down what it did in, in the folder of
/// the downloads.
pub const SETUP_LOG: &str = "setup.log";

/// The age from which a manifest is mentioned in the log.
const OLD_MANIFEST: Duration = Duration::from_secs(90 * 24 * 60 * 60);

/// What this client was made for, in its executable for whoever packs it
/// ([`parties_update::made_for`]). Nothing here reads it: `used` and the
/// reference in [`UpdateSetup::of_this_build`] keep the compiler and the
/// linker from leaving it out.
#[used]
static MADE_FOR: [u8; MARK_LEN] = mark(
    option_env!("PARTIES_UPDATE_FEED"),
    option_env!("PARTIES_UPDATE_KEY"),
    option_env!("PARTIES_UPDATE_CHANNEL"),
);

/// When checks run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pace {
    /// From the start of the client to the first check: the start itself
    /// has more important things to do with the disk and the network.
    pub first: Duration,
    /// From one check to the next.
    pub period: Duration,
    /// From a check that failed to the next.
    pub retry: Duration,
}

impl Default for Pace {
    fn default() -> Self {
        Self {
            first: Duration::from_secs(15),
            period: Duration::from_secs(4 * 60 * 60),
            retry: Duration::from_secs(20 * 60),
        }
    }
}

/// What an updater is made of.
#[derive(Clone)]
pub struct UpdateSetup {
    /// Where updates come from.
    pub feed: Arc<dyn Feed>,
    /// Whose manifests count.
    pub key: ReleaseKey,
    /// Who must have signed the update, in a build that expects somebody.
    pub publisher: Option<String>,
    /// The version that runs.
    pub version: Version,
    /// The channel the client that runs was made for.
    pub build: Channel,
    /// The version of the data of this client: one that reads only an older
    /// form of it is not offered.
    pub data: u32,
    /// The platform, as a manifest names it.
    pub platform: String,
    /// When checks run.
    pub pace: Pace,
}

impl fmt::Debug for UpdateSetup {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("UpdateSetup")
            .field("key", &self.key)
            .field("publisher", &self.publisher)
            .field("version", &self.version)
            .field("build", &self.build)
            .field("data", &self.data)
            .field("platform", &self.platform)
            .field("pace", &self.pace)
            .finish_non_exhaustive()
    }
}

impl UpdateSetup {
    /// The updater of this build in the client that runs `executable`, if
    /// it has one. `may_register` says that the client runs on the user's
    /// own data directory ([`crate::policy::may_register`]): a trial does
    /// not replace what is installed.
    #[must_use]
    pub fn of_this_build(executable: Option<&Path>, may_register: bool) -> Option<Self> {
        core::hint::black_box(&MADE_FOR);
        let config = UpdateConfig::read(
            option_env!("PARTIES_UPDATE_FEED"),
            option_env!("PARTIES_UPDATE_KEY"),
            option_env!("PARTIES_UPDATE_CHANNEL"),
            option_env!("PARTIES_UPDATE_PUBLISHER"),
        );
        let config = match config {
            Ok(config) => config?,
            Err(error) => {
                tracing::error!(%error, "this build cannot update itself");
                return None;
            }
        };
        if !may_register || !executable.is_some_and(is_installed) {
            return None;
        }
        Some(Self {
            feed: Arc::new(HttpsFeed::new(config.feed)),
            key: config.key,
            publisher: config.publisher,
            version: parties_update::parse_version(env!("CARGO_PKG_VERSION"))?,
            build: config.channel,
            data: parties_store::SCHEMA_VERSION,
            platform: PLATFORM.to_owned(),
            pace: Pace::default(),
        })
    }
}

/// What the updater says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Said {
    /// What it does or found.
    State(UpdateState),
    /// The feature the client followed is not on the feed any more, and is
    /// not followed any more.
    FeatureRemoved(FeatureName),
}

/// Told what the updater does or found.
pub type Say = Box<dyn Fn(Said) + Send + Sync>;

/// Why the update was not installed, in words for the user. The client
/// goes on as it was.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum InstallError {
    /// There is no update.
    #[error("{}", msg::update_nothing())]
    Nothing,
    /// The file changed since it was fetched.
    #[error("{}", msg::update_damaged())]
    Damaged,
    /// It is not signed by the publisher this build expects.
    #[error("{}", msg::update_publisher())]
    Publisher,
    /// This user may not change the folder the client is in.
    #[error("{}", msg::update_folder())]
    Folder,
    /// It does not run on this version of the system.
    #[error("{}", msg::update_system())]
    System,
    /// The user joined a voice room since they asked for it.
    #[error("{}", msg::update_in_call())]
    InCall,
    /// The system would not start it, or it is not what its manifest says.
    #[error("{}", msg::update_not_started())]
    Start,
}

impl From<&StartError> for InstallError {
    fn from(error: &StartError) -> Self {
        match error {
            StartError::Folder(_) => Self::Folder,
            StartError::Publisher(_) => Self::Publisher,
            StartError::System(_) => Self::System,
            StartError::InCall => Self::InCall,
            StartError::Service(_) => Self::Start,
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The updater of a client that runs.
pub struct Updater {
    setup: UpdateSetup,
    staging: Staging,
    installer: Arc<dyn Installer>,
    say: Say,
    /// What the client follows. [`Self::follow`] may be called by whoever
    /// `say` waits for: nothing is said while this is locked.
    follows: Mutex<Follows>,
    /// A check is wanted now.
    wanted: Notify,
    /// What a restart installs.
    ready: Mutex<Option<Staged>>,
    /// The update is being installed, or was: this client is on its way out.
    installing: AtomicBool,
    stopping: AtomicBool,
}

impl fmt::Debug for Updater {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Updater")
            .field("setup", &self.setup)
            .field("staging", &self.staging)
            .finish_non_exhaustive()
    }
}

impl Updater {
    /// An updater that keeps its downloads in `folder`. Nothing happens
    /// before [`Self::run`].
    #[must_use]
    pub fn new(
        setup: UpdateSetup,
        folder: PathBuf,
        follows: Follows,
        installer: Arc<dyn Installer>,
        say: Say,
    ) -> Self {
        Self {
            setup,
            staging: Staging::new(folder),
            installer,
            say,
            follows: Mutex::new(follows),
            wanted: Notify::new(),
            ready: Mutex::new(None),
            installing: AtomicBool::new(false),
            stopping: AtomicBool::new(false),
        }
    }

    fn say_state(&self, state: UpdateState) {
        (self.say)(Said::State(state));
    }

    /// Checks for updates until the updater is stopped.
    pub async fn run(self: Arc<Self>) {
        self.say_state(UpdateState::Checking);
        let mut wait = self.setup.pace.first;
        let mut cleaned = false;
        loop {
            tokio::select! {
                () = tokio::time::sleep(wait) => {}
                () = self.wanted.notified() => {}
            }
            if self.stopping.load(Ordering::Acquire) {
                return;
            }
            let this = Arc::clone(&self);
            // Before anything can be ready to be installed.
            let clean = !core::mem::replace(&mut cleaned, true);
            let checked = tokio::task::spawn_blocking(move || {
                if clean {
                    this.installer.clean_up(this.staging.root());
                }
                this.check()
            });
            let Ok(answered) = checked.await else {
                return;
            };
            wait = if answered {
                self.setup.pace.period
            } else {
                self.setup.pace.retry
            };
        }
    }

    /// Looks for an update now.
    pub fn check_now(&self) {
        self.wanted.notify_one();
    }

    /// The client follows this from now on. When updates come from another
    /// channel by it, a download from the one before stops, and what it had
    /// ready is not offered any more, whether or not the check that follows
    /// gets an answer.
    pub fn follow(&self, follows: Follows) {
        let mut followed = lock(&self.follows);
        let changed = followed.channel() != follows.channel();
        *followed = follows;
        if changed {
            *lock(&self.ready) = None;
            self.wanted.notify_one();
        }
    }

    fn channel(&self) -> Channel {
        lock(&self.follows).channel()
    }

    /// The features with a build for this platform. Blocks. `None` when the
    /// feed came to no answer.
    pub fn features(&self) -> Option<Vec<Feature>> {
        match features::fetch(&*self.setup.feed) {
            Ok(mut listed) => {
                listed.retain(|feature| feature.runs_on(&self.setup.platform));
                Some(listed)
            }
            Err(error) => {
                tracing::warn!(%error, "the features could not be listed");
                None
            }
        }
    }

    /// Ends [`Self::run`], and a download at its next piece.
    pub fn stop(&self) {
        self.stopping.store(true, Ordering::Release);
        self.wanted.notify_one();
    }

    /// One check. Blocks. Says whether it came to an answer.
    fn check(&self) -> bool {
        if self.installing.load(Ordering::Acquire) {
            // The folder of the version that is being installed stays.
            return true;
        }
        let channel = self.channel();
        // What is ready stays on show while the next check runs, and when
        // that fails.
        if lock(&self.ready).is_none() {
            self.say_state(UpdateState::Checking);
        }
        let rollout = match self.staging.rollout_id() {
            Ok(rollout) => rollout,
            Err(error) => {
                tracing::warn!(%error, "no update check: the system gives no random numbers");
                self.say_state(UpdateState::Failed);
                return false;
            }
        };
        let installation = Installation {
            version: self.setup.version.clone(),
            build: self.setup.build.clone(),
            data: self.setup.data,
            platform: self.setup.platform.clone(),
            rollout,
        };
        let downloading = AtomicBool::new(false);
        let found = Checker {
            feed: &*self.setup.feed,
            key: &self.setup.key,
            staging: &self.staging,
            installation: &installation,
        }
        .check(&channel, &|version| {
            if !downloading.swap(true, Ordering::AcqRel) {
                // The one before it, if any, is gone from the disk.
                *lock(&self.ready) = None;
                tracing::info!(%version, "fetching an update");
                self.say_state(UpdateState::Downloading(version.to_string()));
            }
            !self.stopping.load(Ordering::Acquire) && self.channel() == channel
        });
        let (ready, state) = match found {
            Ok(Found::UpToDate) => (None, UpdateState::UpToDate),
            Ok(Found::HeldBack(version)) => (None, UpdateState::HeldBack(version.to_string())),
            Ok(Found::Ready(staged)) => {
                let state = UpdateState::Ready(staged.version.to_string());
                (Some(staged), state)
            }
            Ok(Found::DataTooNew(version)) => (None, UpdateState::DataTooNew(version.to_string())),
            // The client ends, or follows another channel.
            Err(CheckError::Stage(StageError::Stopped)) => return false,
            Err(CheckError::FeatureGone(feature)) => {
                self.leave_removed(feature, &channel);
                return false;
            }
            Err(error) => {
                tracing::warn!(%error, "the update check failed");
                if self.channel() == channel && lock(&self.ready).is_none() {
                    self.say_state(UpdateState::Failed);
                }
                return false;
            }
        };
        {
            let followed = lock(&self.follows);
            if followed.channel() != channel {
                // The answer of a channel the user left meanwhile.
                return false;
            }
            *lock(&self.ready) = ready;
        }
        tracing::info!(?state, "checked for updates");
        self.note_an_old_manifest(&channel);
        self.say_state(state);
        true
    }

    /// The feature of `channel` is gone from the feed: the client follows
    /// `stable` or `beta` again, and looks there at once. Not when the user
    /// left it meanwhile.
    fn leave_removed(&self, feature: FeatureName, channel: &Channel) {
        {
            let mut followed = lock(&self.follows);
            if followed.channel() != *channel {
                return;
            }
            *followed = followed.without_feature();
            *lock(&self.ready) = None;
        }
        tracing::info!(%feature, "the feature was removed from the feed");
        (self.say)(Said::FeatureRemoved(feature));
        self.wanted.notify_one();
    }

    /// Writes down that the feed had nothing new for a long time. It is no
    /// error: the release key is offline, and a manifest is signed when
    /// there is a release. It may also be a feed that somebody holds back.
    fn note_an_old_manifest(&self, channel: &Channel) {
        if let Some(signed) = self.staging.newest(channel)
            && signed.age(SystemTime::now()) > OLD_MANIFEST
        {
            tracing::warn!(%signed, "the update feed has had nothing new for a long time");
        }
    }

    /// Installs the update that is ready, as far as that goes while this
    /// client runs. Blocks. `true` when it did: the caller then ends the
    /// client, which the rest waits for. `false` when another call is at it
    /// already.
    ///
    /// The package is verified once more, through a handle that keeps it
    /// from being changed, and used while that handle is held. `may_end`
    /// says whether the client may end now: it is asked late, because all
    /// of that takes time.
    ///
    /// # Errors
    ///
    /// An [`InstallError`]: the client is as it was.
    pub fn install(&self, may_end: MayEnd<'_>) -> Result<bool, InstallError> {
        let Some(staged) = lock(&self.ready).clone() else {
            return Err(InstallError::Nothing);
        };
        if self.installing.swap(true, Ordering::AcqRel) {
            // Pressed twice. The first one may still fail, so this says
            // nothing about the client having to end.
            return Ok(false);
        }
        let started = self.start(&staged, may_end);
        if let Err(error) = started {
            self.installing.store(false, Ordering::Release);
            if error == InstallError::Damaged {
                *lock(&self.ready) = None;
                self.check_now();
            }
        }
        started.map(|()| true)
    }

    fn start(&self, staged: &Staged, may_end: MayEnd<'_>) -> Result<(), InstallError> {
        let locked = staged.lock().map_err(|error| {
            tracing::warn!(%error, "the update is not what was fetched");
            InstallError::Damaged
        })?;
        if let Some(publisher) = &self.setup.publisher
            && !self
                .installer
                .is_signed_by(locked.file(), locked.path(), publisher)
        {
            tracing::error!("the update is not signed by the expected publisher");
            return Err(InstallError::Publisher);
        }
        tracing::info!(version = %staged.version, "installing the update");
        let update = Update {
            package: locked.path(),
            version: &staged.version,
            // Only the way into a feature or out of it leads to an older
            // version, and the user has just asked for it to be installed.
            allow_older: staged.version < self.setup.version,
            publisher: self.setup.publisher.as_deref(),
            downloads: self.staging.root(),
        };
        let started = if may_end() {
            self.installer.start(&update, may_end)
        } else {
            Err(StartError::InCall)
        };
        let started = started.map_err(|error| {
            tracing::warn!(%error, "the update was not installed");
            InstallError::from(&error)
        });
        // Held until the system has the program, which it then keeps from
        // being written itself, or until the image was read.
        drop(locked);
        started
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_copy_nobody_installed_does_not_update_itself() {
        // Whatever this was built with: a test is no installed client.
        let own = std::env::current_exe().expect("known");
        assert!(UpdateSetup::of_this_build(Some(&own), true).is_none());
        assert!(UpdateSetup::of_this_build(None, true).is_none());
    }
}
