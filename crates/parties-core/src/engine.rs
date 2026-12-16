//! The engine: the sessions of a client and what they share
//! (`docs/rust-rewrite/08-client-design.md` section 2).

use core::net::SocketAddr;
use core::time::Duration;
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use parties_identity::PublicKey;
use parties_proto::bytes::Bytes;
use parties_proto::v2::PictureFormat;
use parties_store::{PartyAddress, PartyId, PictureType, Store};
use parties_transport::{ClientConfig, ClientEndpoint, EndpointError};
use tokio::runtime::Handle;
use tokio::sync::watch;

use crate::audio::AudioControl;
use crate::audio::service::AudioService;
use crate::cache::seal::{ServerFolder, ServerKeys};
use crate::cache::{CacheControl, DiskCache, mib};
use crate::connect::{Connect, ServerRef};
use crate::diagnostics::DiagnosticsControl;
use crate::error::{ConnectError, EngineError, NamedKey, RequestError};
use crate::limits::{BULK_TIMEOUT, REQUEST_TIMEOUT};
use crate::pictures::{self, Picture, PictureError, PictureHash, PictureStore, PictureUpdate};
use crate::platform::PlatformServices;
use crate::query::{QueryControl, QueryPolicy, QueryService};
use crate::reconnect::ReconnectPolicy;
use crate::request::{BulkRequest, Request};
use crate::resolve::Resolver;
use crate::session::pictures::OwnPicture;
use crate::session::{SessionHandle, SessionReader};
use crate::state::ConnectionState;
use crate::video::VideoControl;
use crate::video::service::VideoService;
use crate::voice::microphone::Microphone;

/// The id of a session in its engine. It is local to this process and is
/// not the id the server gives a connection
/// ([`SessionState::server_session_id`](crate::SessionState::server_session_id)).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SessionId(pub(crate) u32);

impl SessionId {
    /// The id as a number, for a user interface that keys rows by it.
    #[must_use]
    pub const fn get(self) -> u32 {
        self.0
    }
}

/// How an engine is set up. The defaults are those of the documents.
#[derive(Clone, Debug)]
pub struct EngineConfig {
    /// The configuration of the transport: the profile of the protocol,
    /// keep-alive, the handshake timeout.
    pub transport: ClientConfig,
    /// When a session comes back by itself.
    pub reconnect: ReconnectPolicy,
    /// How long a request waits for its response.
    pub request_timeout: Duration,
    /// How long a bulk request may take.
    pub bulk_timeout: Duration,
    /// The times of the server query: how often the saved parties are
    /// asked, how long a query waits, how long an answer is held.
    pub queries: QueryPolicy,
    /// How the name of a host becomes addresses, for a connect, a
    /// reconnect and a server query: the system's resolver by default.
    pub resolver: Resolver,
    /// The runtime the sessions run on. `None` takes the runtime
    /// [`Engine::with_config`] is called in.
    pub runtime: Option<Handle>,
    /// The folder of the pictures kept on disk ([`crate::cache`]): the
    /// profile pictures of others and the attachments that are shown in
    /// place, so that they are not fetched again by the next run. The
    /// engine creates it when it first writes, and writes nowhere else.
    /// `None`, the default, keeps nothing on disk: a bot, a test.
    pub picture_cache: Option<PathBuf>,
}

impl Default for EngineConfig {
    fn default() -> Self {
        Self {
            transport: ClientConfig::default(),
            reconnect: ReconnectPolicy::DEFAULT,
            request_timeout: REQUEST_TIMEOUT,
            bulk_timeout: BULK_TIMEOUT,
            queries: QueryPolicy::DEFAULT,
            resolver: Resolver::system(),
            runtime: None,
            picture_cache: None,
        }
    }
}

/// One session, as the list of sessions shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionSummary {
    /// The id of the session.
    pub id: SessionId,
    /// The party's record in the client database, once there is one.
    pub party: Option<PartyId>,
    /// The identity key of the server.
    pub server_key: PublicKey,
    /// Where the server is reached.
    pub address: PartyAddress,
    /// The name of the server, as it last said. Untrusted text.
    pub name: String,
    /// Where the connection stands.
    pub connection: ConnectionState,
}

/// What the engine knows across its sessions.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EngineState {
    /// The sessions, in the order they were connected.
    pub sessions: Vec<SessionSummary>,
    /// The session that has the microphone: at most one at a time
    /// (decision D-14). It is the session whose voice room the user is
    /// in: the only one that sends the microphone and plays what it
    /// receives. Joining a voice room gives a session the microphone, and
    /// the session that had it leaves its room; see
    /// [`Engine::set_microphone_owner`].
    pub microphone: Option<SessionId>,
}

