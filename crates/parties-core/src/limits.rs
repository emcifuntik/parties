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
//! | [`CONTROL_END_GRACE`] | A server that ended the control stream and did not close the connection in this time is at fault: the connection is closed with `PROTOCOL_VIOLATION` |
//! | [`MAX_ADDRESSES_PER_NAME`] | Further addresses of a name are neither connected to nor asked |
//! | [`ADDRESS_STAGGER`] | The next address of a name is tried as well when the attempt before it has neither failed nor succeeded by then |
//! | [`CONNECT_RESOLVE_TIMEOUT`] | The connect fails with [`ConnectError::Address`](crate::ConnectError::Address); a reconnect tries again later |
//! | [`LEAVE_TIMEOUT`] | A session that leaves and has not seen the server end the control stream in this time closes the connection with `NORMAL` without the answer |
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
//! | [`LEAVE_CAUSE_GRACE`] | A leave of the voice room the session did not ask for, and the end of a share's track, wait this long for the event that says why; then the leave counts as a removal and the share as ended by the server ([`LeaveCause`](crate::LeaveCause)) |
//!
//! # Audio service
//!
//! | Bound | What happens when it is reached |
//! |---|---|
//! | The audio worker's command queue (64: `parties_audio::worker::COMMAND_QUEUE_LEN`) | The audio thread keeps what it could not tell and tells it in its next round, [`AUDIO_TICK`] later |
//! | The audio worker's event queue (256: `parties_audio::worker::EVENT_QUEUE_LEN`) | The worker drops the event. The one event the engine needs (a new source in the mix, for its volume) is then missed: that member plays at the unchanged volume until they leave the room |
//! | [`MAX_USER_AUDIO_ENTRIES`] | A volume or a local mute for one more member is refused with [`AudioError::TooManyUsers`](crate::AudioError::TooManyUsers) |
//! | [`MAX_STREAM_AUDIO_ENTRIES`] | The same for the sound of one more member's stream |
//! | [`MAX_LISTED_DEVICES`] | Devices beyond it are not listed in the state. They can still be the default |
//! | [`LEVEL_INTERVAL`] | The input meter is published at most this often |
//! | [`DROPOUT_LOG_INTERVAL`] | The log says at most this often that the speakers ran dry or the microphone overran; what came meanwhile is told together |
//! | [`TEST_SOUND`], [`TEST_SOUND_TAIL`] | The output device stays open this long for the test sound when nothing else needs it; a second sound asked for meanwhile starts the first over |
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
//!
//! # Attachments shown in place
//!
//! | Bound | What happens when it is reached |
//! |---|---|
//! | [`MAX_INLINE_LEN`] | A longer attachment is not fetched into memory: [`InlineLookup::Unavailable`](crate::InlineLookup::Unavailable). It can still be downloaded to a path |
//! | [`INLINE_CACHE_BYTES`], [`MAX_CACHED_INLINE`] | The files that were asked for longest ago are dropped. They are fetched again when asked for |
//! | [`MAX_WANTED_INLINE`] | An attachment beyond it is not queued. It is asked for again with the next lookup |
//! | [`MAX_ACTIVE_INLINE_FETCHES`] | The rest waits, in the order it was asked for. A fetch also waits while the uploads and downloads of the session use the file streams of the connection: they go first |
//! | [`MAX_MISSING_INLINE`], [`INLINE_RETRY_AFTER`] | A file that did not come, or was not the bytes of its hash, is not asked for again for this long. Beyond the bound the entry that runs out first is forgotten |
//!
//! # Pictures on disk
//!
//! | Bound | What happens when it is reached |
//! |---|---|
//! | The limit of the setting (`parties_store::StorageSettings`, 64 MiB to 4 GiB, 256 MiB unless set), over the files of all servers as they are on disk | Before a write that would pass it, the files that were used longest ago are removed, whichever server they are of. A limit that is lowered removes them at once |
//! | [`DISK_CACHE_MAX_FILES`] | The same, by the count of files |
//! | [`DISK_CACHE_MAX_FILE_LEN`] | Longer content is not written, and a file found in the folder that is longer than that and what sealing adds (28 bytes) is removed unread |
//! | [`DISK_LOOKUP_BATCH`] | Further profile pictures wait for the next look at the disk; one look runs at a time, and one attachment is looked for at a time |
//! | [`DISK_CACHE_RECORD_AFTER`] | A read writes the time of the use into the file only when what the file records is older than this |
//! | [`DISK_CACHE_REST`] | After a write that failed nothing is written for this long. Pictures are shown from memory meanwhile |
//! | [`DISK_CACHE_PART_STALE`] | A file that was being written and is older than this belongs to a client that stopped: the next start removes it |
//!
//! # Video
//!
//! The bounds of the pipelines themselves (the slot between capture and
//! encoder, the reorder buffer, the decode queue, the rates) are those of
//! `parties_video::limits` and `parties-media`.
//!
//! | Bound | What happens when it is reached |
//! |---|---|
//! | One screen and one camera a session (the protocol's kinds) | A second share of a kind is refused with [`VideoError::Busy`](crate::VideoError::Busy). The server may allow fewer (`max_published_video_tracks`) and refuses with `LIMIT_EXCEEDED` |
//! | [`MAX_WATCHED_STREAMS`] | One more stream is refused with [`VideoError::TooManyWatched`](crate::VideoError::TooManyWatched) |
//! | [`MAX_STREAM_ROWS`] | Further streams of the room have no row and cannot be watched |
//! | [`VIDEO_EGRESS_QUEUE`] | The send pipeline never waits: a frame the queue has no room for is not sent ([`VideoCounters::frames_shed`](crate::VideoCounters::frames_shed)), and the pipeline makes the next one a keyframe |
//! | [`MAX_FRAMES_IN_FLIGHT`] | The same, for a frame beyond the streams a share has open |
//! | [`VIDEO_SEND_TIMEOUT`] | A frame that is not acknowledged in time is failed and its stream reset ([`VideoCounters::frames_failed`](crate::VideoCounters::frames_failed)) |
//! | [`ANNOUNCE_RETRY`] | A codec and size whose announcement did not get through are announced again after this long; their frames are not sent until then ([`VideoCounters::frames_unannounced`](crate::VideoCounters::frames_unannounced)) |
//! | [`MAX_INCOMING_FRAMES`] | The session accepts no further frame stream until one ends. The server cannot open more: the client grants it that many streams |
//! | [`VIDEO_INGRESS_BYTES`] | The frame is turned away with `FRAME_DROPPED` ([`VideoCounters::frames_over_budget`](crate::VideoCounters::frames_over_budget)); its pipeline sees a gap and asks for a keyframe |
//! | 4 MiB a frame stream (the protocol) | The transport stops the stream with `TOO_LARGE` ([`VideoCounters::frames_too_large`](crate::VideoCounters::frames_too_large)) |
//! | [`VIDEO_HEADER_TIMEOUT`], [`VIDEO_FRAME_TIMEOUT`] | A frame stream that does not say what it is, or does not end, in time is stopped ([`VideoCounters::frames_malformed`](crate::VideoCounters::frames_malformed), [`VideoCounters::frames_aborted`](crate::VideoCounters::frames_aborted)) |
//! | Four keyframe requests a second a session (the protocol) | A request over it is not sent ([`VideoCounters::keyframe_requests_limited`](crate::VideoCounters::keyframe_requests_limited)); the receive pipeline asks again with its backoff |
//! | [`MAX_COUNTED_VIEWERS`] | Further viewers of a share are not counted |
//! | [`MAX_QUEUED_VIDEO_REQUESTS`] | A track or a subscription that is given back beyond it is not told to the server, which ends both with the room |
//! | [`MAX_GIVE_BACK_ATTEMPTS`], [`GIVE_BACK_RETRY_MIN`], [`GIVE_BACK_RETRY_MAX`] | A track or a subscription the server said to give back later is given back after the time it named, within these bounds, and at most this often. After that the server keeps it until the session leaves its room. The track of a share's sound the server said to ask for later is asked for again within the same bounds; after that the share goes without its sound |
//! | [`CODEC_ANNOUNCE_RETRY`] | A session whose room refused to be told its video codecs again tells it again after this, as long as they still differ (`video::capability`). A codec comes and goes at most [`MAX_HARDWARE_CODEC_WITHDRAWALS`](crate::video::MAX_HARDWARE_CODEC_WITHDRAWALS) times a run |
//! | [`VIDEO_TICK`], [`VIDEO_DIAGNOSTICS_INTERVAL`] | The pipelines get the connection's statistics this often, and the diagnostics of the video are published at most this often |
//! | One preview picture of a share under way at a time, [`STREAM_PREVIEW_SEND_TIMEOUT`] | The next preview is due an interval after the one before was (`video::still`); one that is not at the server in time is given up ([`VideoCounters::previews_unsent`](crate::VideoCounters::previews_unsent)), and the next is due at its time |
//! | [`MAX_SHOWN_STREAM_PREVIEWS`] | Streams beyond it that a caller says it shows have no preview fetched |
//! | [`MAX_HELD_STREAM_PREVIEWS`] | The preview of a stream the caller no longer shows leaves; each is at most `parties_proto::limits::MAX_TRACK_PREVIEW_LEN` bytes, in memory only |
//! | [`MAX_STREAM_PREVIEW_FETCHES`], [`STREAM_PREVIEW_RETRY`] | Further previews wait for one of the fetches to end; one that could not be fetched is asked for again after this long, while it is still shown |
//! | The queue behind the capture of a share's sound (200 ms: `parties_video::stream_audio::STREAM_AUDIO_QUEUE_FRAMES`) | The capture never waits: frames that do not fit are dropped and counted ([`VideoCounters::sound_frames_dropped`](crate::VideoCounters::sound_frames_dropped)) |
//! | [`STREAM_AUDIO_SEND_QUEUE`], [`STREAM_AUDIO_SEND_BATCH`], [`STREAM_AUDIO_POLL`] | A packet of a share's sound that finds the queue to the session's task full is dropped where it was encoded ([`VideoCounters::sound_packets_unsent`](crate::VideoCounters::sound_packets_unsent)); the task sends this many in one go; the encoding thread looks for sound this often while there is none |
//! | The jitter buffer of a watched stream's sound (16 packets, 320 ms: `parties_audio::jitter::STREAM_MAX_JITTER_PACKETS`) | The oldest packet is evicted; a queue that stays over 100 ms loses a frame every half second until it is back |
//! | [`LIMIT_BACKOFF`], [`LIMIT_FLOOR_FPS`], [`LIMIT_FLOOR_STRIKES`] | An episode of frames the server refused for a role limit lowers the share's ceiling to this share of what it was, down to the floor; this many episodes in a row that can lower nothing end the share with [`ShareEnd::Limit`](crate::ShareEnd::Limit) |
//! | [`LIMIT_RECOVERY`], [`LIMIT_RECOVERY_MAX`], [`LIMIT_RECOVERY_STEPS`] | A lowered ceiling rises by one step after this long without a refusal; a refusal after a rise doubles the wait, up to the longest |
//! | [`LIMIT_EVIDENCE_WINDOW`], [`LIMIT_EVIDENCE_KEPT`], [`MAX_COUNTED_FRAMES`] | What a share counts of the frames it sent, to tell what a refusal was for. A frame beyond the bound pushes the oldest out of the count |
//! | [`LIMIT_REASON_WAIT`] | The step that answers a refusal waits this long for the server's `FramesRefused` event when the stop of a stream was heard first; then it is made from the share's own numbers |
//!
//! # Server query
//!
//! The times are the defaults of [`QueryPolicy`](crate::QueryPolicy), which
//! an engine may be given others of ([`EngineConfig::queries`](crate::EngineConfig::queries)).
//!
//! | Bound | What happens when it is reached |
//! |---|---|
//! | [`MAX_POLLED_PARTIES`] | Saved parties beyond it, in the order of the list, are not asked and have no row in [`QueryState::parties`](crate::QueryState::parties) |
//! | [`MAX_QUERIES_IN_FLIGHT`] | A query that is due, of a saved party or of a lookup, waits until one that is under way has ended. A name the system is still resolving after its query gave up keeps its place until the system answers, so no more than this many names are ever being resolved |
//! | [`QUERY_PERIOD`] | A saved party is asked at most this often, whatever the host does: one that answered is asked again this long after it was asked |
//! | [`QUERY_BACKOFF_MAX`] | A party that does not answer is asked again after [`QUERY_PERIOD`], then after twice as long each time, and never later than this |
//! | [`QUERY_TIMEOUT`] | The query ends without an answer ([`QueryFailure::NoAnswer`](crate::QueryFailure::NoAnswer)) and its sockets are closed: an answer that comes later reaches nobody. The addresses of a name are asked within it, [`ADDRESS_STAGGER`] apart, one datagram each: at most [`MAX_ADDRESSES_PER_NAME`] datagrams a query, and an address whose turn comes after the deadline is not asked |
//! | [`QUERY_RESOLVE_TIMEOUT`] | A name that has not resolved by then counts as a party that does not answer |
//! | [`QUERY_ANSWER_LIFETIME`] | An answer is not held longer. While the party is still asked and stays silent it turns into [`Reach::Silent`](crate::Reach::Silent); otherwise the row is removed and nothing is known |
//! | [`QUERY_SILENCE_LIFETIME`] | What is known of a party that did not answer, or answered with another key, is forgotten after this long without news: the row is removed |
//! | [`QUERY_REPLY_BYTES`] | The most of one datagram that is read as an answer. A longer datagram is not an answer: it is cut and does not verify, or the system refuses to hand it out, which ends the query without an answer |
//! | [`QUERY_NAME_CHARS`] | A name in an answer that is longer, or that breaks another rule of a server's name, is not handed out: the answer has no name |
//! | [`MAX_LOOKUPS_PER_MINUTE`] | The next query of the same [`Lookups`](crate::Lookups) waits until the oldest of the last ones is a minute old |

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

