//! `parties-server service …`: the server as a Windows service
//! (`docs/rust-rewrite/06-server-design.md` section 10.1).
//!
//! | Command | What it does |
//! |---|---|
//! | `service install` | Registers the service, gives its account the data directory, and says what to do next. Does not start it |
//! | `service start`, `service stop` | Asks the service manager, and waits until it is so |
//! | `service status` | Says how the service is; exits 0 only when it runs |
//! | `service uninstall` | Stops the service and removes it. The data directory stays |
//! | `service run` | What the service manager starts: [`host`] |
//!
//! | Property of the service | Value |
//! |---|---|
//! | Name | [`SERVICE_NAME`] |
//! | Account | [`SERVICE_ACCOUNT`], the virtual account Windows makes for the service of that name: no password, no rights but those of every user, and none over other services |
//! | Start | With the system |
//! | After a failure | Started again: [`RECOVERY`] |
//! | Data directory | On its command line, so that what the environment of whoever installed it said stays true. `server.toml` in it is the configuration |
//! | Log | `logs/parties-server.log` in the data directory ([`crate::log_file`]) |
//!
//! # The data directory
//!
//! `%ProgramData%` lets every user make directories in it, so one that is
//! there already is not trusted for being there. Whoever made it could have
//! put a database into it in which they are the owner, or a configuration:
//! `service install` refuses one with anything in it that belongs to an
//! account other than `Administrators`, `SYSTEM`, the one that installs and
//! the one of the service, which owns what an earlier installation wrote.
//! Then it makes `Administrators` the owner of it and of everything in it, and replaces
//! every access list by one that names the account of the service, `SYSTEM`
//! and `Administrators`. As this would ruin a directory that is something
//! else (`--data-dir C:\`), it is done only to a directory that holds
//! nothing but what a server keeps in one ([`check_data_dir`]).
//!
//! # What stands behind an interface
//!
//! The service manager and the access lists are the trait [`System`]. The
//! commands are written against it and tested with a machine that is not
//! one; `windows` holds the real one, and is as thin as it can be.

pub mod host;
#[cfg(windows)]
pub mod windows;

use core::fmt::Write as _;
use core::time::Duration;
use std::path::{Component, Path, PathBuf};

use thiserror::Error;

use crate::cli::{self, LoadError, Options, ServiceAction};
use crate::data_dir;
use crate::log_file;

/// The name of the service, as `sc.exe` and `Get-Service` take it.
pub const SERVICE_NAME: &str = "PartiesServer";

/// The name of the service as the list of services shows it.
pub const SERVICE_DISPLAY_NAME: &str = "Parties Server";

/// What the list of services says about it.
pub const SERVICE_DESCRIPTION: &str =
    "Voice, video and chat for the members of this Parties server.";

/// The virtual account of the service.
pub const SERVICE_ACCOUNT: &str = r"NT SERVICE\PartiesServer";

/// The security identifier of [`SERVICE_ACCOUNT`]. Windows computes it from
/// the name of the service, so it is the same on every machine, before the
/// service is there and after it is gone (`sc.exe showsid PartiesServer`).
pub const SERVICE_ACCOUNT_SID: &str =
    "S-1-5-80-447516081-1036125077-208494839-4120841431-1735697306";

/// What the service manager does when the service fails: when the process
/// ends without having said that it stopped, or when it stopped with an
/// error. It is started again after the first delay, after the second when
/// it fails again, and after the last from then on. A mistake in
/// `server.toml` is an error too: the service tries again every five
/// minutes, and says each time in its log what is wrong.
pub const RECOVERY: Recovery = Recovery {
    delays: [
        Duration::from_secs(5),
        Duration::from_secs(30),
        Duration::from_secs(300),
    ],
    reset_after: Duration::from_secs(24 * 60 * 60),
};

/// How long the system waits for the service when it shuts down.
pub const PRESHUTDOWN_TIMEOUT: Duration = Duration::from_secs(30);

