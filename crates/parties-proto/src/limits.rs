//! Every bound of the protocol as a named constant
//! (`docs/rust-rewrite/02-target-architecture.md` section 2, principle 7:
//! every queue, buffer, stream count and message size has a named bound
//! here).
//!
//! "03" below is `docs/rust-rewrite/03-protocol-v2.md`, "04" is
//! `docs/rust-rewrite/04-connection-security.md`, "05" is
//! `docs/rust-rewrite/05-permissions-and-roles.md`, "06" is
//! `docs/rust-rewrite/06-server-design.md`, "07" is
//! `docs/rust-rewrite/07-server-management.md` and "13" is
//! `docs/rust-rewrite/13-profiles-access-and-hardware-keys.md`.
//!
//! The rules behind the numbers (04 section 8): nothing is buffered without
//! a cap that is checked while receiving, and the memory a connection can
//! claim before it has authenticated is a small constant.
//!
//! Some bounds were first written down in the crate that enforces them.
//! They have a constant of the same value and type here, and the comment of
//! each names the item it is the twin of, so that the other crate can use
//! this one instead.

use core::time::Duration;

const KIB: usize = 1024;
const MIB: u64 = 1024 * 1024;

// ---------------------------------------------------------------------------
// Transport profile (03 section 1)
// ---------------------------------------------------------------------------

/// The QUIC idle timeout (03 section 1).
pub const IDLE_TIMEOUT: Duration = Duration::from_secs(30);

/// How often the client sends a QUIC keep-alive (03 section 1).
pub const KEEP_ALIVE_INTERVAL: Duration = Duration::from_secs(10);

/// How many bytes of datagrams wait to be sent, per connection, before the
/// oldest are dropped: about 200 ms of eight speakers (03 section 6.2,
/// "Send queue", and section 9, "Datagram queues"; 06 section 6.1).
///
/// Twin of `parties_transport::config::DEFAULT_DATAGRAM_SEND_BUFFER`.
pub const DATAGRAM_SEND_BUFFER: usize = 32 * KIB;

/// How many bytes of received datagrams wait to be read, per connection,
/// before the oldest are dropped (03 section 9, "Datagram queues"). It is
/// also the largest datagram a peer may send.
///
/// Twin of `parties_transport::config::DEFAULT_DATAGRAM_RECEIVE_BUFFER`.
pub const DATAGRAM_RECEIVE_BUFFER: usize = 64 * KIB;

// ---------------------------------------------------------------------------
// Before authentication (03 sections 4 and 9; 04 section 6.1)
// ---------------------------------------------------------------------------

/// The time from accepting a connection to a successful `AuthResult`,
/// independent of keep-alives (03 sections 4 and 9; 04 section 6.1,
/// "Deadline").
pub const AUTH_DEADLINE: Duration = Duration::from_secs(10);

/// How many `Authenticate` attempts one connection gets (03 section 4.2 and
/// section 9, rate class "Authentication").
pub const MAX_AUTH_ATTEMPTS: u32 = 3;

/// The longest control frame before authentication, in bytes of the message
/// (03 section 9; 04 section 6.1, "Budget"). It applies in both directions
/// until the handshake ends: to `ClientHandshake` frames, and to
/// `ServerHandshake` frames other than `Ready`.
pub const MAX_CONTROL_FRAME_LEN_PRE_AUTH: usize = 4 * KIB;

/// How many bidirectional streams a connection may open before it has
/// authenticated: the control stream (03 sections 4 and 9; 04 section 6.1,
/// "Budget").
pub const MAX_BIDI_STREAMS_PRE_AUTH: u64 = 1;

/// How many unidirectional streams a connection may open before it has
/// authenticated: none. Its datagrams are dropped unread (03 sections 4
/// and 9).
pub const MAX_UNI_STREAMS_PRE_AUTH: u64 = 0;

