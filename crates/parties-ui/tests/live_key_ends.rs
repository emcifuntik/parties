//! How a request to a passkey or a security key ends: a cancel that crosses
//! the answer, a party that takes its time over the new key, a window that
//! is busy, and a client that is closed meanwhile
//! (`docs/architecture/13-profiles-access-and-hardware-keys.md`, section
//! 7.5).

#![cfg(feature = "live")]

mod common;
mod key_window;
mod live_support;

use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex};

use key_window::{NEW_PIN, TOUCH, TOUCH_AGAIN, Window, pin, typed};
use live_support::{Live, ME, POLL, STEP, Setup, TestServer, snapshot, soon};
use parties_perm::Permissions;
use parties_proto::v2::client_frame::Body;
use parties_ui::Command;
use parties_ui::live::LiveOptions;
use parties_ui::live::authenticator::{
    Answer, AskCredential, Authenticator, AuthenticatorError, FakeAuthenticator, FakeCall, KeyTalk,
    Made, NewCredential,
};
use parties_ui::live::limits::{EFFECT_QUEUE_CAPACITY, MAX_EFFECTS_IN_FLIGHT};
use parties_ui::model::{KeyDialog, KeyReply, PartySettingsPage, PinAsked};

/// A key that answers when the test says so and hears of no cancel: its
/// answer was on the way as the user pressed it.
#[derive(Clone)]
struct DeafKey {
    credentials: FakeAuthenticator,
    /// Whether the window says the steps, or a dialog of the system.
    asks_in_window: bool,
    state: Arc<(Mutex<Deaf>, Condvar)>,
}

#[derive(Default)]
struct Deaf {
    calls: usize,
    answers: VecDeque<Result<(), AuthenticatorError>>,
}

impl DeafKey {
    fn new(asks_in_window: bool) -> Self {
        Self {
            credentials: FakeAuthenticator::new(),
            asks_in_window,
            state: Arc::default(),
        }
    }

    fn answers(&self, answer: Result<(), AuthenticatorError>) {
        self.state
            .0
            .lock()
            .expect("the key")
            .answers
            .push_back(answer);
        self.state.1.notify_all();
    }

    /// Waits until `calls` calls were made.
    async fn called(&self, calls: usize) {
        let deadline = tokio::time::Instant::now() + STEP;
        while self.state.0.lock().expect("the key").calls < calls {
            assert!(tokio::time::Instant::now() < deadline, "no call {calls}");
            tokio::time::sleep(POLL).await;
        }
    }

    fn call<T>(
        &self,
        talk: &KeyTalk,
        answer: impl FnOnce() -> Result<T, AuthenticatorError>,
    ) -> Result<T, AuthenticatorError> {
        if self.asks_in_window {
            talk.tell(TOUCH)?;
        }
        let (state, changed) = &*self.state;
        let mut deaf = state.lock().expect("the key");
        deaf.calls += 1;
        let (mut deaf, _) = changed
            .wait_timeout_while(deaf, STEP, |deaf| deaf.answers.is_empty())
            .expect("the key");
        let said = deaf.answers.pop_front().expect("the test answers in time");
        drop(deaf);
        said?;
        answer()
    }
}

impl Authenticator for DeafKey {
    fn make(&self, request: &NewCredential, talk: &KeyTalk) -> Result<Made, AuthenticatorError> {
        self.call(talk, || self.credentials.make(request, talk))
    }

    fn ask(&self, request: &AskCredential, talk: &KeyTalk) -> Result<Answer, AuthenticatorError> {
        self.call(talk, || self.credentials.ask(request, talk))
    }

    fn cancel(&self) {}

    fn asks_in_window(&self) -> bool {
        self.asks_in_window
    }
}

async fn client(authenticator: Arc<dyn Authenticator>) -> Live {
    Live::with(Setup {
        options: LiveOptions {
            authenticator: Some(authenticator),
            ..LiveOptions::default()
        },
        ..Setup::default()
    })
    .await
}