/// How long `service start`, `stop` and `uninstall` wait for the service.
const STATE_TIMEOUT: Duration = Duration::from_secs(60);

/// How long they wait between two looks at it.
const STATE_POLL: Duration = Duration::from_millis(250);

/// What a data directory holds, by name; the files of the database, the
/// backups and the log have more names than these, but no other place.
const DATA_DIR_ENTRIES: [&str; 13] = [
    "parties.db",
    "parties.db-wal",
    "parties.db-shm",
    data_dir::OWNER_CODE_FILE,
    "first-join-code.txt.new",
    "local-token.txt",
    "local-token.txt.new",
    "server.lock",
    cli::CONFIG_FILE,
    "files",
    "tmp",
    "backups",
    log_file::LOG_DIR,
];

/// See [`RECOVERY`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Recovery {
    /// How long after the first, the second and every later failure the
    /// service is started again.
    pub delays: [Duration; 3],
    /// After how long without a failure the next one is the first again.
    pub reset_after: Duration,
}

/// What `service install` registers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Definition {
    /// The executable.
    pub executable: PathBuf,
    /// The arguments the service manager starts it with.
    pub arguments: Vec<String>,
    /// The account it runs as.
    pub account: &'static str,
    /// What happens after a failure.
    pub recovery: Recovery,
}

/// How a service is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// It starts, and does not serve yet.
    Starting,
    /// It serves.
    Running {
        /// Its process.
        process: Option<u32>,
    },
    /// It was asked to stop and closes its sessions and its database.
    Stopping,
    /// It does not run.
    Stopped {
        /// 0 after a clean stop, or before the first start.
        exit_code: u32,
    },
    /// Something the server never says it is (paused).
    Other,
}

/// An installed service.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Status {
    /// How it is.
    pub state: State,
    /// The account it runs as.
    pub account: String,
    /// Its command line.
    pub command_line: String,
}

/// What went wrong on the system's side.
#[derive(Debug, Error)]
pub enum SystemError {
    /// The caller may not do this.
    #[error("access is denied: run this in a terminal opened with \"Run as administrator\"")]
    AccessDenied,
    /// A service that was removed and still waits for somebody to close a
    /// window that shows it.
    #[error(
        "the service was removed and is still held open: close the Services window and Task \
         Manager, or restart Windows, and try again"
    )]
    BeingDeleted,
    /// Anything else, as the system says it.
    #[error("{0}")]
    Other(String),
}

/// The machine the commands work on: its service manager and its access
/// lists. All of it is about the one service [`SERVICE_NAME`].
pub trait System {
    /// How the service is; `None` when there is none of that name.
    ///
    /// # Errors
    ///
    /// The service manager does not say.
    fn status(&self) -> Result<Option<Status>, SystemError>;

    /// Registers the service, stopped.
    ///
    /// # Errors
    ///
    /// The service manager refuses. No service is left behind then.
    fn create(&self, definition: &Definition) -> Result<(), SystemError>;

    /// Removes the service.
    ///
    /// # Errors
    ///
    /// The service manager refuses.
    fn delete(&self) -> Result<(), SystemError>;

    /// Asks for the service to start; it has not started when this returns.
    ///
    /// # Errors
    ///
    /// The service manager refuses, or cannot start the process.
    fn start(&self) -> Result<(), SystemError>;

    /// Asks the service to stop; it has not stopped when this returns.
    ///
    /// # Errors
    ///
    /// The service manager refuses.
    fn stop(&self) -> Result<(), SystemError>;

    /// What in `dir`, or `dir` itself, belongs to an account other than
    /// `Administrators`, `SYSTEM`, the one of this process and the one of
    /// the service, in words. Empty when there is no `dir`.
    ///
    /// # Errors
    ///
    /// It cannot be told.
    fn strangers(&self, dir: &Path) -> Result<Vec<String>, SystemError>;

