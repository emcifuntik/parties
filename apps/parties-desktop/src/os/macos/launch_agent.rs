//! The start at sign-in on macOS: a launch agent of the user, a file in
//! `~/Library/LaunchAgents` that names what to start. The system reads the
//! folder when the user signs in, and shows the entry under "Login Items"
//! in its settings, where it can be turned off as well.
//!
//! The file is written here and nothing is started: the client that writes
//! it runs already.

use std::path::{Path, PathBuf};

use crate::services::{Autostart, ServiceError};

/// The name of the agent, and of its file.
const LABEL: &str = "org.parties.client";

/// The autostart entry of the current user.
#[derive(Clone, Debug)]
pub struct LaunchAgent {
    file: PathBuf,
    content: String,
}

impl LaunchAgent {
    /// The agent that starts `executable`, in the folder of the user whose
    /// home is `home`.
    #[must_use]
    pub fn new(home: &Path, executable: &Path) -> Self {
        Self {
            file: home
                .join("Library")
                .join("LaunchAgents")
                .join(format!("{LABEL}.plist")),
            content: content(executable),
        }
    }
}

impl Autostart for LaunchAgent {
    fn is_enabled(&self) -> Result<bool, ServiceError> {
        // An agent that starts another executable (the client was moved) is
        // not this client's: it reads as missing and is written anew.
        Ok(std::fs::read_to_string(&self.file).is_ok_and(|content| content == self.content))
    }

    fn set_enabled(&self, enabled: bool) -> Result<(), ServiceError> {
        if enabled {
            if let Some(folder) = self.file.parent() {
                std::fs::create_dir_all(folder).map_err(ServiceError::failed)?;
            }
            return std::fs::write(&self.file, &self.content).map_err(ServiceError::failed);
        }
        match std::fs::remove_file(&self.file) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                Err(ServiceError::failed(error))
            }
            _ => Ok(()),
        }
    }
}

/// The property list of the agent that starts `executable`.
fn content(executable: &Path) -> String {
    let executable = escaped(&executable.to_string_lossy());
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>{LABEL}</string>
    <key>ProgramArguments</key>
    <array>
        <string>{executable}</string>
        <string>--autostart</string>
    </array>
    <key>RunAtLoad</key>
    <true/>
    <key>ProcessType</key>
    <string>Interactive</string>
</dict>
</plist>
"#
    )
}

/// `text` as the content of an element.
fn escaped(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_agent_comes_and_goes_with_the_switch() {
        let home = tempfile::tempdir().expect("a directory");
        let agent = LaunchAgent::new(home.path(), Path::new("/Applications/A & B.app/parties"));
        assert_eq!(agent.is_enabled(), Ok(false));
        agent.set_enabled(false).expect("nothing to remove");
        agent.set_enabled(true).expect("written");
        assert_eq!(agent.is_enabled(), Ok(true));

        // The system can read it, and finds what to start.
        let read = std::process::Command::new("/usr/bin/plutil")
            .args(["-extract", "ProgramArguments", "json", "-o", "-"])
            .arg(&agent.file)
            .output()
            .expect("plutil runs");
        assert_eq!(
            String::from_utf8_lossy(&read.stdout)
                .replace("\\/", "/")
                .trim(),
            r#"["/Applications/A & B.app/parties","--autostart"]"#
        );

        // A client that was moved writes its own.
        let moved = LaunchAgent::new(home.path(), Path::new("/Users/mila/parties"));
        assert_eq!(moved.is_enabled(), Ok(false));
        moved.set_enabled(true).expect("written");
        assert_eq!(agent.is_enabled(), Ok(false));
        moved.set_enabled(false).expect("removed");
        assert_eq!(moved.is_enabled(), Ok(false));
    }
}
