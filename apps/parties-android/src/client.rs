//! The composition: the engine, the client database and the window's feed,
//! on the services of the phone. No window and no activity is needed for it,
//! which is how the tests run it.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use parties_core::audio::{AudioHost, AudioHostFactory};
use parties_core::{Engine, EngineError, PlatformServices};
use parties_store::{DATABASE_FILE_NAME, Keystore, Store, StoreError};
use parties_transport::handshake::client::ClientInfo;
use parties_ui::ShellModel;
use parties_ui::live::{LiveCore, LiveError, LiveOptions};
use tokio::runtime::Runtime;

/// How long the runtime gets to end its tasks after the client stopped.
const RUNTIME_SHUTDOWN: Duration = Duration::from_secs(5);

/// Why the client could not start.
#[derive(Debug, thiserror::Error)]
pub enum StartError {
    /// The threads of the engine could not be started.
    #[error("the runtime could not be started: {0}")]
    Runtime(#[source] std::io::Error),
    /// The client database could not be opened.
    #[error("the client database could not be opened: {0}")]
    Store(#[from] StoreError),
    /// The engine could not be made.
    #[error("the engine could not be started: {0}")]
    Engine(#[from] EngineError),
    /// The window's feed could not be started.
    #[error("the window could not be fed: {0}")]
    Live(#[source] LiveError),
}

/// Makes the sound of the phone, on the thread that will own it.
pub type SoundOfPhone = Arc<dyn Fn() -> AudioHost + Send + Sync>;

/// What the engine has of the phone. The video is what the engine brings
/// itself: nothing of the phone is filmed, and a stream is decoded on the
/// processor.
struct AndroidPlatform {
    keystore: Arc<dyn Keystore>,
    sound: SoundOfPhone,
}

impl PlatformServices for AndroidPlatform {
    fn keystore(&self) -> &dyn Keystore {
        &*self.keystore
    }

    fn client_info(&self) -> ClientInfo {
        ClientInfo {
            name: "Parties".to_owned(),
            version: env!("CARGO_PKG_VERSION").to_owned(),
            platform: std::env::consts::OS.to_owned(),
        }
    }

    fn audio_host(&self) -> AudioHostFactory {
        let sound = Arc::clone(&self.sound);
        Box::new(move || sound())
    }
}

/// The running client, without its window.
#[derive(Debug)]
pub struct Client {
    runtime: Runtime,
    core: LiveCore,
}

impl Client {
    /// Opens the client database in the directory `data`, a new one the
    /// first time, and starts the engine and the window's feed on it. No
    /// device of `sound` is opened before something needs it.
    ///
    /// # Errors
    ///
    /// A [`StartError`]; nothing is left running then.
    pub fn start(
        data: &Path,
        keystore: Arc<dyn Keystore>,
        sound: SoundOfPhone,
    ) -> Result<Self, StartError> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .thread_name("parties-runtime")
            .build()
            .map_err(StartError::Runtime)?;
        let store = Store::open(data.join(DATABASE_FILE_NAME))?;
        let platform: Arc<dyn PlatformServices> = Arc::new(AndroidPlatform { keystore, sound });
        let core = runtime.block_on(async {
            let engine = Engine::new(Arc::clone(&platform), store)?;
            LiveCore::start(engine, platform, LiveOptions::default())
                .await
                .map_err(StartError::Live)
        })?;
        tracing::info!("the client started");
        Ok(Self { runtime, core })
    }

    /// The view model the window is opened on.
    #[must_use]
    pub fn model(&self) -> ShellModel {
        self.core.model()
    }

    /// Stops the window's feed and the engine, which closes the sessions and
    /// the database.
    pub fn stop(self) {
        self.runtime.block_on(self.core.stop());
        self.runtime.shutdown_timeout(RUNTIME_SHUTDOWN);
        tracing::info!("the client stopped");
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};

    use parties_store::MemoryKeystore;

    use super::*;

    #[test]
    fn the_sound_of_the_phone_is_made_when_the_engine_asks_for_it() {
        let made = Arc::new(AtomicBool::new(false));
        let platform = AndroidPlatform {
            keystore: Arc::new(MemoryKeystore::new()),
            sound: Arc::new({
                let made = Arc::clone(&made);
                move || {
                    made.store(true, Ordering::Relaxed);
                    AudioHost::silent()
                }
            }),
        };
        let factory = platform.audio_host();
        assert!(!made.load(Ordering::Relaxed), "only on its own thread");
        factory();
        assert!(made.load(Ordering::Relaxed));
    }
}
