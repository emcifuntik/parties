//! A security key this window asks itself, end to end: the dialog, the
//! core, the thread that asks and the client database, with a key that does
//! what the test says
//! ([`ScriptedAuthenticator`](parties_ui::live::authenticator::ScriptedAuthenticator)).
//! No key is touched, and nothing speaks to USB
//! (`docs/architecture/13-profiles-access-and-hardware-keys.md`, section
//! 7.5; `docs/design/specs/hardware-key-on-mac.md`, "Which one follows
//! which").

#![cfg(feature = "live")]

mod common;
mod live_support;

use std::sync::Arc;

use common::Harness;
use common::key::{ShownKey, press_beside, shown, type_text};
use live_support::{Live, POLL, STEP, Setup};
use parties_identity::{passkey, pin::Pin};
use parties_store::{IdentitySecret, MemoryKeystore, NewKey, Store, Timestamp};
use parties_ui::Command;
use parties_ui::live::LiveOptions;
use parties_ui::live::authenticator::{
    AuthenticatorError, FakeAuthenticator, ScriptedAuthenticator,
};
use parties_ui::model::{KeyHome, KeyReply, KeyStep, PinAsked, RestoreMethod, SettingsPage};

/// The credential of a key the user has already, and what it answers with.
const KNOWN: (&[u8], u8) = (&[7, 7, 7], 0x42);

const PLUG_IN: KeyStep = KeyStep::PlugIn { taken_out: false };
const TOUCH: KeyStep = KeyStep::Touch { second: false };
const TOUCH_AGAIN: KeyStep = KeyStep::Touch { second: true };
const NEW_PIN: KeyStep = KeyStep::NewPin {
    least: 4,
    refused: false,
};

const fn pin(why: PinAsked, attempts_left: u32) -> KeyStep {
    KeyStep::Pin { why, attempts_left }
}

/// A client whose window this test looks at, and its key.
struct Window {
    live: Live,
    shell: Harness,
    key: ScriptedAuthenticator,
    /// What was ever asked of the key.
    credentials: FakeAuthenticator,
}

impl Window {
    async fn on(setup: Setup) -> Self {
        let credentials = FakeAuthenticator::new().with_credential(KNOWN.0, KNOWN.1, true);
        let key = ScriptedAuthenticator::new(credentials.clone());
        let live = Live::with(Setup {
            options: LiveOptions {
                authenticator: Some(Arc::new(key.clone())),
                ..LiveOptions::default()
            },
            ..setup
        })
        .await;
        let shell = Harness::on_model(live.model.clone(), false);
        Self {
            live,
            shell,
            key,
            credentials,
        }
    }

    /// A client on its first run.
    async fn first_run() -> Self {
        Self::on(Setup {
            identity: None,
            ..Setup::default()
        })
        .await
    }

    /// A client whose identity is on the key it knows, just started.
    async fn locked() -> Self {
        Self::on(Setup {
            identity: None,
            prepare: Box::new(keep_on_the_known_key),
            ..Setup::default()
        })
        .await
    }

    /// Waits for what the dialog about the key shows; `None` when it is
    /// closed.
    async fn until(&mut self, what: &str, wanted: impl Fn(Option<&ShownKey>) -> bool) {
        let deadline = tokio::time::Instant::now() + STEP;
        loop {
            let now = shown(&mut self.shell);
            if wanted(now.as_ref()) {
                return;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "the dialog never showed: {what}; it shows {now:?}"
            );
            tokio::time::sleep(POLL).await;
        }
    }

    /// The key goes to `step`; the dialog follows and has `title` and
    /// `words` on its line or in its row.
    async fn step(&mut self, step: KeyStep, title: &str, words: &str) {
        self.key.step(step);
        self.shows(title, words).await;
    }

    async fn shows(&mut self, title: &str, words: &str) {
        self.until(&format!("{title}: {words}"), |now| {
            now.is_some_and(|now| {
                now.title == title && (now.line == words || now.row.as_deref() == Some(words))
            })
        })
        .await;
    }

    async fn closed(&mut self) {
        self.until("no dialog", |now| now.is_none()).await;
    }