    /// Makes `dir` where it is missing, and gives it and everything in it
    /// to `account` and administrators, and to nobody else: see the module
    /// documentation.
    ///
    /// # Errors
    ///
    /// The access lists cannot be set.
    fn give_data_dir(&self, dir: &Path, account: &str) -> Result<(), SystemError>;

    /// Waits.
    fn pause(&self, time: Duration);
}

/// Why a `service` command could not be carried out.
#[derive(Debug, Error)]
pub enum ServiceError {
    /// This is not Windows.
    #[error(
        "`service` is for Windows. On Linux the packages install a systemd unit: \
         systemctl status parties-server"
    )]
    NotWindows,
    /// `service run` by hand.
    #[error(
        "`service run` is what the service manager of Windows starts. To run the server in this \
         console, leave the word out: parties-server"
    )]
    NotFromConsole,
    /// The service manager or the access lists.
    #[error(transparent)]
    System(#[from] SystemError),
    /// There is no service.
    #[error("the service is not installed: parties-server service install")]
    NotInstalled,
    /// There is one already.
    #[error("the service is installed already: parties-server service status shows how")]
    AlreadyInstalled,
    /// The configuration is wrong.
    #[error(transparent)]
    Load(#[from] LoadError),
    /// The executable is where the service must not run it from.
    #[error(
        "{0} is in a user's profile: the account of the service cannot read it there. Move the \
         program to a directory only administrators can write to, as \
         \"C:\\Program Files\\Parties Server\", and run this again"
    )]
    InProfile(PathBuf),
    /// The path of the executable or of the data directory cannot be used.
    #[error("{path}: {problem}")]
    Path {
        /// Which.
        path: PathBuf,
        /// Why.
        problem: String,
    },
    /// Somebody else prepared the data directory.
    #[error(
        "{dir} was not made by you, by an administrator or by an earlier installation of the \
         service. Whoever made it could have put a database into it that gives them this \
         server:\n  {}\nRemove it, or choose another directory with --data-dir. If you know \
         that all of it is right, make it the administrators' and run this again:\n  \
         icacls \"{dir}\" /setowner *S-1-5-32-544 /t",
        .strangers.join("\n  "), dir = .dir.display()
    )]
    Strangers {
        /// The data directory.
        dir: PathBuf,
        /// What belongs to somebody else, and to whom.
        strangers: Vec<String>,
    },
    /// The service stopped instead of starting.
    #[error(
        "the service did not start (exit code {0}). What was wrong is in logs\\parties-server.log \
         in its data directory; `parties-server service status` shows which that is"
    )]
    DidNotStart(u32),
    /// The service takes too long.
    #[error("the service has not {0} after {limit} seconds; it may still do so", limit = STATE_TIMEOUT.as_secs())]
    TooSlow(&'static str),
    /// `service status`, of a service that does not run: the text of the
    /// status, for an exit code that says so.
    #[error("{0}")]
    NotRunning(String),
}

/// Carries out a `service` command; what to print. Not for
/// [`ServiceAction::Run`], which is [`run`].
///
/// # Errors
///
/// A [`ServiceError`].
pub fn command(action: ServiceAction, options: &Options) -> Result<String, ServiceError> {
    #[cfg(windows)]
    {
        let system = windows::Machine;
        match action {
            ServiceAction::Install => {
                let place = Place::of_this_process(options)?;
                install(&system, &place, |options| cli::load(options).map(drop))
            }
            ServiceAction::Uninstall => uninstall(&system),
            ServiceAction::Start => start(&system),
            ServiceAction::Stop => stop(&system),
            ServiceAction::Status => status(&system),
            ServiceAction::Run => run(options).map(|()| String::new()),
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (action, options);
        Err(ServiceError::NotWindows)
    }
}

/// Runs as the service: returns when it has stopped.
///
/// # Errors
///
/// [`ServiceError::NotFromConsole`] when the service manager did not start
/// this process; [`ServiceError::NotWindows`].
pub fn run(options: &Options) -> Result<(), ServiceError> {
    #[cfg(windows)]
    {
        windows::run(options)
    }
    #[cfg(not(windows))]
    {
        let _ = options;
        Err(ServiceError::NotWindows)
    }
}

/// What `service install` installs, and where the machine keeps things.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    /// The executable, absolute.
    pub executable: PathBuf,
    /// The data directory, absolute.
    pub data_dir: PathBuf,
    /// Where the profiles of the users are (`C:\Users`).
    pub profiles: Option<PathBuf>,
    /// Where programs are installed (`C:\Program Files`), which only
    /// administrators write to.
    pub programs: Option<PathBuf>,
}

