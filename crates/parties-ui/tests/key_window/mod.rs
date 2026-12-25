//! A client whose window a test looks at, with a security key that does
//! what the test says
//! ([`ScriptedAuthenticator`](parties_ui::live::authenticator::ScriptedAuthenticator)).

// Every test binary uses a different part of this module.
#![allow(dead_code)]

use std::sync::Arc;

use parties_identity::{passkey, pin::Pin};
use parties_store::{IdentitySecret, MemoryKeystore, NewKey, Store, Timestamp};
use parties_ui::Command;
use parties_ui::live::LiveOptions;
use parties_ui::live::authenticator::{FakeAuthenticator, ScriptedAuthenticator};
use parties_ui::model::{KeyStep, PinAsked};

use crate::common::Harness;
use crate::common::key::{ShownKey, shown, type_text};
use crate::live_support::{Live, POLL, STEP, Setup};

/// The credential of a key the user has already, and what it answers with.
pub const KNOWN: (&[u8], u8) = (&[7, 7, 7], 0x42);

pub const PLUG_IN: KeyStep = KeyStep::PlugIn { taken_out: false };
pub const TOUCH: KeyStep = KeyStep::Touch { second: false };
pub const TOUCH_AGAIN: KeyStep = KeyStep::Touch { second: true };
pub const NEW_PIN: KeyStep = KeyStep::NewPin {
    least: 4,
    refused: false,
};

pub const fn pin(why: PinAsked, attempts_left: u32) -> KeyStep {
    KeyStep::Pin { why, attempts_left }
}

/// A client whose window this test looks at, and its key.
pub struct Window {
    pub live: Live,
    pub shell: Harness,
    pub key: ScriptedAuthenticator,
    /// What was ever asked of the key.
    pub credentials: FakeAuthenticator,
}

impl Window {
    pub async fn on(setup: Setup) -> Self {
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
    pub async fn first_run() -> Self {
        Self::on(Setup {
            identity: None,
            ..Setup::default()
        })
        .await
    }

    /// A client whose identity is on the key it knows, just started.
    pub async fn locked() -> Self {
        Self::on(Setup {
            identity: None,
            prepare: Box::new(keep_on_the_known_key),
            ..Setup::default()
        })
        .await
    }

    /// Waits for what the dialog about the key shows; `None` when it is
    /// closed.
    pub async fn until(&mut self, what: &str, wanted: impl Fn(Option<&ShownKey>) -> bool) {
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
    pub async fn step(&mut self, step: KeyStep, title: &str, words: &str) {
        self.key.step(step);
        self.shows(title, words).await;
    }

    pub async fn shows(&mut self, title: &str, words: &str) {
        self.until(&format!("{title}: {words}"), |now| {
            now.is_some_and(|now| {
                now.title == title && (now.line == words || now.row.as_deref() == Some(words))
            })
        })
        .await;
    }

    pub async fn closed(&mut self) {
        self.until("no dialog", |now| now.is_none()).await;
    }

    /// Types `text` into the field with the caret and presses Enter; the
    /// key is given it, and "Checking" is on until it answers.
    pub async fn enter_pin(&mut self, text: &str) {
        type_text(&mut self.shell, text);
        self.shell.key("Enter");
        self.until("the key checks", |now| {
            now.is_some_and(|now| now.buttons.contains(&("Checking".to_owned(), false)))
        })
        .await;
    }

    /// Waits until the thread that asked the key is free again.
    pub async fn free(&self) {
        let deadline = tokio::time::Instant::now() + STEP;
        while self.key.is_asked() {
            assert!(
                tokio::time::Instant::now() < deadline,
                "the request never ended"
            );
            tokio::time::sleep(POLL).await;
        }
    }

    pub async fn notice(&self, text: &str) {
        self.live
            .until(text, |state| {
                state.toasts.iter().any(|toast| toast.text == text)
            })
            .await;
    }

    pub fn unlock(&self) {
        self.live.dispatch(Command::RestoreIdentity);
    }

    pub async fn is_in(&self) {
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

pub fn typed(text: &str) -> Pin {
    Pin::new(text.to_owned())
}
