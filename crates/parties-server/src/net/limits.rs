//! Every bound of the network part, by name, with what happens when it is
//! reached (`docs/architecture/02-target-architecture.md` section 2,
//! principle 7; `docs/architecture/04-connection-security.md` section 8).
//!
//! The bounds of the protocol itself are in `parties_proto::limits`; those
//! of the world in [`crate::bounds`]. The ones that a test or an operator
//! may want to change are fields of [`NetLimits`], with these constants as
//! their defaults.
//!
//! | Bound | Default | When it is reached |
//! |---|---|---|
//! | [`WORLD_QUEUE`] | 1024 commands | A connection waits to hand over its next request: it stops reading its control stream. The world never waits for a connection |
//! | [`MAX_REQUESTS_IN_FLIGHT`] | 8 per session | As above, for one session: one client cannot fill the world's queue |
//! | [`OUTBOX_BYTES`] | 2 MiB per session | Nothing on the control stream may be dropped, so the session is closed with `SLOW_CONSUMER` |
//! | [`OUTBOX_FRAME_OVERHEAD`] | 64 bytes per frame | Counted with every frame against the outbox bound, so that many tiny frames cost what they hold |
//! | [`MAX_UNAUTHENTICATED`] | 200 connections | A new attempt is refused |
//! | [`MAX_UNAUTHENTICATED_PER_ADDRESS`] | 8 per address (per /64 for IPv6), validated ones | A new attempt from that address is refused |
//! | (not a setting) | 1 unvalidated attempt per address | The next one is asked to prove its address (QUIC Retry) |
//! | [`MAX_CONNECTIONS_PER_ADDRESS`] | 32 per address, validated ones | A new attempt from that address is refused |
//! | [`MAX_NEW_IDENTITIES_PER_ADDRESS`] in [`NEW_IDENTITY_WINDOW`] | 100 a day per address (per /64 for IPv6) | The join policy (open, or a password) makes no further member for that address: `JOIN_REQUIRED`. A join code still admits |
//! | [`ADDRESS_TABLE_CAPACITY`] | 8192 addresses | The oldest idle entry is forgotten; with none idle, the attempt is refused |
//! | [`AUTH_BACKOFF_BASE`], [`AUTH_BACKOFF_MAX`] | 1 s doubling to 60 s | After a failed authentication, attempts from that address are refused until the delay has passed |
//! | [`JOIN_FAILURE_WINDOW`], [`MAX_JOIN_FAILURES_PER_ADDRESS`], [`MAX_JOIN_FAILURES_GLOBAL`], [`JOIN_LOCKOUT`] | 10 min, 10, 100, 15 min | Join credentials from that address (or from everyone) are not looked at until the lockout ends; one audit entry per lockout |
//! | [`RATE_LIMIT_STRIKES`] in [`RATE_LIMIT_STRIKE_WINDOW`] | 50 in 10 s | The connection is closed with `RATE_LIMITED` |
//! | [`SEARCH_TIME`] | 1 s per search | The page as far as it got, or `LIMIT_EXCEEDED` when nothing was found |
//! | [`SEARCH_QUEUE`], [`MAX_SEARCHES_PER_MEMBER`] | 16 waiting, 2 under way per member | A new search is answered `RATE_LIMITED` |
//! | [`MAX_TRANSFERS`] | 256 at once | A new transfer stream is reset with `LIMIT_EXCEEDED` |
//! | [`MAX_TRANSFERS_PER_ADDRESS`] | 32 per address (per /64 for IPv6) | As above: the connections of one address cannot take the whole pool |
//! | [`VIDEO_BITRATE_WINDOW`], [`VIDEO_BITRATE_TOLERANCE`] | 2 s, 5/4 | A frame over the role's bitrate (a burst of the window) is reset with `LIMIT_EXCEEDED`, counted, and the track waits for its next keyframe |
//! | [`VIDEO_FRAME_RATE_TOLERANCE`], [`VIDEO_FRAME_RATE_WINDOW`] | 5/4, burst of 1 s | A frame over the role's frame rate, likewise |
//! | [`FRAMES_REFUSED_INTERVAL`] | 1 s per track | The publisher is told of refused frames with a `FramesRefused` event: the first at once, the ones of the second after it together, with their count. Per track one report waits at most, whatever is refused |
//! | [`MAX_BIDI_STREAMS_PER_CONNECTION`], [`MAX_UNI_STREAMS_PER_CONNECTION`] | 9, 64 | Granted by the transport ([`super::server_transport`]): the client waits for a stream to end |
//! | [`MAX_VIDEO_FRAMES_IN_FLIGHT`] | 48 per viewer | A frame for that viewer is dropped as if the transport had refused it: the viewer waits for a keyframe |
//! | [`STREAM_HEADER_TIMEOUT`] | 10 s | A stream whose type or header has not arrived is reset |
//! | [`VIDEO_FRAME_TIMEOUT`] | 5 s | A frame stream that has not ended is stopped with `CANCELLED` |
//! | [`TRANSFER_IDLE_TIMEOUT`] | 30 s | A transfer that moves no byte for this long is reset; an upload can be resumed |
//! | [`CLOSE_LINGER`] | 1 s | A session closed by the server gets this long to receive what was queued for it |
//! | [`LEAVE_LINGER`] | 3 s | A session that left (its client finished the control stream) is over at once: its datagrams and other streams are no longer served, and a connection still open after this is closed with `NORMAL` |
//! | [`AUDIO_TRACK_RATE`] | 120 datagrams/s, burst 24 | Excess audio datagrams of a track are dropped and counted |

