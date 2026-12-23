//! The client without its window: where it keeps its data, that a second
//! start finds it again, and that a start that fails is an answer.

use std::sync::Arc;

use parties_android::client::{Client, SoundOfPhone, StartError};
use parties_core::audio::AudioHost;
use parties_identity::PhraseV2;
use parties_store::{
    DATABASE_FILE_NAME, IdentitySecret, Keystore, MemoryKeystore, NewKey, Store, Timestamp,
};

fn silent() -> SoundOfPhone {
    Arc::new(AudioHost::silent)
}

#[test]
fn a_start_makes_the_database_in_the_directory_it_is_given() {
    let data = tempfile::tempdir().expect("a directory");
    let client = Client::start(data.path(), Arc::new(MemoryKeystore::new()), silent())
        .expect("a first start");
    assert!(data.path().join(DATABASE_FILE_NAME).is_file());
    // Nobody has an identity here yet: the window asks for one.
    assert!(client.model().snapshot().onboarding.is_some());
    client.stop();
}

#[test]
fn a_stopped_client_leaves_an_identity_the_next_one_starts_with() {
    let data = tempfile::tempdir().expect("a directory");
    let keystore: Arc<dyn Keystore> = Arc::new(MemoryKeystore::new());
    let path = data.path().join(DATABASE_FILE_NAME);
    Client::start(data.path(), Arc::clone(&keystore), silent())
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

    let client = Client::start(data.path(), keystore, silent()).expect("a second start");
    assert!(client.model().snapshot().onboarding.is_none());
    client.stop();
}

#[test]
fn a_directory_that_is_none_is_an_error_and_no_panic() {
    let data = tempfile::tempdir().expect("a directory");
    let missing = data.path().join("missing");
    let refused = Client::start(&missing, Arc::new(MemoryKeystore::new()), silent());
    assert!(matches!(refused, Err(StartError::Store(_))), "{refused:?}");
    assert!(!missing.exists());
}
