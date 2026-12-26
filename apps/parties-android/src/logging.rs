//! The client's log: `tracing` events on the standard error of the process,
//! which `android-activity` hands to the log of the system line by line. In
//! `logcat` they have the tag `RustStdoutStderr`, and so has what a panic
//! says.
//!
//! What is never logged is what no client logs
//! (`docs/architecture/02-target-architecture.md` section 7): keys, recovery
//! phrases, join codes and links, PINs, message text. The keystore library
//! writes the names of entries at debug level, through the crate `log`;
//! nothing here takes events from that crate.
//!
//! Nothing of winit is logged, at any level. Its version for Android does not
//! know the event the software keyboard sends its text with, and warns of
//! each with the whole text of the input in it: a join code, a message, a
//! recovery phrase. The rest is mostly tasks of its own still to be done; a
//! few real failures of its input and its window are lost with them.

use tracing::{Level, Subscriber};
use tracing_subscriber::Layer as _;
use tracing_subscriber::filter::{FilterExt as _, LevelFilter, filter_fn};
use tracing_subscriber::fmt::MakeWriter;
use tracing_subscriber::layer::SubscriberExt as _;

/// The most that is logged, of the client, the window toolkit and every
/// other crate. There is no switch for more, unlike on the desktop: below
/// this level the toolkit writes a line for every pass.
pub const LEVEL: Level = Level::INFO;

/// Whether an event is one of winit's, whose warnings have what is typed.
fn is_of_winit(target: &str) -> bool {
    target == "winit" || target.starts_with("winit::")
}

/// A subscriber that writes every event at [`LEVEL`] or above to `writer`,
/// but for those of winit: one line each, without colour codes and without
/// the time, which the system adds.
pub fn subscriber<W>(writer: W) -> impl Subscriber + Send + Sync
where
    W: for<'a> MakeWriter<'a> + Send + Sync + 'static,
{
    let not_of_winit = filter_fn(|event| !is_of_winit(event.target())).with_max_level_hint(LEVEL);
    let lines = tracing_subscriber::fmt::layer()
        .with_ansi(false)
        .without_time()
        .with_writer(writer)
        .with_filter(LevelFilter::from_level(LEVEL).and(not_of_winit));
    tracing_subscriber::registry().with(lines)
}

/// Sends the events of the process to the log of the system. A second
/// activity in the same process finds that done and changes nothing.
pub fn init() {
    let _ = tracing::subscriber::set_global_default(subscriber(std::io::stderr));
}

#[cfg(test)]
mod tests {
    use std::io::Write;
    use std::sync::{Arc, Mutex, PoisonError};

    use super::*;

    /// Keeps what is logged.
    #[derive(Clone, Default)]
    struct Lines(Arc<Mutex<Vec<u8>>>);

    impl Write for Lines {
        fn write(&mut self, buffer: &[u8]) -> std::io::Result<usize> {
            self.0
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .write(buffer)
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    /// What the log has of the events `run` makes.
    fn logged(run: impl FnOnce()) -> String {
        let lines = Lines::default();
        let writer = lines.clone();
        tracing::subscriber::with_default(subscriber(move || writer.clone()), run);
        let kept = lines.0.lock().unwrap_or_else(PoisonError::into_inner);
        String::from_utf8(kept.clone()).expect("text")
    }

    #[test]
    fn the_log_has_what_happened_and_no_detail_of_any_crate() {
        let text = logged(|| {
            tracing::info!(parties = 3, "started");
            tracing::debug!("the client's detail");
            tracing::warn!(target: "lurq::app", "the toolkit's warning");
            tracing::debug!(target: "lurq::reactivity", "a pass settled");
        });
        assert!(text.contains("started parties=3"), "{text}");
        assert!(text.contains("the toolkit's warning"), "{text}");
        assert!(!text.contains("the client's detail"), "{text}");
        assert!(!text.contains("a pass settled"), "{text}");
        assert_eq!(text.lines().count(), 2, "one line each: {text}");
        assert!(!text.contains('\u{1b}'), "no colour codes: {text}");
    }

    #[test]
    fn what_is_typed_does_not_reach_the_log_through_winit() {
        let text = logged(|| {
            tracing::warn!(
                target: "winit::platform_impl::android",
                "Unknown android_activity input event TextEvent({:?})",
                "typed in a warning"
            );
            tracing::error!(target: "winit::platform_impl::android", "typed in an error");
            tracing::warn!(target: "winit", "typed at the root");
            tracing::warn!(target: "lurq::app", "the toolkit's warning");
            tracing::warn!(target: "winit_of_another", "a crate with a longer name");
        });
        assert!(!text.contains("typed"), "{text}");
        assert!(text.contains("the toolkit's warning"), "{text}");
        assert!(text.contains("a crate with a longer name"), "{text}");
        assert_eq!(text.lines().count(), 2, "{text}");
    }
}
