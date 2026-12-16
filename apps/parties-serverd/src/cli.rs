//! The command line, by hand: a few flags and subcommands do not need a
//! parser crate.
//!
//! The configuration file is the one `--config` names. Without the flag it
//! is `server.toml` in the data directory, when there is one: the
//! directory `--data-dir` names, else `PARTIES_DATA_DIR`, else the default
//! one. Every notice of the server says "set it in server.toml", and that
//! is the file it means. A file found this way that sends the data
//! elsewhere (`data_dir` under `[storage]`) is an error and not followed:
//! the directory that holds the file is the data directory.

use std::path::{Path, PathBuf};

use thiserror::Error;

use crate::config::{self, Config, ConfigError};

/// The help text.
pub const USAGE: &str = "\
Usage:
  parties-server [--config <server.toml>] [--data-dir <dir>] [--new-identity]
      Serve until Ctrl-C. A data directory that holds a database and no
      identity.key is a server that lost its key, and the server does not
      start there: put the key back from a backup. With --new-identity it
      makes a new key instead: members then need new join codes.
  parties-server check-config [--config <server.toml>] [--data-dir <dir>]
      Check the configuration and print what it amounts to.
  parties-server backup [--config <server.toml>] [--data-dir <dir>]
      Copy the database and the identity key into backups/, also while the
      server runs.
  parties-server owner show|reset [--config <server.toml>] [--data-dir <dir>]
      Say who owns the server, or take the ownership away and print the
      join code that makes the next owner. Only while no server uses the
      data directory.
  parties-server ban list [--config <server.toml>] [--data-dir <dir>]
  parties-server ban remove <id> [--config <server.toml>] [--data-dir <dir>]
      List the bans, or lift one, without a connection to the server. Only
      while no server uses the data directory.
  parties-server healthcheck [--config <server.toml>] [--data-dir <dir>]
      Ask the running server's [metrics] listener for /health; exit 0 when
      it is healthy.
  parties-server import-v1 --from <1.x directory or server.toml> --data-dir <dir> [--dry-run]
                           [--owner <1.x user id>] [--max-file-storage-gb <GiB>]
      Import the data of a 1.x server into a new data directory; with
      --dry-run, only print what the import would do. --owner names the
      owner where the 1.x data does not say who it is. The import stops
      when the uploaded files exceed the ceiling of the new server's file
      store: --max-file-storage-gb sets it as max_file_storage_gb under
      [ceilings] does (50 by default, 0 for none).
  parties-server --help | --version

Without --config the server reads server.toml in the data directory, when
there is one; otherwise no file is read. Then the PARTIES_PORT,
PARTIES_PUBLIC_ADDRESS, PARTIES_PUBLIC_PORT, PARTIES_DATA_DIR,
PARTIES_OWNER_KEY, PARTIES_LOG_LEVEL and PARTIES_METRICS_LISTEN environment
variables apply. --data-dir overrides both.

The server makes join codes only once it knows the address people reach it
at: `address` under `[public]` in server.toml, or PARTIES_PUBLIC_ADDRESS. A
server without an owner prints a join code at its start, and whoever joins
with it becomes the owner.";

/// The longest a command line argument may be.
const MAX_ARGUMENT_LEN: usize = 4096;

/// The largest configuration file read.
const MAX_CONFIG_FILE_LEN: u64 = 64 * 1024;

/// The name of the configuration file that is read from the data
/// directory when `--config` names none.
pub const CONFIG_FILE: &str = "server.toml";

/// Where the configuration comes from.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Options {
    /// `--config`.
    pub config: Option<PathBuf>,
    /// `--data-dir`.
    pub data_dir: Option<PathBuf>,
    /// `--new-identity`; only a start takes it.
    pub new_identity: bool,
}

/// What to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    /// Serve.
    Run(Options),
    /// Check the configuration.
    CheckConfig(Options),
    /// Copy the database into `backups/`.
    Backup(Options),
    /// An ownership command.
    Owner(OwnerAction, Options),
    /// A command on the bans.
    Ban(BanAction, Options),
    /// Ask the running server whether it is healthy.
    Healthcheck(Options),
    /// Import a 1.x server.
    ImportV1 {
        /// `--from`: the 1.x directory or its `server.toml`.
        from: PathBuf,
        /// `--data-dir`: the new 2.0 data directory.
        data_dir: PathBuf,
        /// `--dry-run`.
        dry_run: bool,
        /// `--owner`: the 1.x id of the user who owns the server.
        owner: Option<i64>,
        /// `--max-file-storage-gb`: the ceiling of the new server's file
        /// store; `None` for the default.
        max_file_storage_gb: Option<u32>,
    },
    /// Print the help.
    Help,
    /// Print the version.
    Version,
}