use core::time::Duration;

use parties_proto::limits::{
    MAX_BULK_STREAMS, MAX_FILE_STREAMS, MAX_OUTBOX_BYTES, MAX_UNI_STREAMS,
};

use super::rate::RateBudgets;

/// How many commands wait for the world at most.
pub const WORLD_QUEUE: usize = 1024;

/// How many requests of one session the world holds at once: the control
/// stream of that session is not read further until one is answered.
pub const MAX_REQUESTS_IN_FLIGHT: usize = 8;

/// The outbox of a session: control frames written by the world and not
/// yet taken by the connection (`docs/architecture/03-protocol-v2.md`
/// section 9, "Outbox per connection").
pub const OUTBOX_BYTES: usize = MAX_OUTBOX_BYTES;

/// What a frame in an outbox costs besides its bytes: the queue entry and
/// the buffer's header.
pub const OUTBOX_FRAME_OVERHEAD: usize = 64;

/// Connections that have not authenticated, across the server
/// (`[ceilings] max_unauthenticated`).
pub const MAX_UNAUTHENTICATED: u32 = 200;

/// How long a connection has to authenticate before it may lose its place
/// to another when all [`MAX_UNAUTHENTICATED`] are taken: a login over a
/// slow path takes a second.
pub const UNAUTHENTICATED_GRACE: Duration = Duration::from_secs(2);

/// Connections from one address that have not authenticated. Only those
/// whose address is validated count: anyone can write any address on a
/// packet.
pub const MAX_UNAUTHENTICATED_PER_ADDRESS: u32 = 8;

/// Connections from one address, authenticated or not, that proved it.
pub const MAX_CONNECTIONS_PER_ADDRESS: u32 = 32;

/// New members the join policy alone may make for one address within
/// [`NEW_IDENTITY_WINDOW`] (`[ceilings] max_new_identities_per_address`),
/// where a server is open to everybody or asks for a password. An identity
/// costs nothing to make, so something has to bound how many one computer
/// brings. A school or an office is one address too: a hundred people who
/// join on the same day from there all get in, while whoever wants to fill
/// a server of 100,000 members needs a thousand addresses for a day. Beyond
/// the number a join code still admits, because a member vouches with it.
pub const MAX_NEW_IDENTITIES_PER_ADDRESS: u32 = 100;

/// How long new members of an address are counted: a day from the first.
/// The count is in memory, so a restart begins a new one.
pub const NEW_IDENTITY_WINDOW: Duration = Duration::from_secs(24 * 60 * 60);

/// How many addresses the admission table remembers. It is larger than the
/// ceiling of connections, so an entry with a live connection is never the
/// one forgotten.
pub const ADDRESS_TABLE_CAPACITY: usize = 8192;

/// The delay after the first failed authentication from an address.
pub const AUTH_BACKOFF_BASE: Duration = Duration::from_secs(1);

/// The longest delay after failed authentications from an address.
pub const AUTH_BACKOFF_MAX: Duration = Duration::from_secs(60);

/// How long wrong join credentials are counted.
pub const JOIN_FAILURE_WINDOW: Duration = Duration::from_secs(10 * 60);

/// Wrong join credentials from one address within the window that lock
/// the address out.
pub const MAX_JOIN_FAILURES_PER_ADDRESS: u32 = 10;

