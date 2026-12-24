//! Whether and where crashes of this client are reported.
//!
//! What a report holds is decided in `parties-crash` and nowhere else. This
//! module says who may send: a release that was built with the address of a
//! project ([`ADDRESS`]), as long as the user leaves the switch on. A build
//! from source has no address, and its window no switch.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};

use parties_crash::{Program, Setup, dsn_of_build};
use tokio::runtime::Handle;

use crate::paths::DataDir;

/// The address reports go to: a variable of the environment of the build.
const ADDRESS: Option<&str> = option_env!("PARTIES_SENTRY_DSN");
/// The channel the client was built for, as the updater has it.
const CHANNEL: Option<&str> = option_env!("PARTIES_UPDATE_CHANNEL");
/// The channel of a client that was built for none.
const DEFAULT_CHANNEL: &str = "stable";

/// What the switch was put to last.
static WANTED: AtomicBool = AtomicBool::new(false);
/// One change at a time.
static CHANGING: Mutex<()> = Mutex::new(());

/// Starts the reports of this client, if this build has any.
pub fn start(data: &DataDir, enabled: bool) {
    let channel = CHANNEL.map(str::trim).filter(|channel| !channel.is_empty());
    let started = parties_crash::start(&Setup {
        program: Program::Client,
        version: env!("CARGO_PKG_VERSION"),
        channel: channel.unwrap_or(DEFAULT_CHANNEL),
        dsn: dsn_of_build(ADDRESS),
        folder: data.crash_reports(),
        enabled,
    });
    match started {
        Ok(true) => tracing::info!(enabled, "crash reports"),
        Ok(false) => {}
        Err(error) => tracing::warn!(%error, "crashes are not reported"),
    }
}

/// The user moved the switch. On a thread that may touch the disk; what came
/// last counts, in whatever order the threads run.
pub fn switch(runtime: &Handle, on: bool) {
    WANTED.store(on, Ordering::Release);
    runtime.spawn_blocking(|| {
        let _one = CHANGING.lock().unwrap_or_else(PoisonError::into_inner);
        parties_crash::set_enabled(WANTED.load(Ordering::Acquire));
    });
}
