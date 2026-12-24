//! Makes reports, keeps them until they are delivered, and stops at once when
//! it is switched off.

use std::fs::File;
use std::io::{Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, sync_channel};
use std::sync::{Mutex, MutexGuard, PoisonError, TryLockError};
use std::time::{Duration, SystemTime};

use crate::facts::{Facts, Gpu};
use crate::folder::{self, Folder};
use crate::limits::Limits;
use crate::record::{self, Problem};
use crate::report::{self, Evidence, Stamp};
use crate::send::{Delivery, Sender};
use crate::trace::Trace;

/// How long a report that could not be delivered waits for another try.
const RETRY: Duration = Duration::from_secs(15 * 60);
/// How often, and with which pauses, a thread that panics tries to get at the
/// counts. It must not wait for good: it may hold the lock itself.
const LOCK_TRIES: u32 = 20;
const LOCK_PAUSE: Duration = Duration::from_millis(5);
/// How often the graphics card may change in a run and be noted.
const MAX_CARD_CHANGES: u32 = 8;

/// What the threads share under the lock. Whoever changes the folder holds
/// it.
#[derive(Debug)]
struct Work {
    facts: Facts,
    limits: Limits,
    card_changes: u32,
}

/// The reporter of one program.
#[derive(Debug)]
pub(crate) struct Reporter {
    on: AtomicBool,
    folder: Folder,
    /// The name of this run's record.
    run: String,
    work: Mutex<Work>,
    wake: SyncSender<()>,
}

/// What wakes the thread that sends.
pub(crate) struct Woken(Receiver<()>);

impl Reporter {
    /// A reporter that is switched off.
    pub(crate) fn new(facts: Facts, folder: PathBuf) -> (Self, Woken) {
        let (wake, woken) = sync_channel(1);
        let reporter = Self {
            on: AtomicBool::new(false),
            folder: Folder::new(folder),
            run: name(&stamp(SystemTime::now()).id),
            work: Mutex::new(Work {
                facts,
                limits: Limits::default(),
                card_changes: 0,
            }),
            wake,
        };
        (reporter, Woken(woken))
    }

    pub(crate) fn is_on(&self) -> bool {
        self.on.load(Ordering::Acquire)
    }