/// How many bytes of stream data a connection may have sent that the server
/// has not read yet, before it has authenticated: four control frames of
/// the pre-authentication size (03 section 9, "Stream data sent and not yet
/// read, before authentication"; 04 section 8, rule 3).
///
/// Twin of `parties_transport::config::PRE_AUTH_RECEIVE_WINDOW`.
pub const PRE_AUTH_RECEIVE_WINDOW: u64 = 4 * MAX_CONTROL_FRAME_LEN_PRE_AUTH as u64;

/// How long the server waits for a refused client to acknowledge the
/// `AuthResult` before it closes the connection with `AUTH_FAILED` (03
/// section 4.2: "once the client has acknowledged the `AuthResult` or one
/// second has passed").
///
/// Twin of `parties_transport::config::DEFAULT_REFUSAL_LINGER`.
pub const REFUSAL_LINGER: Duration = Duration::from_secs(1);

/// How long an admitted client may take to read `AuthResult` and the whole
/// state snapshot. A client that takes longer is closed with
/// `SLOW_CONSUMER` (03 section 5.3).
///
/// Twin of the default of `parties_transport::ServerConfig::ready_timeout`,
/// which takes [`IDLE_TIMEOUT`] for it.
pub const READY_DEADLINE: Duration = Duration::from_secs(30);

// ---------------------------------------------------------------------------
// After authentication (03 sections 7 and 9)
// ---------------------------------------------------------------------------

/// The longest control frame after authentication, in bytes of the message
/// (03 section 9). `Ready` frames are bound by it too: a larger snapshot is
/// sent as several frames (03 section 5.3).
pub const MAX_CONTROL_FRAME_LEN: usize = 64 * KIB;

/// The longest frame on a bulk stream, in bytes of the message: the request
/// and each result chunk (03 sections 7 and 9).
pub const MAX_BULK_FRAME_LEN: usize = 64 * KIB;

/// How many bidirectional streams a connection may have open after
/// authentication: 1 control, 4 bulk, 4 file, and spare (03 section 9).
pub const MAX_BIDI_STREAMS: u64 = 16;

/// How many unidirectional streams a connection may have open after
/// authentication: video frames (03 section 9).
pub const MAX_UNI_STREAMS: u64 = 64;

/// How many bidirectional streams a client lets its server open: none. A
/// server only opens video frame streams (03 section 9, "Streams after
/// authentication").
///
/// Twin of the literal 0 in `parties_transport::endpoint`.
pub const MAX_BIDI_STREAMS_FROM_SERVER: u64 = 0;

/// How many unidirectional streams a client lets its server have open:
/// video frames toward the viewer (03 section 9, "Streams after
/// authentication").
///
/// `parties_transport::endpoint` takes [`MAX_UNI_STREAMS`] for it.
pub const MAX_UNI_STREAMS_FROM_SERVER: u64 = 64;

/// How many bytes of stream data a connection may have sent that its peer
/// has not read yet, after authentication: the cap on buffered video
/// ingress (03 section 9, "Stream data sent and not yet read, after
/// authentication").
///
/// Twin of the default of
/// `parties_transport::TransportProfile::receive_window`, which takes
/// [`MAX_BUFFERED_VIDEO_INGRESS`] for it.
pub const CONNECTION_RECEIVE_WINDOW: u64 = MAX_BUFFERED_VIDEO_INGRESS;

/// How many bulk request streams may be open per connection (03 sections 7
/// and 9).
pub const MAX_BULK_STREAMS: u64 = 4;

/// How many file transfer streams may be open per connection: uploads,
/// downloads and picture uploads together (03 section 9).
pub const MAX_FILE_STREAMS: u64 = 4;

/// The receive window of a unidirectional stream, in bytes (03 section 9).
pub const UNI_STREAM_RECEIVE_WINDOW: u64 = 4 * MIB;

/// How many `Ready` frames one state snapshot may have (03 sections 5.3
/// and 9). With [`MAX_CONTROL_FRAME_LEN`] that bounds a snapshot to 1 MiB on
/// the wire, several times what the directory of 1,000 members needs.
pub const MAX_READY_FRAMES: usize = 16;

