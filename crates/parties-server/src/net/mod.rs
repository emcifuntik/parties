//! The network part: sockets, connections, media forwarding and file
//! transfers around the [`World`] (`docs/rust-rewrite/06-server-design.md`
//! sections 2 to 7).
//!
//! # Tasks
//!
//! - **The world** runs on a thread of its own, with a current-thread
//!   runtime: it is the only owner of the [`World`] and of the connection
//!   that writes to SQLite. Connection
//!   tasks talk to it over one bounded queue ([`limits::WORLD_QUEUE`]) and get
//!   answers back on one-shot channels. It turns every [`Outcome`] into
//!   frames, written once and shared by every recipient's outbox
//!   ([`outbox`]), and publishes the routing snapshot and what `HelloAck`
//!   says for the other tasks to read without asking it. It
//!   sleeps until [`World::next_deadline`], at most
//!   [`limits::MAX_WORLD_SLEEP`]: the one timer of the world.
//! - **The search thread** runs what the world only begins and answers: the
//!   search over the text of messages, on a read-only connection of its
//!   own, one search at a time and each for [`limits::SEARCH_TIME`] at most.
//! - **An accept loop** per listening address decides on every attempt before
//!   any state exists ([`admission`]).
//! - **A connection task** per connection runs the transport handshake, with
//!   the world as its admission policy, then the session: a writer that drains
//!   the outbox to the control stream, a reader that charges requests to their
//!   rate class and hands them to the world, the datagram path (voice and
//!   keyframe requests), the bidirectional streams (bulk and transfers) and
//!   the video frame streams.
//! - **A media task** sends the keyframe requests that were put off and
//!   samples the path toward each viewer.
//!
//! No lock is held across an `await`. The world never waits for a
//! connection: it pushes into bounded outboxes, and an outbox over its bound
//! closes its session.

pub mod admission;
mod connection;
pub mod files;
pub mod limits;
pub mod media;
pub mod metrics;
pub mod outbox;
pub mod police;
pub mod query;
pub mod rate;
mod search;
pub mod video;
mod world_task;

use core::net::{IpAddr, SocketAddr};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError, RwLock};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use parties_identity::{PublicKey, SigningKey};
use parties_perm::Timestamp;
use parties_proto::bytes::BytesMut;
use parties_proto::ids::{AttachmentId, SessionId, TrackId};
use parties_proto::media::datagram::{KeyframeReason, KeyframeRequest};
use parties_proto::query::QueryInfo;
use parties_proto::v2::QueryVisibility;
use parties_transport::handshake::server::ServerInfo;
use parties_transport::{
    CongestionControl, EndpointError, QueryInbox, QueryStatsHandle, ServerConfig, ServerEndpoint,
    ServerIdentity, TransportProfile,
};
use thiserror::Error;
use tokio::sync::{Notify, Semaphore, mpsc, oneshot};
use tokio::task::JoinHandle;

use crate::World;
use crate::local::LocalAccess;
use crate::outcome::Outcome;
use crate::storage::StorageError;

use self::admission::{AddressKey, AddressTable, Attempt};
use self::files::FileStore;
use self::limits::{MEDIA_TICK, NetLimits, PATH_SAMPLE_INTERVAL, WORLD_QUEUE};
use self::media::MediaTable;
use self::police::{ArrivalClock, VideoClock};
use self::query::QueryResponder;
use self::search::SearchDesk;
use self::video::{Action, ForwardingCore, PathSampler};
use self::world_task::Command;

/// How the network part is set up.
#[derive(Clone, Debug)]
pub struct NetConfig {
    /// The addresses to listen on. Port 0 picks one.
    pub listen: Vec<SocketAddr>,
    /// The transport's configuration.
    pub transport: ServerConfig,
    /// The bounds that may be changed.
    pub limits: NetLimits,
    /// Where attachments are kept (`files/` of the data directory).
    pub files_dir: PathBuf,
    /// Where uploads under way are kept (`tmp/` of the data directory), on
    /// the same volume as `files_dir`.
    pub uploads_dir: PathBuf,
    /// The file that holds the join code of a server without an owner,
    /// removed once the server has an owner.
    pub owner_code_file: Option<PathBuf>,
}

