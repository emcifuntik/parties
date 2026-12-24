//! The main window as the platform shell holds it.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use lurq::app::window::WindowHandle;

use super::{NativeWindow, OnWake};
use crate::components::pop_out::native;

/// Asks the toolkit for full screen, or for its end. Returns whether it
/// did: it does not when the window is told to hide, which may still be
/// ahead of it.
pub type AskFullScreen = Box<dyn Fn() -> bool>;

/// Given the main window and what asks the toolkit to change its full
/// screen, on the window's thread: it asks at once, or later where the
/// window cannot change just then. What was given last is what counts.
pub type ChangeFullScreen = Arc<dyn Fn(NativeWindow, AskFullScreen) + Send + Sync>;

/// The main window as its host holds it. Everything here may be called
/// from any thread, but for [`Self::set_full_screen`]; the window acts on it
/// on its own.
#[derive(Clone)]
pub struct Host {
    pub(crate) window: WindowHandle,
    pub(super) wake: OnWake,
    /// Whether the window was last told to be hidden, by this host.
    pub(super) hidden: Arc<AtomicBool>,
    pub(super) change_full_screen: Option<ChangeFullScreen>,
}

impl Host {
    /// Makes the window's thread run [`StartOptions::on_wake`](super::StartOptions::on_wake) soon.
    pub fn wake(&self) {
        (self.wake)();
    }

    /// Closes the window without asking [`StartOptions::on_close`](super::StartOptions::on_close), which
    /// ends [`run_with`](super::run_with): the "Quit" of a tray menu.
    pub fn close(&self) {
        self.window.close();
    }

    /// Shows the window where it was, back from the tray or the taskbar;
    /// with `activate` the system may give it the focus as it does, and
    /// without it the focus stays where it is.
    pub fn show(&self, activate: bool) {
        // The toolkit shows a window that never takes the focus without
        // activating it, and has no other way to say so for one showing.
        self.hidden.store(false, Ordering::Release);
        if !activate {
            self.window.set_no_activate(true);
        }
        self.window.set_visible(true);
        self.window.set_minimized(false);
        if !activate {
            self.window.set_no_activate(false);
        }
    }

    /// Hides the window: it leaves the screen and the taskbar.
    pub fn hide(&self) {
        self.hidden.store(true, Ordering::Release);
        self.window.set_visible(false);
    }

    /// Whether the window is hidden: by [`Self::hide`], or from the start
    /// ([`StartOptions::hidden`](super::StartOptions::hidden)).
    #[must_use]
    pub fn is_hidden(&self) -> bool {
        self.hidden.load(Ordering::Acquire)
    }

    /// Whether the window is on the screen as far as the toolkit knows:
    /// not hidden and not minimised. Another window may cover it.
    #[must_use]
    pub fn is_shown(&self) -> bool {
        !self.is_hidden() && !self.window.info().is_minimized
    }

    /// Whether the window has the keyboard: it is the one in front.
    #[must_use]
    pub fn is_focused(&self) -> bool {
        self.is_shown() && self.window.info().is_focused
    }

    /// Runs `work` with the system's handle of the window in the next
    /// frames the window draws, until it answers `true`: what can only be
    /// done once the window shows. A window that is hidden draws none.
    pub fn when_drawn(&self, work: impl Fn(NativeWindow) -> bool + Send + 'static) {
        let window = self.window.clone();
        // The window keeps the callback until it is done.
        let _ = self
            .window
            .on_frame(move |_| !native(&window).is_some_and(&work));
    }

    /// The system's handle of the window; `None` before the system has
    /// made it.
    pub fn native(&self) -> Option<NativeWindow> {
        native(&self.window)
    }

    /// Makes the window fill the monitor it is on, without a frame and
    /// over the taskbar, or brings it back to the place, the size and the
    /// maximised state it had (lurq's borderless full screen, which is
    /// winit's: the system keeps where the window was). A window that is
    /// as asked already stays as it is. On the window's thread, for the
    /// host's [`StartOptions::change_full_screen`](super::StartOptions::change_full_screen).
    pub fn set_full_screen(&self, full_screen: bool) {
        self.set_full_screen_and(full_screen, |_| {});
    }

    /// [`Self::set_full_screen`], and `then` what is asked of the window
    /// after it, whenever that is.
    pub(crate) fn set_full_screen_and(
        &self,
        full_screen: bool,
        then: impl Fn(&WindowHandle) + 'static,
    ) {
        let window = self.window.clone();
        let (Some(change), Some(native)) = (&self.change_full_screen, self.native()) else {
            window.set_full_screen(full_screen);
            return then(&window);
        };
        let hidden = Arc::clone(&self.hidden);
        let ask = move || {
            if hidden.load(Ordering::Acquire) {
                return false;
            }
            // winit can take a window for minimised that was opened again,
            // and leaves its frame as it is then. Told that it is not, it
            // does nothing else to a window on the screen.
            window.set_minimized(false);
            window.set_full_screen(full_screen);
            then(&window);
            true
        };
        change(native, Box::new(ask));
    }
}

impl core::fmt::Debug for Host {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Host").finish_non_exhaustive()
    }
}