/// How many entries the repeated fields of one state snapshot may hold
/// together: roles, channels, per-channel permissions, voice states, tracks
/// and members (03 sections 5.3 and 9). It bounds what a snapshot costs a
/// client in memory, where an entry is much larger than its shortest
/// encoding.
pub const MAX_READY_ITEMS: usize = 16 * KIB;

/// How many bytes of control frames, length prefixes included, may wait in
/// a connection's outbox. A client that lets it overflow is closed with
/// `SLOW_CONSUMER` (03 section 9). The bound is twice the largest state
/// snapshot: the snapshot fits, with the events that queue up behind it
/// while the client reads it.
pub const MAX_OUTBOX_BYTES: usize = 2 * MAX_READY_FRAMES * MAX_CONTROL_FRAME_LEN;

// ---------------------------------------------------------------------------
// Media plane (03 section 6)
// ---------------------------------------------------------------------------

/// The longest Opus payload of an audio datagram, in bytes (03 sections 6.1
/// and 9).
pub const MAX_AUDIO_PAYLOAD_LEN: usize = 1000;

/// How many audio datagrams per second the server forwards per track;
/// excess is dropped (03 section 6.2, "Rate cap").
pub const MAX_AUDIO_DATAGRAMS_PER_SECOND: u32 = 120;

/// The clock of audio timestamps: samples per second (03 section 6.1).
pub const AUDIO_CLOCK_RATE: u32 = 48_000;

/// The longest video frame stream, in bytes: stream type, track id, frame
/// header and payload together (03 sections 6.3 and 9).
pub const MAX_VIDEO_FRAME_STREAM_LEN: u64 = 4 * MIB;

/// How many bytes of unfinished video frame streams the server buffers per
/// session (03 sections 6.3 and 9).
pub const MAX_BUFFERED_VIDEO_INGRESS: u64 = 16 * MIB;

// ---------------------------------------------------------------------------
// Role limits on video frames (03 sections 6.3 and 9)
//
// The server holds the frames of a track to the limits of its publisher's
// roles with these numbers, and a publisher that is refused reasons from
// them (how long to hold before its next keyframe): both use this one
// definition.
// ---------------------------------------------------------------------------

/// The window a publisher's video bitrate is measured over: the server's
/// budget holds this long of the role's bitrate, so a keyframe may be
/// larger than the average (03 section 6.3).
pub const VIDEO_BITRATE_WINDOW: Duration = Duration::from_secs(2);

/// How far over the role's video bitrate a publisher may go before frames
/// are refused, as a fraction (numerator, denominator): encoders overshoot
/// their target (03 section 6.3).
pub const VIDEO_BITRATE_TOLERANCE: (u64, u64) = (5, 4);

/// The window a publisher's frame rate is measured over: the server's
/// budget holds this long of the role's frames (03 section 6.3).
pub const VIDEO_FRAME_RATE_WINDOW: Duration = Duration::from_secs(1);

/// How far over the role's frame rate a publisher may go, as a fraction
/// (numerator, denominator) (03 section 6.3).
pub const VIDEO_FRAME_RATE_TOLERANCE: (u64, u64) = (5, 4);

/// How often at most the server tells a publisher that frames of one of
/// its tracks were refused (`FramesRefused`, 03 sections 6.3 and 9): the
/// first refusal is told at once, and the ones of the interval after it
/// are told together when it is over.
pub const FRAMES_REFUSED_INTERVAL: Duration = Duration::from_secs(1);

// ---------------------------------------------------------------------------
// Preview pictures of video tracks (03 sections 6.6 and 9)
// ---------------------------------------------------------------------------

/// The largest width of the preview picture of a video track, in pixels
/// (03 section 6.6). A publisher scales its picture down to fit, and never
/// up.
pub const MAX_TRACK_PREVIEW_WIDTH: u32 = 640;

/// The largest height of the preview picture of a video track, in pixels
/// (03 section 6.6).
pub const MAX_TRACK_PREVIEW_HEIGHT: u32 = 360;

