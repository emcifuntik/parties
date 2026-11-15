//! What the client writes into the registry, all of it under
//! `HKEY_CURRENT_USER`: no elevation, and nothing another user sees.
//!
//! | What | Where |
//! |---|---|
//! | Start at sign-in | `Software\Microsoft\Windows\CurrentVersion\Run`, value `Parties` |
//! | Open `parties://` links | `Software\Classes\parties` |
//! | The name notifications are shown under | `Software\Classes\AppUserModelId\Parties.Client` |
//!
//! Only a client on the default data directory writes any of it
//! ([`crate::policy::may_register`]).
//!
//! # The link handler and what a link can carry
//!
//! Windows puts the link where the command says `%1`. A link comes from a
//! web page, and a page may try to end the quotes around it and add
//! arguments of its own. So the handler's command passes the link after
//! `--open-link`, and the command line takes nothing else when it sees
//! that option ([`crate::cli::parse`]): a start with anything more on the
//! line is refused.

use std::path::Path;

use windows_registry::CURRENT_USER;

use crate::services::{Autostart, LinkHandler, ServiceError};

/// The key of the programs that start at sign-in.
const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
/// The name of the client's value in it.
const RUN_VALUE: &str = "Parties";
/// The key of the `parties:` scheme.
const SCHEME_KEY: &str = r"Software\Classes\parties";
/// The identifier notifications are shown under.
pub const APP_USER_MODEL_ID: &str = "Parties.Client";

/// The command of the autostart entry: the executable, and the flag that
/// says the system started it.
#[must_use]
pub fn autostart_command(executable: &Path) -> String {
    format!("\"{}\" --autostart", executable.display())
}

/// The command of the link handler: the executable, and the link as the
/// one argument of `--open-link`.
#[must_use]
pub fn link_command(executable: &Path) -> String {
    format!("\"{}\" --open-link \"%1\"", executable.display())
}

/// The autostart entry of the current user.
#[derive(Clone, Debug)]
pub struct RunKeyAutostart {
    command: String,
}

impl RunKeyAutostart {
    /// The entry that starts `executable`.
    #[must_use]
    pub fn new(executable: &Path) -> Self {
        Self {
            command: autostart_command(executable),
        }
    }
}

impl Autostart for RunKeyAutostart {
    fn is_enabled(&self) -> Result<bool, ServiceError> {
        // An entry that starts another executable (the client was moved)
        // is not this client's: it reads as missing and is written anew.
        Ok(CURRENT_USER
            .open(RUN_KEY)
            .and_then(|key| key.get_string(RUN_VALUE))
            .is_ok_and(|command| command == self.command))
    }

    fn set_enabled(&self, enabled: bool) -> Result<(), ServiceError> {
        if enabled {
            CURRENT_USER
                .create(RUN_KEY)
                .and_then(|key| key.set_string(RUN_VALUE, &self.command))
                .map_err(ServiceError::failed)
        } else {
            match CURRENT_USER.open(RUN_KEY) {
                // Removing a value that is not there fails; the entry is
                // gone either way.
                Ok(key) => {
                    let _ = key.remove_value(RUN_VALUE);
                    Ok(())
                }
                Err(_) => Ok(()),
            }
        }
    }
}

/// The handler of `parties://` links of the current user.
#[derive(Clone, Debug)]
pub struct SchemeHandler {
    command: String,
}

impl SchemeHandler {
    /// The handler that opens links with `executable`.
    #[must_use]
    pub fn new(executable: &Path) -> Self {
        Self {
            command: link_command(executable),
        }
    }
}

impl LinkHandler for SchemeHandler {
    fn register(&self) -> Result<(), ServiceError> {
        let register = || -> windows_registry::Result<()> {
            let scheme = CURRENT_USER.create(SCHEME_KEY)?;
            scheme.set_string("", "URL:Parties")?;
            // The value that makes the key a scheme; its content is not
            // read.
            scheme.set_string("URL Protocol", "")?;
            CURRENT_USER
                .create(format!(r"{SCHEME_KEY}\shell\open\command"))?
                .set_string("", &self.command)
        };
        register().map_err(ServiceError::failed)
    }
}

/// Gives notifications of this client a name: without it Windows shows a
/// toast of a program that was not installed under no name, or not at all.
///
/// # Errors
///
/// What the registry reports.
pub fn register_notification_name() -> Result<(), ServiceError> {
    CURRENT_USER
        .create(format!(
            r"Software\Classes\AppUserModelId\{APP_USER_MODEL_ID}"
        ))
        .and_then(|key| key.set_string("DisplayName", "Parties"))
        .map_err(ServiceError::failed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_commands_quote_the_executable_and_the_link() {
        let executable = Path::new(r"C:\Program Files\Parties\parties.exe");
        assert_eq!(
            autostart_command(executable),
            r#""C:\Program Files\Parties\parties.exe" --autostart"#
        );
        assert_eq!(
            link_command(executable),
            r#""C:\Program Files\Parties\parties.exe" --open-link "%1""#
        );
    }
}