/// What `owner` does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OwnerAction {
    /// `owner show`.
    Show,
    /// `owner reset`.
    Reset,
}

/// What `ban` does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BanAction {
    /// `ban list`.
    List,
    /// `ban remove <id>`.
    Remove(u64),
}

/// A command line that cannot be followed.
#[derive(Clone, Debug, Error, PartialEq, Eq)]
pub enum CliError {
    /// An argument this program does not know.
    #[error("unknown argument {0:?}")]
    Unknown(String),
    /// A flag without its value.
    #[error("{0} needs a value")]
    MissingValue(&'static str),
    /// A flag given twice.
    #[error("{0} is given twice")]
    Twice(&'static str),
    /// A flag a command needs.
    #[error("{0} is required")]
    Required(&'static str),
    /// A value that has to be a number, and is none or is out of range.
    #[error("{0} must be a number, and {1:?} is none it takes")]
    NotANumber(&'static str, String),
    /// A flag that another command takes.
    #[error("{0} goes with a start of the server only")]
    OnlyAtAStart(&'static str),
    /// An argument too long to be a path.
    #[error("an argument is longer than {MAX_ARGUMENT_LEN} bytes")]
    TooLong,
}

/// Reads the arguments after the program name.
///
/// # Errors
///
/// A [`CliError`].
pub fn parse(args: &[String]) -> Result<Command, CliError> {
    let rest = args.get(1..).unwrap_or(&[]);
    match args.first().map(String::as_str) {
        Some("import-v1") => return parse_import(rest),
        Some("backup") => {
            return parse_options(rest).map(|o| o.map_or(Command::Help, Command::Backup));
        }
        Some("healthcheck") => {
            return parse_options(rest).map(|o| o.map_or(Command::Help, Command::Healthcheck));
        }
        Some("owner") => {
            let action = match rest.first().map(String::as_str) {
                Some("show") => OwnerAction::Show,
                Some("reset") => OwnerAction::Reset,
                Some("-h" | "--help") => return Ok(Command::Help),
                Some(other) => return Err(CliError::Unknown(other.chars().take(64).collect())),
                None => return Err(CliError::Required("show or reset")),
            };
            return parse_options(rest.get(1..).unwrap_or(&[]))
                .map(|o| o.map_or(Command::Help, |options| Command::Owner(action, options)));
        }
        Some("ban") => {
            let (action, taken) =
                match rest.first().map(String::as_str) {
                    Some("list") => (BanAction::List, 1),
                    Some("remove") => {
                        let id = rest.get(1).filter(|id| !id.starts_with('-')).ok_or(
                            CliError::Required("the id of the ban, as `ban list` shows it"),
                        )?;
                        (BanAction::Remove(number("the id of the ban", id)?), 2)
                    }
                    Some("-h" | "--help") => return Ok(Command::Help),
                    Some(other) => return Err(CliError::Unknown(other.chars().take(64).collect())),
                    None => return Err(CliError::Required("list or remove")),
                };
            return parse_options(rest.get(taken..).unwrap_or(&[]))
                .map(|o| o.map_or(Command::Help, |options| Command::Ban(action, options)));
        }
        _ => {}
    }
    let mut options = Options::default();
    let mut check = false;
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        if arg.len() > MAX_ARGUMENT_LEN {
            return Err(CliError::TooLong);
        }
        match arg.as_str() {
            "-h" | "--help" | "help" => return Ok(Command::Help),
            "-V" | "--version" => return Ok(Command::Version),
            "check-config" if !check => check = true,
            "--new-identity" if !options.new_identity => options.new_identity = true,
            "--new-identity" => return Err(CliError::Twice("--new-identity")),
            "--config" => set(&mut options.config, "--config", rest.next())?,
            "--data-dir" => set(&mut options.data_dir, "--data-dir", rest.next())?,
            other => {
                if let Some(value) = other.strip_prefix("--config=") {
                    set(&mut options.config, "--config", Some(&value.to_owned()))?;
                } else if let Some(value) = other.strip_prefix("--data-dir=") {
                    set(&mut options.data_dir, "--data-dir", Some(&value.to_owned()))?;
                } else {
                    return Err(CliError::Unknown(other.chars().take(64).collect()));
                }
            }
        }
    }
    Ok(if check {
        // Checking a configuration makes no key.
        if options.new_identity {
            return Err(CliError::OnlyAtAStart("--new-identity"));
        }
        Command::CheckConfig(options)
    } else {
        Command::Run(options)
    })
}

/// A value that has to be a number.
fn number<T: core::str::FromStr>(what: &'static str, value: &str) -> Result<T, CliError> {
    if value.len() > MAX_ARGUMENT_LEN {
        return Err(CliError::TooLong);
    }
    value
        .parse()
        .map_err(|_| CliError::NotANumber(what, value.chars().take(64).collect()))
}

/// A flag whose value is a number.
fn set_number<T: core::str::FromStr>(
    slot: &mut Option<T>,
    flag: &'static str,
    value: Option<&String>,
) -> Result<(), CliError> {
    if slot.is_some() {
        return Err(CliError::Twice(flag));
    }
    let value = value
        .filter(|value| !value.is_empty() && !value.starts_with("--"))
        .ok_or(CliError::MissingValue(flag))?;
    *slot = Some(number(flag, value)?);
    Ok(())
}

/// `--config` and `--data-dir` and nothing else; `None` for `--help`.
fn parse_options(args: &[String]) -> Result<Option<Options>, CliError> {
    let mut options = Options::default();
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        if arg.len() > MAX_ARGUMENT_LEN {
            return Err(CliError::TooLong);
        }
        match arg.as_str() {
            "-h" | "--help" => return Ok(None),
            "--config" => set(&mut options.config, "--config", rest.next())?,
            "--data-dir" => set(&mut options.data_dir, "--data-dir", rest.next())?,
            other => {
                if let Some(value) = other.strip_prefix("--config=") {
                    set(&mut options.config, "--config", Some(&value.to_owned()))?;
                } else if let Some(value) = other.strip_prefix("--data-dir=") {
                    set(&mut options.data_dir, "--data-dir", Some(&value.to_owned()))?;
                } else {
                    return Err(CliError::Unknown(other.chars().take(64).collect()));
                }
            }
        }
    }
    Ok(Some(options))
}

fn parse_import(args: &[String]) -> Result<Command, CliError> {
    let mut from = None;
    let mut data_dir = None;
    let mut dry_run = false;
    let mut owner = None;
    let mut max_file_storage_gb = None;
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        if arg.len() > MAX_ARGUMENT_LEN {
            return Err(CliError::TooLong);
        }
        match arg.as_str() {
            "-h" | "--help" => return Ok(Command::Help),
            "--dry-run" if !dry_run => dry_run = true,
            "--dry-run" => return Err(CliError::Twice("--dry-run")),
            "--from" => set(&mut from, "--from", rest.next())?,
            "--data-dir" => set(&mut data_dir, "--data-dir", rest.next())?,
            "--owner" => set_number(&mut owner, "--owner", rest.next())?,
            "--max-file-storage-gb" => set_number(
                &mut max_file_storage_gb,
                "--max-file-storage-gb",
                rest.next(),
            )?,
            other => {
                if let Some(value) = other.strip_prefix("--from=") {
                    set(&mut from, "--from", Some(&value.to_owned()))?;
                } else if let Some(value) = other.strip_prefix("--data-dir=") {
                    set(&mut data_dir, "--data-dir", Some(&value.to_owned()))?;
                } else if let Some(value) = other.strip_prefix("--owner=") {
                    set_number(&mut owner, "--owner", Some(&value.to_owned()))?;
                } else if let Some(value) = other.strip_prefix("--max-file-storage-gb=") {
                    set_number(
                        &mut max_file_storage_gb,
                        "--max-file-storage-gb",
                        Some(&value.to_owned()),
                    )?;
                } else {
                    return Err(CliError::Unknown(other.chars().take(64).collect()));
                }
            }
        }
    }
    Ok(Command::ImportV1 {
        from: from.ok_or(CliError::Required("--from"))?,
        data_dir: data_dir.ok_or(CliError::Required("--data-dir"))?,
        dry_run,
        owner,
        max_file_storage_gb,
    })
}

fn set(
    slot: &mut Option<PathBuf>,
    flag: &'static str,
    value: Option<&String>,
) -> Result<(), CliError> {
    if slot.is_some() {
        return Err(CliError::Twice(flag));
    }
    let value = value
        .filter(|value| !value.is_empty() && !value.starts_with("--"))
        .ok_or(CliError::MissingValue(flag))?;
    if value.len() > MAX_ARGUMENT_LEN {
        return Err(CliError::TooLong);
    }
    *slot = Some(PathBuf::from(value));
    Ok(())
}

/// Why the configuration could not be loaded.
#[derive(Debug, Error)]
pub enum LoadError {
    /// The file could not be read.
    #[error("{path}: {source}")]
    Read {
        /// The file.
        path: PathBuf,
        /// Why.
        source: std::io::Error,
    },
    /// The file is too large to be a configuration.
    #[error("{0}: larger than {MAX_CONFIG_FILE_LEN} bytes")]
    TooLarge(PathBuf),
    /// A value is wrong.
    #[error("{path}: {error}")]
    Config {
        /// The file, or "environment" when there is none.
        path: String,
        /// What is wrong.
        error: ConfigError,
    },
    /// The `server.toml` found in the data directory sends the data to
    /// another directory.
    #[error(
        "{file}: `data_dir` under `[storage]` names {data_dir}, and this file was read because \
         it lies in the data directory. Remove that line, or name the file with --config"
    )]
    OtherDataDir {
        /// The file that was found.
        file: PathBuf,
        /// The directory it names.
        data_dir: PathBuf,
    },
}

