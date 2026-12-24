//! The buttons of the desktop's question about the key of a party: each trusts
//! the key that stands in the dialog, by its name, and no other.

mod common;

use std::sync::{Arc, Mutex};

use common::{
    Harness,
    entrance::{HASH, WORDS, asks, first_contact, new_key_in_code},
};
use parties_ui::{Command, ShellModel, model::TrustDialog};

/// What the window sends for a press on `button`, with `trust` on show.
fn pressed(trust: TrustDialog, button: &str) -> Vec<Command> {
    let sent: Arc<Mutex<Vec<Command>>> = Arc::default();
    let heard = Arc::clone(&sent);
    let model = ShellModel::with_handler(
        asks(trust),
        Arc::new(move |_: &ShellModel, command| heard.lock().expect("a list").push(command)),
    );
    let mut shell = Harness::on_model(model, false);
    shell.pass();
    sent.lock().expect("a list").clear();
    shell.click(button);
    sent.lock().expect("a list").clone()
}

#[test]
fn trust_and_join_names_the_key_that_is_shown() {
    assert_eq!(
        pressed(first_contact(false), "trust-join"),
        [Command::TrustParty(WORDS.to_owned())]
    );
}

/// The key the code names, and not the one that is kept, which stands over it.
#[test]
fn trust_the_new_key_names_the_one_in_the_code() {
    assert_eq!(
        pressed(new_key_in_code(), "trust-new-key"),
        [Command::TrustParty(HASH.to_owned())]
    );
}

#[test]
fn cancel_trusts_nothing() {
    for trust in [first_contact(false), new_key_in_code()] {
        assert_eq!(pressed(trust, "trust-cancel"), [Command::CancelTrust]);
    }
}