impl Place {
    /// This executable, and the data directory `options`, the environment
    /// or the default name.
    #[cfg(windows)]
    fn of_this_process(options: &Options) -> Result<Self, ServiceError> {
        let var = |name: &str| {
            std::env::var_os(name)
                .filter(|value| !value.is_empty())
                .map(PathBuf::from)
        };
        let problem = |path: &Path, problem: String| ServiceError::Path {
            path: path.to_path_buf(),
            problem,
        };
        let executable = std::env::current_exe()
            .map_err(|error| problem(Path::new("parties-server.exe"), error.to_string()))?;
        let data_dir = options
            .data_dir
            .clone()
            .or_else(|| var("PARTIES_DATA_DIR"))
            .or_else(cli::default_data_dir)
            .ok_or_else(|| {
                problem(
                    Path::new("%ProgramData%"),
                    "is not set; name the data directory with --data-dir".to_owned(),
                )
            })?;
        let data_dir = std::path::absolute(&data_dir)
            .map_err(|error| problem(&data_dir, error.to_string()))?;
        Ok(Self {
            executable,
            data_dir,
            // `%PUBLIC%` is the one profile that is always beside the
            // others.
            profiles: var("PUBLIC").and_then(|public| public.parent().map(Path::to_path_buf)),
            programs: var("ProgramFiles"),
        })
    }
}

/// Whether `path` lies in `directory`, as Windows compares names.
fn lies_in(path: &Path, directory: &Path) -> bool {
    let mut path = path.components();
    directory.components().all(|expected| {
        path.next()
            .is_some_and(|part| part.as_os_str().eq_ignore_ascii_case(expected.as_os_str()))
    })
}

/// Refuses a data directory whose access lists must not be replaced: the
/// root of a drive, a link to somewhere else, a directory that holds what a
/// server does not keep in its own.
///
/// # Errors
///
/// [`ServiceError::Path`].
pub fn check_data_dir(dir: &Path) -> Result<(), ServiceError> {
    let refuse = |problem: String| {
        Err(ServiceError::Path {
            path: dir.to_path_buf(),
            problem,
        })
    };
    if !dir
        .components()
        .any(|part| matches!(part, Component::Normal(_)))
    {
        return refuse("is a whole drive; the data directory must be one of its own".to_owned());
    }
    let metadata = match std::fs::symlink_metadata(dir) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return refuse(error.to_string()),
    };
    // Also true of a junction.
    if metadata.is_symlink() {
        return refuse("is a link; name the directory it leads to".to_owned());
    }
    if !metadata.is_dir() {
        return refuse("is not a directory".to_owned());
    }
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) => return refuse(error.to_string()),
    };
    for entry in entries {
        let name = match entry {
            Ok(entry) => entry.file_name(),
            Err(error) => return refuse(error.to_string()),
        };
        if !DATA_DIR_ENTRIES
            .iter()
            .any(|known| name.eq_ignore_ascii_case(known))
        {
            return refuse(format!(
                "holds {name:?}, which is not the server's. Its access lists would be replaced, \
                 so the data directory must be one of its own"
            ));
        }
    }
    Ok(())
}

