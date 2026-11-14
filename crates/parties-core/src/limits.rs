//! Every bound of the engine, as a named constant.
//!
//! | Bound | What happens when it is reached |
//! |---|---|
//! | [`MAX_SESSIONS`] | `connect` fails with [`ConnectError::TooManySessions`](crate::ConnectError::TooManySessions) |
//! | [`COMMAND_QUEUE_CAPACITY`] | The caller's `request` waits for room. The session task never waits on the network while it holds a command, so the wait is short |
//! | [`MAX_IN_FLIGHT_REQUESTS`] | The request fails at once with [`RequestError::Busy`](crate::RequestError::Busy) |
//! | [`MAX_REQUEST_OUTBOX_BYTES`] | The same: a server that does not read gets no more requests queued |
//! | [`MAX_BULK_STREAMS`] | The bulk request waits in a queue of [`MAX_QUEUED_BULK_REQUESTS`]; beyond that it fails with `Busy` |
//! | [`CHANGE_STREAM_CAPACITY`] | The oldest batches are dropped for the subscriber that fell behind, which is told to read the snapshot again ([`Update::Resync`](crate::Update::Resync)). The session task never waits for a subscriber |
//! | [`MAX_TABLE_ROWS`] | The server is at fault: the connection is closed with `PROTOCOL_VIOLATION` |
//! | [`REQUEST_TIMEOUT`], [`BULK_TIMEOUT`] | The request fails with [`RequestError::TimedOut`](crate::RequestError::TimedOut); a late answer is ignored |
//!
//! # Voice
//!
//! | Bound | What happens when it is reached |
//! |---|---|
//! | The audio worker's queue of encoded packets (32 packets, 640 ms: `parties_audio::worker::OUTGOING_QUEUE_PACKETS`) | The worker never waits: a packet the queue has no room for is dropped and counted by the queue. It only fills while no session drains it, and then the audio thread empties it |
//! | [`VOICE_SEND_BACKLOG`] | The session that sends fell behind: all but the newest packets of the queue are dropped, oldest first, and counted ([`VoiceDiagnostics::stale`](crate::VoiceDiagnostics::stale)) |
//! | The datagram backlog gate (32 datagrams, or 200 ms for the oldest: `parties_media::DatagramBacklogLimits::CLIENT`) | A voice datagram is not handed to the transport and is counted ([`VoiceDiagnostics::gate_dropped`](crate::VoiceDiagnostics::gate_dropped)); after the queue drained, voice is held off for 100 ms |
//! | The transport's datagram send buffer (32 KiB, [`EngineConfig::transport`](crate::EngineConfig::transport)) | The transport drops the oldest datagram ([`VoiceDiagnostics::evicted`](crate::VoiceDiagnostics::evicted)). The gate keeps the queue far below it |
//! | The transport's datagram receive buffer (64 KiB) | The transport drops the oldest datagram that was not read. Nothing counts it |
//! | [`DATAGRAM_READ_BATCH`] | The session task turns to its other inputs and comes back for the rest |
//! | [`VOICE_RATE_PER_SECOND`], [`VOICE_RATE_BURST`] | A track over the cap: the datagram is dropped and counted ([`VoiceDiagnostics::rate_limited`](crate::VoiceDiagnostics::rate_limited)) |
//! | The audio worker's queue of received packets (128 packets: `parties_audio::worker::INCOMING_QUEUE_PACKETS`) | The packet is dropped and counted ([`VoiceDiagnostics::overflowed`](crate::VoiceDiagnostics::overflowed)) |
//! | [`MAX_ROUTED_TRACKS`] | Tracks beyond it are not played; their datagrams count as [`VoiceDiagnostics::unknown_sender`](crate::VoiceDiagnostics::unknown_sender). The mixer of `parties-audio` holds 64 sources and refuses more itself |
//! | [`MAX_SPEAKING_ROWS`] | A session beyond it never shows as speaking |
//! | [`SPEAKING_RELEASE`], [`SPEAKING_MIN_INTERVAL`], [`SPEAKING_TICK`] | A speaking row turns off this long after the last audible packet, changes at most this often, and is looked at this often |
//! | [`MAX_SEQUENCE_GAP`] | A jump of sequence numbers beyond it is a sender that started over, not loss |
//! | [`DIAGNOSTICS_INTERVAL`] | The diagnostics of a session are published at most this often |
//!
//! # Audio service
//!
//! | Bound | What happens when it is reached |
//! |---|---|
//! | The audio worker's command queue (64: `parties_audio::worker::COMMAND_QUEUE_LEN`) | The audio thread keeps what it could not tell and tells it in its next round, [`AUDIO_TICK`] later |
//! | The audio worker's event queue (256: `parties_audio::worker::EVENT_QUEUE_LEN`) | The worker drops the event. The one event the engine needs (a new source in the mix, for its volume) is then missed: that member plays at the unchanged volume until they leave the room |
//! | [`MAX_USER_AUDIO_ENTRIES`] | A volume or a local mute for one more member is refused with [`AudioError::TooManyUsers`](crate::AudioError::TooManyUsers) |
//! | [`MAX_LISTED_DEVICES`] | Devices beyond it are not listed in the state. They can still be the default |
//! | [`LEVEL_INTERVAL`] | The input meter is published at most this often |
//! | [`SETTINGS_PERSIST_DELAY`] | Every change of the settings within it is one write to the client database |
//!
//! # Chat
//!
//! | Bound | What happens when it is reached |
//! |---|---|
//! | [`MAX_OPEN_CHATS`] | Opening one more closes the chat that was used longest ago, with the uploads of its draft |
//! | [`MAX_WINDOW_MESSAGES`] | A window that grows at its newest end (new messages, a page of newer ones) drops its oldest rows and says that there are older ones ([`Chat::has_older`](crate::Chat::has_older)). One that grows at its oldest end drops its newest rows, says that there are newer ones, and no longer takes new messages until it is brought back |
//! | [`CHAT_PAGE_MESSAGES`], [`CHAT_RESYNC_MESSAGES`] | A page of history asks for this many messages. A server that sends more has its page refused whole ([`ChatDiagnostics::pages_refused`](crate::ChatDiagnostics::pages_refused)); the window stays as it was |
//! | Ten attachments, twenty reactions, fifty mentions and 8000 characters a message (the protocol) | A message of a server beyond them is dropped and counted ([`ChatDiagnostics::messages_dropped`](crate::ChatDiagnostics::messages_dropped)). A message of the user beyond them is refused before it is sent |
//! | [`MAX_UNSENT_MESSAGES`] | One more message is refused with [`ChatError::TooManyUnsent`](crate::ChatError::TooManyUnsent) until one is delivered or discarded |
//! | [`MAX_DEFERRED_CHAT_EVENTS`] | Events that arrive while a page is fetched are kept to be applied to it. Beyond the bound they are not kept, and the newest page is fetched again once this one is in |
//! | [`MARK_READ_DELAY`] | A read marker that moves within it is one `AckRead`, with the last position |
//! | [`MAX_PENDING_ACKS`] | A marker of one more channel is sent at once, without waiting |
//! | [`TYPING_INTERVAL`] | Typing is told to the server at most this often; sending the message ends it |
//! | [`TYPING_EXPIRY`], [`MAX_TYPING_ROWS`] | A typing row ends after this time. When a chat has as many rows as it may, the member who started first makes room |
//! | [`MAX_KNOWN_REACTORS`] | Further members who react are counted and not listed |
//! | [`REQUEST_TIMEOUT`] | A message whose answer does not come is failed with [`RequestError::TimedOut`](crate::RequestError::TimedOut) |
//!
//! # Transfers
//!
//! | Bound | What happens when it is reached |
//! |---|---|
//! | [`MAX_ACTIVE_UPLOADS`], [`MAX_ACTIVE_DOWNLOADS`] | Further transfers are [`Queued`](crate::TransferStatus::Queued) and start as others end, oldest first |
//! | [`MAX_UPLOADS`] | One more upload is refused with [`TransferError::TooMany`](crate::TransferError::TooMany). A draft never has more than the ten attachments a message may have |
//! | [`MAX_QUEUED_DOWNLOADS`] | One more download is refused with `TooMany` |
//! | [`MAX_FINISHED_DOWNLOADS`] | The row of the download that ended longest ago is removed |
//! | [`TRANSFER_BUFFER_LEN`] | A transfer holds one buffer of this size, whatever the size of the file. A file is never in memory as a whole |
//! | [`TRANSFER_PROGRESS_INTERVAL`] | The bytes moved are published at most this often |
//! | [`TRANSFER_STALL_TIMEOUT`] | A stream on which nothing moves for this long ends its transfer with [`TransferError::TimedOut`](crate::TransferError::TimedOut) |
//! | The size announced for a file | A download that carries one byte more is stopped with `TOO_LARGE`, its partial file is deleted, and it fails with [`TransferError::Overrun`](crate::TransferError::Overrun) |
//! | Four bulk streams and four file streams a connection (the protocol) | The transport waits for a stream to end before it opens the next |
//!
//! # Pictures
//!
//! | Bound | What happens when it is reached |
//! |---|---|
//! | [`PICTURE_CACHE_BYTES`], [`MAX_CACHED_PICTURES`] | The pictures that were asked for longest ago are dropped. They are fetched again when asked for |
//! | 128 KiB and 256 by 256 pixels a picture (the protocol) | A picture of a server beyond them is refused and counted ([`ChatDiagnostics::pictures_refused`](crate::ChatDiagnostics::pictures_refused)); one the user sets is refused before it is stored |
//! | [`MAX_WANTED_PICTURES`] | A hash beyond it is not queued. It is asked for again with the next lookup |
//! | Sixteen pictures a request (the protocol) | The rest waits for the next request; one runs at a time |
//! | [`MAX_MISSING_PICTURES`], [`PICTURE_RETRY_AFTER`] | A hash no picture came for is not asked for again for this long. Beyond the bound the entry that runs out first is forgotten |

