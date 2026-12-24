//! The composition: the engine, the client database and the window's feed,
//! on the services of the phone. No window and no activity is needed for it,
//! which is how the tests run it.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use parties_core::audio::{AudioHost, AudioHostFactory};
use parties_core::video::VideoHost;
use parties_core::{Engine, EngineError, PlatformServices};
use parties_store::{DATABASE_FILE_NAME, Keystore, Store, StoreError};
use parties_transport::handshake::client::ClientInfo;
use parties_ui::ShellModel;
use parties_ui::live::{ChooseFiles, FileRequest, LiveCore, LiveError, LiveOptions};
use parties_ui::window::Clipboard;
use tokio::runtime::Runtime;
use tokio::sync::{Notify, mpsc, watch};
use tokio::task::JoinHandle;

use crate::call_watch::{self, CallDisplay, LanguageWatch};
use crate::choices::Choices;
use crate::files::{Access, Files, MAX_WORDS, Word};
use crate::links::Links;
use crate::notices::{self, NoticeDisplay};
use crate::orders::{Attention, MAX_WAITING_ORDERS, Order};
use crate::screen::{self, ScreenDisplay, ScreenWatch};
use crate::secrets::{self, SecretDisplay};
use crate::zone::{self, Zone};

/// How long the client gets to leave the room and its sessions and to close
/// the database. The thread of the activity waits for the stop, and Android
/// ends an application whose thread answers nothing for 5 s. A session takes
/// a second to leave a server that does not answer, all of them at once.
const STOP: Duration = Duration::from_millis(2_500);

/// How long the runtime gets to end its tasks after that.
const RUNTIME_SHUTDOWN: Duration = Duration::from_millis(500);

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

/// What the engine has of the phone.
struct AndroidPlatform {
    keystore: Arc<dyn Keystore>,
    sound: SoundOfPhone,
    video: VideoHost,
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

    fn video_host(&self) -> VideoHost {
        self.video.clone()
    }
}

/// Where the client shows what is not in its window.
pub struct Displays {
    /// The voice room the user is in.
    pub call: Arc<dyn CallDisplay>,
    /// The screen of the phone, while a stream is watched.
    pub screen: Arc<dyn ScreenDisplay>,
    /// What happens while the user is not at the window.
    pub notices: Arc<dyn NoticeDisplay>,
    /// Who may take a picture of the window.
    pub secrets: Arc<dyn SecretDisplay>,
}

/// What the window takes from the phone and gives to it. Without one of them
/// it offers nothing that needs it.
#[derive(Clone, Default)]
pub struct Services {
    /// The clipboard for texts.
    pub clipboard: Option<Arc<dyn Clipboard>>,
    /// The files of the phone.
    pub files: Option<Access>,
    /// The links the system opens the application with.
    pub links: Arc<Links>,
    /// The time zone of the phone; the times are UTC without it.
    pub zone: Option<Arc<Zone>>,
}

/// Tells the window's feed whether somebody sees the window, until it is
/// aborted.
async fn attend(mut said: watch::Receiver<Attention>, core: Arc<LiveCore>) {
    let mut told = Attention::default();
    loop {
        let now = *said.borrow_and_update();
        if now.shown != told.shown {
            core.set_shown(now.shown);
        }
        if now.attended != told.attended {
            core.set_attended(now.attended);
        }
        told = now;
        if said.changed().await.is_err() {
            return;
        }
    }
}

/// Shows what there is to say of the files of the phone, until it is aborted.
async fn say(mut words: mpsc::Receiver<Word>, core: Arc<LiveCore>) {
    while let Some(Word { failed, text }) = words.recv().await {
        core.notice(failed, &text);
    }
}

/// The running client, without its window.
pub struct Client {
    runtime: Runtime,
    core: Arc<LiveCore>,
    /// What follows the engine and the window's feed.
    tasks: Vec<JoinHandle<()>>,
    orders: mpsc::Sender<Order>,
    attention: watch::Sender<Attention>,
    links: Arc<Links>,
    /// Where a thread may wait for the user.
    choices: Option<Arc<Choices>>,
}

impl core::fmt::Debug for Client {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Client").finish_non_exhaustive()
    }
}

