//! A test that measures time, in a process the scheduler prefers.
//!
//! Some tests run real threads in real time and measure what they did:
//! pictures that keep time with their sound, a query that is sent once a
//! period, a tone that is heard without a gap. Their bounds are those of
//! a machine that gives a thread the processor when its timer is due. A
//! build that runs next to the tests takes that away: every core is busy
//! with work of the same priority, a thread that wakes waits for its
//! turn, and the test measures the build.
//!
//! [`ahead_of_other_work`] takes the test out of that queue. The test
//! runs once more, alone, in a process of its own whose priority is above
//! that of ordinary work, so that its threads get a processor when they
//! ask for one whatever else the machine compiles. Nothing a test asserts
//! changes, and nothing is tried twice: the outcome of that one run is
//! the outcome of the test.
//!
//! ```no_run
//! #[test]
//! fn pictures_keep_time_with_their_sound() {
//!     if parties_testkit::ahead::ahead_of_other_work("pictures_keep_time_with_their_sound") {
//!         return;
//!     }
//!     // The test, as it was.
//! }
//! ```
//!
//! It is not a test clock: such a test still depends on a machine that is
//! fast enough for what it runs, and on nothing of the same or a higher
//! priority taking every core. Logic that takes the time as an argument
//! is tested with times of the test's own, and needs none of this.
//!
//! On Windows the process is started with the priority class "above
//! normal" and without a console window. Elsewhere raising a priority
//! needs a privilege a test does not have: the test runs where it is.

use std::process::Command;

/// The environment variable that says a test already runs in the process
/// [`ahead_of_other_work`] started for it.
pub const AHEAD_VARIABLE: &str = "PARTIES_TEST_AHEAD";

/// Runs the test named `test` in a process of its own, ahead of ordinary
/// work, and waits for it. `test` is the name the test harness knows the
/// calling test by: the name of its function, with the path of its
/// modules for a test inside a library (`a::b::the_test`).
///
/// Returns `true` when the test ran there and passed: the caller returns.
/// Returns `false` when the caller is to run the test itself: it is in
/// that process already, or the platform has no such process to offer.
/// What the test printed there is printed here.
///
/// # Panics
///
/// When the test failed in its process, and when no test has that name
/// (a name that was mistyped must not turn a test into nothing).
#[must_use]
pub fn ahead_of_other_work(test: &str) -> bool {
    if std::env::var_os(AHEAD_VARIABLE).is_some() {
        return false;
    }
    let Some(mut command) = command_ahead() else {
        return false;
    };
    command
        .args([
            test,
            "--exact",
            "--include-ignored",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(AHEAD_VARIABLE, "1");
    let Ok(output) = command.output() else {
        // The process could not be started: the test still runs.
        return false;
    };
    let said = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    println!("{said}");
    assert!(
        output.status.success(),
        "`{test}` failed in the process it ran in ({}); what it said is above",
        output.status
    );
    assert!(
        ran_one(&said),
        "no test is named `{test}`: nothing ran in its place"
    );
    true
}

/// Whether the harness says that exactly one test ran and passed.
fn ran_one(said: &str) -> bool {
    said.lines()
        .any(|line| line.starts_with("test result: ok. 1 passed;"))
}

/// This test program once more, to be started ahead of ordinary work.
#[cfg(windows)]
fn command_ahead() -> Option<Command> {
    use std::os::windows::process::CommandExt;

    /// `ABOVE_NORMAL_PRIORITY_CLASS`: above a build, below what the
    /// system itself needs.
    const ABOVE_NORMAL_PRIORITY_CLASS: u32 = 0x0000_8000;
    /// `CREATE_NO_WINDOW`: a test never opens a console window.
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    let mut command = Command::new(std::env::current_exe().ok()?);
    command.creation_flags(ABOVE_NORMAL_PRIORITY_CLASS | CREATE_NO_WINDOW);
    Some(command)
}

/// No such process where raising a priority needs a privilege.
#[cfg(not(windows))]
fn command_ahead() -> Option<Command> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_test_runs_once_in_the_process_made_for_it() {
        let here = std::env::var_os(AHEAD_VARIABLE).is_some();
        let ran_there =
            ahead_of_other_work("ahead::tests::a_test_runs_once_in_the_process_made_for_it");
        // In that process the test runs itself, and nothing is started
        // from there.
        if here {
            assert!(!ran_there);
        }
        // Where there is such a process, the test ran in it.
        assert_eq!(ran_there, cfg!(windows) && !here);
    }

    #[test]
    #[cfg_attr(
        not(windows),
        ignore = "no process ahead of ordinary work on this platform"
    )]
    #[should_panic(expected = "no test is named")]
    fn a_name_no_test_has_is_not_a_test_that_passed() {
        let _ = ahead_of_other_work("ahead::tests::no_such_test");
    }

    #[test]
    #[cfg_attr(
        not(windows),
        ignore = "no process ahead of ordinary work on this platform"
    )]
    #[should_panic(expected = "failed in the process it ran in")]
    fn a_test_that_fails_there_fails_here() {
        if !ahead_of_other_work("ahead::tests::a_test_that_fails_there_fails_here") {
            panic!("the body of the test, where it runs");
        }
    }

    #[test]
    fn the_harness_is_read_for_one_test_that_passed() {
        assert!(ran_one(
            "running 1 test\ntest a ... ok\n\ntest result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 16 filtered out; finished in 0.31s\n"
        ));
        assert!(!ran_one(
            "running 0 tests\n\ntest result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 17 filtered out; finished in 0.00s\n"
        ));
    }
}