impl EngineState {
    /// The summary of one session.
    #[must_use]
    pub fn session(&self, id: SessionId) -> Option<&SessionSummary> {
        self.sessions.iter().find(|session| session.id == id)
    }
}

/// The sessions an engine holds.
#[derive(Default)]
struct Registry {
    last_id: u32,
    sessions: BTreeMap<SessionId, SessionHandle>,
}

/// What an engine, its sessions and its trust prompts share.
pub(crate) struct Shared {
    pub platform: Arc<dyn PlatformServices>,
    pub config: EngineConfig,
    pub runtime: Handle,
    /// The client database: one connection, used by one thread at a time
    /// and only on the blocking pool ([`Shared::with_store`]).
    store: Arc<Mutex<Store>>,
    /// One socket per address family, bound when first needed.
    endpoints: Mutex<[Option<Arc<ClientEndpoint>>; 2]>,
    registry: Mutex<Registry>,
    state: watch::Sender<Arc<EngineState>>,
    /// Set when the engine is dropped: every session task ends.
    shutdown: watch::Sender<bool>,
    /// The audio of the engine: one microphone and one pair of speakers
    /// for all sessions.
    pub audio: AudioService,
    /// Which session has the microphone. Taken after `registry`, never
    /// before it.
    microphone: Mutex<Microphone>,
    /// The profile pictures the engine holds, by hash: one cache for all
    /// sessions.
    pub pictures: Arc<PictureStore>,
    /// The video of the engine: where sources and codecs come from, and
    /// where the pictures of each stream are read.
    pub video: VideoService,
    /// The server queries of the engine: what the saved parties answered,
    /// and the places of the queries under way.
    pub queries: QueryService,
    /// Whether a diagnostics view is on show: the sessions sample their
    /// connection only then ([`crate::diagnostics`]).
    diagnostics: watch::Sender<bool>,
}

