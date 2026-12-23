//! One async runtime per peer, as separate processes would have.
//!
//! A scenario runs a server, a publisher and viewers in one process. Each
//! gets a [`PeerRuntime`]: a thread of its own with a single-threaded
//! runtime, so that one peer's work never waits behind another's on a
//! shared scheduler, and what a viewer measures is the network between the
//! peers and not the test harness.
//!
//! # Timer granularity
//!
//! The QUIC library keeps its timers (pacing, loss detection, delayed
//! acknowledgements) on the runtime's timer. On Windows that timer wakes
//! with the granularity of the system timer: 15.6 ms unless the process
//! raises it. [`Timers::Fine`] makes a helper thread wake the runtime every
//! [`crate::clock::TIMER_STEP`], which makes the runtime look at its timers
//! that often: about what a Linux server has, and what a Windows client has
//! once it raises the timer resolution. [`Timers::Coarse`] leaves the
//! runtime as the operating system gives it. [`timer_granularity`] measures
//! which one a runtime really has.

use core::future::Future;
use core::time::Duration;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread::JoinHandle;
use std::time::Instant;

use thiserror::Error;
use tokio::runtime::Handle;
use tokio::sync::{Notify, oneshot};

use crate::clock::TIMER_STEP;

/// How finely a [`PeerRuntime`] looks at its timers.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Timers {
    /// A helper thread wakes the runtime every
    /// [`TIMER_STEP`](crate::clock::TIMER_STEP).
    #[default]
    Fine,
    /// The runtime wakes when the operating system wakes it.
    Coarse,
}

/// Why a [`PeerRuntime`] could not be started, or a task on it gave no
/// result.
#[derive(Debug, Error)]
pub enum RuntimeError {
    /// A thread or the runtime could not be created.
    #[error("the runtime could not be started: {0}")]
    Start(#[from] std::io::Error),
    /// The runtime's thread ended before it reported back.
    #[error("the runtime's thread ended early")]
    ThreadEnded,
    /// The task panicked or the runtime was shut down under it.
    #[error("the task did not finish")]
    TaskLost,
}

/// A thread with a single-threaded async runtime. Dropping it stops the
/// runtime and every task on it.
#[derive(Debug)]
pub struct PeerRuntime {
    handle: Handle,
    stop: Option<oneshot::Sender<()>>,
    kicking: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    kicker: Option<JoinHandle<()>>,
}

impl PeerRuntime {
    /// Starts a runtime on a thread called `name`.
    ///
    /// # Errors
    ///
    /// A [`RuntimeError`] when a thread or the runtime cannot be created.
    pub fn start(name: &str, timers: Timers) -> Result<Self, RuntimeError> {
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        let (stop_tx, stop_rx) = oneshot::channel::<()>();
        let kick = Arc::new(Notify::new());
        let runtime_kick = Arc::clone(&kick);
        let thread = std::thread::Builder::new()
            .name(format!("testkit-{name}"))
            .spawn(move || {
                let runtime = match tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    Ok(runtime) => runtime,
                    Err(error) => {
                        let _ = ready_tx.send(Err(error));
                        return;
                    }
                };
                let _ = ready_tx.send(Ok(runtime.handle().clone()));
                runtime.block_on(async move {
                    // Every kick wakes this task, and with it the runtime,
                    // which then fires the timers that are due.
                    let kicked = async {
                        loop {
                            runtime_kick.notified().await;
                        }
                    };
                    tokio::select! {
                        () = kicked => {}
                        _ = stop_rx => {}
                    }
                });
            })?;
        let handle = ready_rx
            .recv()
            .map_err(|_| RuntimeError::ThreadEnded)?
            .map_err(RuntimeError::Start)?;

        let kicking = Arc::new(AtomicBool::new(timers == Timers::Fine));
        let kicker = if timers == Timers::Fine {
            let kicking = Arc::clone(&kicking);
            Some(
                std::thread::Builder::new()
                    .name(format!("testkit-{name}-kick"))
                    .spawn(move || {
                        while kicking.load(Ordering::Relaxed) {
                            std::thread::sleep(TIMER_STEP);
                            kick.notify_one();
                        }
                    })?,
            )
        } else {
            None
        };
        Ok(Self {
            handle,
            stop: Some(stop_tx),
            kicking,
            thread: Some(thread),
            kicker,
        })
    }

    /// The handle of the runtime, to spawn on it from anywhere.
    #[must_use]
    pub const fn handle(&self) -> &Handle {
        &self.handle
    }

    /// Starts `future` as a task of this runtime.
    pub fn spawn<F>(&self, future: F) -> tokio::task::JoinHandle<F::Output>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        self.handle.spawn(future)
    }

    /// Runs `future` on this runtime and blocks the calling thread until it
    /// is done. Not to be called from a task of an async runtime.
    ///
    /// # Errors
    ///
    /// [`RuntimeError::TaskLost`] when the task panicked or the runtime was
    /// shut down under it.
    pub fn run<F>(&self, future: F) -> Result<F::Output, RuntimeError>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        let (done_tx, done_rx) = mpsc::sync_channel(1);
        self.handle.spawn(async move {
            let _ = done_tx.send(future.await);
        });
        done_rx.recv().map_err(|_| RuntimeError::TaskLost)
    }
}

impl Drop for PeerRuntime {
    fn drop(&mut self) {
        self.kicking.store(false, Ordering::Relaxed);
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        if let Some(kicker) = self.kicker.take() {
            let _ = kicker.join();
        }
    }
}

/// How late the runtime's own timer fires for a sleep of one millisecond:
/// the median of `samples` sleeps. Call it from a task of the runtime to
/// measure.
pub async fn timer_granularity(samples: u32) -> Duration {
    let mut waits: Vec<Duration> = Vec::new();
    for _ in 0..samples.max(1) {
        let start = Instant::now();
        tokio::time::sleep(Duration::from_millis(1)).await;
        waits.push(start.elapsed());
    }
    waits.sort_unstable();
    waits.get(waits.len() / 2).copied().unwrap_or_default()
}