/// The data directory when nothing names one. `partiesctl --local` looks
/// for the server in the same place.
#[must_use]
pub fn default_data_dir() -> Option<PathBuf> {
    if cfg!(windows) {
        std::env::var_os("ProgramData").map(|base| PathBuf::from(base).join("Parties"))
    } else {
        Some(PathBuf::from("/var/lib/parties"))
    }
}

/// Reads the configuration file, the environment and the flags: see the
/// module documentation for which file that is.
///
/// # Errors
///
/// A [`LoadError`].
pub fn load(options: &Options) -> Result<Config, LoadError> {
    load_from(options, |name| std::env::var(name).ok(), default_data_dir())
}

/// [`load`], with the environment and the default data directory given.
///
/// # Errors
///
/// A [`LoadError`].
pub fn load_from(
    options: &Options,
    env: impl Fn(&str) -> Option<String>,
    default_data_dir: Option<PathBuf>,
) -> Result<Config, LoadError> {
    // The file `--config` names, or the one in the data directory. For the
    // second, the directory is where the data goes when no file says
    // anything: the flag, the environment, the default.
    let (file, in_data_dir) = match &options.config {
        Some(path) => (Some(path.clone()), None),
        None => {
            let dir = options
                .data_dir
                .clone()
                .or_else(|| {
                    env("PARTIES_DATA_DIR")
                        .filter(|value| !value.is_empty())
                        .map(PathBuf::from)
                })
                .or_else(|| default_data_dir.clone());
            match dir {
                Some(dir) => {
                    let file = dir.join(CONFIG_FILE);
                    match std::fs::metadata(&file) {
                        Ok(_) => (Some(file), Some(dir)),
                        Err(error) if error.kind() == std::io::ErrorKind::NotFound => (None, None),
                        Err(source) => return Err(LoadError::Read { path: file, source }),
                    }
                }
                None => (None, None),
            }
        }
    };
    let (text, base, label) = match &file {
        Some(path) => (
            read_config(path)?,
            path.parent().map(Path::to_path_buf),
            path.display().to_string(),
        ),
        None => (String::new(), None, "configuration".to_owned()),
    };
    let mut config = config::parse(
        &text,
        base.as_deref(),
        &env,
        options.data_dir.clone(),
        default_data_dir,
    )
    .map_err(|error| LoadError::Config { path: label, error })?;
    if let (Some(file), Some(dir)) = (&file, &in_data_dir)
        && !same_dir(&config.data_dir, dir)
    {
        return Err(LoadError::OtherDataDir {
            file: file.clone(),
            data_dir: config.data_dir,
        });
    }
    config.file = file;
    config.new_identity = options.new_identity;
    Ok(config)
}

