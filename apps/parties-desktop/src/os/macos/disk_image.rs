//! A disk image that is open for a moment, where nobody sees it.

use std::fs::{self, DirBuilder};
use std::os::unix::fs::{DirBuilderExt as _, MetadataExt as _};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use super::tools::{ToolError, run};
use crate::services::ServiceError;

pub(super) const HDIUTIL: &str = "/usr/bin/hdiutil";
/// How long the system may take to check an image and to open it.
const ATTACH_LIMIT: Duration = Duration::from_secs(120);
/// How long it may take to close one.
const DETACH_LIMIT: Duration = Duration::from_secs(30);
/// How long an image is waited for whose opening was given up. A helper of
/// the system opens it, and finishes that although `hdiutil` is gone: it
/// took 0.1 seconds where that was tried
/// (`docs/spikes/001-macos-updates.md`). Far more than that, for a slow
/// machine: nothing waits for it but the thread of an installation that has
/// failed after [`ATTACH_LIMIT`].
const LATE: Duration = Duration::from_secs(30);
/// How often it is looked for.
const LOOK: Duration = Duration::from_millis(10);

/// An image that is open. It is closed when this goes.
#[derive(Debug)]
pub struct OpenImage {
    volume: PathBuf,
}

impl OpenImage {
    /// Opens `image` for reading only, as the folder `volume`, which is in
    /// a private folder and is made here. The Finder does not show it.
    ///
    /// # Errors
    ///
    /// What the system reports. Nothing is open then, unless the system
    /// opens the image long after it was given up: that is closed by the
    /// next attempt, or by [`close`] at the next start.
    pub fn open(image: &Path, volume: &Path) -> Result<Self, ServiceError> {
        Self::opened_by(&mut attach(image, volume), volume, ATTACH_LIMIT, LATE)
    }

    /// Runs `attach`, which opens an image as the folder `volume`, for
    /// `limit` at most, and waits for one that opens after that for `late`.
    fn opened_by(
        attach: &mut Command,
        volume: &Path,
        limit: Duration,
        late: Duration,
    ) -> Result<Self, ServiceError> {
        close(volume);
        DirBuilder::new()
            .mode(0o700)
            .create(volume)
            .map_err(ServiceError::failed)?;
        // From here on what is open there is closed again, also when the
        // system opened it and says it did not.
        let open = Self {
            volume: volume.to_owned(),
        };
        if let Err(error) = run(attach, limit) {
            if matches!(error, ToolError::Stopped(_)) {
                // The folder has to be there as long: the system also opens
                // the image where the folder was.
                wait_for(volume, late);
            }
            return Err(error.into());
        }
        if is_open(volume) {
            Ok(open)
        } else {
            Err(ServiceError::Failed(
                "the image has no volume that could be opened".to_owned(),
            ))
        }
    }

    /// The folder its content is in.
    #[must_use]
    pub fn volume(&self) -> &Path {
        &self.volume
    }
}

impl Drop for OpenImage {
    fn drop(&mut self) {
        close(&self.volume);
    }
}

/// Opens `image` as the folder `volume`.
fn attach(image: &Path, volume: &Path) -> Command {
    let mut command = Command::new(HDIUTIL);
    command
        .args(["attach", "-readonly", "-nobrowse", "-noautoopen"])
        .arg("-mountpoint")
        .arg(volume)
        .arg(image);
    command
}

/// Closes what is open as `volume`, if anything is, and removes the folder.
/// Also what a client left open that was ended in the middle.
pub fn close(volume: &Path) {
    if is_open(volume) {
        let detach = |force: &[&str]| {
            run(
                Command::new(HDIUTIL).arg("detach").args(force).arg(volume),
                DETACH_LIMIT,
            )
        };
        // Another program may be looking into it: it is read only, so
        // nothing is lost when it is closed under its hands.
        if let Err(error) = detach(&[]).or_else(|_| detach(&["-force"])) {
            tracing::warn!(%error, "the disk image of the update stays open");
            return;
        }
    }
    // Only an empty folder goes this way.
    let _ = fs::remove_dir(volume);
}

/// Waits until something is open as `volume`, for `limit` at most.
fn wait_for(volume: &Path, limit: Duration) {
    let end = Instant::now() + limit;
    while !is_open(volume) && Instant::now() < end {
        std::thread::sleep(LOOK);
    }
}

/// Whether another file system begins at `volume`.
fn is_open(volume: &Path) -> bool {
    let device = |path: &Path| fs::symlink_metadata(path).ok().map(|found| found.dev());
    let own = device(volume);
    own.is_some() && own != volume.parent().and_then(device)
}

#[cfg(test)]
mod tests {
    use super::*;

    const LONG: Duration = Duration::from_secs(60);

    /// An image, and the folder it is opened as.
    fn image_in(temp: &Path) -> (PathBuf, PathBuf) {
        let temp = temp.canonicalize().expect("there");
        let (shown, image) = (temp.join("shown"), temp.join("some.dmg"));
        fs::create_dir(&shown).expect("made");
        fs::write(shown.join("content"), b"something").expect("written");
        run(
            Command::new(HDIUTIL)
                .args(["create", "-fs", "HFS+", "-format", "ULMO", "-srcfolder"])
                .arg(&shown)
                .arg(&image),
            LONG,
        )
        .expect("made");
        (image, temp.join("volume"))
    }

    /// Whether the system has `image` open, wherever.
    fn is_attached(image: &Path) -> bool {
        let info = Command::new(HDIUTIL).arg("info").output().expect("told");
        String::from_utf8_lossy(&info.stdout).contains(image.to_str().expect("text"))
    }

    #[test]
    fn an_image_that_opens_after_it_was_given_up_is_closed() {
        let temp = tempfile::tempdir().expect("a directory");
        let (image, volume) = image_in(temp.path());
        // The shell is stopped, and what it asked for happens after that,
        // as with `hdiutil` and its helper: a second after the shell is
        // gone, however long that took.
        let ended = volume.with_file_name("ended");
        let script =
            "(while kill -0 $$; do sleep 0.1; done; sleep 1; \"$@\"; echo $? > \"$0\") & sleep 60";
        let mut late = Command::new("/bin/sh");
        late.args(["-c", script])
            .args([ended.as_os_str(), HDIUTIL.as_ref()])
            .args(attach(&image, &volume).get_args());
        let limit = Duration::from_secs(2);
        let opened = OpenImage::opened_by(&mut late, &volume, limit, LONG);
        let error = opened.expect_err("given up");
        assert!(error.to_string().contains("took too long"), "{error}");
        let end = Instant::now() + LONG;
        while fs::read_to_string(&ended).unwrap_or_default().is_empty() {
            assert!(Instant::now() < end, "it never ended");
            std::thread::sleep(LOOK);
        }
        // It did open, although nobody waited for the shell any more.
        assert_eq!(fs::read_to_string(&ended).expect("there"), "0\n");
        assert!(!is_open(&volume), "it is still open as the folder");
        assert!(!is_attached(&image), "the system still has the image");
        assert!(!volume.exists(), "the folder is still there");
    }
}