async fn keys_on_record(live: &Live) -> usize {
    live.store(|store| store.keys().expect("the keys").len())
        .await
}

/// The key answers in the moment of the cancel, and the user has begun
/// again by then. Nothing of the first request is kept or said, and the
/// second is asked, answered and stored as if the first had never been.
async fn cross(asks_in_window: bool, answer: Result<(), AuthenticatorError>) {
    let key = DeafKey::new(asks_in_window);
    let live = client(Arc::new(key.clone())).await;
    live.dispatch(Command::AddHardwareKey);
    key.called(1).await;
    key.answers(Ok(()));
    // The credential is made; its secret is being read.
    key.called(2).await;
    live.dispatch(Command::KeyDialogCancel);
    live.dispatch(Command::AddHardwareKey);
    key.answers(answer);

    // The second request reads the credential the first has made.
    key.called(3).await;
    let shown = |live: &Live| live.state().key_dialog;
    live.until("the wait of the second request", |state| {
        matches!(state.key_dialog, Some(KeyDialog::Waiting(_)))
    })
    .await;
    assert_eq!(keys_on_record(&live).await, 1, "nothing of the first");
    assert!(matches!(shown(&live), Some(KeyDialog::Waiting(_))));
    key.answers(Ok(()));
    live.until("the name of the key", |state| {
        matches!(state.key_dialog, Some(KeyDialog::NameHardwareKey(_)))
    })
    .await;
    live.settled().await;
    assert_eq!(keys_on_record(&live).await, 2);
    let calls = key.credentials.calls();
    let made = calls
        .iter()
        .filter(|call| matches!(call, FakeCall::Make(_)));
    assert_eq!(made.count(), 1);
    // The first was cancelled in the window: where that asks it
    // says so once, and of a dialog of the system the user knows.
    let state = live.state();
    let notices: Vec<&str> = state.toasts.iter().map(|toast| &*toast.text).collect();
    let wanted: &[&str] = if asks_in_window {
        &["Cancelled. No key was added."]
    } else {
        &[]
    };
    assert_eq!(notices, wanted);
}

/// Where the window asks, as on a Mac.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_cancel_that_crosses_the_answer_leaves_the_next_request_alone() {
    cross(true, Ok(())).await;
    cross(true, Err(AuthenticatorError::Timeout)).await;
}

/// Where a dialog of the system asks, as on Windows.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_cancel_that_crosses_the_answer_of_the_system_leaves_the_next_request_alone() {
    cross(false, Ok(())).await;
    cross(false, Err(AuthenticatorError::Timeout)).await;
}

/// The key is stored and a party has not answered yet: there is nothing to
/// cancel any more, no word of "No key was added", and what the party says
/// at last changes nothing of the request that was begun meanwhile.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_slow_party_keeps_no_cancel_open_and_disturbs_no_later_request() {
    let mut server = TestServer::start(1, snapshot("Night Shift"));
    let mut window = Window::on(Setup::default()).await;
    window.live.join(&server).await;
    let mut peer = server.peer().await;

    window.live.dispatch(Command::AddHardwareKey);
    for step in [TOUCH, TOUCH_AGAIN] {
        window.key.step(step);
        window.key.done();
    }
    // The dialog goes on while the party thinks about it.
    let title = "Add a hardware key";
    window
        .until("the name of the key", |now| {
            now.is_some_and(|now| now.title == title)
        })
        .await;
    let (link, ()) = peer
        .expect(|body| matches!(body, Body::LinkKey(_)).then_some(()))
        .await;
    window.shell.key("Escape");
    window.closed().await;
    assert!(
        window.live.state().toasts.is_empty(),
        "nothing was cancelled"
    );
    assert_eq!(keys_on_record(&window.live).await, 2);

    window.live.dispatch(Command::AddHardwareKey);
    let title = "Enter the PIN of your key";
    let line = "You touch the key after this.";
    window.step(pin(PinAsked::First, 8), title, line).await;
    peer.ok(link, None).await;
    let deadline = tokio::time::Instant::now() + STEP;
    let linked = |store: &mut parties_store::Store| {
        let added = store.keys().expect("the keys")[1].id;
        store.key_links(added).expect("the links").len()
    };
    while window.live.store(linked).await == 0 {
        assert!(tokio::time::Instant::now() < deadline, "never linked");
        tokio::time::sleep(POLL).await;
    }
    // The second request goes on: it hears the user, and it can be ended.
    window.shows(title, line).await;
    window.enter_pin("482913").await;
    window.shell.key("Escape");
    window.closed().await;
    window.free().await;
    window.live.settled().await;
    assert_eq!(window.key.replies(), [KeyReply::Pin(typed("482913"))]);
    window.notice("Cancelled. No key was added.").await;
    assert_eq!(keys_on_record(&window.live).await, 2);

    // And so does a third.
    window.live.dispatch(Command::AddHardwareKey);
    window
        .step(
            NEW_PIN,
            "Set a PIN for your key",
            "At least 4 characters: digits, letters or both.",
        )
        .await;
    window.shell.key("Escape");
    window.closed().await;
    window.free().await;
}