/// The transport configuration this network part is built for: the stream
/// limits of what the connection task serves
/// ([`limits::MAX_BIDI_STREAMS_PER_CONNECTION`],
/// [`limits::MAX_UNI_STREAMS_PER_CONNECTION`]) and the congestion
/// controller the host chose for what the server sends. The controller
/// matters most for video toward viewers. [`CongestionControl::Media`]
/// comes with the loss detection measured with it
/// ([`TransportProfile::media`]); the others with RFC 9002's.
#[must_use]
pub fn server_transport(congestion: CongestionControl) -> ServerConfig {
    let mut profile = if congestion == CongestionControl::Media {
        TransportProfile::media()
    } else {
        TransportProfile {
            congestion_control: congestion,
            ..TransportProfile::default()
        }
    };
    profile.max_uni_streams = limits::MAX_UNI_STREAMS_PER_CONNECTION;
    ServerConfig {
        profile,
        max_bidi_streams: limits::MAX_BIDI_STREAMS_PER_CONNECTION,
        ..ServerConfig::default()
    }
}

/// Why the network part could not start.
#[derive(Debug, Error)]
pub enum NetError {
    /// No address to listen on.
    #[error("no address to listen on")]
    NoAddress,
    /// A socket could not be bound.
    #[error("cannot listen on {address}: {source}")]
    Bind {
        /// The address.
        address: SocketAddr,
        /// Why.
        source: EndpointError,
    },
    /// The server's identity key could not become a certificate.
    #[error("the server's certificate cannot be made: {0}")]
    Certificate(String),
    /// What `HelloAck` would say is too long.
    #[error("the server name and join requirements do not fit a handshake frame")]
    ServerInfo,
    /// The file store could not be prepared.
    #[error("the file store cannot be prepared: {0}")]
    Files(#[from] std::io::Error),
    /// The database file could not be opened for searches.
    #[error("the database cannot be opened for searches: {0}")]
    Search(#[from] StorageError),
    /// The world's thread could not be started, or it failed.
    #[error("the world's thread failed")]
    WorldThread,
}

/// Bytes in and out, for the statistics page. Egress is what the transport
/// counts as sent (UDP payloads, overhead included), added by the media
/// task once per [`PATH_SAMPLE_INTERVAL`] for every session. The transport
/// counts nothing received, so ingress is what the network part reads:
/// frames, datagrams, video and file bytes, without the transport's own
/// overhead.
#[derive(Debug, Default)]
pub(crate) struct Traffic {
    pub ingress: AtomicU64,
    pub egress: AtomicU64,
}

impl Traffic {
    pub fn add_in(&self, bytes: usize) {
        self.ingress
            .fetch_add(u64::try_from(bytes).unwrap_or(u64::MAX), Ordering::Relaxed);
    }
}

/// Counters of what the network part did, dropped or refused, for tests,
/// logs and the metrics ([`metrics`]).
#[derive(Debug, Default)]
pub(crate) struct Counters {
    /// Audio datagrams of a track that is not routed from this session.
    pub audio_dropped_unrouted: AtomicU64,
    /// Audio datagrams over the track's packet rate.
    pub audio_dropped_rate: AtomicU64,
    /// Datagrams that do not decode, or of a type the server does not
    /// forward.
    pub audio_dropped_malformed: AtomicU64,
    pub audio_forwarded: AtomicU64,
    /// Frame streams refused or dropped on the way in, for any reason but
    /// a role limit.
    pub video_rejected: AtomicU64,
    pub video_forwarded: AtomicU64,
    /// Frames refused for a role limit, by limit.
    pub video_limited: [AtomicU64; video::LIMIT_REASONS],
    /// `FramesRefused` events handed to the world for a publisher.
    pub video_refusal_events: AtomicU64,
    pub transfers_started: AtomicU64,
    pub transfers_refused: AtomicU64,
    pub rate_limited: AtomicU64,
    pub outbox_overflows: AtomicU64,
    /// Connection attempts refused before any state, by reason.
    pub admission_refused: [AtomicU64; admission::REFUSE_REASONS],
    pub admission_retried: AtomicU64,
    pub admission_accepted: AtomicU64,
    /// Logins the join policy would have made a member of, from an address
    /// that had made its members of the day.
    pub newcomers_refused: AtomicU64,
    /// Handshakes that ended in a session.
    pub sessions_admitted: AtomicU64,
    /// Handshakes that ended in a failed authentication.
    pub auth_failed: AtomicU64,
    /// Handshakes that ended otherwise: a deadline, a client that left.
    pub handshakes_abandoned: AtomicU64,
    /// Logins that presented the local token of this run from a loopback
    /// address and got a local session.
    pub local_admitted: AtomicU64,
    /// Logins that presented a local token and were refused, whatever was
    /// wrong.
    pub local_refused: AtomicU64,
    pub query_answered: AtomicU64,
    pub query_malformed: AtomicU64,
    pub query_off: AtomicU64,
    pub query_rate_limited: AtomicU64,
    pub query_send_failed: AtomicU64,
    pub storage_errors: AtomicU64,
}

impl Counters {
    pub fn add(counter: &AtomicU64) {
        counter.fetch_add(1, Ordering::Relaxed);
    }

    pub fn audio_dropped(&self) -> u64 {
        self.audio_dropped_unrouted.load(Ordering::Relaxed)
            + self.audio_dropped_rate.load(Ordering::Relaxed)
            + self.audio_dropped_malformed.load(Ordering::Relaxed)
    }
}

/// The video forwarding state, behind one lock.
#[derive(Debug, Default)]
pub(crate) struct VideoHub {
    pub core: ForwardingCore,
    pub samplers: HashMap<SessionId, PathSampler>,
    /// The role limits of each video track that sent a frame; forgotten
    /// with the track's route.
    pub policers: HashMap<TrackId, police::VideoPolicer>,
    /// The refused frames no `FramesRefused` event has told yet: one entry
    /// per track that had a frame refused, forgotten with the track's
    /// route.
    pub reports: police::RefusalReports,
}

/// What every task of the network part shares.
#[derive(Debug)]
pub(crate) struct Shared {
    pub limits: NetLimits,
    epoch: Instant,
    /// What the role limits on video are measured in.
    pub video_clock: Arc<dyn VideoClock>,
    pub world: mpsc::Sender<Command>,
    pub ended: mpsc::UnboundedSender<SessionId>,
    table: Mutex<AddressTable>,
    info: RwLock<Arc<ServerInfo>>,
    media: RwLock<Arc<MediaTable>>,
    video: Mutex<VideoHub>,
    pub files: FileStore,
    pub transfers: Arc<Semaphore>,
    uploads: Mutex<HashMap<AttachmentId, Arc<Notify>>>,
    pub traffic: Traffic,
    pub counters: Counters,
    pub requests: metrics::RequestCounters,
    pub world_timing: metrics::WorldTiming,
    pub send_buffer: usize,
    pub owner_code_file: Option<PathBuf>,
    /// What recognises the local token of this run; `None` until the host
    /// has written the token's file ([`Server::set_local_access`]), and
    /// for a server that offers no local access.
    local: RwLock<Option<Arc<LocalAccess>>>,
    query_facts: RwLock<Arc<QueryFacts>>,
    query_responder: Mutex<QueryResponder>,
    /// Global transfer slots held per source address (per /64 for IPv6).
    transfer_holders: Mutex<HashMap<AddressKey, usize>>,
}

/// What the server query says before the operator's setting is applied,
/// and that setting: the world's task publishes it when it changes.
pub(crate) type QueryFacts = (QueryInfo, QueryVisibility);

/// A global transfer slot of one address, given back when dropped.
pub(crate) struct TransferSlot {
    shared: Arc<Shared>,
    address: AddressKey,
    _permit: tokio::sync::OwnedSemaphorePermit,
}

impl Drop for TransferSlot {
    fn drop(&mut self) {
        let mut holders = lock(&self.shared.transfer_holders);
        if let Some(held) = holders.get_mut(&self.address) {
            *held = held.saturating_sub(1);
            if *held == 0 {
                holders.remove(&self.address);
            }
        }
    }
}

/// An upload a stream carries ([`Shared::start_upload`]): while it lives,
/// no other stream carries the upload. Dropping it frees the upload, also
/// when the task of the stream is aborted because its connection ended:
/// otherwise the member could never resume it.
pub(crate) struct CarriedUpload {
    shared: Arc<Shared>,
    attachment: AttachmentId,
    /// Told when the world dropped the record of the upload.
    pub cancel: Arc<Notify>,
}

impl Drop for CarriedUpload {
    fn drop(&mut self) {
        lock(&self.shared.uploads).remove(&self.attachment);
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    // Every critical section here finishes its change before it returns,
    // so a panic elsewhere leaves consistent state behind.
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn read<T: Clone>(lock: &RwLock<T>) -> T {
    lock.read().unwrap_or_else(PoisonError::into_inner).clone()
}

fn write<T>(lock: &RwLock<T>, value: T) {
    *lock.write().unwrap_or_else(PoisonError::into_inner) = value;
}

/// The wall clock as the world takes it: milliseconds since the Unix epoch.
#[must_use]
pub fn wall_clock() -> Timestamp {
    let ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_millis());
    Timestamp(u64::try_from(ms).unwrap_or(u64::MAX))
}

impl Shared {
    /// Microseconds of the monotonic clock of the network part.
    pub fn now_us(&self) -> i64 {
        i64::try_from(self.epoch.elapsed().as_micros()).unwrap_or(i64::MAX)
    }

    pub fn table(&self) -> std::sync::MutexGuard<'_, AddressTable> {
        lock(&self.table)
    }

    pub fn info(&self) -> Arc<ServerInfo> {
        read(&self.info)
    }

    pub fn set_info(&self, info: Arc<ServerInfo>) {
        write(&self.info, info);
    }

    pub fn media(&self) -> Arc<MediaTable> {
        read(&self.media)
    }

    pub fn set_media(&self, table: Arc<MediaTable>) {
        write(&self.media, table);
    }

    pub fn video(&self) -> std::sync::MutexGuard<'_, VideoHub> {
        lock(&self.video)
    }

    pub fn local(&self) -> Option<Arc<LocalAccess>> {
        read(&self.local)
    }

    pub fn query_facts(&self) -> Arc<QueryFacts> {
        read(&self.query_facts)
    }

    pub fn set_query_facts(&self, facts: Arc<QueryFacts>) {
        write(&self.query_facts, facts);
    }

    pub fn query_responder(&self) -> std::sync::MutexGuard<'_, QueryResponder> {
        lock(&self.query_responder)
    }

