//! The programs this runner starts: a server and clients.
//!
//! Each is started without a console window and is killed when its
//! [`Proc`] is dropped, which also happens when a scenario panics: the
//! runner never leaves a client behind on the screen of the person whose
//! machine it runs on. For a runner that was itself killed, the next run
//! reads the list the last one left ([`sweep`]) and ends what still runs.

use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

/// Why a program could not be started or did not do what was expected.
#[derive(Debug, thiserror::Error)]
pub enum ProcError {
    #[error("{program} could not be started: {error}")]
    Start {
        program: String,
        error: std::io::Error,
    },
    #[error("{0}")]
    Other(String),
}

/// A program this runner started. Dropping it kills it.
#[derive(Debug)]
pub struct Proc {
    name: String,
    child: Child,
}

/// A command that opens no console window.
fn quiet(program: &Path) -> Command {
    let mut command = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW: a console program gets no console, so nothing
        // comes up on the screen and nothing takes the focus.
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command.stdin(Stdio::null());
    command
}

impl Proc {
    /// Starts `program` with `args`; what it prints goes to `log`.
    ///
    /// # Errors
    ///
    /// [`ProcError::Start`].
    pub fn start(
        name: &str,
        program: &Path,
        args: &[String],
        log: &Path,
    ) -> Result<Self, ProcError> {
        let failed = |error| ProcError::Start {
            program: program.display().to_string(),
            error,
        };
        let out = File::create(log).map_err(failed)?;
        let err = out.try_clone().map_err(failed)?;
        let child = quiet(program)
            .args(args)
            .stdout(out)
            .stderr(err)
            .spawn()
            .map_err(failed)?;
        Ok(Self {
            name: name.to_owned(),
            child,
        })
    }

    #[must_use]
    pub fn pid(&self) -> u32 {
        self.child.id()
    }

    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Whether it ended, and how.
    pub fn exited(&mut self) -> Option<ExitStatus> {
        self.child.try_wait().ok().flatten()
    }