/// The largest preview picture of a video track, in bytes of its PNG (03
/// sections 6.6 and 9). A screen of windows and text weighs 50 to 200 KiB
/// at the largest size, a picture of a game 250 to 350 KiB. One that is
/// all detail weighs more, up to the 675 KiB of its plain pixels: its
/// publisher makes it smaller until it fits, and one step, to 480 by 270
/// pixels, always does, because the plain pixels of that size fit.
pub const MAX_TRACK_PREVIEW_LEN: usize = 384 * KIB;

/// How often a publisher sends a new preview of a track that runs (03
/// section 6.6). The first one follows the first captured picture.
pub const TRACK_PREVIEW_INTERVAL: Duration = Duration::from_secs(60);

/// The shortest time between two previews of one track the server takes
/// (03 sections 6.6 and 9): a preview that follows the last one sooner is
/// refused with `RATE_LIMITED`. Well under [`TRACK_PREVIEW_INTERVAL`], so
/// that a publisher on time is never refused for a late predecessor.
pub const MIN_TRACK_PREVIEW_INTERVAL: Duration = Duration::from_secs(20);

// ---------------------------------------------------------------------------
// Media queues (03 sections 6.2, 6.4 and 9)
//
// The flow control of `parties-media` is a port of the C++, and so are the
// types of these bounds: the twins keep them, so that `parties-media` can
// re-export a constant from here without a conversion.
// ---------------------------------------------------------------------------

/// How many datagrams may wait in the client's send queue before new media
/// datagrams are refused (03 section 6.2, "Send queue").
///
/// Twin of `parties_media::DATAGRAM_BACKLOG_MAX_QUEUED_CLIENT`.
pub const DATAGRAM_BACKLOG_MAX_QUEUED_CLIENT: i32 = 32;

/// How many datagrams may wait in the server's send queue toward one peer
/// before new media datagrams are refused (03 section 6.2, "Send queue").
///
/// Twin of `parties_media::DATAGRAM_BACKLOG_MAX_QUEUED_SERVER`.
pub const DATAGRAM_BACKLOG_MAX_QUEUED_SERVER: i32 = 64;

/// The longest wait of the oldest queued datagram before new media
/// datagrams are refused, in microseconds: 200 ms (03 section 6.2, "Send
/// queue").
///
/// Twin of `parties_media::DATAGRAM_BACKLOG_MAX_DELAY_US`.
pub const DATAGRAM_BACKLOG_MAX_DELAY_US: i64 = 200_000;

/// How long media datagrams stay refused after an episode of drops has
/// drained the queue, in microseconds: 100 ms (03 section 6.2, "Send
/// queue").
///
/// Twin of `parties_media::DATAGRAM_BACKLOG_HOLDOFF_US`.
pub const DATAGRAM_BACKLOG_HOLDOFF_US: i64 = 100_000;

/// The smallest budget of video bytes outstanding toward one viewer, in
/// bytes: 64 KiB (03 section 9, "Video backlog per viewer"; 06
/// section 6.2).
///
/// Twin of `parties_media::VIDEO_BACKLOG_MIN_THRESHOLD_BYTES`.
pub const VIDEO_BACKLOG_MIN_THRESHOLD_BYTES: i64 = 64 * 1024;

/// The largest budget of video bytes outstanding toward one viewer, in
/// bytes: 2 MiB (03 section 9, "Video backlog per viewer"; 06 section 6.2).
///
/// Twin of `parties_media::VIDEO_BACKLOG_MAX_THRESHOLD_BYTES`.
pub const VIDEO_BACKLOG_MAX_THRESHOLD_BYTES: i64 = 2 * 1024 * 1024;

/// How many frames the reorder buffer of one video track holds (03
/// section 9, "Reorder buffer per video track").
///
/// Twin of `parties_media::REORDER_MAX_HELD_FRAMES`.
pub const REORDER_MAX_HELD_FRAMES: usize = 240;