/// How many addresses of one name a connect tries and a server query asks:
/// two of each family when the name has both. The rest of what the system
/// returns is not used.
pub const MAX_ADDRESSES_PER_NAME: usize = 4;

/// How long the attempt at one address of a name runs alone before the
/// next address is tried as well: the "connection attempt delay" of
/// RFC 8305, whose recommended value this is. An attempt that fails
/// earlier starts the next one at once.
pub const ADDRESS_STAGGER: Duration = Duration::from_millis(250);

/// How long the name of a host may take to resolve before a connect.
pub const CONNECT_RESOLVE_TIMEOUT: Duration = Duration::from_secs(10);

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

/// How long the session waits, after the server took it out of its voice
/// room or ended the track of a share without a request of its own, for
/// the event that says why: the server ends the tracks first, then says
/// where the session went, then deletes a room that was deleted, one
/// event after the other. What has not been explained by then was a
/// removal (or, for a track alone, the server ending the share).
pub const LEAVE_CAUSE_GRACE: Duration = Duration::from_secs(1);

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

/// How often at most the log says that the audio devices lost sound: the
/// first time at once, then what came meanwhile.
pub const DROPOUT_LOG_INTERVAL: Duration = Duration::from_secs(10);

/// How many members may have a volume or a local mute of their own, over
/// all sessions.
pub const MAX_USER_AUDIO_ENTRIES: usize = 4_096;

