//! What must be seen before it is agreed to: a key. The one on a page may give
//! way to another at any moment, and a press that was meant for the one before,
//! of a finger or of a keyboard, agrees to nothing.

use std::{
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use lurq::app::ctx::{Ctx, Timeout};

/// How long a key has to be on show before anything agrees to it.
const LONG_ENOUGH: Duration = Duration::from_millis(600);

/// Whether what a page shows has been there for long enough.
pub(super) struct LookedAt {
    what: Mutex<Option<String>>,
    was_seen: Arc<AtomicBool>,
    after: Timeout,
}

impl LookedAt {
    pub(super) fn new(ctx: &mut Ctx) -> Self {
        let was_seen = Arc::new(AtomicBool::new(false));
        let seen = Arc::clone(&was_seen);
        let after = ctx.create_timeout(LONG_ENOUGH, move || seen.store(true, Ordering::Relaxed));
        Self {
            what: Mutex::default(),
            was_seen,
            after,
        }
    }

    /// Says what is on show, or that there is nothing to agree to. Called by
    /// every render of the page.
    pub(super) fn shows(&self, what: Option<&str>) {
        let mut before = self.what.lock().unwrap_or_else(PoisonError::into_inner);
        if before.as_deref() == what {
            return;
        }
        *before = what.map(str::to_owned);
        self.was_seen.store(false, Ordering::Relaxed);
        if what.is_some() {
            self.after.restart();
        } else {
            self.after.cancel();
        }
    }

    /// `act`, which does nothing before that.
    pub(super) fn then<E>(
        &self,
        act: impl Fn(E) + Send + Sync + 'static,
    ) -> impl Fn(E) + Send + Sync + 'static {
        let was_seen = Arc::clone(&self.was_seen);
        move |event: E| {
            if was_seen.load(Ordering::Relaxed) {
                act(event);
            }
        }
    }
}