    /// One of the server's transfer slots for a stream from `address`:
    /// `None` when every slot is taken, or when that address holds its
    /// share ([`limits::MAX_TRANSFERS_PER_ADDRESS`]) already.
    pub fn transfer_slot(self: &Arc<Self>, address: IpAddr) -> Option<TransferSlot> {
        let key = AddressKey::of(address);
        let mut holders = lock(&self.transfer_holders);
        let held = holders.get(&key).copied().unwrap_or(0);
        if held >= self.limits.max_transfers_per_address {
            return None;
        }
        let permit = Arc::clone(&self.transfers).try_acquire_owned().ok()?;
        holders.insert(key, held + 1);
        Some(TransferSlot {
            shared: Arc::clone(self),
            address: key,
            _permit: permit,
        })
    }

    /// Registers an upload a stream carries; `None` when another stream
    /// carries it already. The upload is carried until the returned value
    /// is dropped.
    pub fn start_upload(self: &Arc<Self>, attachment: AttachmentId) -> Option<CarriedUpload> {
        let mut uploads = lock(&self.uploads);
        if uploads.contains_key(&attachment) {
            return None;
        }
        let cancel = Arc::new(Notify::new());
        uploads.insert(attachment, Arc::clone(&cancel));
        Some(CarriedUpload {
            shared: Arc::clone(self),
            attachment,
            cancel,
        })
    }

