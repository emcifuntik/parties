//! Whether and where crashes of this server are reported.
//!
//! What a report holds is decided in `parties-crash` and nowhere else. This
//! module says who may send: a release that was built with the address of a
//! project ([`ADDRESS`]), once whoever runs the server has turned it on
//! (`[crash_reports] send`). A server built from source has no address and
//! sends nothing, whatever its configuration says.

use parties_crash::{Program, Setup, dsn_of_build};

use crate::config::Config;
use crate::data_dir::DataDir;

/// The address reports go to: a variable of the environment of the build.
const ADDRESS: Option<&str> = option_env!("PARTIES_SENTRY_DSN");
/// The folder in the data directory for the reports that wait. Not there
/// while nothing is reported.
const FOLDER: &str = "crash-reports";
/// A server has no channel: there is one for everybody.
const CHANNEL: &str = "release";

/// Starts the reports, or deletes what waits when they are off. The data
/// directory is this process's: its lock is held.
pub fn start(config: &Config, dir: &DataDir) {
    let started = parties_crash::start(&Setup {
        program: Program::Server,
        version: env!("CARGO_PKG_VERSION"),
        channel: CHANNEL,
        dsn: dsn_of_build(ADDRESS),
        folder: dir.root().join(FOLDER),
        enabled: config.crash_reports,
    });
    match started {
        Ok(true) if config.crash_reports => {
            tracing::info!("crash reports are on: a crash is reported to the makers of Parties");
        }
        Ok(false) if config.crash_reports => {
            tracing::warn!(
                "crash reports are asked for, and this build has no address to send them to"
            );
        }
        Ok(_) => {}
        Err(error) => tracing::warn!(%error, "crashes are not reported"),
    }
}

/// One line for `check-config`.
pub(crate) fn said(config: &Config) -> &'static str {
    match (config.crash_reports, dsn_of_build(ADDRESS)) {
        (false, _) => "off",
        (true, Some(_)) => "sent to the makers of Parties",
        (true, None) => "asked for, and this build has no address to send them to",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_build_without_an_address_sends_nothing_whatever_is_asked_for() {
        let place = std::env::temp_dir().join(format!("parties-reports-{}", std::process::id()));
        let config = |text: &str| {
            crate::config::parse(text, None, |_| None, None, Some(place.clone())).expect("valid")
        };
        assert_eq!(said(&config("")), "off");
        let asked = config("[crash_reports]\nsend = true");
        assert!(said(&asked).contains("no address"));
        start(&asked, &DataDir::new(place.clone()));
        assert!(!place.join(FOLDER).exists());
    }
}