/// How many devices of one direction the state lists.
pub const MAX_LISTED_DEVICES: usize = 64;

/// How long the test sound of the settings page is
/// ([`AudioControl::play_test_sound`](crate::AudioControl::play_test_sound)).
pub const TEST_SOUND: Duration =
    Duration::from_millis(parties_audio::playback::TEST_SOUND_MS as u64);

/// How long after the test sound the output device stays open for it:
/// what the audio worker keeps ahead of the device, the ring between them
/// and the device's own buffer have to play out.
pub const TEST_SOUND_TAIL: Duration = Duration::from_millis(250);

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
/// (`docs/rust-rewrite/03-protocol-v2.md` section 9). A fetch into memory
/// ([`MAX_ACTIVE_INLINE_FETCHES`]) takes one of the four as well: an
/// upload or a download that finds all four taken waits for one.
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

// ---------------------------------------------------------------------
// Attachments shown in place
// ---------------------------------------------------------------------

/// The longest attachment that is fetched into memory to be shown where
/// its message is ([`SessionHandle::inline_attachment`](crate::SessionHandle::inline_attachment)):
/// a photograph of a phone and a screenshot of a large screen fit, a video
/// does not. The whole file is in memory while it arrives.
pub const MAX_INLINE_LEN: u64 = 8 * 1024 * 1024;