    /// The world dropped the record of an upload: the stream that carries
    /// it stops.
    pub fn cancel_upload(&self, attachment: AttachmentId) {
        if let Some(cancel) = lock(&self.uploads).get(&attachment) {
            cancel.notify_one();
        }
    }

    /// Hands the reports of refused frames to the world, which tells each
    /// publisher with a `FramesRefused` event through its outbox. A report
    /// the world's queue has no room for waits for the next tick: this
    /// never waits for the world.
    pub fn report_refusals(&self, reports: &[police::RefusalReport]) {
        for report in reports {
            let command = Command::FramesRefused { report: *report };
            if self.world.try_send(command).is_ok() {
                Counters::add(&self.counters.video_refusal_events);
            } else {
                self.video().reports.put_back(report);
            }
        }
    }

    /// Carries out the keyframe requests among `actions`; the other actions
    /// concern a frame being forwarded and are the caller's.
    pub fn request_keyframes(&self, table: &MediaTable, actions: &[Action]) {
        for action in actions {
            if let Action::RequestKeyframe { publisher, track } = *action {
                self.request_keyframe(table, publisher, track, KeyframeReason::BACKLOG_RECOVERY);
            }
        }
    }

    pub fn request_keyframe(
        &self,
        table: &MediaTable,
        publisher: SessionId,
        track: TrackId,
        reason: KeyframeReason,
    ) {
        let Some(peer) = table.peers.get(&publisher) else {
            return;
        };
        let request = KeyframeRequest { track, reason };
        let mut datagram = BytesMut::with_capacity(request.encoded_len());
        request.encode(&mut datagram);
        // A request the backlog gate drops is sent again by the next loss
        // the viewer reports.
        let _ = peer
            .datagrams
            .send(&peer.connection, datagram.freeze(), false, self.now_us());
    }
}

