//! The command line of the installer.
//!
//! | Option | Meaning |
//! |---|---|
//! | (none) | Asks, then installs; without a package it asks, then removes |
//! | `--silent` | No dialog; the exit code says what happened |
//! | `--update` | As `--silent`, and starts the client afterwards. The client starts its updates with it |
//! | `--allow-older` | With `--update`: also puts an older version over a newer one, for a user who asked for that build |
//! | `--start-with-system` | The client started first turns its setting "start with the system" on |
//! | `--uninstall` | Removes the client |
//! | `--remove-data` | With `--uninstall`: removes the user's data as well |
//! | `--log <file>` | Writes what it does into a file |

use std::ffi::OsString;
use std::path::PathBuf;

use parties_update::desktop::{ALLOW_OLDER_OPTION, START_WITH_SYSTEM_OPTION};

/// What a start was asked to do.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Args {
    /// No dialog.
    pub silent: bool,
    /// An update the client started: silent, and the client is started
    /// again, whether the update worked or not.
    pub update: bool,
    /// The user asked for this build, whatever its version.
    pub allow_older: bool,
    /// The client is to start with the system.
    pub start_with_system: bool,
    /// Remove instead of install.
    pub uninstall: bool,
    /// The user's data goes too.
    pub remove_data: bool,
    /// Where to write down what is done.
    pub log: Option<PathBuf>,
}

/// The command line is not one.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ArgsError {
    /// An argument nobody knows.
    #[error("unknown option {0}")]
    Unknown(String),
    /// `--log` without a file.
    #[error("--log needs a file")]
    LogWithoutFile,
    /// Two that do not go together.
    #[error("{0}")]
    Conflict(&'static str),
}

/// Reads the arguments after the name of the program.
///
/// # Errors
///
/// An [`ArgsError`]; nothing is done then.
pub fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Args, ArgsError> {
    let mut parsed = Args::default();
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--silent") => parsed.silent = true,
            Some("--update") => {
                parsed.update = true;
                parsed.silent = true;
            }
            Some(ALLOW_OLDER_OPTION) => parsed.allow_older = true,
            Some(START_WITH_SYSTEM_OPTION) => parsed.start_with_system = true,
            Some("--uninstall") => parsed.uninstall = true,
            Some("--remove-data") => parsed.remove_data = true,
            Some("--log") => {
                let file = args.next().ok_or(ArgsError::LogWithoutFile)?;
                parsed.log = Some(PathBuf::from(file));
            }
            _ => return Err(ArgsError::Unknown(arg.to_string_lossy().into_owned())),
        }
    }
    if parsed.uninstall && (parsed.update || parsed.start_with_system) {
        return Err(ArgsError::Conflict(
            "--uninstall removes the client: it does not start it",
        ));
    }
    // Whoever starts the installer by hand has not asked for an older one.
    if parsed.allow_older && !parsed.update {
        return Err(ArgsError::Conflict("--allow-older needs --update"));
    }
    if parsed.remove_data && !parsed.uninstall {
        return Err(ArgsError::Conflict("--remove-data needs --uninstall"));
    }
    Ok(parsed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(args: &[&str]) -> Result<Args, ArgsError> {
        parse(args.iter().map(OsString::from))
    }

    #[test]
    fn every_option_is_read() {
        assert_eq!(read(&[]), Ok(Args::default()));
        assert_eq!(
            read(&["--update", "--log", "setup.log"]),
            Ok(Args {
                silent: true,
                update: true,
                log: Some(PathBuf::from("setup.log")),
                ..Args::default()
            })
        );
        assert!(read(&["--update", "--allow-older"]).is_ok_and(|args| args.allow_older));
        assert_eq!(
            read(&["--uninstall", "--silent", "--remove-data"]),
            Ok(Args {
                silent: true,
                uninstall: true,
                remove_data: true,
                ..Args::default()
            })
        );
        assert!(read(&["--start-with-system"]).is_ok_and(|args| args.start_with_system));
    }

    #[test]
    fn what_makes_no_sense_is_refused() {
        for args in [
            &["--quiet"][..],
            &["C:\\somewhere"],
            &["--log"],
            &["--remove-data"],
            &["--allow-older"],
            &["--silent", "--allow-older"],
            &["--uninstall", "--allow-older"],
            &["--uninstall", "--update"],
            &["--uninstall", "--start-with-system"],
        ] {
            assert!(read(args).is_err(), "{args:?}");
        }
    }
}
