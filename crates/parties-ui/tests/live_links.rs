//! The way of a link of a message from the command to the browser of the
//! host: what is given to it, what never is, and what the user is told when
//! it does not open. The browser here is a list.

#![cfg(feature = "live")]

mod live_support;

use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

use live_support::{Live, Setup};
use parties_ui::{Command, live::LiveOptions, model::ToastKind};

const PLACE: &str = "https://example.org/?id=1&host=https%3A%2F%2Fexample.org%2Fserver";

/// A browser that keeps what it was given, and opens while it `works`.
#[derive(Default)]
struct Browser {
    opened: Mutex<Vec<String>>,
    works: AtomicBool,
}

async fn live_with(browser: &Arc<Browser>) -> Live {
    let browser = Arc::clone(browser);
    Live::with(Setup {
        options: LiveOptions {
            open_link: Some(Arc::new(move |address: &str| {
                browser.opened.lock().unwrap().push(address.to_owned());
                browser.works.load(Ordering::Acquire)
            })),
            ..LiveOptions::default()
        },
        ..Setup::default()
    })
    .await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn only_a_whole_web_address_reaches_the_browser() {
    let browser = Arc::new(Browser::default());
    browser.works.store(true, Ordering::Release);
    let live = live_with(&browser).await;
    for other in [
        "file:///etc/passwd",
        "javascript:alert(1)",
        "C:\\Windows\\notepad.exe",
        "https://example.org\nfile:///etc/passwd",
    ] {
        live.dispatch(Command::OpenLink(other.to_owned()));
    }
    live.dispatch(Command::OpenLink(PLACE.to_owned()));
    tokio::time::timeout(live_support::STEP, async {
        while browser.opened.lock().unwrap().is_empty() {
            tokio::time::sleep(live_support::POLL).await;
        }
    })
    .await
    .expect("the link opens");
    live.settled().await;
    assert_eq!(*browser.opened.lock().unwrap(), [PLACE]);
    assert!(
        live.state().toasts.is_empty(),
        "an opened link needs no word"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_link_that_does_not_open_is_told() {
    let broken = live_with(&Arc::new(Browser::default())).await;
    // A host that opens nothing at all says the same.
    let without = Live::start().await;
    for live in [broken, without] {
        live.dispatch(Command::OpenLink(PLACE.to_owned()));
        let state = live
            .until("the notice", |state| !state.toasts.is_empty())
            .await;
        assert_eq!(
            state.toasts[0].text,
            "The link could not be opened. Copy it and open it in your browser."
        );
        assert_eq!(state.toasts[0].kind, ToastKind::Failed);
    }
}