/// Takes a lock that only guards plain data. A panic while it was held
/// left that data whole, so the lock is taken regardless.
fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Shared {
    /// Runs `work` on the client database, on the blocking pool: SQLite
    /// and the keystore may take their time. `None` when the runtime is
    /// shutting down.
    pub(crate) async fn with_store<R: Send + 'static>(
        &self,
        work: impl FnOnce(&mut Store, &dyn PlatformServices) -> R + Send + 'static,
    ) -> Option<R> {
        let store = Arc::clone(&self.store);
        let platform = Arc::clone(&self.platform);
        self.runtime
            .spawn_blocking(move || work(&mut lock(&store), &*platform))
            .await
            .ok()
    }

    /// The socket to reach `server` from, bound on first use.
    pub(crate) fn endpoint(
        &self,
        server: SocketAddr,
    ) -> Result<Arc<ClientEndpoint>, EndpointError> {
        let (slot, local) = match server {
            SocketAddr::V4(_) => (0, SocketAddr::from(([0, 0, 0, 0], 0))),
            SocketAddr::V6(_) => (1, SocketAddr::from(([0u16; 8], 0))),
        };
        let mut endpoints = lock(&self.endpoints);
        if let Some(endpoint) = &endpoints[slot] {
            return Ok(Arc::clone(endpoint));
        }
        // Binding registers the socket with the runtime the sessions run
        // on, whichever thread asks.
        let _runtime = self.runtime.enter();
        let endpoint = Arc::new(ClientEndpoint::bind(local, self.config.transport.clone())?);
        endpoints[slot] = Some(Arc::clone(&endpoint));
        Ok(endpoint)
    }

    /// The picture cache, for a session's handle.
    pub(crate) fn pictures(&self) -> Arc<PictureStore> {
        Arc::clone(&self.pictures)
    }

    /// The wall clock in seconds since the Unix epoch, as the cache on
    /// disk records when a file was used.
    pub(crate) fn unix_seconds(&self) -> u64 {
        u64::try_from(self.platform.now().unix_millis() / 1000).unwrap_or(0)
    }

    /// Writes bytes a server sent, which passed their checks, to the cache
    /// on disk, sealed with the keys of that server. Nobody waits for it.
    pub(crate) fn keep_on_disk(&self, keys: &Arc<ServerKeys>, files: Vec<(PictureHash, Bytes)>) {
        self.pictures
            .keep(&self.runtime, self.unix_seconds(), keys, files);
    }

    /// Removes what the cache on disk holds of the server with this
    /// identity key, and gives up the keys a session holds for it: the
    /// user is no member of it any more, or took it off the list. Returns
    /// when the files are gone. Nothing to do for an engine that keeps
    /// nothing on disk.
    pub(crate) async fn forget_server(&self, server: &PublicKey) {
        let Some(disk) = &self.pictures.disk else {
            return;
        };
        let disk = Arc::clone(disk);
        let folder = ServerFolder::of(server);
        // The runtime is ending when this fails: the next sign-in that is
        // refused, or the next start, finds the folder again.
        let _ = self
            .runtime
            .spawn_blocking(move || disk.remove_server(&folder))
            .await;
    }

    /// A receiver that turns `true` when the engine is dropped.
    pub(crate) fn shutdown(&self) -> watch::Receiver<bool> {
        self.shutdown.subscribe()
    }

    /// Whether a diagnostics view is on show, for a session's task to
    /// follow.
    pub(crate) fn diagnostics_wanted(&self) -> watch::Receiver<bool> {
        self.diagnostics.subscribe()
    }

    /// Whether a diagnostics view is on show.
    pub(crate) fn diagnostics_on_show(&self) -> bool {
        *self.diagnostics.borrow()
    }

    /// A diagnostics view came on show, or left: the sessions and the
    /// audio worker are told.
    pub(crate) fn set_diagnostics_on_show(&self, on_show: bool) {
        self.audio.set_diagnostics_wanted(on_show);
        self.diagnostics.send_if_modified(|current| {
            let changed = *current != on_show;
            *current = on_show;
            changed
        });
    }

    /// The session connected to the server with this key, if there is
    /// one.
    pub(crate) fn session_of(&self, server_key: &PublicKey) -> Option<SessionId> {
        self.state
            .borrow()
            .sessions
            .iter()
            .find(|session| session.server_key == *server_key)
            .map(|session| session.id)
    }

    /// The session with the server whose key is named, if there is one.
    pub(crate) fn session_named(&self, named: &NamedKey) -> Option<SessionId> {
        self.state
            .borrow()
            .sessions
            .iter()
            .find(|session| named.is(&session.server_key))
            .map(|session| session.id)
    }

    /// How many sessions there are.
    pub(crate) fn session_count(&self) -> usize {
        lock(&self.registry).sessions.len()
    }

    /// Adds a session. `start` gets the id and returns the handle of the
    /// session, its first summary, and whatever the caller needs back.
    ///
    /// # Errors
    ///
    /// [`ConnectError::TooManySessions`] and
    /// [`ConnectError::AlreadyConnected`]; `start` was not called then.
    pub(crate) fn register<T>(
        &self,
        server_key: &PublicKey,
        start: impl FnOnce(SessionId) -> (SessionHandle, SessionSummary, T),
    ) -> Result<(SessionId, T), ConnectError> {
        let mut registry = lock(&self.registry);
        if registry.sessions.len() >= crate::limits::MAX_SESSIONS {
            return Err(ConnectError::TooManySessions);
        }
        if let Some(id) = self.session_of(server_key) {
            return Err(ConnectError::AlreadyConnected(id));
        }
        registry.last_id = registry.last_id.wrapping_add(1);
        let id = SessionId(registry.last_id);
        let (handle, summary, rest) = start(id);
        registry.sessions.insert(id, handle);
        self.state
            .send_modify(|state| Arc::make_mut(state).sessions.push(summary));
        Ok((id, rest))
    }

    /// Removes a session that ended. The microphone is free again when it
    /// had it, and what was set for the session's members is forgotten.
    pub(crate) fn unregister(&self, id: SessionId) {
        let owner = {
            let mut registry = lock(&self.registry);
            registry.sessions.remove(&id);
            let mut microphone = lock(&self.microphone);
            microphone.left(id);
            microphone.owner()
        };
        self.state.send_modify(|state| {
            let state = Arc::make_mut(state);
            state.sessions.retain(|session| session.id != id);
            state.microphone = owner;
        });
        self.audio.forget_session(id);
        self.video.forget_session(id);
    }

    /// Whether the engine has this session.
    pub(crate) fn has_session(&self, id: SessionId) -> bool {
        lock(&self.registry).sessions.contains_key(&id)
    }

    /// The state of the engine as it changes: a session learns from it
    /// when the microphone moves.
    pub(crate) fn engine_state(&self) -> watch::Receiver<Arc<EngineState>> {
        self.state.subscribe()
    }

    /// The session that has the microphone.
    pub(crate) fn microphone_owner(&self) -> Option<SessionId> {
        self.state.borrow().microphone
    }

    fn publish_microphone(&self, owner: Option<SessionId>) {
        self.state.send_if_modified(|state| {
            if state.microphone == owner {
                return false;
            }
            Arc::make_mut(state).microphone = owner;
            true
        });
    }

    /// A session is in a voice room now: it takes the microphone, and a
    /// session on another server that was in a room leaves it.
    pub(crate) fn voice_joined(&self, id: SessionId) {
        let displaced = {
            let mut microphone = lock(&self.microphone);
            let displaced = microphone.joined(id);
            self.publish_microphone(microphone.owner());
            displaced
        };
        self.displace(displaced);
    }

    /// A session is in no voice room any more.
    pub(crate) fn voice_left(&self, id: SessionId) {
        let mut microphone = lock(&self.microphone);
        microphone.left(id);
        self.publish_microphone(microphone.owner());
    }

    /// Tells sessions that lost the microphone to leave their rooms. The
    /// telling waits for room in each session's command queue, so it runs
    /// as a task of its own.
    fn displace(&self, sessions: Vec<SessionId>) {
        for session in sessions {
            if let Some(handle) = self.handle(session) {
                self.runtime.spawn(async move {
                    handle.yield_voice().await;
                });
            }
        }
    }

    /// Brings the summary of a session up to date.
    pub(crate) fn update_summary(&self, id: SessionId, update: impl FnOnce(&mut SessionSummary)) {
        self.state.send_if_modified(|state| {
            let Some(index) = state.sessions.iter().position(|session| session.id == id) else {
                return false;
            };
            let mut summary = state.sessions[index].clone();
            update(&mut summary);
            if summary == state.sessions[index] {
                return false;
            }
            Arc::make_mut(state).sessions[index] = summary;
            true
        });
    }

    pub(crate) fn handle(&self, id: SessionId) -> Option<SessionHandle> {
        lock(&self.registry).sessions.get(&id).cloned()
    }
}