use core::time::Duration;

use parties_proto::limits::{
    HISTORY_PAGE, MAX_AUDIO_DATAGRAMS_PER_SECOND, MAX_BULK_STREAMS as WIRE_BULK_STREAMS,
    MAX_CONTROL_FRAME_LEN, MAX_PENDING_UPLOADS, TRANSFER_CHUNK_LEN,
};

/// How many sessions an engine holds at once (decision D-14: more than
/// one).
pub const MAX_SESSIONS: usize = 8;

/// How many commands wait between the callers of a session and its task.
pub const COMMAND_QUEUE_CAPACITY: usize = 64;

/// How many requests of a session may wait for their response at once.
pub const MAX_IN_FLIGHT_REQUESTS: usize = 64;

/// How many bytes of requests may be encoded and not yet taken by the
/// transport: four of the longest control frames.
pub const MAX_REQUEST_OUTBOX_BYTES: usize = 4 * MAX_CONTROL_FRAME_LEN;

/// How many bulk streams a session has open at once: the limit of the
/// protocol (`docs/rust-rewrite/03-protocol-v2.md` section 7).
pub const MAX_BULK_STREAMS: usize = WIRE_BULK_STREAMS as usize;

/// How many bulk requests wait for a free stream.
pub const MAX_QUEUED_BULK_REQUESTS: usize = 16;