/// Whether two paths name one directory: as written, or as the file
/// system resolves them where both are there.
fn same_dir(one: &Path, other: &Path) -> bool {
    one == other
        || matches!(
            (std::fs::canonicalize(one), std::fs::canonicalize(other)),
            (Ok(one), Ok(other)) if one == other
        )
}

fn read_config(path: &Path) -> Result<String, LoadError> {
    let read = |source| LoadError::Read {
        path: path.to_path_buf(),
        source,
    };
    let metadata = std::fs::metadata(path).map_err(read)?;
    if metadata.len() > MAX_CONFIG_FILE_LEN {
        return Err(LoadError::TooLarge(path.to_path_buf()));
    }
    std::fs::read_to_string(path).map_err(read)
}

/// What a configuration amounts to, for `check-config`. Holds nothing
/// secret: the owner key is a public key.
#[must_use]
pub fn describe(config: &Config) -> String {
    let addresses: Vec<String> = config.addresses.iter().map(ToString::to_string).collect();
    format!(
        "configuration file: {}\nlisten: {} port {}\npublic address: {}\ndata directory: {}\nlog: {:?} as {:?}\nceilings: {} connections, {} unauthenticated, {} GB of files{}\nowner: {}\ncongestion control of what the server sends: {}",
        config.file.as_ref().map_or_else(
            || "none: the defaults and the environment (server.toml in the data directory is read when there is one)".to_owned(),
            |file| file.display().to_string(),
        ),
        addresses.join(", "),
        config.port,
        config.public_address.as_ref().map_or_else(
            || "none: the server makes no join codes ([public] address)".to_owned(),
            |host| format!("{host} port {}", config.public_port.unwrap_or(config.port)),
        ),
        config.data_dir.display(),
        config.log_level,
        config.log_format,
        config.max_connections,
        config.max_unauthenticated,
        config.max_file_storage_gb,
        if config.max_file_storage_gb == 0 {
            " (no ceiling)"
        } else {
            ""
        },
        config.owner_key.as_ref().map_or_else(
            || "whoever joins with the first join code, once; the recorded owner from then on".to_owned(),
            |key| format!("{key}, while the server has no owner; the recorded owner from then on"),
        ),
        config.congestion.name(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|&arg| arg.to_owned()).collect()
    }

    #[test]
    fn commands_and_flags_are_read() {
        assert_eq!(parse(&[]), Ok(Command::Run(Options::default())));
        assert_eq!(
            parse(&args(&[
                "check-config",
                "--config",
                "a.toml",
                "--data-dir=d"
            ])),
            Ok(Command::CheckConfig(Options {
                config: Some(PathBuf::from("a.toml")),
                data_dir: Some(PathBuf::from("d")),
                new_identity: false,
            }))
        );
        assert_eq!(parse(&args(&["--help"])), Ok(Command::Help));
        assert_eq!(parse(&args(&["--version"])), Ok(Command::Version));
        assert_eq!(
            parse(&args(&[
                "import-v1",
                "--from",
                "old",
                "--data-dir",
                "new",
                "--dry-run"
            ])),
            Ok(Command::ImportV1 {
                from: PathBuf::from("old"),
                data_dir: PathBuf::from("new"),
                dry_run: true,
                owner: None,
                max_file_storage_gb: None,
            })
        );
        assert_eq!(
            parse(&args(&[
                "import-v1",
                "--from=old",
                "--data-dir=new",
                "--owner",
                "7",
                "--max-file-storage-gb=0"
            ])),
            Ok(Command::ImportV1 {
                from: PathBuf::from("old"),
                data_dir: PathBuf::from("new"),
                dry_run: false,
                owner: Some(7),
                max_file_storage_gb: Some(0),
            })
        );
        assert_eq!(
            parse(&args(&["import-v1", "--owner", "Olga"])),
            Err(CliError::NotANumber("--owner", "Olga".to_owned()))
        );
        assert_eq!(
            parse(&args(&["import-v1", "--owner", "1", "--owner", "2"])),
            Err(CliError::Twice("--owner"))
        );
        assert_eq!(
            parse(&args(&["import-v1", "--from", "old"])),
            Err(CliError::Required("--data-dir"))
        );
        assert!(matches!(
            parse(&args(&["import-v1", "--config", "x"])),
            Err(CliError::Unknown(_))
        ));
    }

    #[test]
    fn the_host_commands_are_read() {
        let options = Options {
            config: Some(PathBuf::from("s.toml")),
            ..Options::default()
        };
        assert_eq!(
            parse(&args(&["backup", "--config", "s.toml"])),
            Ok(Command::Backup(options.clone()))
        );
        assert_eq!(
            parse(&args(&["healthcheck", "--config=s.toml"])),
            Ok(Command::Healthcheck(options.clone()))
        );
        assert_eq!(
            parse(&args(&["owner", "reset", "--config", "s.toml"])),
            Ok(Command::Owner(OwnerAction::Reset, options.clone()))
        );
        assert_eq!(
            parse(&args(&["ban", "list", "--config", "s.toml"])),
            Ok(Command::Ban(BanAction::List, options.clone()))
        );
        assert_eq!(
            parse(&args(&["ban", "remove", "42", "--config=s.toml"])),
            Ok(Command::Ban(BanAction::Remove(42), options))
        );
        assert_eq!(
            parse(&args(&["ban"])),
            Err(CliError::Required("list or remove"))
        );
        assert!(matches!(
            parse(&args(&["ban", "remove"])),
            Err(CliError::Required(_))
        ));
        assert!(matches!(
            parse(&args(&["ban", "remove", "--config", "s.toml"])),
            Err(CliError::Required(_))
        ));
        assert!(matches!(
            parse(&args(&["ban", "remove", "all"])),
            Err(CliError::NotANumber(..))
        ));
        assert!(matches!(
            parse(&args(&["ban", "add", "1"])),
            Err(CliError::Unknown(_))
        ));
        // Only a start makes a key.
        assert_eq!(
            parse(&args(&["--new-identity", "--data-dir", "d"])),
            Ok(Command::Run(Options {
                config: None,
                data_dir: Some(PathBuf::from("d")),
                new_identity: true,
            }))
        );
        assert_eq!(
            parse(&args(&["check-config", "--new-identity"])),
            Err(CliError::OnlyAtAStart("--new-identity"))
        );
        for command in ["backup", "owner", "ban"] {
            let line: &[&str] = match command {
                "owner" => &["owner", "show", "--new-identity"],
                "ban" => &["ban", "list", "--new-identity"],
                _ => &["backup", "--new-identity"],
            };
            assert!(
                matches!(parse(&args(line)), Err(CliError::Unknown(_))),
                "{command}"
            );
        }
        assert_eq!(
            parse(&args(&["owner", "show"])),
            Ok(Command::Owner(OwnerAction::Show, Options::default()))
        );
        assert_eq!(
            parse(&args(&["owner"])),
            Err(CliError::Required("show or reset"))
        );
        assert!(matches!(
            parse(&args(&["owner", "transfer"])),
            Err(CliError::Unknown(_))
        ));
        assert!(matches!(
            parse(&args(&["backup", "--to", "x"])),
            Err(CliError::Unknown(_))
        ));
        assert_eq!(parse(&args(&["backup", "--help"])), Ok(Command::Help));
    }

    #[test]
    fn bad_command_lines_are_errors() {
        assert_eq!(
            parse(&args(&["--config"])),
            Err(CliError::MissingValue("--config"))
        );
        assert_eq!(
            parse(&args(&["--config", "--data-dir", "x"])),
            Err(CliError::MissingValue("--config"))
        );
        assert_eq!(
            parse(&args(&["--data-dir", "a", "--data-dir", "b"])),
            Err(CliError::Twice("--data-dir"))
        );
        assert!(matches!(
            parse(&args(&["serve"])),
            Err(CliError::Unknown(_))
        ));
        assert_eq!(
            parse(&["x".repeat(MAX_ARGUMENT_LEN + 1)]),
            Err(CliError::TooLong)
        );
    }

    #[test]
    fn a_missing_config_file_names_its_path() {
        let error = load(&Options {
            config: Some(PathBuf::from("no-such-dir-parties/server.toml")),
            data_dir: Some(PathBuf::from("d")),
            new_identity: false,
        })
        .expect_err("missing");
        assert!(error.to_string().contains("server.toml"));
    }

    struct Temp(PathBuf);

    impl Temp {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir()
                .join(format!("parties-serverd-cli-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).expect("made");
            Self(path)
        }

        fn write(&self, name: &str, text: &str) -> PathBuf {
            let path = self.0.join(name);
            std::fs::create_dir_all(path.parent().expect("a parent")).expect("made");
            std::fs::write(&path, text).expect("written");
            path
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn no_env(_: &str) -> Option<String> {
        None
    }

    /// What every notice of the server means by "set it in server.toml":
    /// the file in the data directory is read without `--config`, whether
    /// the flag, the environment or the default names the directory.
    #[test]
    fn server_toml_in_the_data_directory_is_read_by_default() {
        let temp = Temp::new("default-file");
        let file = temp.write("data/server.toml", "[public]\naddress = \"den.example\"\n");
        let data = temp.0.join("data");

        let by_flag = Options {
            data_dir: Some(data.clone()),
            ..Options::default()
        };
        let config = load_from(&by_flag, no_env, None).expect("valid");
        assert_eq!(
            config.public_address.as_ref().map(ToString::to_string),
            Some("den.example".to_owned())
        );
        assert_eq!(config.file.as_ref(), Some(&file));
        assert_eq!(config.data_dir, data);

        let by_env = |name: &str| (name == "PARTIES_DATA_DIR").then(|| data.display().to_string());
        let config = load_from(&Options::default(), by_env, None).expect("valid");
        assert!(config.public_address.is_some());
        assert_eq!(config.data_dir, data);

        let config = load_from(&Options::default(), no_env, Some(data.clone())).expect("valid");
        assert!(config.public_address.is_some());
        assert_eq!(config.data_dir, data);
        assert!(describe(&config).contains("server.toml"));
    }

    #[test]
    fn without_a_file_in_the_data_directory_none_is_read() {
        let temp = Temp::new("no-file");
        let options = Options {
            data_dir: Some(temp.0.clone()),
            ..Options::default()
        };
        let config = load_from(&options, no_env, None).expect("the defaults");
        assert_eq!(config.file, None);
        assert_eq!(config.public_address, None);
        // A data directory that is not there yet is no error either.
        let options = Options {
            data_dir: Some(temp.0.join("not-yet")),
            ..Options::default()
        };
        assert_eq!(load_from(&options, no_env, None).expect("valid").file, None);
    }

    /// `--config` names the file, and then the one in the data directory
    /// is not read as well.
    #[test]
    fn a_named_file_is_read_in_place_of_the_one_in_the_data_directory() {
        let temp = Temp::new("named-file");
        temp.write("data/server.toml", "[public]\naddress = \"den.example\"\n");
        let named = temp.write("etc/other.toml", "[listen]\nport = 7900\n");
        let options = Options {
            config: Some(named.clone()),
            data_dir: Some(temp.0.join("data")),
            new_identity: true,
        };
        let config = load_from(&options, no_env, None).expect("valid");
        assert_eq!(config.port, 7900);
        assert_eq!(config.public_address, None);
        assert_eq!(config.file, Some(named));
        assert!(config.new_identity, "the flag reaches the start");
    }

    /// A file that was found because it lies in the data directory cannot
    /// send the data elsewhere: the server would then run from a
    /// directory that does not hold its configuration.
    #[test]
    fn a_file_in_the_data_directory_that_names_another_one_is_an_error() {
        let temp = Temp::new("other-dir");
        let file = temp.write(
            "data/server.toml",
            "[storage]\ndata_dir = \"../elsewhere\"\n",
        );
        let data = temp.0.join("data");
        let error =
            load_from(&Options::default(), no_env, Some(data.clone())).expect_err("refused");
        let LoadError::OtherDataDir {
            file: named,
            data_dir,
        } = &error
        else {
            panic!("{error}");
        };
        assert_eq!(named, &file);
        assert!(data_dir.ends_with("elsewhere"));
        assert!(error.to_string().contains("--config"), "{error}");

        // The same directory, written another way, is no other directory.
        temp.write("data/server.toml", "[storage]\ndata_dir = \".\"\n");
        let config = load_from(&Options::default(), no_env, Some(data.clone())).expect("valid");
        assert!(same_dir(&config.data_dir, &data));
        // And the flag wins over the line, as it always does.
        temp.write(
            "data/server.toml",
            "[storage]\ndata_dir = \"../elsewhere\"\n",
        );
        let options = Options {
            data_dir: Some(data.clone()),
            ..Options::default()
        };
        assert_eq!(
            load_from(&options, no_env, None).expect("valid").data_dir,
            data
        );
    }

    #[test]
    fn a_bad_file_in_the_data_directory_names_its_path() {
        let temp = Temp::new("bad-file");
        temp.write("server.toml", "[listen]\nport = 0\n");
        let options = Options {
            data_dir: Some(temp.0.clone()),
            ..Options::default()
        };
        let error = load_from(&options, no_env, None).expect_err("out of range");
        let said = error.to_string();
        assert!(said.contains("server.toml"), "{said}");
        assert!(said.contains("listen.port"), "{said}");
    }
}