/// How many bytes of frames the reorder buffer of one video track holds:
/// 8 MiB (03 section 9, "Reorder buffer per video track").
///
/// Twin of `parties_media::REORDER_MAX_BYTES`.
pub const REORDER_MAX_BYTES: usize = 8 * 1024 * 1024;

/// The longest the reorder buffer waits for a missing frame, in
/// milliseconds (03 section 9, "Reorder buffer per video track").
///
/// Twin of `parties_media::REORDER_MAX_HOLD_MS`.
pub const REORDER_MAX_HOLD_MS: u32 = 1500;

/// How many aborted frames ahead of the chain the reorder buffer remembers
/// (03 section 9, "Reorder buffer per video track").
///
/// Twin of `parties_media::MAX_ABORTED_TRACKED`.
pub const REORDER_MAX_ABORTED_TRACKED: usize = 64;

/// How many frames may wait in the playout queue of one video track; past
/// it the oldest are played at once (03 section 9, "Playout queue per video
/// track").
///
/// Twin of `parties_media::MAX_PENDING_FRAMES`.
pub const PLAYOUT_MAX_PENDING_FRAMES: usize = 64;

/// The longest the playout clock delays a frame, in milliseconds (03
/// section 9, "Playout queue per video track").
///
/// Twin of `parties_media::PLAYOUT_MAX_DELAY_MS`.
pub const PLAYOUT_MAX_DELAY_MS: u32 = 300;

/// The length of the transit history the playout clock keeps, in
/// milliseconds; it bounds the number of samples held (03 section 9,
/// "Playout queue per video track").
///
/// Twin of `parties_media::PLAYOUT_WINDOW_MS`.
pub const PLAYOUT_WINDOW_MS: u32 = 3000;

// ---------------------------------------------------------------------------
// Text (03 section 9, "Text"; 04 section 7). `crate::text` applies them.
// ---------------------------------------------------------------------------

/// The longest chat message in characters, unless the server's settings say
/// otherwise (03 section 9).
pub const DEFAULT_MAX_MESSAGE_CHARS: u32 = 4000;

/// The highest value the server setting for the longest chat message may
/// take, in characters (03 section 9). At four bytes a character such a
/// message still fits a frame with its attachments and reactions.
pub const MAX_MESSAGE_CHARS_CEILING: u32 = 8000;

/// The shortest display name or nickname, in characters after
/// normalisation (03 section 9; 04 section 7).
pub const MIN_DISPLAY_NAME_CHARS: usize = 1;

/// The longest display name or nickname, in characters after normalisation
/// (03 section 9; 04 section 7).
pub const MAX_DISPLAY_NAME_CHARS: usize = 32;

/// The shortest channel, role or server name, in characters (04 section 7).
pub const MIN_NAME_CHARS: usize = 1;

/// The longest channel, role or server name, in characters (04 section 7).
pub const MAX_NAME_CHARS: usize = 64;

/// The longest channel topic, in characters (03 section 9, "Text").
pub const MAX_TOPIC_CHARS: usize = 1024;

/// The longest server description, in characters (03 section 9,
/// "Text").
pub const MAX_DESCRIPTION_CHARS: usize = 1024;

/// The longest reason of an administrative request, in characters (03
/// section 9, "Text").
pub const MAX_REASON_CHARS: usize = 512;

/// The longest label of a join code or of an account key, in characters
/// (03 section 9, "Text").
pub const MAX_LABEL_CHARS: usize = 64;

/// The longest search query, in characters (03 section 9, "Text").
pub const MAX_SEARCH_QUERY_CHARS: usize = 256;

/// The longest file name of an attachment, in characters (03 section 9,
/// "Text").
pub const MAX_FILE_NAME_CHARS: usize = 255;

/// The longest media type, in bytes (03 section 9, "Text").
pub const MAX_MEDIA_TYPE_LEN: usize = 127;

/// The longest emoji of a reaction, in bytes (03 section 9, "Text").
pub const MAX_REACTION_EMOJI_LEN: usize = 32;

/// How much of a message a reply shows of the message it answers, in
/// characters (03 section 5.6).
pub const MAX_REPLY_EXCERPT_CHARS: usize = 100;