    /// Types `text` into the field with the caret and presses Enter; the
    /// key is given it, and "Checking" is on until it answers.
    async fn enter_pin(&mut self, text: &str) {
        type_text(&mut self.shell, text);
        self.shell.key("Enter");
        self.until("the key checks", |now| {
            now.is_some_and(|now| now.buttons.contains(&("Checking".to_owned(), false)))
        })
        .await;
    }

    /// Waits until the thread that asked the key is free again.
    async fn free(&self) {
        let deadline = tokio::time::Instant::now() + STEP;
        while self.key.is_asked() {
            assert!(
                tokio::time::Instant::now() < deadline,
                "the request never ended"
            );
            tokio::time::sleep(POLL).await;
        }
    }

    async fn notice(&self, text: &str) {
        self.live
            .until(text, |state| {
                state.toasts.iter().any(|toast| toast.text == text)
            })
            .await;
    }

    fn unlock(&self) {
        self.live.dispatch(Command::RestoreIdentity);
    }

    async fn is_in(&self) {
        self.live
            .until("the identity in use", |state| state.onboarding.is_none())
            .await;
    }
}

fn keep_on_the_known_key(store: &mut Store) {
    let output = FakeAuthenticator::output_of(KNOWN.1);
    let (phrase, _) = passkey::unlock(output.expose(), None).expect("nothing to match");
    let secret = IdentitySecret::from_phrase(phrase);
    let new = NewKey::HardwareKey {
        secret: &secret,
        credential_id: KNOWN.0,
        label: "Hardware key",
    };
    let made = Timestamp::from_unix_millis(1_760_000_000_000);
    store
        .add_key(&MemoryKeystore::new(), new, made)
        .expect("the key is on record");
    let mut account = store.account_settings().expect("the settings");
    account.display_name = "Mila".to_owned();
    store.set_account_settings(&account).expect("a name");
}

fn typed(text: &str) -> Pin {
    Pin::new(text.to_owned())
}

/// A key without a PIN, from "Plug in your security key" to the identity:
/// it gets a PIN, which is typed twice and asked for once, and two touches.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_identity_is_made_on_a_key_that_had_no_pin() {
    let mut window = Window::first_run().await;
    window
        .live
        .model
        .onboarding_name_signal()
        .set("Mila".to_owned());
    window
        .live
        .dispatch(Command::SetKeyHome(KeyHome::HardwareKey));
    window.live.dispatch(Command::CreateIdentity);
    // Nothing is said by the key: it is not there.
    window
        .shows(
            "Plug in your security key",
            "Put it into a USB port of your Mac.",
        )
        .await;
    let rule = "At least 4 characters: digits, letters or both.";
    window.step(NEW_PIN, "Set a PIN for your key", rule).await;
    type_text(&mut window.shell, "1111");
    window.shell.key("Enter");
    window.shell.pass();
    window.enter_pin("1111").await;
    // This key refuses such a one.
    let refused = KeyStep::NewPin {
        least: 4,
        refused: true,
    };
    window
        .step(
            refused,
            "Set a PIN for your key",
            "The key does not take this PIN. Choose another.",
        )
        .await;
    type_text(&mut window.shell, "482913");
    window.shell.key("Enter");
    window.shell.pass();
    window.enter_pin("482913").await;
    window
        .step(
            TOUCH,
            "Touch your security key",
            "Press its button or metal part with a finger.",
        )
        .await;
    window.key.done();
    window
        .step(
            TOUCH_AGAIN,
            "Touch it once more",
            "The key is set up. This touch reads it.",
        )
        .await;
    window.key.done();
    window.is_in().await;
    window.closed().await;
    assert_eq!(
        window.key.replies(),
        [
            KeyReply::NewPin(typed("1111")),
            KeyReply::NewPin(typed("482913")),
        ]
    );
    // Made and read: one request of two calls, never two at once.
    assert_eq!(window.credentials.calls().len(), 2);
    assert_eq!(window.key.most_at_once(), 1);
    assert!(window.live.state().toasts.is_empty());
}

