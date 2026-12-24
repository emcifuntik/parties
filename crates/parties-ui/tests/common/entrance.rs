//! The states by which somebody gets into the application and into a party, in
//! the form the live client gives them. Every word, code and key is made up.

use lurq::components::{ContentKind, KeyboardKind, ReturnKey};
use parties_ui::{
    fixtures::{self, FIXTURE_FINGERPRINT, FIXTURE_JOIN_CODE, FIXTURE_PHRASE, Pictures},
    model::{
        BackupPhrase, CheckedPhrase, CreateIdentity, JoinDialog, JoinHolds, JoinServer, KeyHome,
        Onboarding, RestoreIdentity, ShellState, TrustDialog, TrustKind, View,
    },
};

use super::phone::Phone;

pub const PARTY: &str = "Night Shift";
/// The key of a party, as six words.
pub const WORDS: &str = "amber vessel orbit lunar candle river";
pub const OTHER_WORDS: &str = "copper meadow violet anchor summit falcon";
/// The hash a join code names the key of its party by.
pub const HASH: &str = "3q2-7wABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijk";
/// A phrase nobody has a key of.
pub const PHRASE: [&str; 12] = [
    "quilt", "cobalt", "tundra", "velvet", "harbor", "pickle", "saddle", "nephew", "glacier",
    "mosaic", "whisper", "kettle",
];

/// Your parties, with nothing over them.
pub fn home() -> ShellState {
    fixtures::glass_home(&Pictures::none())
}

/// A party in front, whose voice room the user is in.
pub fn on_party() -> ShellState {
    fixtures::glass_shell(&Pictures::none())
}

/// Before any party was joined.
pub fn no_party() -> ShellState {
    let mut state = home();
    state.home.parties.clear();
    state.switcher.parties.clear();
    state.switcher.connected = None;
    state.switcher.view = View::Home;
    state.me.room = None;
    state
}

/// The page of a code that says `holds`, and whose party answered `server`.
pub fn join(holds: JoinHolds, server: JoinServer) -> ShellState {
    let mut state = home();
    state.join = Some(JoinDialog {
        code: if holds == JoinHolds::Nothing {
            String::new().into()
        } else {
            FIXTURE_JOIN_CODE.to_owned().into()
        },
        holds,
        server,
        name: "Mila".to_owned(),
        error: None,
    });
    state
}

/// The same for a whole code.
pub fn join_whole(server: JoinServer) -> ShellState {
    join(leads(true), server)
}

pub fn leads(admits: bool) -> JoinHolds {
    JoinHolds::Party {
        address: "night.example.org:7800".to_owned(),
        admits,
    }
}

pub fn found() -> JoinServer {
    JoinServer::Found {
        name: PARTY.to_owned(),
        online: Some(12),
        needs_code: true,
    }
}

fn trust(kind: TrustKind) -> TrustDialog {
    TrustDialog {
        party_name: PARTY.to_owned(),
        address: "friends.example.org:7800".to_owned(),
        kind,
    }
}

/// `trust`, asked about the party of [`leads`]: the server a code led to.
pub fn at_the_code(mut trust: TrustDialog) -> TrustDialog {
    "night.example.org:7800".clone_into(&mut trust.address);
    trust
}

/// A party of the list whose key this phone keeps none of.
pub fn first_contact(matches_link: bool) -> TrustDialog {
    trust(TrustKind::FirstContact {
        fingerprint: WORDS.to_owned(),
        matches_link,
        remember: true,
    })
}

/// One that shows another key than the kept one.
pub fn key_changed() -> TrustDialog {
    trust(TrustKind::KeyChanged {
        known: WORDS.to_owned(),
        trusted_since: "14 Mar 2026".to_owned(),
        presented: OTHER_WORDS.to_owned(),
    })
}

/// A join code that names another key than the kept one.
pub fn new_key_in_code() -> TrustDialog {
    trust(TrustKind::NewKeyInCode {
        known: WORDS.to_owned(),
        named: HASH.to_owned(),
    })
}

/// Your parties with that question over them.
pub fn asks(trust: TrustDialog) -> ShellState {
    let mut state = home();
    state.trust = Some(trust);
    state
}

/// The first start of the live client, which has the key on the device.
pub fn first_start(name: &str) -> ShellState {
    step(Onboarding::Create(CreateIdentity::new(
        name.to_owned(),
        KeyHome::Device,
    )))
}

pub fn write_down() -> ShellState {
    step(Onboarding::Backup(BackupPhrase {
        words: PHRASE.map(str::to_owned).to_vec().into(),
        written: false,
        in_passkey: false,
    }))
}

pub fn restore(phrase: &str) -> ShellState {
    step(Onboarding::Restore(RestoreIdentity {
        phrase: phrase.to_owned().into(),
        ..RestoreIdentity::new()
    }))
}

pub fn step(step: Onboarding) -> ShellState {
    let mut state = no_party();
    state.onboarding = Some(step);
    state
}

/// A picture that is adjusted, on the page of the user.
pub fn picture() -> ShellState {
    fixtures::glass_crop(&Pictures::none())
}

/// "Restore" with `phrase` in its field, whose key is known once it is `checked`.
pub fn read(phrase: &[&str], checked: bool, error: Option<&str>) -> ShellState {
    let phrase = phrase.join(" ");
    let mut restore = RestoreIdentity {
        error: error.map(str::to_owned),
        ..RestoreIdentity::new()
    };
    phrase.clone_into(&mut restore.phrase);
    if checked {
        restore.checked = Some(CheckedPhrase {
            words: restore.words().into(),
            fingerprint: FIXTURE_FINGERPRINT.to_owned(),
        });
    }
    step(Onboarding::Restore(restore))
}

/// Every page of the whole window with every form it takes, by its id.
pub fn pages() -> Vec<(&'static str, ShellState)> {
    let mut refused = join_whole(found());
    refused.join.as_mut().expect("the page").error =
        Some("This code was already used or has expired.".to_owned());
    let missing = RestoreIdentity::missing(FIXTURE_FINGERPRINT.to_owned());
    vec![
        (
            "phone-join-page",
            join(JoinHolds::Nothing, JoinServer::Unknown),
        ),
        ("phone-join-page", join(leads(false), JoinServer::Answers)),
        ("phone-join-page", join_whole(JoinServer::Unreachable)),
        ("phone-join-page", join_whole(JoinServer::Joining)),
        ("phone-join-page", join_whole(found())),
        ("phone-join-page", refused),
        ("phone-check-key", asks(first_contact(true))),
        ("phone-key-changed", asks(key_changed())),
        ("phone-key-changed", asks(new_key_in_code())),
        ("phone-first-start", first_start("Mila")),
        ("phone-write-down", write_down()),
        ("phone-restore", restore("")),
        ("phone-restore", read(&FIXTURE_PHRASE, true, None)),
        (
            "phone-restore",
            read(
                &FIXTURE_PHRASE,
                false,
                Some("This is not a recovery phrase."),
            ),
        ),
        ("phone-restore", step(Onboarding::Restore(missing))),
        ("phone-picture", picture()),
    ]
}

/// What the keyboard of the device is told about the field `id`, which gets
/// the keyboard: its letters, what may be filled in, and its Return.
pub fn traits(phone: &mut Phone, id: &str) -> (KeyboardKind, ContentKind, ReturnKey) {
    phone.press(id);
    let told = phone.window.tree.keyboard_traits().expect("a field");
    (told.kind, told.content, told.return_key)
}
