//! The client without its window: where it keeps its data, that a second
//! start finds it again, and that a start that fails is an answer.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use parties_core::audio::AudioHost;
use parties_core::video::VideoHost;
use parties_identity::PhraseV2;
use parties_phone::call::CallNotice;
use parties_phone::call_watch::CallDisplay;
use parties_phone::client::{Application, Client, Displays, Services, SoundOfPhone, StartError};
use parties_phone::notices::{Notice, NoticeDisplay};
use parties_phone::screen::{Screen, ScreenDisplay};
use parties_phone::secrets::{Secrecy, SecretDisplay};
use parties_store::{
    DATABASE_FILE_NAME, IdentitySecret, Keystore, MemoryKeystore, NewKey, Store, Timestamp,
};

fn silent() -> SoundOfPhone {
    Arc::new(AudioHost::silent)
}

/// A phone that is told of nothing: nobody has a party here.
struct NoCall;

impl CallDisplay for NoCall {
    fn show(&self, notice: Option<&CallNotice>) {
        panic!("nobody is in a room: {notice:?}");
    }
}

impl ScreenDisplay for NoCall {
    fn set(&self, screen: Screen) {
        panic!("nobody watches a stream: {screen:?}");
    }
}

impl NoticeDisplay for NoCall {
    fn show(&self, notice: &Notice) {
        panic!("nothing happens: {notice:?}");
    }

    fn clear(&self) {}
}

impl SecretDisplay for NoCall {
    fn keep(&self, secrecy: Secrecy) {
        panic!("no secret is on show: {secrecy:?}");
    }
}

fn start(data: &Path, keystore: Arc<dyn Keystore>) -> Result<Client, StartError> {
    let displays = Displays {
        call: Arc::new(NoCall),
        screen: Some(Arc::new(NoCall)),
        notices: Some(Arc::new(NoCall)),
        secrets: Some(Arc::new(NoCall)),
    };
    start_with(displays, data, keystore)
}

fn start_with(
    displays: Displays,
    data: &Path,
    keystore: Arc<dyn Keystore>,
) -> Result<Client, StartError> {
    Client::start(
        Application {
            version: "0.0.0",
            stop: Duration::from_secs(2),
            runtime_shutdown: Duration::from_millis(500),
        },
        data,
        keystore,
        silent(),
        VideoHost::synthetic(),
        displays,
        Services::default(),
    )
}

#[test]
fn a_start_makes_the_database_in_the_directory_it_is_given() {
    let data = tempfile::tempdir().expect("a directory");
    let client = start(data.path(), Arc::new(MemoryKeystore::new())).expect("a first start");
    assert!(data.path().join(DATABASE_FILE_NAME).is_file());
    // Nobody has an identity here yet: the window asks for one.
    assert!(client.model().snapshot().onboarding.is_some());
    // This start was given no clipboard and no files, and nothing offers one.
    // It was given a display for notifications.
    let model = client.model();
    assert!(!model.copies_texts() && !model.picks_files());
    assert!(model.notifies());
    client.stop();
}

#[test]
fn a_client_without_a_display_for_notices_offers_no_settings_for_them() {
    let data = tempfile::tempdir().expect("a directory");
    let displays = Displays {
        call: Arc::new(NoCall),
        screen: None,
        notices: None,
        secrets: None,
    };
    let client = start_with(displays, data.path(), Arc::new(MemoryKeystore::new()));
    let client = client.expect("a start with the call alone");
    assert!(!client.model().notifies());
    client.stop();
}

#[test]
fn a_stopped_client_leaves_an_identity_the_next_one_starts_with() {
    let data = tempfile::tempdir().expect("a directory");
    let keystore: Arc<dyn Keystore> = Arc::new(MemoryKeystore::new());
    let path = data.path().join(DATABASE_FILE_NAME);
    start(data.path(), Arc::clone(&keystore))
        .expect("a first start")
        .stop();

    let secret =
        IdentitySecret::from_phrase(PhraseV2::from_entropy(&[0x11; 16]).expect("a phrase"));
    let mut store = Store::open(path).expect("the database it left");
    store
        .add_key(
            &*keystore,
            NewKey::Device {
                secret: &secret,
                label: "This device",
            },
            Timestamp::now(),
        )
        .expect("an identity");
    drop(store);

    let client = start(data.path(), keystore).expect("a second start");
    assert!(client.model().snapshot().onboarding.is_none());
    client.stop();
}

#[test]
fn a_directory_that_is_none_is_an_error_and_no_panic() {
    let data = tempfile::tempdir().expect("a directory");
    let missing = data.path().join("missing");
    let refused = start(&missing, Arc::new(MemoryKeystore::new()));
    assert!(matches!(refused, Err(StartError::Store(_))), "{refused:?}");
    assert!(!missing.exists());
}