/// Three wrong PINs in a row: the key is taken out, put back, and asks with
/// the attempts that are left.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_key_is_unlocked_after_three_wrong_pins_and_a_replug() {
    let title = "Enter the PIN of your key";
    let mut window = Window::locked().await;
    // A start asks no key: only a press does.
    window.live.settled().await;
    assert!(!window.key.is_asked());
    assert_eq!(shown(&mut window.shell), None);

    window.unlock();
    window
        .step(
            pin(PinAsked::First, 8),
            title,
            "You touch the key after this.",
        )
        .await;
    window.enter_pin("1").await;
    window
        .step(
            pin(PinAsked::Wrong, 7),
            title,
            "Wrong PIN. 7 attempts left.",
        )
        .await;
    window.enter_pin("2").await;
    window
        .step(
            pin(PinAsked::Wrong, 6),
            title,
            "Wrong PIN. 6 attempts left.",
        )
        .await;
    window.enter_pin("3").await;
    window
        .step(
            KeyStep::Replug { attempts_left: 5 },
            "Take the key out and put it back",
            "After 3 wrong PINs in a row it asks for that.",
        )
        .await;
    window
        .step(
            KeyStep::PlugIn { taken_out: true },
            "Plug in your security key",
            "The key was taken out. Put it in again.",
        )
        .await;
    window
        .step(pin(PinAsked::First, 5), title, "5 attempts left")
        .await;
    window.enter_pin("482913").await;
    window
        .step(
            TOUCH,
            "Touch your security key",
            "Press its button or metal part with a finger.",
        )
        .await;
    window.key.done();
    window.is_in().await;
    window.closed().await;
    let replies = ["1", "2", "3", "482913"].map(|text| KeyReply::Pin(typed(text)));
    assert_eq!(window.key.replies(), replies);
}

/// The last attempt was wrong: the key is locked, and "Use another key"
/// begins the same task from the start.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_locked_key_leads_to_another_one() {
    let mut window = Window::locked().await;
    window.unlock();
    window
        .step(
            pin(PinAsked::Wrong, 1),
            "Enter the PIN of your key",
            "Wrong PIN. 1 attempt left, then the key locks for good.",
        )
        .await;
    window.enter_pin("4").await;
    window.key.fails(AuthenticatorError::PinBlocked);
    window
        .shows(
            "The security key is locked",
            "Too many wrong PINs. It takes no more tries.",
        )
        .await;
    window.free().await;
    // Enter is "Use another key", also right after a PIN.
    window.shell.key("Enter");
    window
        .step(
            KeyStep::Choose { keys: 2 },
            "Touch the key you want to use",
            "2 security keys are plugged in.",
        )
        .await;
    window
        .step(
            TOUCH,
            "Touch your security key",
            "Press its button or metal part with a finger.",
        )
        .await;
    window.key.done();
    window.is_in().await;
    window.closed().await;
}

/// A finger that is not recognised, and the PIN instead: by the button, and
/// by the key once it takes no more fingers.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_finger_gives_way_to_the_pin() {
    let mut window = Window::first_run().await;
    window.live.dispatch(Command::ShowRestore);
    window
        .live
        .dispatch(Command::SetRestoreMethod(RestoreMethod::HardwareKey));
    window.live.dispatch(Command::RestoreIdentity);
    let finger = "Put your finger on your key";
    window
        .step(
            KeyStep::Finger { refused: None },
            finger,
            "Its reader checks that it is you.",
        )
        .await;
    window
        .step(
            KeyStep::Finger { refused: Some(2) },
            finger,
            "Not recognised. 2 attempts left.",
        )
        .await;
    window.shell.click("key-dialog-alternative");
    let deadline = tokio::time::Instant::now() + STEP;
    while window.key.replies() != [KeyReply::UsePin] {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the key never heard"
        );
        tokio::time::sleep(POLL).await;
    }
    window
        .step(
            pin(PinAsked::First, 8),
            "Enter the PIN of your key",
            "It is the PIN of the key, not the password of your Mac.",
        )
        .await;
    window
        .step(
            pin(PinAsked::FingerFailed, 8),
            "Enter the PIN of your key",
            "The fingerprint did not work. The PIN of the key does.",
        )
        .await;
    window.enter_pin("482913").await;
    window.key.done();
    window.is_in().await;
    window.closed().await;
}