/// The client engine: it owns the sessions, mirrors each server's state,
/// sends requests and applies events. It has no user interface and needs
/// none: a window, a bot and a command-line tool drive it the same way.
///
/// Dropping the engine ends every session: each leaves its server (while
/// the runtime still runs) and its connection closes with `NORMAL`, and
/// what they shared and watched stops.
pub struct Engine {
    shared: Arc<Shared>,
}

impl core::fmt::Debug for Engine {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Engine")
            .field("sessions", &self.shared.session_count())
            .finish_non_exhaustive()
    }
}

impl Engine {
    /// An engine with the default configuration, on the tokio runtime this
    /// is called in.
    ///
    /// # Errors
    ///
    /// [`EngineError::NoRuntime`] outside a runtime.
    pub fn new(platform: Arc<dyn PlatformServices>, store: Store) -> Result<Self, EngineError> {
        Self::with_config(platform, store, EngineConfig::default())
    }

    /// An engine with its own configuration.
    ///
    /// # Errors
    ///
    /// [`EngineError::NoRuntime`] when the configuration names no runtime
    /// and this is called outside one.
    pub fn with_config(
        platform: Arc<dyn PlatformServices>,
        store: Store,
        config: EngineConfig,
    ) -> Result<Self, EngineError> {
        let runtime = match &config.runtime {
            Some(runtime) => runtime.clone(),
            None => Handle::try_current().map_err(|_| EngineError::NoRuntime)?,
        };
        // The audio starts from what the client database keeps. A row
        // that cannot be read is the defaults: audio is not worth failing
        // an engine for.
        let voice = store.voice_settings().unwrap_or_else(|error| {
            tracing::warn!(%error, "the audio settings could not be read");
            Default::default()
        });
        let audio = AudioService::new(&voice, platform.audio_host());
        // Making the host opens nothing: no device is touched before a
        // caller lists what can be shared or starts a share.
        let video = VideoService::new(platform.video_host());
        // The pictures on disk: limited to what the client database says.
        // The folder is read on the blocking pool; until then the cache
        // answers file by file.
        let disk = config.picture_cache.clone().map(|dir| {
            let limit = store.storage_settings().unwrap_or_else(|error| {
                tracing::warn!(%error, "the storage settings could not be read");
                Default::default()
            });
            let disk = Arc::new(DiskCache::in_folder(dir, mib(limit.picture_cache_mib)));
            let now = u64::try_from(platform.now().unix_millis() / 1000).unwrap_or(0);
            let opened = Arc::clone(&disk);
            drop(runtime.spawn_blocking(move || opened.open(now)));
            disk
        });
        Ok(Self {
            shared: Arc::new(Shared {
                platform,
                config,
                runtime,
                store: Arc::new(Mutex::new(store)),
                endpoints: Mutex::new([None, None]),
                registry: Mutex::new(Registry::default()),
                state: watch::Sender::new(Arc::default()),
                shutdown: watch::Sender::new(false),
                audio,
                microphone: Mutex::new(Microphone::default()),
                pictures: Arc::new(PictureStore::new(disk)),
                video,
                queries: QueryService::new(),
                diagnostics: watch::Sender::new(false),
            }),
        })
    }