// ---------------------------------------------------------------------------
// Chat (03 sections 5.6 and 9)
// ---------------------------------------------------------------------------

/// How many attachments one message may have (03 section 9).
pub const MAX_ATTACHMENTS_PER_MESSAGE: usize = 10;

/// How many different emoji the reactions of one message may use (03
/// section 9).
pub const MAX_REACTIONS_PER_MESSAGE: usize = 20;

/// How many members and roles one message may mention, together (03
/// section 9).
pub const MAX_MENTIONS_PER_MESSAGE: usize = 50;

/// How many messages may be pinned in one channel (03 section 9).
pub const MAX_PINS_PER_CHANNEL: usize = 50;

/// How often a client repeats `Typing` while the user keeps typing (03
/// section 5.6).
pub const TYPING_INTERVAL: Duration = Duration::from_secs(5);

/// How long a client shows a member as typing after `TypingStarted` (03
/// section 5.6).
pub const TYPING_EXPIRY: Duration = Duration::from_secs(10);

// ---------------------------------------------------------------------------
// Bulk requests (03 sections 7 and 9)
// ---------------------------------------------------------------------------

/// How many entries a bulk request returns: the default when the request
/// asks for 0, and the most it can ask for (03 section 7).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PageLimit {
    /// The number of entries when the request asks for 0.
    pub default: u32,
    /// The largest number of entries. A request that asks for more gets
    /// this many.
    pub max: u32,
}

impl PageLimit {
    /// The number of entries a request that asks for `asked` gets at most.
    #[must_use]
    pub const fn resolve(self, asked: u32) -> u32 {
        if asked == 0 {
            self.default
        } else if asked > self.max {
            self.max
        } else {
            asked
        }
    }
}

/// `FetchHistory`: 50 messages, at most 100 (03 section 9).
pub const HISTORY_PAGE: PageLimit = PageLimit {
    default: 50,
    max: 100,
};

/// `SearchMessages`: 25 messages, at most 50 (03 section 9).
pub const SEARCH_PAGE: PageLimit = PageLimit {
    default: 25,
    max: 50,
};

/// `ListMembers`: 100 members, at most 200 (03 section 9).
pub const MEMBER_PAGE: PageLimit = PageLimit {
    default: 100,
    max: 200,
};

/// `ListBans`: 50 bans, at most 100 (03 section 9).
pub const BAN_PAGE: PageLimit = PageLimit {
    default: 50,
    max: 100,
};

/// `ListJoinCodes`: 50 codes, at most 100 (03 section 9).
pub const JOIN_CODE_PAGE: PageLimit = PageLimit {
    default: 50,
    max: 100,
};

/// `FetchAuditLog`: 50 entries, at most 100 (03 section 9).
pub const AUDIT_PAGE: PageLimit = PageLimit {
    default: 50,
    max: 100,
};

/// How many members `ListMembers` looks up by id in one request (03
/// section 9).
pub const MAX_MEMBER_LOOKUP: usize = 100;

/// How many pictures `FetchPicture` asks for in one request (03 section 9).
pub const MAX_PICTURES_PER_FETCH: usize = 16;

/// The length of every part of a picture but its last, in bytes (03
/// section 7).
pub const PICTURE_PART_LEN: usize = 32 * KIB;

/// How many changed values one audit entry lists (03 section 9).
pub const MAX_AUDIT_CHANGES: usize = 16;

/// The longest value of a change in an audit entry, in characters; a
/// longer value is cut (03 section 9).
pub const MAX_AUDIT_VALUE_CHARS: usize = 256;

// ---------------------------------------------------------------------------
// File transfer (03 sections 7 and 9)
// ---------------------------------------------------------------------------

/// The longest frame on a file transfer stream, in bytes of the message:
/// the headers and the replies (03 sections 7 and 9).
pub const MAX_TRANSFER_FRAME_LEN: usize = 4 * KIB;

