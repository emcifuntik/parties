//! The running call: who holds it, and when it ends.
//!
//! The owner of the devices closes a stream before it opens it again, and
//! for a moment nobody holds the call. A call that ended there would send
//! the phone back to its own route, which breaks the stream that opens
//! next, and so on without an end. So a call nobody holds runs on for
//! [`CALL_LINGER`], and the next hold keeps it.
//!
//! Nothing asks the backend for anything after its last stream has closed,
//! so a thread waits for that end. There is one while a call waits to end,
//! and none otherwise.

use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use super::{CallAudio, DeviceError, StreamHealth, StreamStatus};

/// How long a call nobody holds runs on: longer than it takes to open a
/// stream again, short enough that music another application plays sounds
/// right again soon after the user has left.
pub(super) const CALL_LINGER: Duration = Duration::from_secs(1);

/// How many times longer an interrupted call runs on after each try to open
/// a stream. The owner of the devices tries once in
/// [`DEVICE_POLL_INTERVAL_MS`](crate::device::DEVICE_POLL_INTERVAL_MS), which
/// is as long as one [`CALL_LINGER`], and may be late.
const INTERRUPTED_LINGERS: u32 = 3;

#[derive(Default)]
struct State {
    /// What the streams that hold the call report through.
    holds: Vec<Arc<StreamHealth>>,
    /// When the call that nobody holds ends.
    ends_at: Option<Instant>,
    /// Whether a thread waits for that.
    waited_for: bool,
    /// Whether the router is gone: no stream opens again.
    abandoned: bool,
}

impl State {
    const fn runs(&self) -> bool {
        !self.holds.is_empty() || self.ends_at.is_some()
    }
}

/// The call of a phone, running or not. It begins and ends under the lock
/// of its state, so that neither overtakes the other.
pub(super) struct Call {
    audio: Arc<dyn CallAudio>,
    linger: Duration,
    state: Mutex<State>,
    changed: Condvar,
}

/// A stream's part in the call: the call runs while there is one. The
/// stream closes before it lets go of this.
pub struct CallHold {
    call: Arc<Call>,
    health: Arc<StreamHealth>,
}

impl CallHold {
    /// What the stream has to report through: an interruption of the call
    /// breaks it there.
    #[must_use]
    pub const fn health(&self) -> &Arc<StreamHealth> {
        &self.health
    }
}

impl Drop for CallHold {
    fn drop(&mut self) {
        self.call.release(&self.health);
    }
}

impl Call {
    /// A call that does not run yet.
    pub(super) fn new(audio: Arc<dyn CallAudio>, linger: Duration) -> Arc<Self> {
        Arc::new(Self {
            audio,
            linger,
            state: Mutex::default(),
            changed: Condvar::new(),
        })
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn runs(&self) -> bool {
        self.state().runs()
    }

    /// Whether a stream of the call is open, or opens.
    pub(super) fn is_held(&self) -> bool {
        !self.state().holds.is_empty()
    }

    /// Makes every stream of the call one that has to be opened again.
    pub(super) fn break_streams(&self) {
        for health in &self.state().holds {
            health.set_status(StreamStatus::Invalidated);
        }
    }

    /// Lets a call that nobody holds run on for longer. One that does not
    /// run stays that way.
    pub(super) fn outlast_an_interruption(&self) {
        let mut state = self.state();
        if state.ends_at.is_some() {
            // Whoever waits for the earlier end finds this one then.
            state.ends_at = Some(Instant::now() + self.linger * INTERRUPTED_LINGERS);
        }
    }

    /// Keeps the call running, and begins it when it does not run: `true`
    /// then.
    pub(super) fn hold(self: &Arc<Self>) -> Result<(CallHold, bool), DeviceError> {
        let mut state = self.state();
        let begins = !state.runs();
        if begins {
            self.audio.begin()?;
        }
        let health = Arc::new(StreamHealth::default());
        state.holds.push(Arc::clone(&health));
        state.ends_at = None;
        self.changed.notify_one();
        let call = Arc::clone(self);
        Ok((CallHold { call, health }, begins))
    }

    fn release(self: &Arc<Self>, health: &Arc<StreamHealth>) {
        let mut state = self.state();
        state.holds.retain(|held| !Arc::ptr_eq(held, health));
        if !state.holds.is_empty() {
            return;
        }
        if state.abandoned {
            self.audio.end();
            return;
        }
        state.ends_at = Some(Instant::now() + self.linger);
        if state.waited_for {
            // It still waits for an end that was called off, and finds this
            // later one.
            return;
        }
        let call = Arc::clone(self);
        let waits = std::thread::Builder::new()
            .name("parties-call".into())
            .spawn(move || call.wait_for_the_end());
        state.waited_for = waits.is_ok();
        if waits.is_err() {
            // Better a gap when a stream opens again than a phone that stays
            // in the mode of a call.
            state.ends_at = None;
            self.audio.end();
        }
    }

    /// Ends the call when its time has come, unless somebody holds it by
    /// then.
    fn wait_for_the_end(&self) {
        let mut state = self.state();
        while let Some(at) = state.ends_at {
            let left = at.saturating_duration_since(Instant::now());
            if left.is_zero() {
                state.ends_at = None;
                self.audio.end();
            } else {
                let woken = self.changed.wait_timeout(state, left);
                state = woken.unwrap_or_else(PoisonError::into_inner).0;
            }
        }
        state.waited_for = false;
    }

    /// The router is gone. A call that only waited to end does so now, and
    /// one that is held ends with its last hold.
    pub(super) fn abandon(&self) {
        let mut state = self.state();
        state.abandoned = true;
        if state.ends_at.take().is_some() {
            self.audio.end();
        }
        self.changed.notify_one();
    }
}
