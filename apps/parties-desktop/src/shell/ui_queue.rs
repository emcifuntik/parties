//! The jobs of the window's thread.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, PoisonError, RwLock};

use super::lock;

/// The most jobs that may wait for the window's thread. One more is
/// dropped and logged: the window's thread is not running.
pub const MAX_UI_JOBS: usize = 256;

/// A job for the window's thread.
type Job = Box<dyn FnOnce() + Send>;

/// What wakes the window's thread.
type Wake = Arc<dyn Fn() + Send + Sync>;

/// Work that must run on the window's thread, from whichever thread it is
/// asked for.
///
/// While a window is attached ([`UiQueue::attach`]) a job waits until the
/// window's thread runs the queue ([`UiQueue::run`]). Without a window
/// (before it opens, after it closed, in a test) the thread that posts is
/// the window's thread for that job: it runs at once.
#[derive(Default)]
pub struct UiQueue {
    jobs: Mutex<VecDeque<Job>>,
    wake: RwLock<Option<Wake>>,
}

impl core::fmt::Debug for UiQueue {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("UiQueue")
            .field("waiting", &lock(&self.jobs).len())
            .finish_non_exhaustive()
    }
}

impl UiQueue {
    /// Queues a job. At most [`MAX_UI_JOBS`] wait; one more is dropped.
    pub fn post(&self, job: impl FnOnce() + Send + 'static) {
        // Held until the job waits, so that a window that goes meanwhile
        // runs it on its way out.
        let attached = self.wake.read().unwrap_or_else(PoisonError::into_inner);
        let Some(wake) = attached.clone() else {
            drop(attached);
            // Not through the queue: another thread that runs it would take
            // the job, and what this one posts from inside a turn would
            // overtake the turn.
            return job();
        };
        {
            let mut jobs = lock(&self.jobs);
            if jobs.len() >= MAX_UI_JOBS {
                tracing::warn!("the window's thread is not taking jobs: one was dropped");
                return;
            }
            jobs.push_back(Box::new(job));
        }
        drop(attached);
        wake();
    }

    /// Runs every job that waits. The window's thread calls it when it was
    /// woken.
    pub fn run(&self) {
        loop {
            // The lock is not held while a job runs: a job may post.
            let Some(job) = lock(&self.jobs).pop_front() else {
                return;
            };
            job();
        }
    }

    /// A window is open: `wake` makes its thread call [`UiQueue::run`].
    pub fn attach(&self, wake: Wake) {
        *self.wake.write().unwrap_or_else(PoisonError::into_inner) = Some(wake);
    }

    /// The window is gone: jobs run where they are posted again.
    pub fn detach(&self) {
        *self.wake.write().unwrap_or_else(PoisonError::into_inner) = None;
        self.run();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::thread;

    use super::*;

    #[test]
    fn without_a_window_a_job_runs_on_the_thread_that_posts_it() {
        let queue = Arc::new(UiQueue::default());
        let (started, has_started) = mpsc::channel();
        let (go_on, may_go_on) = mpsc::channel::<()>();
        // One thread is in the middle of a job,
        let busy = {
            let queue = Arc::clone(&queue);
            thread::spawn(move || {
                queue.post(move || {
                    started.send(()).unwrap();
                    may_go_on.recv().unwrap();
                });
            })
        };
        has_started.recv().unwrap();
        // and what another posts is done when `post` returns, by itself.
        let (say, said) = mpsc::channel();
        queue.post(move || say.send(thread::current().id()).unwrap());
        assert_eq!(said.try_recv(), Ok(thread::current().id()));
        go_on.send(()).unwrap();
        busy.join().unwrap();
    }

    #[test]
    fn a_window_that_goes_runs_what_waits() {
        let queue = UiQueue::default();
        let woken = Arc::new(Mutex::new(0));
        let wake = Arc::clone(&woken);
        queue.attach(Arc::new(move || *lock(&wake) += 1));
        let (say, said) = mpsc::channel();
        queue.post(move || say.send(()).unwrap());
        assert!(said.try_recv().is_err());
        assert_eq!(*lock(&woken), 1);
        queue.detach();
        assert!(said.try_recv().is_ok());
    }
}