/// The length of an upload token, in bytes (03 section 7).
pub const UPLOAD_TOKEN_LEN: usize = 16;

/// The length of the hash of a file, SHA-512, in bytes (03 section 7). The
/// hash of a profile picture is the same kind: [`PICTURE_HASH_LEN`].
pub const CONTENT_HASH_LEN: usize = 64;

/// How many bytes of a file a side reads or writes at a time: the buffer
/// one transfer holds, since files stream to and from disk (03 section 7;
/// 04 section 8, rule 2).
pub const TRANSFER_CHUNK_LEN: usize = 64 * KIB;

/// How long an upload token stays good while no stream carries it (03
/// section 7). An upload that is cut off can resume within this time.
pub const UPLOAD_IDLE_TIMEOUT: Duration = Duration::from_secs(10 * 60);

/// How long a finished upload waits for the message that names it before
/// the server removes it (03 section 7).
pub const UNSENT_ATTACHMENT_LIFETIME: Duration = Duration::from_secs(60 * 60);

/// How many uploads one member may have under way or finished and not yet
/// sent (03 section 9).
pub const MAX_PENDING_UPLOADS: usize = 10;

// ---------------------------------------------------------------------------
// Moderation and the server (03 section 9; 05 section 8; 07)
// ---------------------------------------------------------------------------

/// The longest timeout of a member (03 section 9; 05 section 8).
pub const MAX_TIMEOUT: Duration = Duration::from_secs(28 * 24 * 60 * 60);

/// The length of the local token of a running server, in bytes (03 section
/// 4; 07 section 7.1): `local_token` of `Authenticate` holds exactly this
/// many, and a server refuses any other length like a wrong token.
pub const LOCAL_TOKEN_LEN: usize = 32;

/// The length of the cache key of a server, in bytes (03 section 5.3; 08
/// section 6.4): `picture_cache_key` of `Ready` holds exactly this many, or
/// none. A client takes any other length for no key.
pub const PICTURE_CACHE_KEY_LEN: usize = 32;

/// The shortest time the audit log is kept, in days (07 section 6).
pub const MIN_AUDIT_RETENTION_DAYS: u32 = 30;

// ---------------------------------------------------------------------------
// Members, pictures and join codes (13)
// ---------------------------------------------------------------------------

/// Up to this many members, `Ready` carries the whole member directory;
/// above it, only the members who are online (13 section 2).
pub const MAX_MEMBERS_IN_READY: usize = 1000;

/// The length of a picture hash, SHA-512, in bytes (13 section 3.1).
pub const PICTURE_HASH_LEN: usize = 64;

/// The largest profile picture, in bytes (13 sections 3.1 and 3.4).
pub const MAX_PICTURE_LEN: usize = 128 * KIB;

/// The width and the height of a profile picture, in pixels (13
/// section 3.1).
pub const PICTURE_SIDE_PIXELS: u32 = 256;

/// The number of characters of the secret of a join code, without the
/// separator it is shown with: what `join_code` of `Authenticate` carries
/// (13 section 5.2).
pub const JOIN_CODE_LEN: usize = 10;

/// The most characters of a whole join code: what `code` of
/// `CreateJoinCodeResult` carries. A code with a host name of 253
/// characters has this many (13 section 5.2).
pub const MAX_JOIN_CODE_TEXT_LEN: usize = 292;

/// How long a join code is valid unless its creator says otherwise (13
/// section 5.2).
pub const DEFAULT_JOIN_CODE_LIFETIME: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// How often one join code can be redeemed at most (03 section 9). It
/// bounds the list of members who redeemed it, which the record of the code
/// carries.
pub const MAX_JOIN_CODE_USES: u32 = 1000;

/// How many bytes of profile pictures a client keeps on disk, least
/// recently used first (13 section 3.3).
pub const CLIENT_PICTURE_CACHE_BYTES: u64 = 64 * MIB;

// ---------------------------------------------------------------------------
// Features (03 section 11)
// ---------------------------------------------------------------------------

/// How many feature names `Hello` and `HelloAck` may list (03 section 11).
pub const MAX_FEATURES: usize = 64;