impl Client {
    /// Opens the client database in the directory `data`, a new one the
    /// first time, and starts the engine and the window's feed on it. No
    /// device of `sound` is opened before something needs it. Watched streams
    /// are decoded with `video` ([`phone_video`](crate::phone_video)).
    ///
    /// # Errors
    ///
    /// A [`StartError`]; nothing is left running then.
    pub fn start(
        data: &Path,
        keystore: Arc<dyn Keystore>,
        sound: SoundOfPhone,
        video: VideoHost,
        displays: Displays,
        services: Services,
    ) -> Result<Self, StartError> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .thread_name("parties-runtime")
            .build()
            .map_err(StartError::Runtime)?;
        let store = Store::open(data.join(DATABASE_FILE_NAME))?;
        let platform: Arc<dyn PlatformServices> = Arc::new(AndroidPlatform {
            keystore,
            sound,
            video,
        });
        let language = LanguageWatch::new();
        let screen = Arc::new(ScreenWatch::default());
        let turned = Arc::new(Notify::new());
        let Services {
            clipboard,
            files,
            links,
            zone,
        } = services;
        if let Some(zone) = &zone {
            zone.install();
        }
        let choices = files.as_ref().map(|files| Arc::clone(&files.choices));
        let (says, words) = mpsc::channel(MAX_WORDS);
        let options = LiveOptions {
            wake: Some(Arc::new({
                let (language, screen) = (Arc::clone(&language), Arc::clone(&screen));
                let (turned, links) = (Arc::clone(&turned), Arc::clone(&links));
                move || {
                    language.look();
                    screen.look();
                    turned.notify_one();
                    links.turned();
                }
            })),
            clipboard: clipboard.map(|clipboard| {
                Arc::new(move |text: &str| {
                    clipboard.write(text);
                }) as parties_ui::live::Clipboard
            }),
            files: files.map(|access| {
                let files = Files::new(access, says);
                Arc::new(move |request: &FileRequest| files.paths(request)) as ChooseFiles
            }),
            full_screen: Some(Arc::new({
                let screen = Arc::clone(&screen);
                move |fills| screen.fill(fills)
            })),
            notifies: true,
            ..LiveOptions::default()
        };
        let (state, core) = runtime.block_on(async {
            let engine = Engine::new(Arc::clone(&platform), store)?;
            let state = engine.state();
            let core = LiveCore::start(engine, platform, options)
                .await
                .map_err(StartError::Live)?;
            Ok::<_, StartError>((state, core))
        })?;
        let (orders, pressed) = mpsc::channel(MAX_WAITING_ORDERS);
        let core = Arc::new(core);
        let (attention, said) = watch::channel(Attention::default());
        let mut tasks = vec![
            runtime.spawn(notices::follow(
                state.clone(),
                core.model(),
                attention.subscribe(),
                displays.notices,
            )),
            runtime.spawn(call_watch::follow(
                state,
                core.model(),
                pressed,
                language,
                displays.call,
            )),
            runtime.spawn(screen::follow(screen, core.model(), displays.screen)),
            runtime.spawn(secrets::follow(turned, core.model(), displays.secrets)),
            runtime.spawn(attend(said, Arc::clone(&core))),
            runtime.spawn(say(words, Arc::clone(&core))),
        ];
        if let Some(zone) = zone {
            tasks.push(runtime.spawn(zone::follow(zone, Arc::clone(&core))));
        }
        tracing::info!("the client started");
        Ok(Self {
            runtime,
            core,
            tasks,
            orders,
            attention,
            links,
            choices,
        })
    }

    /// Where the buttons of the call's notification go.
    #[must_use]
    pub fn orders(&self) -> mpsc::Sender<Order> {
        self.orders.clone()
    }

    /// Where it is said whether somebody sees the window.
    #[must_use]
    pub fn attention(&self) -> watch::Sender<Attention> {
        self.attention.clone()
    }

    /// Opens the link the system opened the application with, once it can: to
    /// be called on the window's thread each time [`Links`] wakes it.
    pub fn opens_links(&self) -> impl Fn() + Send + Sync + 'static {
        // Whoever holds the client keeps it from stopping, and a window may
        // be held for longer than the client runs.
        let (core, links) = (Arc::downgrade(&self.core), Arc::clone(&self.links));
        move || {
            if let Some(core) = core.upgrade() {
                links.open(&core);
            }
        }
    }

    /// The view model the window is opened on.
    #[must_use]
    pub fn model(&self) -> ShellModel {
        self.core.model()
    }

    /// Stops the window's feed and the engine, which leaves the voice room
    /// and closes the sessions and the database. What has not ended in time
    /// is given up: the next start finds the database whole all the same.
    pub fn stop(self) {
        let Self {
            runtime,
            core,
            tasks,
            choices,
            ..
        } = self;
        // The engine's feed waits for the threads it asked.
        if let Some(choices) = choices {
            choices.end();
        }
        for task in &tasks {
            task.abort();
        }
        runtime.block_on(async {
            // They read the engine, and the database stays open that long.
            for task in tasks {
                let _ = task.await;
            }
            // Its other holders were among them.
            let Some(core) = Arc::into_inner(core) else {
                tracing::warn!("the client is still in use and was given up");
                return;
            };
            match tokio::time::timeout(STOP, core.stop()).await {
                Ok(()) => tracing::info!("the client stopped"),
                Err(_) => tracing::warn!("the client did not stop in time and was given up"),
            }
        });
        runtime.shutdown_timeout(RUNTIME_SHUTDOWN);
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
            video: VideoHost::synthetic(),
        };
        let factory = platform.audio_host();
        assert!(!made.load(Ordering::Relaxed), "only on its own thread");
        factory();
        assert!(made.load(Ordering::Relaxed));
    }
}
