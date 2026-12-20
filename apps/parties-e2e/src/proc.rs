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

/// The file a run lists its programs in, for the next run's [`sweep`].
fn list_file(reports: &Path) -> PathBuf {
    reports.join("running.txt")
}

/// Notes that `proc` runs, in the list of this run.
pub fn note(reports: &Path, proc: &Proc) {
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(list_file(reports))
    {
        let _ = writeln!(file, "{} {}", proc.pid(), proc.name());
    }
}

/// This run ended and killed what it started: the list is empty again.
pub fn forget(reports: &Path) {
    let _ = std::fs::remove_file(list_file(reports));
}

/// Ends what a run that was killed left behind: every program its list
/// names that still runs and is still one of the three this runner
/// starts. A process id is reused by the system, so the name is checked.
/// Returns the names of what it ended.
pub fn sweep(reports: &Path) -> Vec<String> {
    let mut ended = Vec::new();
    let Ok(list) = std::fs::read_to_string(list_file(reports)) else {
        return ended;
    };
    for line in list.lines() {
        let Some(pid) = line
            .split_whitespace()
            .next()
            .and_then(|pid| pid.parse::<u32>().ok())
        else {
            continue;
        };
        if let Some(image) = image_of(pid)
            && [
                "parties.exe",
                "parties-server.exe",
                "parties",
                "parties-server",
            ]
            .contains(&image.as_str())
            && kill(pid)
        {
            ended.push(format!("{image} ({pid})"));
        }
    }
    forget(reports);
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

    #[test]
    fn a_list_that_names_nothing_of_ours_ends_nothing() {
        let dir = std::env::temp_dir().join(format!("parties-e2e-sweep-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // This test's own process is not one of the three programs.
        std::fs::write(
            list_file(&dir),
            format!("{} client-a\nnonsense\n", std::process::id()),
        )
        .unwrap();
        assert!(sweep(&dir).is_empty());
        assert!(!list_file(&dir).exists());
        assert!(sweep(&dir).is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
