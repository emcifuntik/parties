//! Running the programs of the system: named by their absolute path, given
//! their arguments one by one, and never waited for without an end.

use std::io::{self, Read as _};
use std::path::Path;
use std::process::{Child, ChildStderr, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use crate::services::ServiceError;

/// How often a program that runs is looked at.
const LOOK: Duration = Duration::from_millis(10);
/// The most of what a program complains that is kept, in bytes.
const MAX_COMPLAINT: u64 = 1024;
/// How long the last words of a program that ended may take to arrive.
const LAST_WORDS: Duration = Duration::from_secs(1);
/// How long a program that is stopped may take to be gone. It is longer
/// only when it is stuck in the system itself.
const STOP_LIMIT: Duration = Duration::from_secs(5);

/// Why a program did not do what it was run for.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ToolError {
    /// It could not be started, or ended badly.
    #[error("{0}")]
    Failed(String),
    /// It took too long and was stopped. What it asked another program of
    /// the system to do may still happen.
    #[error("{0}: it took too long")]
    Stopped(String),
}

impl From<ToolError> for ServiceError {
    fn from(error: ToolError) -> Self {
        Self::failed(error)
    }
}

/// Runs `command` to its end, for `limit` at most.
///
/// # Errors
///
/// A [`ToolError`]. A program that takes longer is stopped, and does
/// nothing more when this returns. It is a tool this started itself.
pub fn run(command: &mut Command, limit: Duration) -> Result<(), ToolError> {
    let name = command.get_program().to_string_lossy().into_owned();
    let failed = |what: &str| ToolError::Failed(format!("{name}: {what}"));
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| failed(&error.to_string()))?;
    let complaint = child.stderr.take().map(listen);
    let Some(status) = wait(&mut child, limit).map_err(|error| failed(&error.to_string()))? else {
        let _ = child.kill();
        let _ = wait(&mut child, STOP_LIMIT);
        return Err(ToolError::Stopped(name));
    };
    if status.success() {
        return Ok(());
    }
    let said = complaint
        .and_then(|complaint| complaint.recv_timeout(LAST_WORDS).ok())
        .unwrap_or_default();
    Err(failed(&without_paths(
        command,
        &format!("{status}: {said}"),
    )))
}

/// Waits for the end of `child`; `None` when it still runs after `limit`.
pub(super) fn wait(
    child: &mut Child,
    limit: Duration,
) -> io::Result<Option<std::process::ExitStatus>> {
    let end = Instant::now() + limit;
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(Some(status));
        }
        if Instant::now() >= end {
            return Ok(None);
        }
        std::thread::sleep(LOOK);
    }
}

/// Reads what a program complains, on a thread of its own: a program whose
/// words nobody takes stops.
fn listen(mut complaint: ChildStderr) -> mpsc::Receiver<String> {
    let (said, heard) = mpsc::channel();
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = (&mut complaint).take(MAX_COMPLAINT).read_to_end(&mut bytes);
        let _ = said.send(String::from_utf8_lossy(&bytes).trim().to_owned());
        let _ = io::copy(&mut complaint, &mut io::sink());
    });
    heard
}

/// `said` for the log: the paths the program was given have the name of the
/// user in them.
fn without_paths(command: &Command, said: &str) -> String {
    let paths = command
        .get_args()
        .filter(|arg| Path::new(arg).is_absolute())
        .filter_map(|arg| arg.to_str());
    paths.fold(said.to_owned(), |said, path| said.replace(path, "<path>"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const LONG: Duration = Duration::from_secs(20);

    #[test]
    fn a_program_that_ends_well_is_no_error() {
        assert_eq!(run(&mut Command::new("/usr/bin/true"), LONG), Ok(()));
    }

    #[test]
    fn a_program_that_fails_says_why_and_not_where() {
        let temp = tempfile::tempdir().expect("a directory");
        let missing = temp.path().join("missing");
        let error = run(Command::new("/bin/ls").arg(&missing), LONG).expect_err("nothing there");
        let said = error.to_string();
        assert!(said.contains("<path>") && said.contains("No such file"));
        assert!(!said.contains(&*temp.path().to_string_lossy()), "{said}");

        let error = run(&mut Command::new("/usr/bin/no-such-program"), LONG).expect_err("none");
        assert!(error.to_string().starts_with("/usr/bin/no-such-program: "));
    }

    #[test]
    fn a_program_that_does_not_end_is_given_up() {
        let begun = Instant::now();
        let limit = Duration::from_millis(200);
        let stopped = run(Command::new("/bin/sleep").arg("60"), limit);
        assert_eq!(stopped, Err(ToolError::Stopped("/bin/sleep".to_owned())));
        assert!(begun.elapsed() < LONG);
    }

    #[test]
    fn a_program_that_was_stopped_is_gone() {
        let temp = tempfile::tempdir().expect("a directory");
        let number = temp.path().join("number");
        let script = "echo $$ > \"$1\"; exec /bin/sleep 60";
        let stopped = run(
            Command::new("/bin/sh")
                .args(["-c", script, "sh"])
                .arg(&number),
            Duration::from_secs(2),
        );
        assert!(matches!(stopped, Err(ToolError::Stopped(_))), "{stopped:?}");
        // Not even as an entry in the list that nobody asked about: `ps`
        // finds those too.
        let number = std::fs::read_to_string(&number).expect("it was started");
        let found = run(Command::new("/bin/ps").args(["-p", number.trim()]), LONG);
        assert!(matches!(found, Err(ToolError::Failed(_))), "{found:?}");
    }

    #[test]
    fn a_program_may_complain_without_end() {
        // Far more than a pipe holds, and than is kept.
        let error = run(
            Command::new("/bin/sh").args(["-c", "/usr/bin/head -c 1000000 /dev/zero >&2; exit 3"]),
            LONG,
        )
        .expect_err("it failed");
        assert!(error.to_string().len() < 2 * MAX_COMPLAINT as usize);
    }
}