    /// The audio of the engine: devices, settings, push-to-talk, the
    /// volumes of members and the input meter. There is one for all
    /// sessions; the session that has the microphone is the one it
    /// serves.
    ///
    /// The first call lists the audio devices of the platform. No device
    /// is opened before the user is in a voice room or the input meter is
    /// turned on.
    #[must_use]
    pub fn audio(&self) -> AudioControl {
        AudioControl::new(Arc::clone(&self.shared))
    }

    /// The video of the engine: what can be shared, sharing a screen, a
    /// window or a camera into the voice room a session is in, and
    /// watching the streams of the others there.
    ///
    /// Nothing is captured, encoded or decoded before a caller asks for
    /// it, and everything stops with its room, its session and the
    /// engine.
    #[must_use]
    pub fn video(&self) -> VideoControl {
        VideoControl::new(Arc::clone(&self.shared))
    }

    /// The server queries of the engine: how the saved parties are that it
    /// is not connected to, while the host says that somebody looks at
    /// them, and one-off queries for an address the user named.
    ///
    /// Nothing is sent before the host says that somebody looks
    /// ([`QueryControl::set_watching`]) or asks about an address
    /// ([`Lookups::ask`](crate::Lookups::ask)), and everything stops with
    /// the engine.
    #[must_use]
    pub fn queries(&self) -> QueryControl {
        QueryControl::new(Arc::clone(&self.shared))
    }

    /// The pictures the engine keeps on disk: how much there is, and the
    /// control that empties it. An engine that was given no folder for
    /// them ([`EngineConfig::picture_cache`]) keeps none, and the control
    /// says so.
    #[must_use]
    pub fn picture_cache(&self) -> CacheControl {
        CacheControl::new(Arc::clone(&self.shared))
    }

    /// The diagnostics of the engine that are for a diagnostics view
    /// alone: the connection of each session, what became of the audio of
    /// each track, what the jitter buffers did.
    ///
    /// Nothing of it is sampled before the host says that such a view is
    /// on show ([`DiagnosticsControl::set_on_show`]).
    #[must_use]
    pub fn diagnostics(&self) -> DiagnosticsControl {
        DiagnosticsControl::new(Arc::clone(&self.shared))
    }

    /// A reader of the engine's state: the list of sessions, and each
    /// session's state and changes.
    #[must_use]
    pub fn state(&self) -> StateReader {
        StateReader {
            engine: self.shared.state.subscribe(),
            shared: Arc::clone(&self.shared),
        }
    }

    /// Connects to a server and signs in.
    ///
    /// The server's key is checked before anything is sent to it
    /// (`docs/rust-rewrite/04-connection-security.md` section 4):
    ///
    /// - a key that matches the pin of the party, the key the caller
    ///   vouches for ([`ServerRef::with_server_key`]), or a key with the
    ///   hash a join code names ([`ServerRef::link`]) connects:
    ///   [`Connect::Connected`], and the whole key is the pin from then
    ///   on;
    /// - with no pin at all nothing is trusted silently: the result is
    ///   [`Connect::TrustNeeded`], and the caller shows the key's six words
    ///   and accepts or rejects;
    /// - any other key than the pinned one is
    ///   [`ConnectError::KeyChanged`]. There is no way to go on from it
    ///   here.
    ///
    /// # Errors
    ///
    /// A [`ConnectError`]. Nothing is left behind: no session, and no
    /// record in the client database.
    pub async fn connect(&self, server: ServerRef) -> Result<Connect, ConnectError> {
        crate::connect::connect(&self.shared, server).await
    }

    /// Sends a request on a session and waits for its typed result.
    ///
    /// # Errors
    ///
    /// A [`RequestError`]: what the server answered, or what went wrong on
    /// the way.
    pub async fn request<R: Request>(
        &self,
        session: SessionId,
        request: R,
    ) -> Result<R::Response, RequestError> {
        self.session(session)
            .ok_or(RequestError::NoSuchSession)?
            .request(request)
            .await
    }