/// How many batches of changes a subscriber may be behind.
pub const CHANGE_STREAM_CAPACITY: usize = 256;

/// How many rows one collection of the mirror holds. A state snapshot has
/// at most 16,384 entries in all; events may add to that, and a server must
/// not be able to make a client buffer without bound.
pub const MAX_TABLE_ROWS: usize = 65_536;

/// How long a request waits for its response.
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

/// How long a bulk request may take from opening its stream to the end of
/// the result.
pub const BULK_TIMEOUT: Duration = Duration::from_secs(60);

// ---------------------------------------------------------------------
// Voice
// ---------------------------------------------------------------------

/// How many encoded packets may wait between the audio worker and the
/// session that sends them before the session drops the oldest: 100 ms of
/// voice. In steady state one packet waits, for less than a millisecond.
pub const VOICE_SEND_BACKLOG: usize = 5;

/// How many datagrams a session reads in one go before it looks at its
/// other inputs again.
pub const DATAGRAM_READ_BATCH: usize = 32;

/// How many audio datagrams per second one track may deliver
/// (`docs/rust-rewrite/03-protocol-v2.md` section 6.2).
pub const VOICE_RATE_PER_SECOND: u32 = MAX_AUDIO_DATAGRAMS_PER_SECOND;

/// How many audio datagrams of one track may arrive at once: 600 ms of
/// voice that a network held back and delivers in one go.
pub const VOICE_RATE_BURST: u32 = 30;

