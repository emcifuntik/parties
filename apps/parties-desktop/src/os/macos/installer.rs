//! Putting a new client in the place of this one.
//!
//! The client is a bundle, `Parties.app` or whatever the user called it, in
//! a folder of their choice, and the package is the disk image people
//! download. There is no program that installs: this client does it itself,
//! and ends afterwards.
//!
//! 1. A private folder is made beside the bundle, so on the same volume.
//! 2. The image is opened in the private folder of the downloads, the bundle
//!    is copied out of it into the folder beside the client, and the image
//!    is closed.
//! 3. The **copy** is checked: that it is this client, in the version of the
//!    manifest, whole and signed, by the publisher if the build names one,
//!    and for the version of macOS that runs.
//! 4. The two bundles change places in one step of the file system
//!    (`renameatx_np` with `RENAME_SWAP`). Before it the old client is at the
//!    path of the app, after it the new one, and never nothing or a half. A
//!    volume that cannot do that keeps its old client, and so does a user
//!    who joined a voice room meanwhile.
//! 5. The new client starts once this one has ended ([`super::relaunch`]).
//!
//! The old client runs from the private folder until it ends, so the folder
//! stays that long: the new client removes it ([`Installer::clean_up`]). An
//! attempt that was interrupted leaves the same folder, and the next start
//! or attempt removes it.

use std::fs::{self, DirBuilder, File};
use std::io;
use std::os::unix::fs::{DirBuilderExt as _, MetadataExt as _};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use objc2_foundation::NSProcessInfo;
use parties_update::mac;
use rustix::fs::{CWD, RenameFlags, StatVfsMountFlags, renameat_with, statvfs};
use rustix::io::Errno;

use super::disk_image::{self, OpenImage};
use super::relaunch::Relaunch;
use super::tools::run;
use crate::services::ServiceError;
use crate::updates::{Installer, MayEnd, StartError, Update};

#[cfg(test)]
mod tests;

/// The folder the image is opened as, in the folder of the downloads.
const VOLUME: &str = "volume";
/// The folder beside the client, with the number of the user after it: two
/// users of one Mac may update the client they share.
const WORK_FOLDER: &str = ".parties-update-";

/// How long the bundle may take to be copied.
const COPY_LIMIT: Duration = Duration::from_secs(120);
/// How long `codesign` may take to look at it.
const CHECK_LIMIT: Duration = Duration::from_secs(60);

/// Whether an update can replace the client that runs `executable`: it is
/// in a bundle, where the user put it, and not on a volume nobody can write
/// to, such as the disk image it came in.
#[must_use]
pub fn is_installed(executable: &Path) -> bool {
    let executable = real(executable);
    mac::app_of(&executable).is_some_and(|app| {
        statvfs(app).is_ok_and(|volume| !volume.f_flag.contains(StatVfsMountFlags::RDONLY))
    })
}

/// The path as the file system knows it: the bundle itself is replaced, not
/// a link to it.
fn real(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_owned())
}

/// Which file is at `path`, whatever it is called.
fn file_at(path: &Path) -> Option<(u64, u64)> {
    let found = fs::symlink_metadata(path).ok()?;
    Some((found.dev(), found.ino()))
}

/// Replaces the bundle of the client that runs.
#[derive(Clone, Debug)]
pub struct SystemInstaller {
    executable: PathBuf,
    /// The file that runs.
    running: Option<(u64, u64)>,
}

impl SystemInstaller {
    /// The installer of the client that runs `executable`, asked for at its
    /// start.
    #[must_use]
    pub fn new(executable: &Path) -> Self {
        let executable = real(executable);
        Self {
            running: file_at(&executable),
            executable,
        }
    }

    /// The bundle of this client. The user may have moved it since it
    /// started, or put another version in its place by hand: then what is
    /// there is not replaced.
    fn app(&self) -> Result<&Path, ServiceError> {
        if self.running.is_none() || file_at(&self.executable) != self.running {
            return Err(ServiceError::Failed(
                "the client is not where it was started".to_owned(),
            ));
        }
        mac::app_of(&self.executable)
            .ok_or_else(|| ServiceError::Failed("the client is in no bundle".to_owned()))
    }

    /// [`Installer::start`]; `prepare` arranges the start of the new client
    /// at the path it is given ([`Relaunch::prepare`]).
    fn install(
        &self,
        update: &Update<'_>,
        may_end: MayEnd<'_>,
        prepare: impl FnOnce(&Path) -> Result<Relaunch, ServiceError>,
    ) -> Result<(), StartError> {
        let app = self.app()?;
        let mut work = WorkFolder::make(app)?;
        let new = work.path.join(mac::APP);
        take_out(update, &new)?;
        check(&new, update, system_version())?;
        flush(&new).map_err(ServiceError::failed)?;
        let mut relaunch = prepare(app)?;
        // Again, right before it counts: all of that took its time.
        self.app()?;
        if !may_end() {
            return Err(StartError::InCall);
        }
        swap(&new, app)?;
        if let Err(error) = relaunch.allow() {
            // Nobody would start the new client: this one goes on, from
            // where it was.
            work.keep = swap(&new, app).is_err();
            return Err(error.into());
        }
        work.keep = true;
        relaunch.when_this_process_ended();
        tracing::info!(version = %update.version, "the new client is in its place");
        Ok(())
    }
}

impl Installer for SystemInstaller {
    /// The image is signed as well as the bundle in it, which
    /// [`Self::start`] asks about itself.
    fn is_signed_by(&self, _file: &File, path: &Path, publisher: &str) -> bool {
        signed_by(path, publisher)
            .inspect_err(|error| tracing::warn!(%error, "the signature of the image"))
            .is_ok()
    }

