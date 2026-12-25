//! Crash reports of Parties (docs/architecture/11-quality-and-release.md
//! section 8, decision D-48).
//!
//! A panic of Rust, a crash outside Rust (a graphics driver, a codec
//! library) and a part that gave up while the program goes on each make a
//! report of a few kilobytes: what happened, the place in the code, the
//! version and the machine in general terms. The report goes to the project
//! at Sentry whose address the build was made with. A build without an
//! address does nothing of all this.
//!
//! - **One place decides what is sent**: [`report::build`]. It takes what was
//!   found and writes the fields that are allowed, each through a function of
//!   [`allowed`].
//! - **No memory leaves the machine**, so none that could hold a key: of the
//!   stack a report has the addresses of the calls. What they are called is
//!   found at the receiver, in the debug information of the release.
//! - **The switch works at once**: off, nothing is collected or sent, and
//!   what waited is deleted ([`set_enabled`]).
//! - **Nobody waits**: reports are files, a thread of their own delivers
//!   them, and what a dying program could not send its next start does.
//! - **It is bounded**: a problem once in a run, and [`limits`].
//!
//! The crate knows nothing of a window, of lurq or of a graphics card: the
//! programs tell it what it has to know.

mod allowed;
mod cause;
mod dsn;
mod facts;
mod folder;
mod limits;
#[cfg(test)]
#[path = "../tests/linked/mod.rs"]
mod linked;
#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
mod native;
#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
#[path = "native_none.rs"]
mod native;
mod os;
mod panics;
mod record;
mod report;
mod reporter;
mod send;
mod trace;

use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

pub use dsn::{Dsn, DsnError};
pub use facts::Program;
pub use panics::caught;
pub use report::Part;

use facts::{Facts, Gpu};
use folder::Folder;
use report::Evidence;
use reporter::{Reporter, Woken};
use send::Sender;

/// The reporter of this program, once it was started.
static RUNNING: OnceLock<Running> = OnceLock::new();
/// The graphics card, which may be known before the reporter runs.
static GPU: Mutex<Option<Gpu>> = Mutex::new(None);

struct Running {
    program: Program,
    reporter: Arc<Reporter>,
    /// What the thread that sends is made of, until it is.
    parts: Mutex<Option<(Dsn, Woken)>>,
}

/// What a program tells about itself when it starts the reports.
#[derive(Clone, Debug)]
pub struct Setup<'a> {
    /// Which program it is.
    pub program: Program,
    /// Its version.
    pub version: &'a str,
    /// The channel it was released on.
    pub channel: &'a str,
    /// Where reports go: [`dsn_of_build`].
    pub dsn: Option<&'a str>,
    /// The folder for what waits. It belongs to this crate alone.
    pub folder: PathBuf,
    /// The switch.
    pub enabled: bool,
}