/// How many bytes of such attachments an engine keeps in memory: four of
/// the longest, and some hundred screenshots.
pub const INLINE_CACHE_BYTES: usize = 32 * 1024 * 1024;

/// How many such attachments an engine keeps in memory.
pub const MAX_CACHED_INLINE: usize = 256;

/// How many attachments of one session wait to be fetched into memory.
pub const MAX_WANTED_INLINE: usize = 64;

/// How many attachments of one session are fetched into memory at once.
/// Each takes one of the four file streams of the connection, and only one
/// that no upload or download uses.
pub const MAX_ACTIVE_INLINE_FETCHES: usize = 2;

/// How many hashes an engine remembers no file came for.
pub const MAX_MISSING_INLINE: usize = 256;

/// How long an attachment that did not come is not asked for again.
pub const INLINE_RETRY_AFTER: Duration = Duration::from_secs(60);

// ---------------------------------------------------------------------
// Pictures on disk
// ---------------------------------------------------------------------

/// How many files the cache on disk holds ([`crate::cache`]), whatever its
/// limit in bytes: what the index of the cache holds in memory is bounded
/// by it (some hundred bytes a file). A profile picture is usually some
/// ten kilobytes, so the count is reached before the largest limit is.
pub const DISK_CACHE_MAX_FILES: usize = 32_768;

