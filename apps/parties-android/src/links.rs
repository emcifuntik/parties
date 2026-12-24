//! `parties://` links the system opens the application with: from a web page,
//! a message, or any other application of the phone, which may put into one
//! whatever it likes.
//!
//! What such a link does is the same on every system and is in
//! [`parties_shell::links`]: it opens "Join a party" and asks nobody
//! anything. Here is how it gets there. Java tells a link when it comes,
//! which may be before there is a client or a window, and the dialog opens on
//! the window's thread.

use std::sync::{Mutex, MutexGuard, PoisonError};

use parties_shell::links::{OutsideLink, check};
use parties_ui::live::LiveCore;

type WakeWindow = Box<dyn Fn() + Send>;

/// The way of a link from Java into the window. No link is ever logged: one
/// with a join code lets whoever reads it into a party.
#[derive(Default)]
pub struct Links {
    link: OutsideLink,
    wake: Mutex<Option<WakeWindow>>,
}

impl Links {
    fn wake(&self) -> MutexGuard<'_, Option<WakeWindow>> {
        self.wake.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn wake_window(&self) {
        if let Some(wake) = &*self.wake() {
            wake();
        }
    }

    /// The system opened the application with `text`. On the main thread of
    /// Java, which does not wait for what comes of it.
    pub fn arrived(&self, text: &str) {
        match check(text) {
            Ok(link) => {
                self.link.arrived(link);
                self.wake_window();
            }
            Err(error) => tracing::warn!(%error, "the system gave a link that is none"),
        }
    }

    /// The window is there: `wake` has its thread call [`Self::open`]. It does
    /// so at once for a link that came before the window.
    pub fn window_opens(&self, wake: impl Fn() + Send + 'static) {
        *self.wake() = Some(Box::new(wake));
        self.turned();
    }

    /// The window may show something else now: a link that waited for the end
    /// of the first start may be opened. Called after each turn of the feed.
    pub fn turned(&self) {
        if self.link.waits() {
            self.wake_window();
        }
    }

    /// Opens "Join a party" with the link that waits, if there is one and the
    /// user has an identity. On the window's thread.
    pub fn open(&self, core: &LiveCore) {
        self.link.open(core);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU32, Ordering};

    use super::*;

    const LINK: &str = "parties://127.0.0.1:7800#h=AAAAAAAAAAAAAAAAAAAAAA";

    fn window(links: &Links) -> Arc<AtomicU32> {
        let woken = Arc::new(AtomicU32::new(0));
        let counts = Arc::clone(&woken);
        links.window_opens(move || {
            counts.fetch_add(1, Ordering::Relaxed);
        });
        woken
    }

    #[test]
    fn a_link_wakes_the_window_whichever_comes_first() {
        let links = Links::default();
        let woken = window(&links);
        assert_eq!(woken.load(Ordering::Relaxed), 0, "nothing waits");
        links.turned();
        assert_eq!(woken.load(Ordering::Relaxed), 0);
        links.arrived(LINK);
        assert_eq!(woken.load(Ordering::Relaxed), 1);
        // It is not open yet: the user has no identity.
        links.turned();
        assert_eq!(woken.load(Ordering::Relaxed), 2);

        // The link that started the application.
        let links = Links::default();
        links.arrived(LINK);
        assert_eq!(window(&links).load(Ordering::Relaxed), 1);
    }

    #[test]
    fn what_is_no_link_goes_nowhere() {
        let links = Links::default();
        let woken = window(&links);
        let long = format!("{LINK}&x={}", "y".repeat(100_000));
        for text in ["", "parties://", "https://parties.app", "\0", &long] {
            links.arrived(text);
            links.turned();
        }
        assert_eq!(woken.load(Ordering::Relaxed), 0);
    }
}