    /// Runs a bulk request on a session and returns its page.
    ///
    /// # Errors
    ///
    /// As [`Engine::request`].
    pub async fn fetch<B: BulkRequest>(
        &self,
        session: SessionId,
        request: B,
    ) -> Result<B::Page, RequestError> {
        self.session(session)
            .ok_or(RequestError::NoSuchSession)?
            .fetch(request)
            .await
    }

    /// The handle of a session: requests with a reason, the voice
    /// helpers, its state.
    #[must_use]
    pub fn session(&self, id: SessionId) -> Option<SessionHandle> {
        self.shared.handle(id)
    }

    /// The ids of the sessions, in the order they were connected.
    #[must_use]
    pub fn sessions(&self) -> Vec<SessionId> {
        self.shared
            .state
            .borrow()
            .sessions
            .iter()
            .map(|session| session.id)
            .collect()
    }

    /// Asks a session to connect again now: it leaves `Disconnected`, or
    /// skips the wait of a reconnect. Returns whether there is such a
    /// session.
    pub async fn reconnect(&self, id: SessionId) -> bool {
        match self.shared.handle(id) {
            Some(session) => session.reconnect().await,
            None => false,
        }
    }

    /// Disconnects a session and removes it. A connected session leaves:
    /// it waits for the server to say that the session is over there, at
    /// most [`LEAVE_TIMEOUT`](crate::limits::LEAVE_TIMEOUT), and then the
    /// connection closes with `NORMAL`. When this returns, a server that
    /// answered has ended the session, so a sign-in that follows is not
    /// refused for it. Readers keep the last state, with
    /// [`ConnectionState::Disconnected`]. Returns whether there was such a
    /// session.
    pub async fn disconnect(&self, id: SessionId) -> bool {
        match self.shared.handle(id) {
            Some(session) => {
                session.close().await;
                true
            }
            None => false,
        }
    }

