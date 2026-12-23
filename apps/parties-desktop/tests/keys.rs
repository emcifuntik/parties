//! An identity in a passkey and on a hardware key, through the whole
//! client: the shell, the window's feed, the engine, the client database
//! and the keystore in the data directory, across a restart, against a
//! real server in the same process.
//!
//! The passkeys and the security keys are the fake of
//! `parties_desktop::services::fake`: credentials in memory, no dialog,
//! nothing of the system asked
//! (`docs/architecture/13-profiles-access-and-hardware-keys.md`, sections
//! 6.7 and 7).

mod support;

use std::path::Path;

use parties_desktop::services::fake::Fakes;
use parties_identity::{Host, JoinLink, passkey};
use parties_ui::live::authenticator::{AskCredential, Attachment, FakeAuthenticator, FakeCall};
use parties_ui::model::{KeyDialog, KeyHome, KeyKind, Onboarding, RestoreMethod, View};
use parties_ui::{Command, ShellModel};
use support::{TestServer, settled, setup, shows, soon, start};

/// The id and the seed of the first credential the fake makes.
const FIRST_MADE: ([u8; 4], u8) = ([0xC0, 1, 1, 1], 0x81);

/// The files of the keystore in the data directory.
fn stored_secrets(data: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(data.join("keystore")) else {
        return Vec::new();
    };
    entries
        .filter_map(Result::ok)
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect()
}

/// Makes the identity of the first run where `home` says.
async fn create(model: &ShellModel, home: KeyHome) {
    model.onboarding_name_signal().set("Mila".to_owned());
    model.dispatch(Command::SetKeyHome(home));
    model.dispatch(Command::CreateIdentity);
    // A key in a passkey has a recovery phrase to write down first (doc
    // 13, 7.2); a key on a hardware key has none.
    let state = shows(model, "the identity", |state| {
        state.onboarding.is_none() || matches!(state.onboarding, Some(Onboarding::Backup(_)))
    })
    .await;
    if state.onboarding.is_some() {
        assert_eq!(home, KeyHome::Passkey, "only a passkey has words");
        model.dispatch(Command::SetPhraseWritten(true));
        model.dispatch(Command::FinishBackup);
        shows(model, "the identity", |state| state.onboarding.is_none()).await;
    }
}

/// Comes into a new server as its owner.
async fn claim(model: &ShellModel, server: &TestServer) {
    // The first join code of the server, whole, as it prints it at its
    // first start.
    let code = JoinLink::new(
        Host::parse("127.0.0.1").expect("a host"),
        server.address.port(),
        Some(server.claim.clone()),
        server.key.public_key(),
    )
    .expect("a join code")
    .to_code()
    .to_string();
    model.dispatch(Command::JoinWithCode);
    model.join_code_dialog_signal().set(code);
    model.dispatch(Command::ContinueJoin);
    shows(model, "the party it owns", |state| {
        matches!(state.switcher.view, View::Party(_)) && state.party.owned
    })
    .await;
}

/// Whether `needle` is somewhere in `haystack`.
fn holds(haystack: &[u8], needle: &[u8]) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle)
}