    /// Waits for it to end by itself.
    pub fn wait_exit(&mut self, timeout: Duration) -> Option<ExitStatus> {
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(status) = self.exited() {
                return Some(status);
            }
            if Instant::now() >= deadline {
                return None;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

impl Drop for Proc {
    fn drop(&mut self) {
        if self.exited().is_none() {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

/// Runs `program` to its end and answers with what it printed.
///
/// # Errors
///
/// [`ProcError`] when it does not start, does not end in `timeout` or
/// ends in failure.
pub fn run(program: &Path, args: &[String], timeout: Duration) -> Result<String, ProcError> {
    let mut child = quiet(program)
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| ProcError::Start {
            program: program.display().to_string(),
            error,
        })?;
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(30)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(ProcError::Other(format!(
                    "{} did not end in {timeout:?}",
                    program.display()
                )));
            }
        }
    }
    let output = child
        .wait_with_output()
        .map_err(|error| ProcError::Other(error.to_string()))?;
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    if output.status.success() {
        Ok(text)
    } else {
        Err(ProcError::Other(format!(
            "{} ended with {}: {text}",
            program.display(),
            output.status
        )))
    }
}

/// What the list of a run is called: `running-<process id of the
/// runner>.txt`. Each run has its own, so that several runs at once in
/// one folder of reports leave each other's programs alone.
const LIST_PREFIX: &str = "running-";
const LIST_SUFFIX: &str = ".txt";

/// The file the run of the runner `runner` lists its programs in, for a
/// later run's [`sweep`].
fn list_file(reports: &Path, runner: u32) -> PathBuf {
    reports.join(format!("{LIST_PREFIX}{runner}{LIST_SUFFIX}"))
}

/// The runner whose list `file` is.
fn runner_of(file: &Path) -> Option<u32> {
    file.file_name()?
        .to_str()?
        .strip_prefix(LIST_PREFIX)?
        .strip_suffix(LIST_SUFFIX)?
        .parse()
        .ok()
}

/// Notes that `proc` runs, in the list of this run.
pub fn note(reports: &Path, proc: &Proc) {
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(list_file(reports, std::process::id()))
    {
        let _ = writeln!(file, "{} {}", proc.pid(), proc.name());
    }
}

/// This run ended and killed what it started: its list goes.
pub fn forget(reports: &Path) {
    let _ = std::fs::remove_file(list_file(reports, std::process::id()));
}

/// The names the runner itself has in the list of processes.
const RUNNER_IMAGES: [&str; 2] = ["parties-e2e.exe", "parties-e2e"];
/// The names of the programs a run starts.
const PROGRAM_IMAGES: [&str; 4] = [
    "parties.exe",
    "parties-server.exe",
    "parties",
    "parties-server",
];

/// Ends what runs that were killed left behind: every program that the
/// list of a runner that no longer runs names, that still runs and is
/// still one of the programs a runner starts. The list of a runner that
/// runs is another run at work: nothing of it is touched. A process id
/// is reused by the system, so the names are checked. Returns the names
/// of what it ended.
pub fn sweep(reports: &Path) -> Vec<String> {
    sweep_with(reports, std::process::id(), &image_of, &kill)
}

/// [`sweep`] with the system given: which program a process id is, and
/// how one is ended.
fn sweep_with(
    reports: &Path,
    own: u32,
    image_of: &dyn Fn(u32) -> Option<String>,
    kill: &dyn Fn(u32) -> bool,
) -> Vec<String> {
    let mut ended = Vec::new();
    let Ok(folder) = std::fs::read_dir(reports) else {
        return ended;
    };
    for file in folder.flatten().map(|entry| entry.path()) {
        let Some(runner) = runner_of(&file) else {
            continue;
        };
        let runs = runner != own
            && image_of(runner).is_some_and(|image| RUNNER_IMAGES.contains(&image.as_str()));
        if runs {
            continue;
        }
        let list = std::fs::read_to_string(&file).unwrap_or_default();
        for line in list.lines() {
            let Some(pid) = line
                .split_whitespace()
                .next()
                .and_then(|pid| pid.parse::<u32>().ok())
            else {
                continue;
            };
            if let Some(image) = image_of(pid)
                && PROGRAM_IMAGES.contains(&image.as_str())
                && kill(pid)
            {
                ended.push(format!("{image} ({pid})"));
            }
        }
        let _ = std::fs::remove_file(&file);
    }
    ended
}

/// The file name of the program with this process id, when it runs.
fn image_of(pid: u32) -> Option<String> {
    #[cfg(windows)]
    {
        let system = std::env::var_os("SystemRoot").map(PathBuf::from)?;
        let text = run(
            &system.join("System32").join("tasklist.exe"),
            &[
                "/FI".to_owned(),
                format!("PID eq {pid}"),
                "/FO".to_owned(),
                "CSV".to_owned(),
                "/NH".to_owned(),
            ],
            Duration::from_secs(10),
        )
        .ok()?;
        let first = text.lines().find(|line| line.starts_with('"'))?;
        Some(first.trim_start_matches('"').split('"').next()?.to_owned())
    }
    #[cfg(not(windows))]
    {
        std::fs::read_to_string(format!("/proc/{pid}/comm"))
            .ok()
            .map(|name| name.trim().to_owned())
    }
}

fn kill(pid: u32) -> bool {
    #[cfg(windows)]
    {
        let Some(system) = std::env::var_os("SystemRoot").map(PathBuf::from) else {
            return false;
        };
        run(
            &system.join("System32").join("taskkill.exe"),
            &["/PID".to_owned(), pid.to_string(), "/F".to_owned()],
            Duration::from_secs(10),
        )
        .is_ok()
    }
    #[cfg(not(windows))]
    {
        run(
            Path::new("kill"),
            &["-9".to_owned(), pid.to_string()],
            Duration::from_secs(10),
        )
        .is_ok()
    }
}

/// A port of the loopback interface that is free right now, for a server
/// that listens on UDP (QUIC).
///
/// # Errors
///
/// When the system gives none.
pub fn free_udp_port() -> std::io::Result<u16> {
    let socket = std::net::UdpSocket::bind(("127.0.0.1", 0))?;
    Ok(socket.local_addr()?.port())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_free_port_is_not_zero() {
        assert_ne!(free_udp_port().unwrap(), 0);
    }

    /// A folder of reports for one test, and the lists in it.
    fn folder(name: &str, lists: &[(u32, &str)]) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("parties-e2e-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for (runner, list) in lists {
            std::fs::write(list_file(&dir, *runner), list).unwrap();
        }
        dir
    }

    #[test]
    fn a_list_that_names_nothing_of_ours_ends_nothing() {
        // This test's own process is not one of the programs of a run.
        let own = std::process::id();
        let dir = folder("sweep", &[(own, &format!("{own} client-a\nnonsense\n"))]);
        assert!(sweep(&dir).is_empty());
        assert!(!list_file(&dir, own).exists());
        assert!(sweep(&dir).is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_programs_of_a_run_that_still_runs_are_left_alone() {
        // Runner 7 runs, runner 8 was killed, and this run is runner 9,
        // whose own list is from a run with the same process id long ago.
        let dir = folder(
            "runs",
            &[
                (7, "70 client-a\n71 server\n"),
                (8, "80 client-a\n81 server\n82 client-b\n"),
                (9, "90 client-a\n"),
            ],
        );
        std::fs::write(dir.join("report.md"), "not a list").unwrap();
        let image_of = |pid: u32| match pid {
            7 => Some("parties-e2e.exe".to_owned()),
            // The system gave the id of the dead runner to another program.
            8 => Some("notepad.exe".to_owned()),
            70 | 80 | 90 => Some("parties.exe".to_owned()),
            71 | 81 => Some("parties-server.exe".to_owned()),
            // And the id of its second client too.
            82 => Some("explorer.exe".to_owned()),
            _ => None,
        };
        let killed = std::sync::Mutex::new(Vec::new());
        let kill = |pid: u32| {
            killed.lock().unwrap().push(pid);
            true
        };
        let mut ended = sweep_with(&dir, 9, &image_of, &kill);
        ended.sort();
        assert_eq!(
            ended,
            [
                "parties-server.exe (81)",
                "parties.exe (80)",
                "parties.exe (90)"
            ]
        );
        let mut killed = killed.into_inner().unwrap();
        killed.sort_unstable();
        assert_eq!(killed, [80, 81, 90]);
        // The list of the run that runs is still there; the others went.
        assert!(list_file(&dir, 7).exists());
        assert!(!list_file(&dir, 8).exists());
        assert!(!list_file(&dir, 9).exists());
        assert!(dir.join("report.md").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