/// What the network part holds right now, for tests and diagnostics: every
/// value is under a named bound.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Probe {
    /// Connections that have not authenticated.
    pub unauthenticated: u32,
    /// Addresses the admission table remembers.
    pub addresses: usize,
    /// Connection attempts that were asked to prove their address first.
    pub retried: u64,
    /// Sessions the media table knows.
    pub peers: usize,
    /// Transfer streams open.
    pub transfers: usize,
    /// Audio datagrams forwarded (per recipient).
    pub audio_forwarded: u64,
    /// Audio datagrams dropped: not routed, over the rate, malformed.
    pub audio_dropped: u64,
    /// Video frames forwarded (per viewer).
    pub video_forwarded: u64,
    /// Video frame streams refused or dropped on the way in.
    pub video_rejected: u64,
    /// Transfer streams refused.
    pub transfers_refused: u64,
    /// Requests answered `RATE_LIMITED`.
    pub rate_limited: u64,
    /// Sessions closed because their outbox overflowed.
    pub outbox_overflows: u64,
    /// Video frames refused for a role limit, by [`video::LimitReason::index`].
    pub video_limited: [u64; video::LIMIT_REASONS],
    /// `FramesRefused` events handed to the world for a publisher.
    pub video_refusal_events: u64,
    /// Server queries answered.
    pub queries_answered: u64,
    /// Server queries not answered: malformed, switched off, over a rate,
    /// not sent.
    pub queries_refused: u64,
    /// Server queries the transport dropped because its queue was full.
    pub queries_dropped: u64,
}

/// The running network part. See the [module documentation](self).
#[derive(Debug)]
pub struct Server {
    shared: Arc<Shared>,
    endpoints: Vec<Arc<ServerEndpoint>>,
    accept_tasks: Vec<JoinHandle<()>>,
    query_tasks: Vec<JoinHandle<()>>,
    query_stats: Vec<QueryStatsHandle>,
    media_task: JoinHandle<()>,
    world_done: Option<oneshot::Receiver<World>>,
    world_thread: Option<std::thread::JoinHandle<()>>,
    public_key: PublicKey,
}

impl Server {
    /// Starts serving `world` on the addresses of `config`, with `key` as
    /// the server's identity. Must be called inside a Tokio runtime with
    /// time and I/O enabled; the world gets a thread of its own.
    ///
    /// # Errors
    ///
    /// A [`NetError`]; nothing is left running then.
    pub fn start(world: World, key: Arc<SigningKey>, config: NetConfig) -> Result<Self, NetError> {
        Self::start_with_video_clock(world, key, config, Arc::new(ArrivalClock))
    }