/// The longest feature name, in bytes (03 section 11).
pub const MAX_FEATURE_NAME_LEN: usize = 32;

// ---------------------------------------------------------------------------
// Rate classes (03 section 9)
// ---------------------------------------------------------------------------

/// The budget of a rate class as a token bucket: `count` requests per
/// `period` in the long run, and at most `burst` at once.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct RateLimit {
    /// How many requests are allowed per `period`.
    pub count: u32,
    /// The time over which `count` requests are allowed.
    pub period: Duration,
    /// How many requests may be made at once after a quiet time: the size
    /// of the bucket.
    pub burst: u32,
}

impl RateLimit {
    /// `count` requests per second with the given burst.
    #[must_use]
    pub const fn per_second(count: u32, burst: u32) -> Self {
        Self {
            count,
            period: Duration::from_secs(1),
            burst,
        }
    }

    /// The time after which one more request is allowed: `period / count`.
    #[must_use]
    pub const fn interval(&self) -> Duration {
        // `count` is never 0 in a budget of this module; a zero count would
        // mean "never", which the longest duration stands for.
        match self.period.checked_div(self.count) {
            Some(interval) => interval,
            None => Duration::MAX,
        }
    }
}

/// The rate classes of requests (03 section 9, "Rate classes"). A request
/// over budget gets the status `RATE_LIMITED` with `retry_after_ms`;
/// sustained abuse closes the connection.
///
/// Authentication is not a token bucket: see [`MAX_AUTH_ATTEMPTS`]. Chat
/// sends are limited by the channel's slow mode as well.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RateClass {
    /// Presence, typing, voice state.
    Presence,
    /// Join, leave, move.
    Join,
    /// Chat send.
    ChatSend,
    /// History and member pages.
    Pages,
    /// Search.
    Search,
    /// Administrative changes.
    Admin,
    /// Keyframe requests, per session (03 section 6.4).
    KeyframeRequest,
}

impl RateClass {
    /// Every rate class, in the order the design document lists them.
    pub const ALL: [Self; 7] = [
        Self::Presence,
        Self::Join,
        Self::ChatSend,
        Self::Pages,
        Self::Search,
        Self::Admin,
        Self::KeyframeRequest,
    ];

    /// The budget of the class.
    #[must_use]
    pub const fn limit(self) -> RateLimit {
        match self {
            Self::Presence => RATE_PRESENCE,
            Self::Join => RATE_JOIN,
            Self::ChatSend => RATE_CHAT_SEND,
            Self::Pages => RATE_PAGES,
            Self::Search => RATE_SEARCH,
            Self::Admin => RATE_ADMIN,
            Self::KeyframeRequest => RATE_KEYFRAME_REQUEST,
        }
    }
}

/// Presence, typing, voice state: 5 per second, burst 10 (03 section 9).
pub const RATE_PRESENCE: RateLimit = RateLimit::per_second(5, 10);

/// Join, leave, move: 1 per second, burst 5 (03 section 9).
pub const RATE_JOIN: RateLimit = RateLimit::per_second(1, 5);

/// Chat send: 5 per 5 seconds (03 section 9).
pub const RATE_CHAT_SEND: RateLimit = RateLimit {
    count: 5,
    period: Duration::from_secs(5),
    burst: 5,
};

/// History and member pages: 2 per second, burst 4 (03 section 9).
pub const RATE_PAGES: RateLimit = RateLimit::per_second(2, 4);

/// Search: 1 per second, burst 2 (03 section 9).
pub const RATE_SEARCH: RateLimit = RateLimit::per_second(1, 2);

/// Administrative changes: 2 per second, burst 10 (03 section 9).
pub const RATE_ADMIN: RateLimit = RateLimit::per_second(2, 10);

/// Keyframe requests: 4 per second per session, burst 4 (03 sections 6.4
/// and 9).
pub const RATE_KEYFRAME_REQUEST: RateLimit = RateLimit::per_second(4, 4);