/// The longest content the cache on disk holds: the longest attachment
/// that is fetched into memory. A profile picture is far shorter. The
/// file of it is longer by what sealing adds, a nonce and a tag.
pub const DISK_CACHE_MAX_FILE_LEN: u64 = MAX_INLINE_LEN;

/// How many profile pictures are looked for on disk in one go.
pub const DISK_LOOKUP_BATCH: usize = 32;

/// How old the use a file records has to be before a read records a new
/// one. A read is then a write once a day at most, and the order in which
/// files go is off by no more than a day across runs. Within a run the
/// order is exact: it is kept in memory.
pub const DISK_CACHE_RECORD_AFTER: Duration = Duration::from_secs(24 * 60 * 60);

/// How long nothing is written to the cache on disk after a write failed:
/// a full disk is not written to once for every picture.
pub const DISK_CACHE_REST: Duration = Duration::from_secs(60);

/// How old a file that was being written has to be before a start removes
/// it: far longer than a write takes, so that the file of a second client
/// that runs on the same folder is left alone.
pub const DISK_CACHE_PART_STALE: Duration = Duration::from_secs(60 * 60);

// ---------------------------------------------------------------------
// Video
// ---------------------------------------------------------------------

/// How many streams a session watches at once: the number of video tracks
/// the server lets one session subscribe to. The C++ client had no bound
/// of its own; every watched stream is a decoder and two threads.
pub const MAX_WATCHED_STREAMS: usize = 16;

/// How many video streams of one voice room have a row.
pub const MAX_STREAM_ROWS: usize = 256;

/// How many streams a caller can show the preview picture of at once
/// ([`VideoControl::show_previews`](crate::VideoControl::show_previews)):
/// the tiles of a room that fit a window. Only these are fetched.
pub const MAX_SHOWN_STREAM_PREVIEWS: usize = 32;