/// How many tracks of a voice room a session routes to the mixer.
pub const MAX_ROUTED_TRACKS: usize = 256;

/// How many sessions of a voice room are followed for the speaking
/// indicator: one per routed track, and the user's own.
pub const MAX_SPEAKING_ROWS: usize = MAX_ROUTED_TRACKS + 1;

/// How long a member counts as speaking after their last audible packet.
/// The C++ client held the indicator for 200 ms; a packet is 20 ms, and a
/// burst of loss should not make a row blink.
pub const SPEAKING_RELEASE: Duration = Duration::from_millis(250);

/// The shortest time between two changes of one speaking row.
pub const SPEAKING_MIN_INTERVAL: Duration = Duration::from_millis(100);

/// How often the speaking rows are brought up to date. No row changes
/// more often than this, whatever arrives.
pub const SPEAKING_TICK: Duration = Duration::from_millis(50);

/// The quietest level, in -dBov, at which a voice packet counts as
/// audible for the speaking indicator: -60 dBov, the floor of the meters.
/// The level is the byte of the audio header
/// (`docs/rust-rewrite/03-protocol-v2.md` section 6.1).
pub const SPEAKING_MAX_LEVEL_DBOV: u8 = 60;

/// The largest jump of sequence numbers that is read as loss or
/// reordering: a minute of voice. Beyond it the sender started over.
pub const MAX_SEQUENCE_GAP: u16 = 3_000;

/// How often the diagnostics of a session are sampled and published.
pub const DIAGNOSTICS_INTERVAL: Duration = Duration::from_secs(1);

// ---------------------------------------------------------------------
// Audio service
// ---------------------------------------------------------------------

/// How often the audio thread looks at what is wanted and at the audio
/// worker while the devices run.
pub const AUDIO_TICK: Duration = Duration::from_millis(10);

/// The same for synthetic devices, which the audio thread also has to let
/// time pass on: finer than the 20 ms the audio worker keeps ahead of the
/// speakers.
pub const SYNTHETIC_AUDIO_TICK: Duration = Duration::from_millis(5);

/// How often the input meter is published: 20 times a second.
pub const LEVEL_INTERVAL: Duration = Duration::from_millis(50);

/// How many members may have a volume or a local mute of their own, over
/// all sessions.
pub const MAX_USER_AUDIO_ENTRIES: usize = 4_096;

/// How many devices of one direction the state lists.
pub const MAX_LISTED_DEVICES: usize = 64;

/// How long the audio settings wait before they are written to the client
/// database, so that a slider that is dragged is one write.
pub const SETTINGS_PERSIST_DELAY: Duration = Duration::from_millis(500);

// ---------------------------------------------------------------------
// Chat
// ---------------------------------------------------------------------

/// How many chats a session has open at once. The window shows one, a
/// second one in a split view, and the ones the user just left stay warm.
pub const MAX_OPEN_CHATS: usize = 8;

/// How many messages of the server one chat window holds: eight pages.
pub const MAX_WINDOW_MESSAGES: usize = 400;