    fn lock(&self) -> MutexGuard<'_, Work> {
        self.work.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn lock_soon(&self) -> Option<MutexGuard<'_, Work>> {
        for _ in 0..LOCK_TRIES {
            match self.work.try_lock() {
                Ok(work) => return Some(work),
                Err(TryLockError::Poisoned(work)) => return Some(work.into_inner()),
                Err(TryLockError::WouldBlock) => std::thread::sleep(LOCK_PAUSE),
            }
        }
        None
    }

    /// The record of this run, for the handler of a crash.
    pub(crate) fn make_record(&self) -> std::io::Result<File> {
        self.folder.make_record(&self.run)
    }

    /// Switches on: from now on problems are reported. `record` is the record
    /// of this run, if there is one.
    pub(crate) fn switch_on(&self, record: Option<&File>) {
        let mut work = self.lock();
        work.limits = Limits::of_text(&self.folder.counts());
        note_facts(record, &work.facts);
        self.on.store(true, Ordering::Release);
    }

    /// Switches off: from now on nothing is collected, and what waited is
    /// deleted. A delivery that is under way at this moment cannot be called
    /// back.
    pub(crate) fn switch_off(&self, record: Option<&File>) -> std::io::Result<()> {
        self.on.store(false, Ordering::Release);
        let _work = self.lock();
        let Some(mut record) = record else {
            return self.folder.clear(None);
        };
        // The handler of a crash keeps the file for the whole run: it is
        // emptied, and goes with the next start.
        let emptied = record
            .set_len(0)
            .and_then(|()| record.seek(SeekFrom::Start(0)));
        let cleared = self.folder.clear(Some(&self.folder.record(&self.run)));
        emptied.and(cleared)
    }

    /// Notes the graphics card the window draws with.
    pub(crate) fn set_gpu(&self, gpu: Gpu, record: Option<&File>) {
        let mut work = self.lock();
        if work.facts.gpu.as_ref() == Some(&gpu) || work.card_changes >= MAX_CARD_CHANGES {
            return;
        }
        work.card_changes += 1;
        work.facts.gpu = Some(gpu);
        if self.is_on() {
            note_facts(record, &work.facts);
        }
    }

    /// Reports something that went wrong just now, unless there were enough.
    /// Runs on the thread it went wrong on, and does not wait for the network.
    pub(crate) fn report(&self, evidence: &Evidence, trace: &Trace) {
        if !self.is_on() {
            return;
        }
        let Some(mut work) = self.lock_soon() else {
            return;
        };
        let stamp = stamp(SystemTime::now());
        let problem = report::problem_of(evidence, trace);
        // Asked again under the lock: it may have been switched off since.
        if self.is_on() && work.limits.take_now(problem, stamp.seconds) {
            let report = record::report(stamp, &work.facts, evidence, trace);
            self.keep(&work.limits, stamp, &report);
        }
    }

    /// Makes reports of the crashes earlier runs ended with.
    pub(crate) fn take_crashes(&self) {
        let this_run = self.folder.record(&self.run);
        for path in self.folder.records() {
            if path == this_run {
                continue;
            }
            let mut work = self.lock();
            if !self.is_on() {
                return;
            }
            let bytes = self.folder.read(&path);
            if let Some(crash) = bytes.and_then(|bytes| record::read_crash(&bytes)) {
                let Problem {
                    facts,
                    evidence,
                    trace,
                } = &crash;
                let problem = report::problem_of(evidence, trace);
                let stamp = stamp(folder::modified(&path));
                let today = seconds(SystemTime::now());
                if work.limits.take_of_earlier(problem, today) {
                    let report = record::report(stamp, facts, evidence, trace);
                    self.keep(&work.limits, stamp, &report);
                }
            }
            folder::remove(&path);
        }
    }

    /// Puts a report into the folder and wakes the thread that sends. A
    /// report that cannot be kept is lost: a full disk is no reason to fail
    /// a second time.
    fn keep(&self, limits: &Limits, stamp: Stamp, report: &[u8]) {
        let kept = self
            .folder
            .set_counts(&limits.to_text())
            .and_then(|()| self.folder.put(&name(&stamp.id), report));
        if kept.is_ok() {
            // Full means that it is awake already.
            let _ = self.wake.try_send(());
        }
    }

    /// Sends what waits, the oldest first. `true` if something is left that
    /// is worth another try.
    fn send_waiting(&self, sender: &Sender) -> bool {
        let waiting = {
            let _work = self.lock();
            self.folder.waiting()
        };
        for path in waiting {
            let Some(report) = self.next(&path) else {
                continue;
            };
            // Not under the lock: this may take as long as it takes.
            match sender.deliver(&report) {
                Delivery::Done | Delivery::Refused => {
                    let _work = self.lock();
                    folder::remove(&path);
                }
                Delivery::Later => return true,
            }
        }
        false
    }

    /// The bytes to send of a report that waits, as long as reports are
    /// switched on. They are made now, out of what the file says; one that is
    /// no report is deleted.
    fn next(&self, path: &Path) -> Option<Vec<u8>> {
        let _work = self.lock();
        if !self.is_on() {
            return None;
        }
        let kept = self.folder.read(path);
        let report = kept
            .and_then(|bytes| record::read_report(&bytes))
            .map(|(stamp, problem)| {
                report::build(&problem.evidence, &problem.trace, &problem.facts, stamp)
            });
        if report.is_none() {
            folder::remove(path);
        }
        report
    }

    /// The work of the thread that sends, for as long as the program runs.
    /// Nobody waits for it: a program that ends leaves the rest to its next
    /// start.
    pub(crate) fn send_all(&self, sender: &Sender, woken: &Woken) {
        self.take_crashes();
        loop {
            let ended = if self.send_waiting(sender) {
                woken.0.recv_timeout(RETRY) == Err(RecvTimeoutError::Disconnected)
            } else {
                woken.0.recv().is_err()
            };
            if ended {
                return;
            }
        }
    }
}

fn note_facts(record: Option<&File>, facts: &Facts) {
    if let Some(record) = record
        && let Err(error) = record::write_facts(record, facts)
    {
        tracing::debug!(%error, "the record of a crash could not be begun");
    }
}