/// How many preview pictures of streams a session holds, in memory and
/// nowhere else: those the caller shows, and of the others the ones that
/// still fit. With the most a preview is long
/// (`parties_proto::limits::MAX_TRACK_PREVIEW_LEN`, 384 KiB) that is 12 MiB.
pub const MAX_HELD_STREAM_PREVIEWS: usize = MAX_SHOWN_STREAM_PREVIEWS;

/// How many preview pictures a session fetches at once: each is a bulk
/// stream, and the chat's pages travel on those too.
pub const MAX_STREAM_PREVIEW_FETCHES: usize = 2;

/// How long a session waits before it asks again for a preview picture it
/// could not fetch.
pub const STREAM_PREVIEW_RETRY: Duration = Duration::from_secs(10);

/// How long the preview picture of a share may take to reach the server.
/// One that takes longer is given up: the next is due at its time.
pub const STREAM_PREVIEW_SEND_TIMEOUT: Duration = Duration::from_secs(20);

/// How many encoded frames wait between a send pipeline and the task that
/// opens their streams. In steady state none waits: the pipeline admits a
/// frame only while little is outstanding.
pub const VIDEO_EGRESS_QUEUE: usize = 8;

/// How many frames of one share are under way at once, each on a stream of
/// its own: half of the unidirectional streams the server grants a client
/// (`docs/rust-rewrite/03-protocol-v2.md` section 9), so that a screen and
/// a camera together stay within them.
pub const MAX_FRAMES_IN_FLIGHT: usize = 32;

/// How long the session waits for the server to close the connection
/// after the server ended the control stream.
///
/// A server that ends a session (it stops, or it removes the member) ends
/// the control stream first, so that its last events arrive, and then
/// closes the connection with the code that says why
/// (`docs/rust-rewrite/03-protocol-v2.md` section 10). The close follows the
/// end of the stream by a round trip; this is that, with room.
pub const CONTROL_END_GRACE: Duration = Duration::from_secs(2);

/// How long a session that leaves waits for the server to answer.
///
/// A session that is disconnected, closed with the engine, or dropped
/// leaves: it finishes its side of the control stream, and the server ends
/// the session and then finishes its own side
/// (`docs/rust-rewrite/03-protocol-v2.md` section 10). When that end
/// arrives, the session is over on the server too, and the connection is
/// closed with `NORMAL`. A server that does not answer in this time (a
/// build from before the answer, a server that is gone) gets the close
/// anyway; it costs this wait and nothing else. On a working path the
/// answer takes a round trip.
pub const LEAVE_TIMEOUT: Duration = Duration::from_secs(1);

/// How long a frame may take from the opening of its stream to the peer's
/// acknowledgement of all of it.
pub const VIDEO_SEND_TIMEOUT: Duration = Duration::from_secs(5);

/// How long the codec and the size of a share's frames wait to be
/// announced again after an announcement that did not get through (the
/// server said to wait, or did not answer).
pub const ANNOUNCE_RETRY: Duration = Duration::from_secs(1);

/// How many frame streams of the server a session reads at once: the
/// unidirectional streams a client grants the server (section 9).
pub const MAX_INCOMING_FRAMES: usize = 64;

/// How many bytes of frames that have not arrived whole a session holds:
/// 16 MiB, the bound the server has for a publisher's frames (section 9).
/// A frame is at most 4 MiB, and a frame of a megabit stream a few
/// kilobytes.
pub const VIDEO_INGRESS_BYTES: usize = 16 * 1024 * 1024;

/// How long a frame stream may take to say its track and its frame
/// header.
pub const VIDEO_HEADER_TIMEOUT: Duration = Duration::from_secs(5);

/// How long a frame may take to arrive whole after its header.
pub const VIDEO_FRAME_TIMEOUT: Duration = Duration::from_secs(10);

/// How many sessions are counted as watching one share of the user.
pub const MAX_COUNTED_VIEWERS: usize = 4_096;

