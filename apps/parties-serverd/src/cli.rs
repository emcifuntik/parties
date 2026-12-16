//! The command line, by hand: three flags and a few subcommands do not
//! need a parser crate.

use std::path::{Path, PathBuf};

use thiserror::Error;

use crate::config::{self, Config, ConfigError};

/// The help text.
pub const USAGE: &str = "\
Usage:
  parties-server [--config <server.toml>] [--data-dir <dir>]
      Serve until Ctrl-C.
  parties-server check-config [--config <server.toml>] [--data-dir <dir>]
      Check the configuration and print what it amounts to.
  parties-server backup [--config <server.toml>] [--data-dir <dir>]
      Copy the database into backups/, also while the server runs.
  parties-server owner show|reset [--config <server.toml>] [--data-dir <dir>]
      Say who owns the server, or take the ownership away and print the
      join code that makes the next owner. Only while no server uses the
      data directory.
  parties-server healthcheck [--config <server.toml>] [--data-dir <dir>]
      Ask the running server's [metrics] listener for /health; exit 0 when
      it is healthy.
  parties-server import-v1 --from <1.x directory or server.toml> --data-dir <dir> [--dry-run]
      Import the data of a 1.x server into a new data directory; with
      --dry-run, only print what the import would do.
  parties-server --help | --version

Without --config no file is read: the defaults and the PARTIES_PORT,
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

/// Where the configuration comes from.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Options {
    /// `--config`.
    pub config: Option<PathBuf>,
    /// `--data-dir`.
    pub data_dir: Option<PathBuf>,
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
        Command::CheckConfig(options)
    } else {
        Command::Run(options)
    })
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
            other => {
                if let Some(value) = other.strip_prefix("--from=") {
                    set(&mut from, "--from", Some(&value.to_owned()))?;
                } else if let Some(value) = other.strip_prefix("--data-dir=") {
                    set(&mut data_dir, "--data-dir", Some(&value.to_owned()))?;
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

/// Reads the file `options` names, the environment and the flags.
///
/// # Errors
///
/// A [`LoadError`].
pub fn load(options: &Options) -> Result<Config, LoadError> {
    let (text, base, label) = match &options.config {
        Some(path) => (
            read_config(path)?,
            path.parent().map(Path::to_path_buf),
            path.display().to_string(),
        ),
        None => (String::new(), None, "configuration".to_owned()),
    };
    config::parse(
        &text,
        base.as_deref(),
        |name| std::env::var(name).ok(),
        options.data_dir.clone(),
        default_data_dir(),
    )
    .map_err(|error| LoadError::Config { path: label, error })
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
        "listen: {} port {}\npublic address: {}\ndata directory: {}\nlog: {:?} as {:?}\nceilings: {} connections, {} unauthenticated, {} GB of files{}\nowner: {}\ncongestion control of what the server sends: {}",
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
            || "whoever joins with the first join code".to_owned(),
            ToString::to_string,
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
            })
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
            data_dir: None,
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
            Ok(Command::Owner(OwnerAction::Reset, options))
        );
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
        })
        .expect_err("missing");
        assert!(error.to_string().contains("server.toml"));
    }
}
