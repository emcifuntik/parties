//! The client's log: `tracing` events on the standard error of the program.
//!
//! iOS keeps that for nobody. It is read by whoever starts the application
//! from a Mac (`xcrun simctl launch --console`, `xcrun devicectl device process
//! launch --console`), and lost when a finger starts it.
//!
//! What is never logged is what no client logs
//! (`docs/architecture/02-target-architecture.md` section 7): keys, recovery
//! phrases, join codes and links, PINs, message text, and the clipboard.

use tracing::Level;

/// The most that is logged. Below it the toolkit writes a line for every
/// pass.
const LEVEL: Level = Level::INFO;

/// Sends the events of the process there. What a panic says goes there by
/// itself.
pub(super) fn init() {
    let lines = tracing_subscriber::fmt()
        .with_max_level(LEVEL)
        .with_ansi(false)
        .with_writer(std::io::stderr)
        .finish();
    // Nobody else has set one: this is the first thing `run` does.
    let _ = tracing::subscriber::set_global_default(lines);
}