    /// [`Server::start`], measuring the frame rate and the bitrate of
    /// video tracks against the role limits in the time of `video_clock`
    /// ([`police`]) instead of when the frames arrive.
    ///
    /// # Errors
    ///
    /// A [`NetError`]; nothing is left running then.
    pub fn start_with_video_clock(
        mut world: World,
        key: Arc<SigningKey>,
        config: NetConfig,
        video_clock: Arc<dyn VideoClock>,
    ) -> Result<Self, NetError> {
        if config.listen.is_empty() {
            return Err(NetError::NoAddress);
        }
        let hello = world.hello_info();
        let info =
            ServerInfo::new(hello.server_name, hello.join).map_err(|_| NetError::ServerInfo)?;
        let files = FileStore::open(&config.files_dir, &config.uploads_dir)?;
        let searches = SearchDesk::start(world.searcher()?).map_err(|_| NetError::WorldThread)?;

        // The unspecified IPv6 address first: where the system makes it a
        // dual-stack socket (Linux by default), it takes the IPv4 port too,
        // and the unspecified IPv4 address of the same port is then served
        // already.
        let mut listen = config.listen.clone();
        listen.sort_by_key(|address| !(address.is_ipv6() && address.ip().is_unspecified()));
        let mut endpoints: Vec<Arc<ServerEndpoint>> = Vec::new();
        let mut inboxes = Vec::new();
        for address in listen {
            let identity = ServerIdentity::self_signed(Arc::clone(&key))
                .map_err(|error| NetError::Certificate(error.to_string()))?;
            match ServerEndpoint::bind_with_queries(address, identity, config.transport.clone()) {
                Ok((endpoint, inbox)) => {
                    endpoints.push(Arc::new(endpoint));
                    inboxes.push(inbox);
                }
                Err(source) => {
                    let covered = address.is_ipv4()
                        && address.ip().is_unspecified()
                        && address.port() != 0
                        && endpoints.iter().any(|bound| {
                            bound.local_addr().is_ok_and(|bound| {
                                bound.is_ipv6()
                                    && bound.ip().is_unspecified()
                                    && bound.port() == address.port()
                            })
                        });
                    if covered {
                        tracing::info!(%address, "served by the dual-stack IPv6 socket");
                        continue;
                    }
                    return Err(NetError::Bind { address, source });
                }
            }
        }

        // The port a join code names when the host configured a public
        // address without one: the port the server was given, which a
        // listen address with port 0 only learns here.
        if let Some(port) = endpoints
            .iter()
            .find_map(|endpoint| endpoint.local_addr().ok())
            .map(|address| address.port())
        {
            world.listening_on(port);
        }

        let (world_tx, world_rx) = mpsc::channel(WORLD_QUEUE);
        let (ended_tx, ended_rx) = mpsc::unbounded_channel();
        let shared = Arc::new(Shared {
            epoch: Instant::now(),
            video_clock,
            world: world_tx,
            ended: ended_tx,
            table: Mutex::new(AddressTable::new(config.limits.clone())),
            info: RwLock::new(Arc::new(info)),
            media: RwLock::new(Arc::new(MediaTable::new(world.routing()))),
            video: Mutex::new(VideoHub::default()),
            files,
            transfers: Arc::new(Semaphore::new(config.limits.max_transfers)),
            uploads: Mutex::new(HashMap::new()),
            traffic: Traffic::default(),
            counters: Counters::default(),
            requests: metrics::RequestCounters::default(),
            world_timing: metrics::WorldTiming::default(),
            send_buffer: config.transport.profile.datagram_send_buffer,
            owner_code_file: config.owner_code_file.clone(),
            local: RwLock::new(None),
            query_facts: RwLock::new(Arc::new(world.query_facts())),
            query_responder: Mutex::new(QueryResponder::new()),
            transfer_holders: Mutex::new(HashMap::new()),
            limits: config.limits,
        });

        let (done_tx, done_rx) = oneshot::channel();
        let thread_shared = Arc::clone(&shared);
        let world_thread = std::thread::Builder::new()
            .name("parties-world".to_owned())
            .spawn(move || {
                let runtime = match tokio::runtime::Builder::new_current_thread()
                    .enable_time()
                    .build()
                {
                    Ok(runtime) => runtime,
                    Err(error) => {
                        tracing::error!(%error, "the world's runtime cannot start");
                        return;
                    }
                };
                let world = runtime.block_on(world_task::run(
                    world,
                    world_rx,
                    ended_rx,
                    searches,
                    thread_shared,
                ));
                let _ = done_tx.send(world);
            })
            .map_err(|_| NetError::WorldThread)?;

        let accept_tasks = endpoints
            .iter()
            .map(|endpoint| tokio::spawn(accept_loop(Arc::clone(endpoint), Arc::clone(&shared))))
            .collect();
        let query_stats = inboxes.iter().map(QueryInbox::stats_handle).collect();
        let query_tasks = inboxes
            .into_iter()
            .map(|inbox| tokio::spawn(query::serve(inbox, Arc::clone(&shared), Arc::clone(&key))))
            .collect();
        let media_task = tokio::spawn(media_loop(Arc::clone(&shared)));
        Ok(Self {
            public_key: key.public_key(),
            shared,
            endpoints,
            accept_tasks,
            query_tasks,
            query_stats,
            media_task,
            world_done: Some(done_rx),
            world_thread: Some(world_thread),
        })
    }

    /// The addresses the server listens on.
    #[must_use]
    pub fn local_addrs(&self) -> Vec<SocketAddr> {
        self.endpoints
            .iter()
            .filter_map(|endpoint| endpoint.local_addr().ok())
            .collect()
    }

    /// The server's identity key.
    #[must_use]
    pub const fn public_key(&self) -> &PublicKey {
        &self.public_key
    }

    /// Says which local token this run accepts
    /// (`docs/rust-rewrite/07-server-management.md` section 7,
    /// [`crate::local`]), or with `None` that it accepts none.
    ///
    /// A server starts without one. The host calls this once the token is
    /// in a file only the server's account can read, and not before: a
    /// token nobody was given need not be accepted. It is kept in memory
    /// only, so every start begins without one again.
    pub fn set_local_access(&self, access: Option<LocalAccess>) {
        write(&self.shared.local, access.map(Arc::new));
    }

