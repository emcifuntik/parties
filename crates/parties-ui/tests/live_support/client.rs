//! The user's side of a test: a live core over an engine of its own, and
//! what it starts with.

use std::path::PathBuf;
use std::sync::Arc;

use parties_audio::device::virtual_device::VirtualBackend;
use parties_core::{
    Engine, EngineConfig, HeadlessPlatform, PlatformServices, StateReader, VideoControl, VideoHost,
};
use parties_identity::{JoinLink, PhraseV2};
use parties_store::{IdentitySecret, Keystore, MemoryKeystore, NewKey, Store, Timestamp};
use parties_transport::handshake::client::ClientInfo;
use parties_ui::live::{LiveCore, LiveOptions};
use parties_ui::model::ShellState;
use parties_ui::{Command, ShellModel};

use super::{POLL, STEP, TestServer, config, soon};

/// The user's side: a live core over an engine with a database in memory
/// and a keystore in memory.
pub struct Live {
    pub core: LiveCore,
    pub model: ShellModel,
    /// The engine's own state, read past the window: what a test compares
    /// the window against, such as the statistics of the video.
    pub reader: StateReader,
    /// The engine's video: where a test reads the picture slots past the
    /// window.
    pub video: VideoControl,
}

/// What a [`Live`] starts with.
pub struct Setup {
    /// The seed of the identity; `None` for a client on its first run.
    pub identity: Option<u8>,
    /// The display name on record.
    pub name: &'static str,
    /// Changes the database before the core starts.
    pub prepare: Box<dyn FnOnce(&mut Store) + Send>,
    pub options: LiveOptions,
    /// The database file and the keystore of a device that is there before
    /// the client and after it. Without them both are in memory.
    pub device: Option<(PathBuf, Arc<MemoryKeystore>)>,
    pub config: EngineConfig,
    /// Synthetic audio devices: the test keeps a clone to feed the
    /// microphone and to change the lists. Without them the client has a
    /// microphone that hears nothing and speakers nobody listens to.
    pub audio: Option<VirtualBackend>,
    /// The video host: other test patterns than the engine's own. Without
    /// it the client has the engine's default, which is test patterns and
    /// the software codecs too. No test opens a screen, a camera or a
    /// graphics card.
    pub video: Option<VideoHost>,
}

impl Default for Setup {
    fn default() -> Self {
        Self {
            identity: Some(9),
            name: "Mila",
            prepare: Box::new(|_| {}),
            options: LiveOptions::default(),
            device: None,
            config: config(),
            audio: None,
            video: None,
        }
    }
}

impl Live {
    /// A client with an identity and the display name "Mila".
    pub async fn start() -> Self {
        Self::with(Setup::default()).await
    }

    pub async fn with(setup: Setup) -> Self {
        let (opened, keystore) = match setup.device {
            Some((path, keystore)) => (Store::open(&path), keystore),
            None => (Store::open_in_memory(), Arc::default()),
        };
        let mut store = opened.expect("a database");
        if let Some(seed) = setup.identity {
            let phrase = PhraseV2::from_entropy(&[seed; 16]).expect("a phrase");
            let secret = IdentitySecret::from_phrase(phrase);
            store
                .add_key(
                    &*keystore,
                    NewKey::Device {
                        secret: &secret,
                        label: "This device",
                    },
                    Timestamp::from_unix_millis(1_760_000_000_000),
                )
                .expect("the identity is stored");
            let mut account = store.account_settings().expect("the settings");
            account.display_name = setup.name.to_owned();
            store.set_account_settings(&account).expect("a name");
        }
        (setup.prepare)(&mut store);
        let keystore: Arc<dyn Keystore> = keystore;
        let mut headless = HeadlessPlatform::new(
            keystore,
            ClientInfo {
                name: "parties-ui tests".to_owned(),
                version: "0".to_owned(),
                platform: "test".to_owned(),
            },
        );
        if let Some(audio) = setup.audio {
            headless = headless.with_audio(audio);
        }
        if let Some(video) = setup.video {
            headless = headless.with_video(video);
        }
        let platform: Arc<dyn PlatformServices> = Arc::new(headless);
        let engine = Engine::with_config(Arc::clone(&platform), store, setup.config)
            .expect("inside a runtime");
        let reader = engine.state();
        let video = engine.video();
        let core = LiveCore::start(engine, platform, setup.options)
            .await
            .expect("the database is readable");
        let model = core.model();
        Self {
            core,
            model,
            reader,
            video,
        }
    }

    pub fn dispatch(&self, command: Command) {
        self.model.dispatch(command);
    }

    pub fn state(&self) -> ShellState {
        self.model.snapshot()
    }

    /// Waits until the window's state satisfies `wanted`, and returns it.
    pub async fn until(&self, what: &str, wanted: impl Fn(&ShellState) -> bool) -> ShellState {
        let deadline = tokio::time::Instant::now() + STEP;
        loop {
            let state = self.model.snapshot();
            if wanted(&state) {
                // The window takes a new state part by part, and this one
                // may have been read halfway. A moment later it is whole.
                tokio::time::sleep(POLL).await;
                let whole = self.model.snapshot();
                return if wanted(&whole) { whole } else { state };
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "the window never showed: {what}; it shows the view {:?}, the join dialog \
                 {:?}, the trust dialog {:?}, the prompt {:?} and the notices {:?}",
                state.switcher.view,
                state.join,
                state.trust,
                state.prompt,
                state.toasts
            );
            tokio::time::sleep(POLL).await;
        }
    }

    /// Waits until every effect the commands so far asked for has run.
    pub async fn settled(&self) {
        let deadline = tokio::time::Instant::now() + STEP;
        while !self.core.is_idle() {
            assert!(
                tokio::time::Instant::now() < deadline,
                "the effects never finished"
            );
            tokio::time::sleep(POLL).await;
        }
    }

    /// Runs `read` on the client database.
    pub async fn store<R: Send + 'static>(
        &self,
        read: impl FnOnce(&mut Store) -> R + Send + 'static,
    ) -> R {
        soon(self.core.with_store(read))
            .await
            .expect("the core is running")
    }

    /// Joins `server` through a join link pasted into the join dialog, and
    /// waits until the window is on the party.
    pub async fn join(&self, server: &TestServer) -> ShellState {
        self.join_link(&server.link(None)).await
    }

    /// Joins the party of `link`, pasted into the join dialog, and waits
    /// until the window is on it.
    pub async fn join_link(&self, link: &JoinLink) -> ShellState {
        self.dispatch(Command::JoinWithCode);
        self.model
            .join_code_dialog_signal()
            .set(link.to_uri().as_str().to_owned());
        self.dispatch(Command::ContinueJoin);
        self.until("the party it joined", |state| {
            matches!(state.switcher.view, parties_ui::model::View::Party(_))
                && !state.party.name.is_empty()
        })
        .await
    }
}
