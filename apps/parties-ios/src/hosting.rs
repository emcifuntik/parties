//! What the window tells the client: the links it is opened with, and where
//! the application stands.

use std::sync::Arc;

use parties_phone::links::Links;
use parties_phone::orders::Attention;
use parties_ui::window::{AppState, Clipboard, Form, OnWake, StartOptions};
use tokio::sync::watch;

use crate::attention::after;

type Does = Box<dyn Fn() + Send + Sync>;

/// Who hears of it. All of it is told on the thread of the window, so nothing
/// here may wait.
pub struct Hearing {
    /// The links the system opens the application with.
    pub links: Arc<Links>,
    /// Opens the link that waits.
    pub opens_links: OnWake,
    /// Where it is said who looks at the window.
    pub attention: watch::Sender<Attention>,
    /// The application was away, and is on its way back.
    pub comes_back: Does,
    /// The application is in front and takes input.
    pub in_front: Does,
}

/// The window of the phone, whose fields cut and paste with `clipboard`.
///
/// iOS has no key for "back", and says so itself how large the window is.
#[must_use]
pub fn options(hearing: Hearing, clipboard: Arc<dyn Clipboard>) -> StartOptions {
    let Hearing {
        links,
        opens_links,
        attention,
        comes_back,
        in_front,
    } = hearing;
    let arriving = Arc::clone(&links);
    StartOptions {
        form: Form::Phone,
        on_link: Some(Arc::new(move |link| arriving.arrived(&link))),
        on_app_state: Some(Arc::new(move |state| {
            attention.send_modify(|now| *now = after(*now, state));
            match state {
                AppState::Foreground => comes_back(),
                AppState::Active => in_front(),
                AppState::Inactive | AppState::Background => {}
            }
        })),
        on_start: Some(Box::new(move |host| {
            links.window_opens(move || host.wake());
        })),
        on_wake: Some(opens_links),
        clipboard: Some(clipboard),
        ..StartOptions::default()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU32, Ordering};

    use super::*;

    const LINK: &str = "parties://127.0.0.1:7800#h=AAAAAAAAAAAAAAAAAAAAAA";

    struct NoClipboard;

    impl Clipboard for NoClipboard {
        fn write(&self, _text: &str) -> bool {
            false
        }

        fn read(&self) -> Option<String> {
            None
        }
    }

    fn counter() -> (Arc<AtomicU32>, Does) {
        let count = Arc::new(AtomicU32::new(0));
        let counts = Arc::clone(&count);
        let does = Box::new(move || {
            counts.fetch_add(1, Ordering::Relaxed);
        });
        (count, does)
    }

    /// The options of a window, and how often it was told that the application
    /// comes back and is in front.
    fn hearing(
        links: &Arc<Links>,
    ) -> (
        StartOptions,
        watch::Receiver<Attention>,
        [Arc<AtomicU32>; 2],
    ) {
        let (attention, told) = watch::channel(Attention::default());
        let ((back, comes_back), (front, in_front)) = (counter(), counter());
        let hearing = Hearing {
            links: Arc::clone(links),
            opens_links: Arc::new(|| {}),
            attention,
            comes_back,
            in_front,
        };
        (options(hearing, Arc::new(NoClipboard)), told, [back, front])
    }

    #[test]
    fn a_link_reaches_the_client_before_the_window_opens_and_after() {
        let links = Arc::new(Links::default());
        let (options, _told, _counts) = hearing(&links);
        let on_link = options.on_link.expect("links are heard");
        // The one that started the application.
        on_link(LINK.to_owned());
        let (woken, wake) = counter();
        links.window_opens(wake);
        assert_eq!(woken.load(Ordering::Relaxed), 1);
        on_link(LINK.to_owned());
        assert_eq!(woken.load(Ordering::Relaxed), 2);
        on_link("https://parties.app".to_owned());
        assert_eq!(woken.load(Ordering::Relaxed), 2, "that is no link of ours");
    }

    #[test]
    fn the_client_hears_who_looks_and_that_the_application_is_back() {
        let (options, told, [back, front]) = hearing(&Arc::default());
        let on_state = options.on_app_state.expect("the states are heard");
        let counts = || [back.load(Ordering::Relaxed), front.load(Ordering::Relaxed)];
        for (state, attention, counted) in [
            (AppState::Active, (true, true), [0, 1]),
            (AppState::Inactive, (true, false), [0, 1]),
            (AppState::Background, (false, false), [0, 1]),
            (AppState::Foreground, (true, false), [1, 1]),
            (AppState::Active, (true, true), [1, 2]),
        ] {
            on_state(state);
            let now = *told.borrow();
            assert_eq!((now.shown, now.attended), attention, "{state:?}");
            assert_eq!(counts(), counted, "{state:?}");
        }
    }
}
