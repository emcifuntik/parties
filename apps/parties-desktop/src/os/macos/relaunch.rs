//! Starting the client again once this one has ended.
//!
//! A client that starts while another one of its data directory runs hands
//! over to that one and ends ([`crate::instance`]). So something that is not
//! the client has to wait: a shell of the system with a fixed script, which
//! gets the path as an argument.
//!
//! It holds the other end of a pipe of this process. The system closes a
//! pipe with the process, however that ends: no number of a process has to
//! be watched, which might be another one's by then, and nothing is ever
//! made to end. The shell is told that the new client is in its place before
//! that; when this process ends without having said so, it starts nothing.

use std::io::Write as _;
use std::os::unix::process::CommandExt as _;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use super::tools;
use crate::services::ServiceError;

/// How long the old client may take to end once the new one is in its
/// place: several times what stopping its engine and its runtime takes.
/// After that nothing is started by itself, and the user starts it.
const OLD_CLIENT_LIMIT: Duration = Duration::from_secs(60);

/// How long the shell may take to end when its pipe is closed: it has
/// nothing to do then but that, or to start the client.
const SHELL_LIMIT: Duration = Duration::from_secs(5);

/// The shell: the one of the system that can wait for a line with a limit.
const SHELL: &str = "/bin/bash";
/// `$1` is the bundle, `$2` the limit in seconds. `read` fails at the end of
/// the pipe and at the limit alike; the clock tells which it was. `-n`
/// starts a new client although another one, with a data directory of its
/// own, may run from the same bundle.
const SCRIPT: &str = r#"
IFS= read -r word && [ "$word" = go ] || exit 1
SECONDS=0
read -r -t "$2" word
[ "$SECONDS" -lt "$2" ] || exit 1
exec /usr/bin/open -n "$1"
"#;

/// A start that waits for its word: the shell, with this end of its pipe.
#[derive(Debug)]
pub struct Relaunch {
    shell: Child,
}

impl Relaunch {
    /// Gets the start of the bundle `app` ready. When this goes, nothing is
    /// started.
    ///
    /// # Errors
    ///
    /// What the system reports.
    pub fn prepare(app: &Path) -> Result<Self, ServiceError> {
        Self::within(SCRIPT, app, OLD_CLIENT_LIMIT)
    }

    pub(super) fn within(script: &str, app: &Path, limit: Duration) -> Result<Self, ServiceError> {
        let shell = Command::new(SHELL)
            .args(["-c", script, "parties-restart"])
            .arg(app)
            .arg(limit.as_secs().to_string())
            // Nothing of what this client was started with changes what the
            // script does, and the folder of the client is not held.
            .env_clear()
            .current_dir("/")
            // When a client ends that the system started, everything in its
            // process group ends with it (`launchd.plist(5)`).
            .process_group(0)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(ServiceError::failed)?;
        Ok(Self { shell })
    }

    /// The new client is in its place: it is started when this process ends,
    /// or when this goes.
    ///
    /// # Errors
    ///
    /// The shell is gone: nothing will be started.
    pub fn allow(&mut self) -> Result<(), ServiceError> {
        let pipe = self.shell.stdin.as_mut();
        let pipe = pipe.ok_or_else(|| ServiceError::Failed("a shell without a pipe".to_owned()))?;
        pipe.write_all(b"go\n").map_err(ServiceError::failed)
    }

    /// Leaves the pipe to the end of this process.
    pub fn when_this_process_ended(self) {
        core::mem::forget(self);
    }
}

/// Closes the pipe and takes note of the end of the shell: the system keeps
/// a program that ended in its list until whoever started it has asked. It is
/// not made to end when it takes longer.
impl Drop for Relaunch {
    fn drop(&mut self) {
        drop(self.shell.stdin.take());
        match tools::wait(&mut self.shell, SHELL_LIMIT) {
            Ok(Some(_)) => {}
            Ok(None) => tracing::warn!("the shell that starts the client again does not end"),
            Err(error) => tracing::warn!(%error, "the shell that starts the client again"),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::*;

    /// The script as it is, with a program in the place of the one that
    /// opens the bundle: what is started here is known by the file it makes.
    fn waits(folder: &Path, limit: Duration) -> Relaunch {
        Relaunch::within(
            &SCRIPT.replace("/usr/bin/open -n", "/bin/mkdir"),
            &folder.join("$(new) 'app'"),
            limit,
        )
        .expect("started")
    }

    fn started(folder: &Path, within: Duration) -> bool {
        let end = Instant::now() + within;
        while Instant::now() < end {
            if folder.join("$(new) 'app'").exists() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        false
    }

    const LONG: Duration = Duration::from_secs(30);

    #[test]
    fn the_new_client_waits_for_the_end_of_the_old_one() {
        let temp = tempfile::tempdir().expect("a directory");
        let mut relaunch = waits(temp.path(), LONG);
        relaunch.allow().expect("it listens");
        assert!(!started(temp.path(), Duration::from_secs(1)));
        drop(relaunch);
        assert!(started(temp.path(), LONG));
    }

    #[test]
    fn an_attempt_that_failed_starts_nothing() {
        let temp = tempfile::tempdir().expect("a directory");
        drop(waits(temp.path(), LONG));
        assert!(!started(temp.path(), Duration::from_secs(2)));
    }

    /// Whether the system still has the process in its list, ended or not.
    fn is_listed(process: u32) -> bool {
        let process = process.to_string();
        tools::run(Command::new("/bin/ps").args(["-p", &process]), LONG).is_ok()
    }

    #[test]
    fn an_attempt_that_failed_leaves_no_shell_behind() {
        let temp = tempfile::tempdir().expect("a directory");
        let relaunch = waits(temp.path(), LONG);
        let shell = relaunch.shell.id();
        assert!(is_listed(shell));
        drop(relaunch);
        assert!(!is_listed(shell));

        // One that ended by itself, before it was told anything.
        let gone = Relaunch::within("exit 1", temp.path(), LONG).expect("started");
        let shell = gone.shell.id();
        std::thread::sleep(Duration::from_millis(500));
        assert!(is_listed(shell), "nobody asked about it yet");
        drop(gone);
        assert!(!is_listed(shell));
    }

    #[test]
    fn a_shell_that_does_not_end_is_not_waited_for_without_an_end() {
        let temp = tempfile::tempdir().expect("a directory");
        let stuck = Relaunch::within("exec /bin/sleep 20", temp.path(), LONG).expect("started");
        let begun = Instant::now();
        drop(stuck);
        let waited = begun.elapsed();
        assert!(
            waited >= SHELL_LIMIT && waited < SHELL_LIMIT * 3,
            "{waited:?}"
        );
    }

    #[test]
    fn the_waiting_has_an_end() {
        let temp = tempfile::tempdir().expect("a directory");
        let mut relaunch = waits(temp.path(), Duration::from_secs(1));
        relaunch.allow().expect("it listens");
        std::thread::sleep(Duration::from_secs(3));
        drop(relaunch);
        assert!(!started(temp.path(), Duration::from_secs(2)));
    }
}