/// `service install`: checks everything that can be checked first, then
/// registers the service and gives it the data directory. When the second
/// fails, the first is taken back. `load` reads the configuration the
/// service will read.
///
/// # Errors
///
/// A [`ServiceError`]; no service is left behind.
pub fn install(
    system: &impl System,
    place: &Place,
    load: impl FnOnce(&Options) -> Result<(), LoadError>,
) -> Result<String, ServiceError> {
    if system.status()?.is_some() {
        return Err(ServiceError::AlreadyInstalled);
    }
    if let Some(profiles) = &place.profiles
        && lies_in(&place.executable, profiles)
    {
        return Err(ServiceError::InProfile(place.executable.clone()));
    }
    let dir = &place.data_dir;
    // The command line of a service is text: a path that is not Unicode
    // would become another one.
    let Some(dir_text) = dir.to_str() else {
        return Err(ServiceError::Path {
            path: dir.clone(),
            problem: "is not Unicode".to_owned(),
        });
    };
    check_data_dir(dir)?;
    // Before anything in it is read.
    let strangers = system.strangers(dir)?;
    if !strangers.is_empty() {
        return Err(ServiceError::Strangers {
            dir: dir.clone(),
            strangers,
        });
    }
    load(&Options {
        config: None,
        data_dir: Some(dir.clone()),
    })?;
    let definition = Definition {
        executable: place.executable.clone(),
        arguments: vec![
            "service".to_owned(),
            "run".to_owned(),
            "--data-dir".to_owned(),
            dir_text.to_owned(),
        ],
        account: SERVICE_ACCOUNT,
        recovery: RECOVERY,
    };
    // The service first: its account exists only with it.
    system.create(&definition)?;
    if let Err(error) = system.give_data_dir(dir, SERVICE_ACCOUNT) {
        let _ = system.delete();
        return Err(error.into());
    }

    let mut text = String::new();
    let _ = writeln!(
        text,
        "The service {SERVICE_NAME} is installed and starts with Windows. It does not run yet.\n\
         \n\
         account:         {SERVICE_ACCOUNT}\n\
         program:         {}\n\
         data directory:  {dir_text}\n\
         configuration:   {}\n\
         log:             {}\n",
        place.executable.display(),
        dir.join(cli::CONFIG_FILE).display(),
        log_file::path_in(dir).display(),
    );
    if !place
        .programs
        .as_ref()
        .is_some_and(|programs| lies_in(&place.executable, programs))
    {
        let _ = writeln!(
            text,
            "The program is not under Program Files. Whoever can write to its directory can \
             replace it: see that only administrators can.\n"
        );
    }
    let _ = write!(
        text,
        "Next:\n\
         1. Set `address` under [public] in the configuration to the address people reach this\n\
         \x20  computer at.\n\
         2. Let the server's UDP port (7800 unless you changed it) through the Windows firewall,\n\
         \x20  and forward it in your router.\n\
         3. parties-server service start\n\
         4. Join with the code in {}.",
        dir.join(data_dir::OWNER_CODE_FILE).display(),
    );
    Ok(text)
}

/// Looks at the service until `done` has an answer.
fn wait_for<T>(
    system: &impl System,
    what: &'static str,
    done: impl Fn(State) -> Option<Result<T, ServiceError>>,
) -> Result<T, ServiceError> {
    let mut waited = Duration::ZERO;
    loop {
        let status = system.status()?.ok_or(ServiceError::NotInstalled)?;
        if let Some(answer) = done(status.state) {
            return answer;
        }
        if waited >= STATE_TIMEOUT {
            return Err(ServiceError::TooSlow(what));
        }
        system.pause(STATE_POLL);
        waited += STATE_POLL;
    }
}

/// `service start`.
///
/// # Errors
///
/// A [`ServiceError`]: [`ServiceError::DidNotStart`] when the server
/// stopped with an error instead.
pub fn start(system: &impl System) -> Result<String, ServiceError> {
    let status = system.status()?.ok_or(ServiceError::NotInstalled)?;
    match status.state {
        State::Running { .. } => return Ok("The service runs already.".to_owned()),
        State::Starting => {}
        State::Stopping => {
            wait_stopped(system)?;
            system.start()?;
        }
        State::Stopped { .. } | State::Other => system.start()?,
    }
    wait_for(system, "started", |state| match state {
        State::Running { .. } => Some(Ok(())),
        State::Stopped { exit_code } => Some(Err(ServiceError::DidNotStart(exit_code))),
        State::Starting | State::Stopping | State::Other => None,
    })?;
    Ok("The service runs.".to_owned())
}