/// How many requests of the video that nobody waits for (a track or a
/// subscription given back) wait for the end of a round of the session's
/// task.
pub const MAX_QUEUED_VIDEO_REQUESTS: usize = 64;

/// How often a track or a subscription is given back again after the
/// server said to wait (`UnpublishTrack` and `PublishTrack` share one rate
/// class, so a member who starts and stops shares quickly runs into it).
pub const MAX_GIVE_BACK_ATTEMPTS: u8 = 5;

/// The shortest wait before a track or a subscription is given back
/// again.
pub const GIVE_BACK_RETRY_MIN: Duration = Duration::from_millis(200);

/// The longest wait before a track or a subscription is given back again,
/// whatever the server named.
pub const GIVE_BACK_RETRY_MAX: Duration = Duration::from_secs(5);

/// How long a session waits before it tells its room its video codecs
/// again after the server refused to be told (`JoinVoice` shares a rate
/// class of one a second with `PublishTrack` and others).
pub const CODEC_ANNOUNCE_RETRY: Duration = Duration::from_secs(2);

/// How often the pipelines of a session are given the connection's
/// statistics, and a source that ended is noticed.
pub const VIDEO_TICK: Duration = Duration::from_millis(100);

/// How often the diagnostics of a session's video are sampled and
/// published. The pipelines publish their own statistics every 250 ms.
pub const VIDEO_DIAGNOSTICS_INTERVAL: Duration = Duration::from_millis(500);

/// How long the thread that encodes the sound of a share sleeps when its
/// capture has delivered nothing: a quarter of a frame of 20 ms, so that a
/// frame waits for its encoder far less than it took to capture. The
/// capture itself is never held up: between the two is the queue of
/// `parties_video::stream_audio` (200 ms; what does not fit is dropped and
/// counted in [`VideoCounters::sound_frames_dropped`](crate::VideoCounters::sound_frames_dropped)).
pub const STREAM_AUDIO_POLL: Duration = Duration::from_millis(5);

/// How many encoded packets of a share's sound wait for the session's
/// task: 160 ms. The task takes them as they come; beyond this a packet is
/// dropped where it was encoded and counted
/// ([`VideoCounters::sound_packets_unsent`](crate::VideoCounters::sound_packets_unsent)),
/// because sound that late is not worth sending.
pub const STREAM_AUDIO_SEND_QUEUE: usize = 8;

/// How many packets of a share's sound the session's task sends in one
/// go before it turns to its other inputs.
pub const STREAM_AUDIO_SEND_BATCH: usize = 4;

/// How many streams may have a volume or a mute of their own, over all
/// sessions: one more is refused with
/// [`AudioError::TooManyUsers`](crate::AudioError::TooManyUsers).
pub const MAX_STREAM_AUDIO_ENTRIES: usize = 1_024;

/// What is left of a share's ceiling (its bitrate, or its frame rate)
/// after an episode of frames the server refused for a limit of the
/// member's roles, as numerator and denominator: seven tenths. The server
/// tolerates five quarters of a limit, so a share that was just over that
/// lands at seven eighths of the limit.
pub const LIMIT_BACKOFF: (u32, u32) = (7, 10);

/// The lowest frame rate refusals bring a share down to, in frames a
/// second (or the share's own, where that is lower). The lowest bitrate
/// is the lowest a pipeline encodes at, `parties_media::VIDEO_MIN_BITRATE`.
pub const LIMIT_FLOOR_FPS: u32 = 5;

/// How many episodes of refusals in a row that can lower nothing end a
/// share with [`ShareEnd::Limit`](crate::ShareEnd::Limit): it cannot get
/// under the limit.
pub const LIMIT_FLOOR_STRIKES: u32 = 3;

/// How long a share stays without a refusal before a lowered ceiling
/// rises by one step.
pub const LIMIT_RECOVERY: Duration = Duration::from_secs(30);

/// The longest wait before a lowered ceiling rises: the wait doubles with
/// every refusal that follows a rise.
pub const LIMIT_RECOVERY_MAX: Duration = Duration::from_secs(480);