fn hex(bytes: &[u8], upper: bool) -> String {
    bytes
        .iter()
        .map(|byte| {
            if upper {
                format!("{byte:02X}")
            } else {
                format!("{byte:02x}")
            }
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_hardware_key_identity_is_never_on_disk_and_is_asked_once_each_start() {
    support::log_dir();
    let temp = tempfile::tempdir().expect("a directory");
    let data = temp.path().join("data");
    let server_dir = temp.path().join("server");
    std::fs::create_dir_all(&server_dir).expect("a directory");
    let server = TestServer::start(&server_dir);
    let fakes = Fakes::new();
    let shell = start(setup(&data, false), &fakes).await;
    let model = shell.model();
    create(&model, KeyHome::HardwareKey).await;

    // The system was asked for a key apart from this device, twice: to
    // make the credential, then for its secret.
    let (id, seed) = FIRST_MADE;
    let calls = fakes.authenticator.calls();
    let [FakeCall::Make(made), FakeCall::Ask(asked)] = calls.as_slice() else {
        panic!("two requests, not {calls:?}");
    };
    assert_eq!(made.attachment, Attachment::CrossPlatform);
    assert_eq!(made.user_name, "Mila");
    assert_eq!(asked.credential.as_deref(), Some(id.as_slice()));

    // The key signs in, and nothing of it is in the data directory.
    claim(&model, &server).await;
    assert!(
        stored_secrets(&data).is_empty(),
        "{:?}",
        stored_secrets(&data)
    );
    assert_eq!(fakes.authenticator.calls().len(), 2);
    settled(&shell).await;
    soon(shell.stop()).await;
    assert!(stored_secrets(&data).is_empty());

    // The next start: the identity is on record and its key is not at
    // hand. The window asks for the hardware key, and asks the system for
    // nothing until the user says so.
    let shell = start(setup(&data, false), &fakes).await;
    let model = shell.model();
    let state = model.snapshot();
    let Some(Onboarding::Restore(step)) = &state.onboarding else {
        panic!("the unlock step, not {:?}", state.onboarding);
    };
    assert_eq!(step.kept, Some(KeyKind::HardwareKey));
    assert_eq!(step.methods(), [RestoreMethod::HardwareKey]);
    assert_eq!(fakes.authenticator.calls().len(), 2);

    model.dispatch(Command::RestoreIdentity);
    shows(&model, "the key unlocked", |state| {
        state.onboarding.is_none()
    })
    .await;
    assert_eq!(
        fakes.authenticator.calls().last(),
        Some(&FakeCall::Ask(AskCredential {
            attachment: Attachment::CrossPlatform,
            credential: Some(id.to_vec()),
        }))
    );
    assert_eq!(fakes.authenticator.calls().len(), 3);

    // The party is entered again with the same account, and the key is
    // asked no further.
    let party = model.snapshot().home.parties[0].id;
    model.dispatch(Command::ShowView(View::Party(party)));
    shows(&model, "the party it owns", |state| {
        matches!(state.switcher.view, View::Party(_)) && state.party.owned
    })
    .await;
    assert_eq!(fakes.authenticator.calls().len(), 3);
    assert!(stored_secrets(&data).is_empty());
    settled(&shell).await;
    soon(shell.stop()).await;

    // The log holds every step at the most verbose level, and nothing of
    // the key: not the secret of the credential, not what is derived
    // from it.
    let output = FakeAuthenticator::output_of(seed);
    let (phrase, key) = passkey::unlock(output.expose(), None).expect("nothing to match");
    let log = support::log_text();
    assert!(!log.is_empty());
    for upper in [false, true] {
        assert!(!holds(&log, hex(output.expose(), upper).as_bytes()));
        assert!(!holds(&log, hex(&[seed; 32], upper).as_bytes()));
        assert!(!holds(
            &log,
            hex(key.to_seed().as_slice(), upper).as_bytes()
        ));
    }
    assert!(!holds(&log, phrase.expose().as_str().as_bytes()));
    soon(server.shutdown()).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_passkey_identity_is_asked_once_for_this_device() {
    support::log_dir();
    let temp = tempfile::tempdir().expect("a directory");
    let data = temp.path().join("data");
    let fakes = Fakes::new();
    let shell = start(setup(&data, false), &fakes).await;
    let model = shell.model();
    create(&model, KeyHome::Passkey).await;
    let calls = fakes.authenticator.calls();
    let [FakeCall::Make(made), FakeCall::Ask(_)] = calls.as_slice() else {
        panic!("two requests, not {calls:?}");
    };
    // Whatever keeps passkeys may answer: Windows Hello, a password
    // manager, a phone.
    assert_eq!(made.attachment, Attachment::Any);
    // The key is in this device's keystore from now on.
    assert_eq!(stored_secrets(&data).len(), 1);
    settled(&shell).await;
    soon(shell.stop()).await;

    // The next start needs no passkey.
    let shell = start(setup(&data, false), &fakes).await;
    let model = shell.model();
    assert_eq!(model.snapshot().onboarding, None);
    model.dispatch(Command::ShowRecoveryPhrase);
    let state = shows(&model, "the recovery phrase", |state| {
        matches!(state.key_dialog, Some(KeyDialog::RecoveryPhrase(_)))
    })
    .await;
    let Some(KeyDialog::RecoveryPhrase(words)) = state.key_dialog else {
        panic!("the dialog of the phrase is open");
    };
    let output = FakeAuthenticator::output_of(FIRST_MADE.1);
    let (phrase, _) = passkey::unlock(output.expose(), None).expect("nothing to match");
    assert_eq!(words.join(" "), phrase.expose().as_str());
    // The start asked nothing; the words were shown after the passkey
    // was asked once more.
    assert_eq!(fakes.authenticator.calls().len(), 3);
    settled(&shell).await;
    soon(shell.stop()).await;

    // The keystore lost the key (another device with the same database,
    // a credential store that was reset): the passkey brings it back.
    for file in stored_secrets(&data) {
        std::fs::remove_file(data.join("keystore").join(file)).expect("removed");
    }
    let shell = start(setup(&data, false), &fakes).await;
    let model = shell.model();
    let state = model.snapshot();
    let Some(Onboarding::Restore(step)) = &state.onboarding else {
        panic!("the unlock step, not {:?}", state.onboarding);
    };
    assert_eq!(step.kept, Some(KeyKind::Passkey));
    assert_eq!(
        step.methods(),
        [RestoreMethod::Passkey, RestoreMethod::Phrase]
    );
    model.dispatch(Command::RestoreIdentity);
    shows(&model, "the key unlocked", |state| {
        state.onboarding.is_none()
    })
    .await;
    assert_eq!(
        fakes.authenticator.calls().last(),
        Some(&FakeCall::Ask(AskCredential {
            attachment: Attachment::Any,
            credential: Some(FIRST_MADE.0.to_vec()),
        }))
    );
    assert_eq!(stored_secrets(&data).len(), 1);
    settled(&shell).await;
    soon(shell.stop()).await;
}
