//! What a client is installed with, and one that is started more than once:
//! its database is a file, and its keys stay where they are between the runs.

use std::path::PathBuf;
use std::sync::Arc;

use parties_audio::device::virtual_device::VirtualBackend;
use parties_core::{
    Connect, ConnectError, Engine, HeadlessPlatform, ServerRef, SessionId, VideoHost,
};
use parties_identity::PhraseV2;
use parties_store::{IdentitySecret, MemoryKeystore, NewKey, Store, Timestamp};
use parties_transport::handshake::client::ClientInfo;
use rusqlite::Connection;

use super::real::TempDir;
use super::{Client, config, soon};

/// Gives a client the identity of `seed`.
pub fn add_identity(store: &mut Store, keystore: &MemoryKeystore, seed: u8) {
    let phrase = PhraseV2::from_entropy(&[seed; 16]).expect("a phrase");
    store
        .add_key(
            keystore,
            NewKey::Device {
                secret: &IdentitySecret::from_phrase(phrase),
                label: "This device",
            },
            Timestamp::from_unix_millis(1_760_000_000_000),
        )
        .expect("the identity is stored");
}

/// The platform of a client of these tests, without devices.
pub fn platform(keystore: Arc<MemoryKeystore>) -> HeadlessPlatform {
    let info = ClientInfo {
        name: "parties-core tests".to_owned(),
        version: "0".to_owned(),
        platform: "test".to_owned(),
    };
    HeadlessPlatform::new(keystore, info)
}

/// The session of a sign-in that needed no question.
#[track_caller]
pub fn connected(answer: Result<Connect, ConnectError>) -> SessionId {
    match answer.expect("the server admits the session") {
        Connect::Connected(session) => session,
        Connect::TrustNeeded(_) => panic!("the key is known"),
    }
}

/// A client as it is installed: a database file and a keystore.
pub struct Installation {
    dir: TempDir,
    keystore: Arc<MemoryKeystore>,
}

/// One run of an [`Installation`].
pub struct Run {
    pub client: Client,
    /// The virtual devices of the run, whose speakers are recorded from its
    /// start.
    pub devices: VirtualBackend,
}

impl Installation {
    /// A client that was never started, with the identity of `seed`.
    pub fn new(seed: u8) -> Self {
        let installation = Self {
            dir: TempDir::new("installation"),
            keystore: Arc::new(MemoryKeystore::new()),
        };
        add_identity(&mut installation.store(), &installation.keystore, seed);
        installation
    }

    fn database(&self) -> PathBuf {
        self.dir.file("client.sqlite")
    }

    /// The database, while no run has it.
    pub fn store(&self) -> Store {
        Store::open(self.database()).expect("the client database")
    }

    /// The database as another program sees it, next to a run.
    pub fn second_connection(&self) -> Connection {
        Connection::open(self.database()).expect("a second connection")
    }

    /// Starts the client.
    pub fn start(&self) -> Run {
        let devices = VirtualBackend::null();
        devices.record_playback(true);
        let platform = platform(self.keystore.clone())
            .with_audio(devices.clone())
            .with_video(VideoHost::synthetic());
        let engine = Engine::with_config(Arc::new(platform), self.store(), config())
            .expect("inside a runtime");
        Run {
            client: Client { engine },
            devices,
        }
    }
}

impl Run {
    /// Signs in to a server whose key is known or vouched for.
    pub async fn connect(&self, server: ServerRef) -> SessionId {
        connected(soon(self.client.engine.connect(server)).await)
    }

    /// Ends the client as its window does.
    pub async fn close(self) {
        soon(self.client.engine.close()).await;
    }
}