/// Wrong join credentials from all addresses together within the window
/// that lock everyone out: a guess spread over many addresses.
pub const MAX_JOIN_FAILURES_GLOBAL: u32 = 100;

/// How long a lockout lasts.
pub const JOIN_LOCKOUT: Duration = Duration::from_secs(15 * 60);

/// Requests refused for their rate that close the connection.
pub const RATE_LIMIT_STRIKES: u32 = 50;

/// The window the strikes are counted in.
pub const RATE_LIMIT_STRIKE_WINDOW: Duration = Duration::from_secs(10);

/// How long one search may take. The searches of everybody run one after
/// another on one thread, so this is also how long one of them can keep the
/// next one waiting.
pub const SEARCH_TIME: Duration = Duration::from_secs(1);

/// How many searches wait for the search thread at most.
pub const SEARCH_QUEUE: usize = 16;

/// How many searches of one member wait or run at once, over all their
/// sessions: an eighth of the queue.
pub const MAX_SEARCHES_PER_MEMBER: usize = SEARCH_QUEUE / 8;

/// Transfer streams (uploads, downloads, pictures) across the server. Each
/// holds one buffer of `TRANSFER_CHUNK_LEN` and one open file.
pub const MAX_TRANSFERS: usize = 256;

/// Transfer streams from one address (per /64 for IPv6) at once: an eighth
/// of the pool, so that the 32 connections one address may hold cannot take
/// every slot from the other clients.
pub const MAX_TRANSFERS_PER_ADDRESS: usize = MAX_TRANSFERS / 8;

// The role limits on video frames and how often a publisher is told of
// refused ones are numbers of the protocol: a publisher reasons from them
// (`docs/architecture/03-protocol-v2.md` sections 6.3 and 9). They are
// defined once, in `parties-proto`.
pub use parties_proto::limits::{
    FRAMES_REFUSED_INTERVAL, VIDEO_BITRATE_TOLERANCE, VIDEO_BITRATE_WINDOW,
    VIDEO_FRAME_RATE_TOLERANCE, VIDEO_FRAME_RATE_WINDOW,
};

/// Transfer streams of one connection at once.
pub const MAX_TRANSFERS_PER_CONNECTION: usize = MAX_FILE_STREAMS as usize;

/// The bidirectional streams an authenticated client may have open at
/// once, as the transport grants them: the control stream, the bulk
/// streams and the transfer streams the connection task serves, and no
/// more (the protocol allows 16). A client that wants another waits for
/// one to end instead of having it reset.
pub const MAX_BIDI_STREAMS_PER_CONNECTION: u64 = 1 + MAX_BULK_STREAMS + MAX_FILE_STREAMS;

/// The unidirectional streams (video frames) a client may have open toward
/// the server at once: the protocol's 64. A publisher of a screen and a
/// camera at 60 frames per second has about 36 frames under way on a path
/// of 300 ms; what they hold together is bounded by bytes, by
/// `MAX_BUFFERED_VIDEO_INGRESS`.
pub const MAX_UNI_STREAMS_PER_CONNECTION: u64 = MAX_UNI_STREAMS;

/// Video frame streams toward one viewer that are written and not yet
/// acknowledged. Below the 64 unidirectional streams a client grants.
pub const MAX_VIDEO_FRAMES_IN_FLIGHT: usize = 48;

/// How long a stream may take to show its type and header.
pub const STREAM_HEADER_TIMEOUT: Duration = Duration::from_secs(10);

/// How long one incoming video frame stream may take from its header to its
/// end.
pub const VIDEO_FRAME_TIMEOUT: Duration = Duration::from_secs(5);

/// How long a transfer may move no byte.
pub const TRANSFER_IDLE_TIMEOUT: Duration = Duration::from_secs(30);

/// How long a session the server closes keeps its connection to receive
/// what was queued for it (the `Removed` event of a kick, for example).
pub const CLOSE_LINGER: Duration = Duration::from_secs(1);

/// How long the connection of a session that left (its client finished the
/// control stream) may stay open. The server ends the session at once,
/// finishes its own side of the control stream after what was queued, and
/// closes the connection with `NORMAL` once the client acknowledged that
/// end, which takes at most two [`CLOSE_LINGER`]s. This bounds a client
/// that does not let it: the connection is closed with `NORMAL` then.
pub const LEAVE_LINGER: Duration = Duration::from_secs(3);