fn wait_stopped(system: &impl System) -> Result<(), ServiceError> {
    wait_for(system, "stopped", |state| {
        matches!(state, State::Stopped { .. }).then_some(Ok(()))
    })
}

/// Stops the service when it runs; whether it did.
fn stop_if_running(system: &impl System, state: State) -> Result<bool, ServiceError> {
    match state {
        State::Stopped { .. } => return Ok(false),
        State::Stopping => {}
        State::Starting => {
            // A service that starts takes no request to stop.
            wait_for(system, "started", |state| {
                (state != State::Starting).then_some(Ok(()))
            })?;
            if !matches!(
                system.status()?.map(|status| status.state),
                Some(State::Stopped { .. }) | None
            ) {
                system.stop()?;
            }
        }
        State::Running { .. } | State::Other => system.stop()?,
    }
    wait_stopped(system)?;
    Ok(true)
}

/// `service stop`.
///
/// # Errors
///
/// A [`ServiceError`].
pub fn stop(system: &impl System) -> Result<String, ServiceError> {
    let status = system.status()?.ok_or(ServiceError::NotInstalled)?;
    Ok(if stop_if_running(system, status.state)? {
        "The service has stopped.".to_owned()
    } else {
        "The service does not run.".to_owned()
    })
}

/// `service uninstall`.
///
/// # Errors
///
/// A [`ServiceError`].
pub fn uninstall(system: &impl System) -> Result<String, ServiceError> {
    let status = system.status()?.ok_or(ServiceError::NotInstalled)?;
    stop_if_running(system, status.state)?;
    system.delete()?;
    let mut text = "The service is removed.".to_owned();
    if let Some(dir) = data_dir_of(&status.command_line) {
        let _ = write!(
            text,
            " The server's data is still in {dir}: installed again, it is the same server. \
             Delete that directory to delete the server."
        );
    }
    Ok(text)
}

/// The data directory in the command line of the service: the last
/// argument, as [`install`] writes it.
fn data_dir_of(command_line: &str) -> Option<&str> {
    let (_, dir) = command_line.rsplit_once(" --data-dir ")?;
    Some(dir.trim().trim_matches('"')).filter(|dir| !dir.is_empty())
}

/// `service status`.
///
/// # Errors
///
/// [`ServiceError::NotRunning`] with the same text when the service does
/// not run; a [`ServiceError`] otherwise.
pub fn status(system: &impl System) -> Result<String, ServiceError> {
    let status = system.status()?.ok_or(ServiceError::NotInstalled)?;
    let (runs, state) = match status.state {
        State::Running { process: Some(id) } => (true, format!("running, process {id}")),
        State::Running { process: None } => (true, "running".to_owned()),
        State::Starting => (false, "starting".to_owned()),
        State::Stopping => (false, "stopping".to_owned()),
        State::Stopped { exit_code: 0 } => (false, "stopped".to_owned()),
        State::Stopped { exit_code } => (
            false,
            format!("stopped with an error (exit code {exit_code}); see the log"),
        ),
        State::Other => (false, "neither running nor stopped".to_owned()),
    };
    let mut text = format!(
        "{SERVICE_NAME}: {state}\naccount: {}\ncommand line: {}",
        status.account, status.command_line
    );
    if let Some(dir) = data_dir_of(&status.command_line) {
        let _ = write!(
            text,
            "\ndata directory: {dir}\nlog: {}",
            log_file::path_in(Path::new(dir)).display()
        );
    }
    if runs {
        Ok(text)
    } else {
        Err(ServiceError::NotRunning(text))
    }
}

#[cfg(test)]
mod tests;