    /// Whether this run accepts a local token.
    #[must_use]
    pub fn has_local_access(&self) -> bool {
        self.shared.local().is_some()
    }

    /// What the network part holds right now.
    #[must_use]
    pub fn probe(&self) -> Probe {
        let shared = &self.shared;
        let table = shared.table();
        let counters = &shared.counters;
        Probe {
            unauthenticated: table.unauthenticated(),
            addresses: table.len(),
            retried: counters.admission_retried.load(Ordering::Relaxed),
            peers: shared.media().peers.len(),
            transfers: shared
                .limits
                .max_transfers
                .saturating_sub(shared.transfers.available_permits()),
            audio_forwarded: counters.audio_forwarded.load(Ordering::Relaxed),
            audio_dropped: counters.audio_dropped(),
            video_forwarded: counters.video_forwarded.load(Ordering::Relaxed),
            video_rejected: counters.video_rejected.load(Ordering::Relaxed),
            transfers_refused: counters.transfers_refused.load(Ordering::Relaxed),
            rate_limited: counters.rate_limited.load(Ordering::Relaxed),
            outbox_overflows: counters.outbox_overflows.load(Ordering::Relaxed),
            video_limited: core::array::from_fn(|reason| {
                counters.video_limited[reason].load(Ordering::Relaxed)
            }),
            video_refusal_events: counters.video_refusal_events.load(Ordering::Relaxed),
            queries_answered: counters.query_answered.load(Ordering::Relaxed),
            queries_refused: counters.query_malformed.load(Ordering::Relaxed)
                + counters.query_off.load(Ordering::Relaxed)
                + counters.query_rate_limited.load(Ordering::Relaxed)
                + counters.query_send_failed.load(Ordering::Relaxed),
            queries_dropped: self
                .query_stats
                .iter()
                .map(|handle| {
                    let stats = handle.stats();
                    stats.queue_full + stats.oversized
                })
                .sum(),
        }
    }

    /// The metrics in the text format of Prometheus
    /// (`docs/rust-rewrite/06-server-design.md` section 9). They hold no
    /// name, no address, no key and no text of anyone.
    #[must_use]
    pub fn metrics_text(&self) -> String {
        let queries = self.query_stats.iter().fold(
            parties_transport::QueryStats::default(),
            |sum, handle| {
                let stats = handle.stats();
                parties_transport::QueryStats {
                    queued: sum.queued + stats.queued,
                    queue_full: sum.queue_full + stats.queue_full,
                    oversized: sum.oversized + stats.oversized,
                    replied: sum.replied + stats.replied,
                    reply_failed: sum.reply_failed + stats.reply_failed,
                }
            },
        );
        let gauges = metrics::Gauges {
            connections: self
                .endpoints
                .iter()
                .map(|endpoint| endpoint.open_connections())
                .sum(),
            unauthenticated: self.shared.table().unauthenticated(),
            sessions: self.shared.query_facts().0.users,
            transfers: self
                .shared
                .limits
                .max_transfers
                .saturating_sub(self.shared.transfers.available_permits()),
            world_queue: WORLD_QUEUE.saturating_sub(self.shared.world.capacity()),
            world_queue_capacity: WORLD_QUEUE,
        };
        metrics::render(&self.shared, &gauges, &queries)
    }