/// The rate cap of one audio track: 120 datagrams a second
/// (`docs/architecture/03-protocol-v2.md` section 6.2), with a burst of
/// 200 ms.
pub const AUDIO_TRACK_RATE: (f64, f64) = (120.0, 24.0);

/// How often the media maintenance runs: deferred keyframe requests.
pub const MEDIA_TICK: Duration = Duration::from_millis(100);

/// How often the path toward each viewer is sampled.
pub const PATH_SAMPLE_INTERVAL: Duration = Duration::from_secs(1);

/// The longest the world task sleeps before it looks at the clock again,
/// so that a jump of the wall clock is noticed.
pub const MAX_WORLD_SLEEP: Duration = Duration::from_secs(60);

/// The shortest time between two preview pictures of one video track
/// (`docs/architecture/03-protocol-v2.md` sections 6.6 and 9): a preview
/// that follows the last one of its track sooner is refused with
/// `RATE_LIMITED`. Publishers send one a minute.
pub const MIN_TRACK_PREVIEW_INTERVAL: Duration = parties_proto::limits::MIN_TRACK_PREVIEW_INTERVAL;

/// The bounds that a test or an operator may change.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NetLimits {
    /// See [`OUTBOX_BYTES`].
    pub outbox_bytes: usize,
    /// See [`MAX_UNAUTHENTICATED`].
    pub max_unauthenticated: u32,
    /// See [`MAX_UNAUTHENTICATED_PER_ADDRESS`].
    pub max_unauthenticated_per_address: u32,
    /// See [`MAX_CONNECTIONS_PER_ADDRESS`].
    pub max_connections_per_address: u32,
    /// See [`MAX_NEW_IDENTITIES_PER_ADDRESS`]; 0 for no limit.
    pub max_new_identities_per_address: u32,
    /// See [`ADDRESS_TABLE_CAPACITY`].
    pub address_table_capacity: usize,
    /// See [`AUTH_BACKOFF_BASE`].
    pub auth_backoff_base: Duration,
    /// See [`AUTH_BACKOFF_MAX`].
    pub auth_backoff_max: Duration,
    /// See [`JOIN_FAILURE_WINDOW`].
    pub join_failure_window: Duration,
    /// See [`MAX_JOIN_FAILURES_PER_ADDRESS`].
    pub max_join_failures_per_address: u32,
    /// See [`MAX_JOIN_FAILURES_GLOBAL`].
    pub max_join_failures_global: u32,
    /// See [`JOIN_LOCKOUT`].
    pub join_lockout: Duration,
    /// Ask every unvalidated address for a QUIC Retry, not only under load.
    pub always_retry: bool,
    /// See [`MAX_TRANSFERS`].
    pub max_transfers: usize,
    /// See [`MAX_TRANSFERS_PER_ADDRESS`].
    pub max_transfers_per_address: usize,
    /// See [`MIN_TRACK_PREVIEW_INTERVAL`].
    pub min_track_preview_interval: Duration,
    /// The requests of a connection, per rate class.
    pub rate_budgets: RateBudgets,
}

impl Default for NetLimits {
    fn default() -> Self {
        Self {
            outbox_bytes: OUTBOX_BYTES,
            max_unauthenticated: MAX_UNAUTHENTICATED,
            max_unauthenticated_per_address: MAX_UNAUTHENTICATED_PER_ADDRESS,
            max_connections_per_address: MAX_CONNECTIONS_PER_ADDRESS,
            max_new_identities_per_address: MAX_NEW_IDENTITIES_PER_ADDRESS,
            address_table_capacity: ADDRESS_TABLE_CAPACITY,
            auth_backoff_base: AUTH_BACKOFF_BASE,
            auth_backoff_max: AUTH_BACKOFF_MAX,
            join_failure_window: JOIN_FAILURE_WINDOW,
            max_join_failures_per_address: MAX_JOIN_FAILURES_PER_ADDRESS,
            max_join_failures_global: MAX_JOIN_FAILURES_GLOBAL,
            join_lockout: JOIN_LOCKOUT,
            always_retry: false,
            max_transfers: MAX_TRANSFERS,
            max_transfers_per_address: MAX_TRANSFERS_PER_ADDRESS,
            min_track_preview_interval: MIN_TRACK_PREVIEW_INTERVAL,
            rate_budgets: RateBudgets::default(),
        }
    }
}