    fn start(&self, update: &Update<'_>, may_end: MayEnd<'_>) -> Result<(), StartError> {
        self.install(update, may_end, Relaunch::prepare)
    }

    fn clean_up(&self, downloads: &Path) {
        disk_image::close(&downloads.join(VOLUME));
        if let Some(folder) = mac::app_of(&self.executable).and_then(work_folder) {
            remove(&folder);
        }
    }
}

/// Copies the bundle out of the image of `update` to `new`.
fn take_out(update: &Update<'_>, new: &Path) -> Result<(), ServiceError> {
    let image = OpenImage::open(update.package, &update.downloads.join(VOLUME))?;
    let app = image.volume().join(mac::APP);
    // Not a link, which would lead out of the image.
    if !fs::symlink_metadata(&app).is_ok_and(|found| found.is_dir()) {
        return Err(ServiceError::Failed(format!(
            "the image has no {}",
            mac::APP
        )));
    }
    // With all that belongs to its signature.
    run(
        Command::new("/usr/bin/ditto").arg(&app).arg(new),
        COPY_LIMIT,
    )?;
    Ok(())
}

/// The version of macOS that runs: major, minor and patch.
fn system_version() -> [u32; 3] {
    let version = NSProcessInfo::processInfo().operatingSystemVersion();
    [
        version.majorVersion,
        version.minorVersion,
        version.patchVersion,
    ]
    .map(|part| u32::try_from(part).unwrap_or_default())
}

/// Checks that the bundle `new` is the client `update` speaks of, and that
/// the version `system` of macOS starts it.
fn check(new: &Path, update: &Update<'_>, system: [u32; 3]) -> Result<(), StartError> {
    codesign(
        &["--deep", "--strict"],
        &mac::client_requirement(update.version),
        new,
    )?;
    if let Some(publisher) = update.publisher {
        signed_by(new, publisher).map_err(|error| StartError::Publisher(error.to_string()))?;
    }
    // Once the old client is gone from its place, one that does not start
    // could not be replaced by an update any more.
    codesign(&[], &mac::system_requirement(system), new)
        .map_err(|error| StartError::System(error.to_string()))
}

/// Whether `path`, a bundle or an image, is signed by the developer team
/// `publisher`.
fn signed_by(path: &Path, publisher: &str) -> Result<(), ServiceError> {
    let team = mac::team_requirement(publisher).ok_or_else(|| {
        ServiceError::Failed("the publisher of this build is no developer team".to_owned())
    })?;
    codesign(&["--strict"], &team, path)
}

/// Has the system check the signature of `path`, and that it meets
/// `requirement`.
fn codesign(options: &[&str], requirement: &str, path: &Path) -> Result<(), ServiceError> {
    run(
        Command::new("/usr/bin/codesign")
            .arg("--verify")
            .args(options)
            .arg(format!("-R={requirement}"))
            .arg(path),
        CHECK_LIMIT,
    )?;
    Ok(())
}

/// Writes every file under `folder` through to the disk, so that a power
/// cut after the change of places finds a whole client.
fn flush(folder: &Path) -> io::Result<()> {
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        if kind.is_dir() {
            flush(&entry.path())?;
        } else if kind.is_file() {
            File::open(entry.path())?.sync_all()?;
        }
    }
    File::open(folder)?.sync_all()
}

/// Lets the two bundles change places, in one step.
fn swap(new: &Path, app: &Path) -> Result<(), StartError> {
    renameat_with(CWD, new, CWD, app, RenameFlags::EXCHANGE).map_err(|error| match error {
        // The bundle belongs to another user of this Mac.
        Errno::ACCESS => StartError::Folder(error.to_string()),
        _ => ServiceError::failed(error).into(),
    })
}

/// The private folder beside a client, which goes with its content unless
/// it is kept.
struct WorkFolder {
    path: PathBuf,
    keep: bool,
}

impl WorkFolder {
    /// Makes the one of the client `app`, in place of what an earlier
    /// attempt left.
    fn make(app: &Path) -> Result<Self, StartError> {
        let path = work_folder(app)
            .ok_or_else(|| ServiceError::Failed("the client is in no folder".to_owned()))?;
        remove(&path);
        // It fails when anything is there: the folder is always a new one,
        // made here.
        match DirBuilder::new().mode(0o700).create(&path) {
            Ok(()) => Ok(Self { path, keep: false }),
            Err(error) => Err(match error.kind() {
                io::ErrorKind::PermissionDenied | io::ErrorKind::ReadOnlyFilesystem => {
                    StartError::Folder(error.to_string())
                }
                _ => ServiceError::failed(error).into(),
            }),
        }
    }
}

impl Drop for WorkFolder {
    fn drop(&mut self) {
        if !self.keep {
            remove(&self.path);
        }
    }
}

/// Where the private folder beside the client `app` is, for this user.
fn work_folder(app: &Path) -> Option<PathBuf> {
    let user = rustix::process::getuid().as_raw();
    Some(app.parent()?.join(format!("{WORK_FOLDER}{user}")))
}

/// Removes the private folder `folder`, if it is there. Anything else of
/// that name was not made here and stays.
fn remove(folder: &Path) {
    if fs::symlink_metadata(folder).is_ok_and(|found| found.is_dir())
        && let Err(error) = fs::remove_dir_all(folder)
    {
        tracing::warn!(%error, "what an update left behind could not be removed");
    }
}