    /// Asks the world to carry out a host action (a kick from the console,
    /// a new join code for the owner) on its own thread. `act` gets the world and
    /// the time; its outcome is carried out like any other.
    ///
    /// # Errors
    ///
    /// [`NetError::WorldThread`] when the world is gone.
    pub async fn with_world<R: Send + 'static>(
        &self,
        act: impl FnOnce(&mut World, Timestamp) -> (R, Outcome) + Send + 'static,
    ) -> Result<R, NetError> {
        let (reply, answer) = oneshot::channel();
        let act = Box::new(move |world: &mut World, now: Timestamp| {
            let (result, outcome) = act(world, now);
            let _ = reply.send(result);
            outcome
        });
        self.shared
            .world
            .send(Command::Host { act })
            .await
            .map_err(|_| NetError::WorldThread)?;
        answer.await.map_err(|_| NetError::WorldThread)
    }

    /// Closes every session with `SERVER_SHUTDOWN` after what was queued
    /// for it, waits for the connections to go (at most a little longer
    /// than [`limits::CLOSE_LINGER`]), stops listening and hands the world
    /// back, its database committed.
    ///
    /// # Errors
    ///
    /// [`NetError::WorldThread`] when the world's thread failed.
    pub async fn shutdown(mut self) -> Result<World, NetError> {
        for task in self.accept_tasks.iter().chain(&self.query_tasks) {
            task.abort();
        }
        let (reply, closed) = oneshot::channel();
        if self
            .shared
            .world
            .send(Command::Shutdown { reply })
            .await
            .is_ok()
        {
            let _ = closed.await;
        }
        let deadline = tokio::time::Instant::now()
            + limits::CLOSE_LINGER
            + core::time::Duration::from_millis(500);
        while self
            .endpoints
            .iter()
            .any(|endpoint| endpoint.open_connections() > 0)
            && tokio::time::Instant::now() < deadline
        {
            tokio::time::sleep(core::time::Duration::from_millis(20)).await;
        }
        for endpoint in &self.endpoints {
            endpoint.close(parties_proto::codes::CloseCode::ServerShutdown);
        }
        self.media_task.abort();
        let world = match self.world_done.take() {
            Some(done) => done.await.map_err(|_| NetError::WorldThread)?,
            None => return Err(NetError::WorldThread),
        };
        if let Some(thread) = self.world_thread.take() {
            let _ = tokio::task::spawn_blocking(move || thread.join()).await;
        }
        Ok(world)
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        for task in self.accept_tasks.iter().chain(&self.query_tasks) {
            task.abort();
        }
        self.media_task.abort();
        for endpoint in &self.endpoints {
            endpoint.close(parties_proto::codes::CloseCode::ServerShutdown);
        }
    }
}

/// Decides on every connection attempt of one endpoint.
async fn accept_loop(endpoint: Arc<ServerEndpoint>, shared: Arc<Shared>) {
    while let Some(incoming) = endpoint.accept().await {
        let address = incoming.remote_address();
        let validated = incoming.address_validated();
        let (attempt, place) = {
            let mut table = shared.table();
            let now = shared.now_us();
            let attempt = table.attempt(address.ip(), validated, now);
            let place =
                (attempt == Attempt::Accept).then(|| table.place(address.ip(), validated, now));
            (attempt, place)
        };
        let counters = &shared.counters;
        match attempt {
            Attempt::Accept => Counters::add(&counters.admission_accepted),
            Attempt::Retry => Counters::add(&counters.admission_retried),
            Attempt::Refuse(reason) => Counters::add(&counters.admission_refused[reason.index()]),
        }
        if let Some(place) = place {
            let unauthenticated = incoming.accept();
            tokio::spawn(connection::serve(
                Arc::clone(&shared),
                unauthenticated,
                address,
                place,
            ));
        } else if attempt == Attempt::Retry {
            if let Err(incoming) = incoming.retry() {
                incoming.refuse();
            }
        } else {
            tracing::debug!(?attempt, "connection attempt refused");
            incoming.refuse();
        }
    }
}

/// Deferred keyframe requests, and samples of the path toward each viewer.
async fn media_loop(shared: Arc<Shared>) {
    let mut interval = tokio::time::interval(MEDIA_TICK);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let samples_every = (PATH_SAMPLE_INTERVAL.as_millis() / MEDIA_TICK.as_millis().max(1)).max(1);
    let mut ticks: u128 = 0;
    let mut actions = Vec::new();
    let mut refusals = Vec::new();
    loop {
        interval.tick().await;
        ticks = ticks.wrapping_add(1);
        let table = shared.media();
        let now = shared.now_us();
        {
            let mut hub = shared.video();
            let VideoHub {
                core,
                samplers,
                policers,
                reports,
            } = &mut *hub;
            // What was refused since each track's last report, once its
            // interval is over.
            reports.due(now, &mut refusals);
            if ticks.is_multiple_of(samples_every) {
                samplers.retain(|session, _| table.peers.contains_key(session));
                policers.retain(|track, _| table.routing.track(*track).is_some());
                reports.retain(|track| table.routing.track(track).is_some());
                for (session, peer) in &table.peers {
                    let stats = peer.connection.stats();
                    let sample = samplers.entry(*session).or_default().sample(&stats);
                    core.set_path(*session, sample.path);
                    shared
                        .traffic
                        .egress
                        .fetch_add(sample.sent_bytes, Ordering::Relaxed);
                }
            }
            core.tick(now, &mut actions);
        }
        shared.request_keyframes(&table, &actions);
        actions.clear();
        shared.report_refusals(&refusals);
        refusals.clear();
    }
}