    /// Runs `work` on the client database the engine owns: the list of
    /// parties, the settings, the identity. It runs on the blocking pool,
    /// one call at a time. `None` when the runtime is shutting down.
    ///
    /// The engine writes a party's pin, its address and its last
    /// connection itself; a pin is replaced only here, by the deliberate
    /// [`Store::repin_party`].
    ///
    /// Three settings a caller changes here are followed at once. Echo
    /// cancellation and automatic gain of the row "Voice and audio": when
    /// `work` left either of them other than it found it, the engine
    /// brings the audio to what the row says now
    /// ([`AudioSettings`](crate::AudioSettings)). And the limit of the
    /// pictures kept on disk (`parties_store::StorageSettings`): when
    /// `work` changed it, the cache has the new limit, and has removed
    /// what is over it, by the time this returns.
    ///
    /// The list of parties is followed as well, by an engine that keeps
    /// pictures on disk: when `work` took a party off the list (the user
    /// left it), or gave it another server key, what the cache holds of
    /// the server whose key the list no longer pins is removed by the
    /// time this returns ([`crate::cache`]). A party whose key was
    /// trusted for one session only is not on record with a key: what
    /// was kept of it stays unreadable until the bound or the user
    /// removes it.
    pub async fn with_store<R: Send + 'static>(
        &self,
        work: impl FnOnce(&mut Store) -> R + Send + 'static,
    ) -> Option<R> {
        let shared = Arc::clone(&self.shared);
        self.shared
            .with_store(move |store, _| {
                let switches = |store: &Store| {
                    store
                        .voice_settings()
                        .ok()
                        .map(|voice| (voice.echo_cancellation, voice.automatic_gain))
                };
                let kept = |store: &Store| {
                    store
                        .storage_settings()
                        .ok()
                        .map(|storage| storage.picture_cache_mib)
                };
                // The server keys the list pins: only an engine that
                // keeps pictures on disk reads them.
                let disk = shared.pictures.disk.as_ref();
                let pinned = |store: &Store| -> Option<BTreeSet<PublicKey>> {
                    disk?;
                    let parties = store.parties().ok()?;
                    Some(
                        parties
                            .iter()
                            .filter_map(|party| party.pin.map(|pin| pin.key))
                            .collect(),
                    )
                };
                let before = (switches(store), kept(store));
                let pinned_before = pinned(store);
                let result = work(store);
                // Still holding the store, so that this and the engine's
                // own write of the row cannot cross. Only a change is
                // followed: the row may be behind what the engine was told
                // and has not written yet.
                if let Some((echo_cancellation, automatic_gain)) = switches(store)
                    && before.0 != Some((echo_cancellation, automatic_gain))
                {
                    shared.audio.follow_store(echo_cancellation, automatic_gain);
                }
                // Still holding the store as well, so that two changes of
                // the limit reach the cache in the order they were
                // written. Files are deleted here, on the blocking pool.
                if let Some(limit) = kept(store)
                    && before.1 != Some(limit)
                    && let Some(disk) = &shared.pictures.disk
                {
                    disk.set_limit(mib(limit));
                }
                // A server the list no longer pins: its files go, and the
                // keys of a session that is still there are given up.
                if let (Some(disk), Some(before), Some(after)) =
                    (disk, pinned_before, pinned(store))
                {
                    for key in before.difference(&after) {
                        disk.remove_server(&ServerFolder::of(key));
                    }
                }
                result
            })
            .await
    }

    /// Makes a file the user's profile picture
    /// (`docs/rust-rewrite/13-profiles-access-and-hardware-keys.md`
    /// section 3). The file comes cropped and encoded: 256 by 256 pixels,
    /// JPEG or PNG, at most 128 KiB. The engine checks exactly that, and
    /// decodes nothing.
    ///
    /// The picture is stored in the client database, and every session
    /// that is connected tells its server the new hash and sends the bytes
    /// when the server asks for them. A session that is not connected
    /// presents the picture when it next signs in.
    ///
    /// # Errors
    ///
    /// A [`PictureError`] for a file that is not a picture as above;
    /// nothing was stored or sent then. What each server answered is in
    /// the result.
    pub async fn set_picture(&self, bytes: Bytes) -> Result<PictureUpdate, PictureError> {
        let format = pictures::check_own(&bytes)?;
        let hash = PictureHash::of(&bytes);
        let stored = {
            let bytes = bytes.clone();
            self.shared
                .with_store(move |store, platform| {
                    store.set_profile_picture(&bytes, platform.now())
                })
                .await
        };
        // The store sniffs the type itself; the two must agree.
        let agreed = match stored {
            Some(Ok(info)) => {
                (info.picture_type == PictureType::Png) == (format == PictureFormat::Png)
            }
            Some(Err(_)) | None => false,
        };
        if !agreed {
            return Err(PictureError::Store);
        }
        self.shared.pictures.with(|cache| {
            cache.insert(
                hash,
                Picture {
                    format,
                    bytes: bytes.clone(),
                },
            );
        });
        let picture = OwnPicture {
            hash,
            format,
            bytes,
        };
        Ok(PictureUpdate {
            hash: Some(hash),
            sessions: self.tell_picture(Some(picture)).await,
        })
    }

    /// Goes back to having no profile picture: the client database drops
    /// it, and every connected session tells its server.
    ///
    /// # Errors
    ///
    /// [`PictureError::Store`] when the client database failed.
    pub async fn remove_picture(&self) -> Result<PictureUpdate, PictureError> {
        let removed = self
            .shared
            .with_store(|store, _| store.remove_profile_picture())
            .await;
        if !matches!(removed, Some(Ok(_))) {
            return Err(PictureError::Store);
        }
        Ok(PictureUpdate {
            hash: None,
            sessions: self.tell_picture(None).await,
        })
    }

    /// Tells the server of every connected session about the user's
    /// picture, one after the other.
    async fn tell_picture(
        &self,
        picture: Option<OwnPicture>,
    ) -> Vec<(SessionId, Result<(), PictureError>)> {
        let mut told = Vec::new();
        for id in self.sessions() {
            let Some(session) = self.shared.handle(id) else {
                continue;
            };
            if !session.state().connection.is_connected() {
                continue;
            }
            told.push((id, session.own_picture(picture.clone()).await));
        }
        told
    }

    /// How many profile pictures the engine holds in memory, and how many
    /// bytes they are. Both are bounded
    /// ([`MAX_CACHED_PICTURES`](crate::limits::MAX_CACHED_PICTURES),
    /// [`PICTURE_CACHE_BYTES`](crate::limits::PICTURE_CACHE_BYTES)).
    #[must_use]
    pub fn picture_cache_usage(&self) -> (usize, usize) {
        self.shared.pictures.usage()
    }

    /// How many attachments the engine holds in memory to be shown in
    /// place, and how many bytes they are. Both are bounded
    /// ([`MAX_CACHED_INLINE`](crate::limits::MAX_CACHED_INLINE),
    /// [`INLINE_CACHE_BYTES`](crate::limits::INLINE_CACHE_BYTES)).
    #[must_use]
    pub fn inline_cache_usage(&self) -> (usize, usize) {
        self.shared.pictures.inline.usage()
    }

    /// Gives the microphone to one session, or to none. Returns whether
    /// the session exists; the owner stays as it was when it does not.
    ///
    /// A session gets the microphone by itself when it joins a voice
    /// room, so most callers never call this. What it is for:
    ///
    /// - `None` puts the voice on hold: the session that had the
    ///   microphone stays in its room, sends nothing and plays nothing,
    ///   until the microphone is given back to it.
    /// - `Some` gives it to a session that is in no room yet, or back to
    ///   one on hold. The user is in one voice room at a time: any other
    ///   session that is in a room leaves it.
    pub fn set_microphone_owner(&self, owner: Option<SessionId>) -> bool {
        let displaced = {
            // The registry lock keeps a session from ending in between.
            let registry = lock(&self.shared.registry);
            if owner.is_some_and(|id| !registry.sessions.contains_key(&id)) {
                return false;
            }
            let mut microphone = lock(&self.shared.microphone);
            let displaced = microphone.claim(owner);
            self.shared.publish_microphone(microphone.owner());
            displaced
        };
        self.shared.displace(displaced);
        true
    }

    /// The session that has the microphone.
    #[must_use]
    pub fn microphone_owner(&self) -> Option<SessionId> {
        self.shared.microphone_owner()
    }
}

