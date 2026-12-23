//! The server as the service manager runs it: the same server and the same
//! stop as on a console, with its state reported and its log in a file.
//!
//! | State reported | When |
//! |---|---|
//! | Starting | At once |
//! | Running | When the server listens, not before: whoever waits for the service to start can connect then |
//! | Stopping | When the stop was asked for |
//! | Stopped, clean | When the sessions and the database are closed |
//! | Stopped, failed | When the server could not start or failed; the service manager starts it again ([`super::RECOVERY`]) |
//!
//! What goes wrong before the configuration names a log level and a data
//! directory (a mistake in `server.toml`, above all) is written to the log
//! file too, as one line: there is nowhere else to say it.

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::cli::{self, Options};
use crate::config::Config;
use crate::data_dir::DataDir;
use crate::log_file::LogFile;
use crate::serve;

/// What the service manager is told.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// The process runs, the server does not serve yet.
    Starting,
    /// The server listens.
    Running,
    /// The stop was asked for.
    Stopping,
    /// The server is done. `failed` is what makes the service manager
    /// start it again.
    Stopped {
        /// It stopped because of an error.
        failed: bool,
    },
}

/// Who is told: the service manager, or a test.
pub trait Report {
    /// Tells it.
    fn report(&self, phase: Phase);
}

/// Serves until `stop` completes, and reports each [`Phase`] on the way:
/// `Starting` first, `Stopped` last and exactly once.
///
/// `start_logging` makes the log file the log of the process.
pub fn serve(
    options: &Options,
    report: &impl Report,
    start_logging: impl FnOnce(&Config, LogFile),
    stop: impl Future<Output = ()>,
) {
    report.report(Phase::Starting);
    let failed = match prepare(options) {
        Ok((config, log)) => {
            start_logging(&config, log);
            let result = serve::run_reporting(
                &config,
                async {
                    stop.await;
                    report.report(Phase::Stopping);
                },
                || report.report(Phase::Running),
            );
            if let Err(error) = &result {
                tracing::error!(%error, "the server stopped");
            }
            result.is_err()
        }
        Err(problem) => {
            say(options, &problem);
            true
        }
    };
    report.report(Phase::Stopped { failed });
}

/// The configuration, the data directory and the log file in it.
fn prepare(options: &Options) -> Result<(Config, LogFile), String> {
    let config = cli::load(options).map_err(|error| error.to_string())?;
    DataDir::new(config.data_dir.clone())
        .prepare()
        .map_err(|error| error.to_string())?;
    let log = LogFile::open(&config.data_dir)
        .map_err(|error| format!("the log file cannot be opened: {error}"))?;
    Ok((config, log))
}

/// Writes one line to the log file of the data directory the command line
/// names, or of the default one. When that is not possible either, only
/// the exit code of the service says that something is wrong.
fn say(options: &Options, problem: &str) {
    let dir: Option<PathBuf> = options.data_dir.clone().or_else(cli::default_data_dir);
    if let Some(dir) = dir {
        let _ = write_line(&dir, problem);
    }
}

fn write_line(dir: &Path, problem: &str) -> std::io::Result<()> {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |time| time.as_secs());
    // One line, whatever the text holds (an error of the TOML parser shows
    // the place on lines of its own).
    let problem = problem.lines().collect::<Vec<_>>().join(" | ");
    LogFile::open(dir)?.write_all(
        format!("ERROR at {seconds} s since 1970 (UTC): the server cannot start: {problem}\n")
            .as_bytes(),
    )
}