/// Why crash reports do not run.
#[derive(Debug, thiserror::Error)]
pub enum StartError {
    /// The build has a wrong address.
    #[error(transparent)]
    Dsn(#[from] DsnError),
    /// The folder for what waits is none of ours: a link, for one. Nothing in
    /// it is read, written or deleted.
    #[error("the folder of the crash reports cannot be used: {0}")]
    Folder(#[source] std::io::Error),
    /// They run already.
    #[error("crash reports are started once")]
    Twice,
}

/// The address a release was built with. `None` for an empty one, and for
/// every build with debug assertions, whatever it was built with: a trial or
/// a test of a developer sends nothing.
#[must_use]
pub fn dsn_of_build(address: Option<&'static str>) -> Option<&'static str> {
    address
        .map(str::trim)
        .filter(|address| !address.is_empty() && !cfg!(debug_assertions))
}

/// Starts crash reports, or finds out that this build has none: `false`.
/// Then nothing of this crate runs, and what another build left in the folder
/// is deleted: nobody would ever send it.
///
/// Switched off, it deletes what an earlier run left and waits for
/// [`set_enabled`].
///
/// # Errors
///
/// A [`StartError`]. The program goes on without crash reports.
pub fn start(setup: &Setup<'_>) -> Result<bool, StartError> {
    let folder = Folder::new(setup.folder.clone());
    folder.is_there().map_err(StartError::Folder)?;
    let dsn = match setup.dsn.map(Dsn::parse).transpose() {
        Ok(Some(dsn)) => dsn,
        no_way_out => {
            if let Err(error) = folder.clear(None) {
                told_later(&error);
            }
            return no_way_out.map(|_| false).map_err(StartError::Dsn);
        }
    };
    let mut facts = Facts::of_this_machine(setup.program, setup.version, setup.channel);
    facts.gpu = GPU.lock().unwrap_or_else(PoisonError::into_inner).clone();
    let (reporter, woken) = Reporter::new(facts, setup.folder.clone());
    let running = Running {
        program: setup.program,
        reporter: Arc::new(reporter),
        parts: Mutex::new(Some((dsn, woken))),
    };
    RUNNING.set(running).map_err(|_| StartError::Twice)?;
    set_enabled(setup.enabled);
    Ok(true)
}

/// Whether this program can send crash reports at all: there is something to
/// switch.
#[must_use]
pub fn is_available() -> bool {
    RUNNING.get().is_some()
}

/// Switches crash reports on or off, at once and for this run: the program
/// keeps the choice itself. Touches the disk.
pub fn set_enabled(on: bool) {
    let Some(running) = RUNNING.get() else {
        return;
    };
    if on {
        running.engage();
    } else {
        native::arm(false);
        if let Err(error) = running.reporter.switch_off(native::record()) {
            told_later(&error);
        }
    }
}

fn told_later(error: &std::io::Error) {
    tracing::warn!(%error, "crash reports that waited could not all be deleted; the next start tries again");
}

/// Notes the graphics card the window draws with and the version of its
/// driver.
pub fn set_gpu(name: &str, driver: &str) {
    let gpu = Gpu {
        name: name.to_owned(),
        driver: driver.to_owned(),
    };
    *GPU.lock().unwrap_or_else(PoisonError::into_inner) = Some(gpu.clone());
    if let Some(running) = RUNNING.get() {
        running.reporter.set_gpu(gpu, native::record());
    }
}

/// Reports that a part gave up while the program goes on. `names` say what it
/// was, in words that stand in the source: a library, a codec. The same part
/// with the same names is reported once in a run.
///
/// A name is one word of letters, digits and `.-+_`: anything else in it
/// would be left out.
pub fn given_up(part: Part, names: [&'static str; 2]) {
    debug_assert!(
        names.iter().all(|name| allowed::word(name) == *name),
        "no names: {names:?}"
    );
    let names = names.map(Into::into);
    report_here(&Evidence::GivenUp { part, names });
}

/// Reports `evidence` with the stack of this thread.
fn report_here(evidence: &Evidence) {
    let Some(running) = RUNNING.get().filter(|running| running.reporter.is_on()) else {
        return;
    };
    let mut trace = Box::default();
    os::trace_here(&mut trace);
    running.reporter.report(evidence, &trace);
}

impl Running {
    /// Switches on, and puts in place what runs from then on: the handlers
    /// and the thread that sends.
    fn engage(&self) {
        let parts = self
            .parts
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if parts.is_some() {
            os::prepare();
            panics::install();
            let installed = self
                .reporter
                .make_record()
                .map_err(|error| error.to_string())
                .and_then(|record| native::install(record).map_err(|error| error.to_string()));
            if let Err(error) = installed {
                tracing::warn!(%error, "only panics are reported");
            }
        }
        self.reporter.switch_on(native::record());
        native::arm(true);
        if let Some((dsn, woken)) = parts {
            let reporter = Arc::clone(&self.reporter);
            let program = self.program;
            let sending = move || reporter.send_all(&Sender::new(dsn, program), &woken);
            let spawned = std::thread::Builder::new()
                .name("parties-crash".to_owned())
                .spawn(sending);
            if let Err(error) = spawned {
                tracing::warn!(%error, "crash reports wait for the next start");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_build_without_an_address_runs_nothing() {
        let temp = tempfile::tempdir().expect("a directory");
        let folder = temp.path().join("crash-reports");
        // What an earlier build left that had one.
        let left = || {
            std::fs::create_dir(&folder).expect("made");
            std::fs::write(folder.join("counts"), b"x").expect("written");
        };
        left();
        let setup = Setup {
            program: Program::Client,
            version: "2.0.1",
            channel: "stable",
            dsn: None,
            folder: folder.clone(),
            enabled: true,
        };
        assert!(!start(&setup).expect("no error"));
        assert!(!is_available());
        set_enabled(true);
        given_up(Part::VideoDecoder, ["nvdec", "H.265"]);
        assert!(!folder.exists());
        // And a wrong one is an error the program goes on after.
        left();
        let wrong = Setup {
            dsn: Some("https://example.org"),
            ..setup
        };
        assert!(matches!(start(&wrong), Err(StartError::Dsn(_))));
        assert!(!folder.exists());
        assert!(!is_available());
    }

    /// The tests of this repository are builds with debug assertions.
    #[test]
    fn a_build_of_a_developer_has_no_address() {
        let address = Some("https://0a1b@example.org/1");
        assert_eq!(dsn_of_build(address).is_none(), cfg!(debug_assertions));
        assert_eq!(dsn_of_build(Some("  ")), None);
        assert_eq!(dsn_of_build(None), None);
    }
}