/// The queue of what the window asks for is full: a PIN still reaches the
/// key, and so does a cancel.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_busy_window_loses_neither_an_answer_nor_a_cancel() {
    let mut ready = snapshot("Night Shift");
    ready.owner_id = ME;
    ready.server_permissions = Permissions::ALL.bits();
    let mut server = TestServer::start(1, ready);
    let mut window = Window::on(Setup::default()).await;
    window.live.join(&server).await;
    let _peer = server.peer().await;
    window.live.dispatch(Command::AddHardwareKey);
    let title = "Enter the PIN of your key";
    let line = "You touch the key after this.";
    window.step(pin(PinAsked::First, 8), title, line).await;

    // Lists the server does not send: each keeps its place.
    let fill = |window: &Window| {
        for _ in 0..=(EFFECT_QUEUE_CAPACITY + MAX_EFFECTS_IN_FLIGHT) / 2 {
            for page in [PartySettingsPage::Bans, PartySettingsPage::JoinCodes] {
                window.live.dispatch(Command::ShowPartySettings(page));
            }
        }
    };
    fill(&window);
    assert!(!window.live.state().toasts.is_empty(), "the queue is full");
    window.enter_pin("482913").await;
    let deadline = tokio::time::Instant::now() + STEP;
    while window.key.replies().is_empty() {
        assert!(tokio::time::Instant::now() < deadline, "it never heard");
        tokio::time::sleep(POLL).await;
    }
    assert_eq!(window.key.replies(), [KeyReply::Pin(typed("482913"))]);

    window.shell.key("Escape");
    window.closed().await;
    window.free().await;

    // A request that finds no place is not waited for.
    fill(&window);
    window.live.dispatch(Command::AddHardwareKey);
    tokio::time::sleep(parties_ui::live::limits::KEY_LOOKING * 2).await;
    window.closed().await;
    assert!(!window.key.is_asked());
}

/// A client that is closed while a key is asked lets the key go, and does
/// not wait until somebody touches it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_client_is_closed_while_a_key_is_asked() {
    let mut window = Window::on(Setup::default()).await;
    window.live.dispatch(Command::AddHardwareKey);
    window.key.step(TOUCH);
    window.until("the touch", |now| now.is_some()).await;
    soon(window.live.core.stop()).await;
    assert!(!window.key.is_asked());
}

/// The same with a dialog of the system.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_client_is_closed_while_the_system_asks() {
    let system = FakeAuthenticator::new();
    system.set_waits(true);
    let live = client(Arc::new(system.clone())).await;
    live.dispatch(Command::AddHardwareKey);
    let deadline = tokio::time::Instant::now() + STEP;
    while !system.is_waiting() {
        assert!(tokio::time::Instant::now() < deadline, "nothing was asked");
        tokio::time::sleep(POLL).await;
    }
    soon(live.core.stop()).await;
    assert!(!system.is_waiting());
}