/// How many steps take a ceiling from nothing back to its clamp: a step up
/// is an eighth of the clamp.
pub const LIMIT_RECOVERY_STEPS: u32 = 8;

/// How far back a share's own count of what it sent reaches, for telling
/// what a refusal was for: two seconds, the window of the server's bitrate
/// check (`parties_proto::limits::VIDEO_BITRATE_WINDOW`). The frame rate
/// is counted over the last second of it, the window of the server's
/// frame-rate check.
pub const LIMIT_EVIDENCE_WINDOW: Duration = parties_proto::limits::VIDEO_BITRATE_WINDOW;

/// How much longer than [`LIMIT_EVIDENCE_WINDOW`] that count is kept: the
/// numbers of the moment a refusal came in are read when its step is
/// made, a moment later ([`LIMIT_REASON_WAIT`] and a tick).
pub const LIMIT_EVIDENCE_KEPT: Duration = Duration::from_secs(1);

/// How many frames that count holds: three seconds at the highest frame
/// rate of a pipeline, with room. A frame beyond it pushes the oldest
/// out.
pub const MAX_COUNTED_FRAMES: usize = 512;

/// How long the step that answers a refusal waits for the server to say
/// what it refused for (`FramesRefused`), when the stop of a stream was
/// heard before the event. The pipeline holds for a second at least, so
/// the step is made well before the keyframe that ends the hold. A server
/// that sends no such event costs this wait and nothing else.
pub const LIMIT_REASON_WAIT: Duration = Duration::from_millis(300);

// ---------------------------------------------------------------------
// Server query
// ---------------------------------------------------------------------

/// How many saved parties are asked how they are. The client database
/// holds up to 256; a list that long is not looked at as a whole.
pub const MAX_POLLED_PARTIES: usize = 64;

/// How many server queries are under way at once, those of the saved
/// parties and those of the lookups together.
pub const MAX_QUERIES_IN_FLIGHT: usize = 8;

/// How often a saved party that answers is asked. The 1.x client asked
/// every 3 s; a server answers one source twice a second
/// (`docs/rust-rewrite/03-protocol-v2.md` section 8), and several clients
/// may share one address.
pub const QUERY_PERIOD: Duration = Duration::from_secs(5);

/// The longest wait between two queries of a party that does not answer.
pub const QUERY_BACKOFF_MAX: Duration = Duration::from_secs(60);

/// How long a query waits for its answer. The 1.x client waited 800 ms; a
/// round trip over a bad link takes longer.
pub const QUERY_TIMEOUT: Duration = Duration::from_secs(2);

/// How long the name of a host may take to resolve before a query.
pub const QUERY_RESOLVE_TIMEOUT: Duration = Duration::from_secs(3);

/// How long an answer is held: three periods, so that two queries in a row
/// whose datagrams were lost do not turn a party off.
pub const QUERY_ANSWER_LIFETIME: Duration = Duration::from_secs(15);

/// How long it is held that a party did not answer: longer than the longest
/// wait between two queries, so that a party that stays silent stays known
/// as silent while it is asked.
pub const QUERY_SILENCE_LIFETIME: Duration = Duration::from_secs(75);

/// The most bytes of a datagram that are read as an answer: twice the
/// longest reply of this version of the protocol, the room the transport
/// leaves for fields of a later minor version
/// (`parties_transport::query_server`).
pub const QUERY_REPLY_BYTES: usize = 2 * parties_proto::query::MAX_REPLY_LEN;

/// The longest name an answer hands out, in characters: the longest name
/// of a server (`docs/rust-rewrite/03-protocol-v2.md` section 9, "Text").
pub const QUERY_NAME_CHARS: usize = parties_proto::limits::MAX_NAME_CHARS;

/// How many queries one [`Lookups`](crate::Lookups) sends in a minute: the
/// join dialog of a window, whatever is typed into it.
pub const MAX_LOOKUPS_PER_MINUTE: usize = 20;