/// How long [`Engine::close`] waits for the sessions to end before it
/// goes on without them. Each connected session leaves its server first,
/// which takes at most [`LEAVE_TIMEOUT`](crate::limits::LEAVE_TIMEOUT);
/// they leave at the same time.
const CLOSE_TIMEOUT: Duration = Duration::from_secs(5);

impl Engine {
    /// Stops the engine and waits until it has stopped: every session ends,
    /// as when the engine is dropped, and then the write-ahead log of the
    /// client database is merged into its file.
    ///
    /// Dropping the engine only tells the sessions to end. The database
    /// stays open for as long as anything of the engine is held (a
    /// [`StateReader`], the audio or video controls), and a process that
    /// ends then leaves the last writes in the log beside the file. A
    /// host that is about to end calls this first: afterwards the file
    /// alone is the whole database.
    ///
    /// Sessions that have not ended after [`CLOSE_TIMEOUT`] are not waited
    /// for: what they write later stays in the log, which the next start
    /// reads.
    pub async fn close(&self) {
        self.shared.shutdown.send_replace(true);
        self.shared.audio.shutdown();
        let mut state = self.shared.state.subscribe();
        let ended = tokio::time::timeout(
            CLOSE_TIMEOUT,
            state.wait_for(|state| state.sessions.is_empty()),
        )
        .await
        .is_ok();
        if !ended {
            tracing::warn!("sessions were still ending when the engine closed");
        }
        // `None`: the runtime is ending, and the log stays for the next
        // start.
        if let Some(Err(error)) = self.shared.with_store(|store, _| store.checkpoint()).await {
            tracing::warn!(%error, "the client database could not be merged");
        }
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.shared.shutdown.send_replace(true);
        // The devices close and the audio worker stops.
        self.shared.audio.shutdown();
    }
}

/// Reads the state of an engine: what is the same for the window, a bot
/// and a test.
#[derive(Clone)]
pub struct StateReader {
    engine: watch::Receiver<Arc<EngineState>>,
    shared: Arc<Shared>,
}

impl core::fmt::Debug for StateReader {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("StateReader").finish_non_exhaustive()
    }
}

impl StateReader {
    /// The list of sessions and the owner of the microphone, right now.
    #[must_use]
    pub fn engine(&self) -> Arc<EngineState> {
        Arc::clone(&self.engine.borrow())
    }

    /// Waits for a state of the engine newer than the last one this reader
    /// returned from here.
    pub async fn engine_changed(&mut self) -> Arc<EngineState> {
        // The reader itself keeps the sender alive, so this cannot fail;
        // if it did, the state it has is the last there will be.
        let _ = self.engine.changed().await;
        Arc::clone(&self.engine.borrow_and_update())
    }

    /// Waits until the state of the engine satisfies `wanted` and returns
    /// it.
    pub async fn wait_for(
        &mut self,
        mut wanted: impl FnMut(&EngineState) -> bool,
    ) -> Arc<EngineState> {
        loop {
            {
                let state = self.engine.borrow_and_update();
                if wanted(&state) {
                    return Arc::clone(&state);
                }
            }
            if self.engine.changed().await.is_err() {
                return Arc::clone(&self.engine.borrow());
            }
        }
    }

    /// The reader of one session: its snapshots and its changes.
    #[must_use]
    pub fn session(&self, id: SessionId) -> Option<SessionReader> {
        self.shared.handle(id).map(|session| session.reader())
    }
}