/// The key is taken out while its touch is waited for, and is asked for its
/// PIN again when it is back. The dialog closes with its name.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_key_taken_out_in_the_middle_goes_on_when_it_is_back() {
    let mut window = Window::on(Setup::default()).await;
    window
        .live
        .dispatch(Command::ShowSettingsPage(SettingsPage::Keys));
    window.live.dispatch(Command::AddHardwareKey);
    let title = "Enter the PIN of your key";
    window
        .step(
            PLUG_IN,
            "Plug in your security key",
            "Put it into a USB port of your Mac.",
        )
        .await;
    for _ in 0..2 {
        window
            .step(
                pin(PinAsked::First, 8),
                title,
                "You touch the key after this.",
            )
            .await;
        window.enter_pin("482913").await;
        window
            .step(
                TOUCH,
                "Touch your security key",
                "Press its button or metal part with a finger.",
            )
            .await;
        window
            .step(
                KeyStep::PlugIn { taken_out: true },
                "Plug in your security key",
                "The key was taken out. Put it in again.",
            )
            .await;
    }
    window
        .step(
            TOUCH,
            "Touch your security key",
            "Press its button or metal part with a finger.",
        )
        .await;
    window.key.done();
    window
        .step(
            TOUCH_AGAIN,
            "Touch it once more",
            "The key is set up. This touch reads it.",
        )
        .await;
    window.key.done();
    window
        .until("the name of the key", |now| {
            now.is_some_and(|now| now.title == "Add a hardware key")
        })
        .await;
    let keys = window
        .live
        .store(|store| store.keys().expect("the keys"))
        .await;
    assert_eq!(keys.len(), 2);
}

/// Cancel lets the thread go in every step, by Escape and by a press beside
/// the dialog, also while a PIN is typed or checked; what was typed is gone,
/// and the next press asks anew.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cancel_frees_the_key_in_every_step() {
    let mut window = Window::locked().await;
    let steps = [
        PLUG_IN,
        KeyStep::PlugIn { taken_out: true },
        KeyStep::Choose { keys: 2 },
        pin(PinAsked::First, 8),
        NEW_PIN,
        KeyStep::Replug { attempts_left: 5 },
        KeyStep::Finger { refused: None },
        TOUCH,
        TOUCH_AGAIN,
    ];
    for (index, step) in steps.into_iter().enumerate() {
        window.unlock();
        window.key.step(step);
        window.until("the step", |now| now.is_some()).await;
        if index % 2 == 0 {
            window.shell.key("Escape");
        } else {
            press_beside(&mut window.shell);
        }
        window.closed().await;
        window.free().await;
        window.live.settled().await;
        // The next request must find no step of this one.
        assert_eq!(shown(&mut window.shell), None, "{step:?}");
    }

    // While the key checks a PIN.
    window.unlock();
    window.key.step(pin(PinAsked::First, 8));
    window.until("the PIN", |now| now.is_some()).await;
    window.enter_pin("482913").await;
    window.shell.key("Escape");
    window.closed().await;
    window.free().await;
    window.notice("Cancelled. Your key is still locked.").await;

    // Nothing of it is in the way of the next one.
    window.unlock();
    window
        .step(
            TOUCH,
            "Touch your security key",
            "Press its button or metal part with a finger.",
        )
        .await;
    window.key.done();
    window.is_in().await;
    assert_eq!(window.key.most_at_once(), 1);
}

/// What ends a request ends it in words: a key that gave up waiting, and
/// one without a PIN, which holds nothing of Parties.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_request_that_failed_says_why() {
    let mut window = Window::locked().await;
    for (error, title) in [
        (AuthenticatorError::Timeout, "The request ran out of time"),
        (
            AuthenticatorError::NoCredential,
            "No identity on this security key",
        ),
    ] {
        window.unlock();
        window
            .step(
                TOUCH,
                "Touch your security key",
                "Press its button or metal part with a finger.",
            )
            .await;
        window.key.fails(error);
        window
            .until(title, |now| now.is_some_and(|now| now.title == title))
            .await;
        window.shell.key("Escape");
        window.closed().await;
        window.free().await;
    }
}