fn seconds(time: SystemTime) -> u64 {
    time.duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

fn stamp(time: SystemTime) -> Stamp {
    let mut id = [0; 16];
    if getrandom::fill(&mut id).is_err() {
        // Without random numbers the time has to do: two reports of one
        // program are not made in the same moment.
        let nanos = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
        id = nanos.map_or(0, |since| since.as_nanos()).to_be_bytes();
    }
    Stamp {
        id,
        seconds: seconds(time),
    }
}

fn name(id: &[u8; 16]) -> String {
    format!("{:032x}", u128::from_be_bytes(*id))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::allowed::PanicText;
    use crate::facts::Program;
    use crate::limits::MAX_PER_START;
    use crate::report::Place;

    fn reporter() -> (tempfile::TempDir, Reporter, Woken) {
        let temp = tempfile::tempdir().expect("a directory");
        let facts = Facts::of_this_machine(Program::Client, "2.0.1", "stable");
        let (reporter, woken) = Reporter::new(facts, temp.path().join("crash-reports"));
        (temp, reporter, woken)
    }

    fn panic(line: u32) -> Evidence {
        Evidence::Panic {
            text: PanicText::Literal("a test".into()),
            place: Some(Place {
                file: "crates/a.rs".to_owned(),
                line,
            }),
            caught_by: None,
        }
    }

    #[test]
    fn a_problem_is_kept_once_and_wakes_the_sender() {
        let (_temp, reporter, woken) = reporter();
        reporter.report(&panic(1), &Trace::default());
        assert!(reporter.folder.waiting().is_empty(), "it is off");
        reporter.switch_on(None);
        for _ in 0..3 {
            reporter.report(&panic(1), &Trace::default());
        }
        assert_eq!(reporter.folder.waiting().len(), 1);
        assert_eq!(woken.0.try_recv(), Ok(()));
        for line in 2..50 {
            reporter.report(&panic(line), &Trace::default());
        }
        assert_eq!(reporter.folder.waiting().len(), MAX_PER_START);
    }

    #[test]
    fn switched_off_nothing_is_left_and_nothing_comes() {
        let (temp, reporter, _woken) = reporter();
        let record = reporter.make_record().expect("made");
        reporter.switch_on(Some(&record));
        reporter.report(&panic(1), &Trace::default());
        let waiting = reporter.folder.waiting();
        assert_eq!(waiting.len(), 1);

        reporter.switch_off(Some(&record)).expect("deleted");
        reporter.report(&panic(2), &Trace::default());
        reporter.set_gpu(
            Gpu {
                name: "AMD".to_owned(),
                driver: "1.2".to_owned(),
            },
            Some(&record),
        );
        assert!(waiting.iter().all(|path| reporter.next(path).is_none()));
        let left = std::fs::read_dir(temp.path().join("crash-reports")).expect("the folder");
        let left: Vec<_> = left.flatten().map(|entry| entry.path()).collect();
        assert_eq!(left, [reporter.folder.record(&reporter.run)]);
        assert_eq!(record.metadata().expect("its length").len(), 0);

        // On again: the record begins anew.
        reporter.switch_on(Some(&record));
        reporter.report(&panic(3), &Trace::default());
        assert_eq!(reporter.folder.waiting().len(), 1);
        let written = std::fs::read_to_string(&left[0]).expect("read");
        assert!(written.starts_with("facts {"), "{written}");
        assert_eq!(written.lines().count(), 1);
    }

    /// Whatever lies in the folder: only what a report may hold leaves it.
    #[test]
    fn a_file_of_somebody_else_is_deleted_and_not_sent() {
        let (temp, reporter, _woken) = reporter();
        reporter.switch_on(None);
        reporter.report(&panic(1), &Trace::default());
        let own = reporter.folder.waiting().remove(0);
        let sent = reporter.next(&own).expect("a report");
        assert!(sent.starts_with(b"{\"event_id\""), "it is made to be sent");
        let written = std::fs::read(&own).expect("read");

        let private = temp.path().join("private");
        std::fs::write(&private, &written).expect("written");
        let folder = temp.path().join("crash-reports");
        // Under names of ours: any other is not even looked at.
        let named = |number: u8| folder.join(name(&[number; 16])).with_extension("report");
        std::fs::hard_link(&private, named(1)).expect("linked");
        std::fs::write(named(2), b"a letter of Oksana").expect("written");
        std::fs::write(named(3), &sent).expect("written");
        let half = &written[..written.len() / 2];
        std::fs::write(named(4), half).expect("written");
        let waiting = reporter.folder.waiting();
        assert_eq!(waiting.len(), 5);
        for path in waiting {
            assert_eq!(reporter.next(&path).is_some(), path == own, "{path:?}");
            assert_eq!(path.exists(), path == own, "{path:?}");
        }
        assert!(private.exists());
    }

    #[test]
    fn a_thread_that_holds_the_lock_and_panics_does_not_wait_for_itself() {
        let (_temp, reporter, _woken) = reporter();
        reporter.switch_on(None);
        let held = reporter.lock();
        let begun = std::time::Instant::now();
        reporter.report(&panic(1), &Trace::default());
        assert!(begun.elapsed() < Duration::from_secs(5));
        drop(held);
        assert!(reporter.folder.waiting().is_empty());
    }
}