/// How many messages a page of history asks for: the default of the
/// protocol (`docs/rust-rewrite/03-protocol-v2.md` section 9).
pub const CHAT_PAGE_MESSAGES: u32 = HISTORY_PAGE.default;

/// How many messages the page asks for that brings a chat up to date after
/// a reconnect: the most the protocol allows. A session that missed more
/// than this drops the window and starts from the page.
pub const CHAT_RESYNC_MESSAGES: u32 = HISTORY_PAGE.max;

/// How many messages of the user one chat holds that were not delivered:
/// on their way, waiting for an upload, or failed.
pub const MAX_UNSENT_MESSAGES: usize = 16;

/// How many events of a chat are kept while a page of it is fetched, to be
/// applied to the page when it arrives.
pub const MAX_DEFERRED_CHAT_EVENTS: usize = 256;

/// How long a read marker waits before `AckRead` is sent, so that
/// scrolling is one request.
pub const MARK_READ_DELAY: Duration = Duration::from_millis(500);

/// How many channels may have a read marker that waits to be sent.
pub const MAX_PENDING_ACKS: usize = 64;

/// How often typing is told to the server while the user keeps typing
/// (`docs/rust-rewrite/03-protocol-v2.md` section 5.6).
pub const TYPING_INTERVAL: Duration = parties_proto::limits::TYPING_INTERVAL;

/// How long a member shows as typing after `TypingStarted` (section 5.6).
pub const TYPING_EXPIRY: Duration = parties_proto::limits::TYPING_EXPIRY;

/// How many members one chat shows as typing.
pub const MAX_TYPING_ROWS: usize = 8;

/// How many members a reaction lists by name
/// ([`ChatReaction::users`](crate::ChatReaction::users)).
pub const MAX_KNOWN_REACTORS: usize = 16;

// ---------------------------------------------------------------------
// Transfers
// ---------------------------------------------------------------------

/// How many uploads of a session read their file or send it at once.
pub const MAX_ACTIVE_UPLOADS: usize = 2;

/// How many downloads of a session run at once. With the uploads that is
/// the four file streams a connection may have
/// (`docs/rust-rewrite/03-protocol-v2.md` section 9).
pub const MAX_ACTIVE_DOWNLOADS: usize = 2;

/// How many uploads a session has that no message was sent with: the
/// number a member may have under way or unsent (section 9).
pub const MAX_UPLOADS: usize = MAX_PENDING_UPLOADS;

/// How many downloads wait for one that runs to end.
pub const MAX_QUEUED_DOWNLOADS: usize = 32;

/// How many downloads that ended keep their row, so that a view can show
/// how they ended.
pub const MAX_FINISHED_DOWNLOADS: usize = 16;

/// The buffer one transfer holds: files are read and written this many
/// bytes at a time (section 7).
pub const TRANSFER_BUFFER_LEN: usize = TRANSFER_CHUNK_LEN;

/// How often the bytes a transfer moved are published: ten times a
/// second.
pub const TRANSFER_PROGRESS_INTERVAL: Duration = Duration::from_millis(100);

/// How long a transfer stream may say nothing: no byte taken, no reply.
pub const TRANSFER_STALL_TIMEOUT: Duration = Duration::from_secs(60);

// ---------------------------------------------------------------------
// Pictures
// ---------------------------------------------------------------------

/// How many bytes of profile pictures an engine keeps in memory. A picture
/// is at most 128 KiB and usually a tenth of that.
pub const PICTURE_CACHE_BYTES: usize = 16 * 1024 * 1024;

/// How many profile pictures an engine keeps in memory.
pub const MAX_CACHED_PICTURES: usize = 1_024;

/// How many picture hashes of one session wait to be fetched.
pub const MAX_WANTED_PICTURES: usize = 256;

/// How many hashes an engine remembers no picture came for.
pub const MAX_MISSING_PICTURES: usize = 256;

/// How long a hash no picture came for is not asked for again.
pub const PICTURE_RETRY_AFTER: Duration = Duration::from_secs(60);
