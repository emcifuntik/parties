//! The client engine of Parties 2.0.
//!
//! This crate is the middle layer of
//! `docs/architecture/08-client-design.md` section 1: the shell knows the
//! operating system, the UI knows how things look, the core knows
//! everything else. It has no UI dependency and runs headless: the window,
//! the test kit's bot and `partiesctl` are all "a client that drives an
//! [`Engine`]".
//!
//! Four passes are in it: the control plane, voice, the text side, and
//! video. With them a client without a window can sit in a voice room,
//! send its microphone and hear the others, share a screen or a camera
//! there and watch the streams of the others, read and write the chat of a
//! channel, search it, send and fetch files, and show profile pictures. A
//! fifth, small one asks servers how they are without connecting to them.
//!
//! | Module | Document, section | What it holds |
//! |---|---|---|
//! | [`engine`] | 08, 2 | [`Engine`]: the sessions, the microphone owner, [`StateReader`] |
//! | [`connect`] | 04, 4 | [`ServerRef`], [`Connect`], [`TrustPrompt`]: which key is trusted, and what is pinned |
//! | [`session`] | 08, 2; 02, 6; 03, 6 | One task per server connection; [`SessionHandle`], [`SessionReader`], [`ChangeStream`]. The task also sends and receives the session's voice datagrams, and publishes, subscribes and announces for its video |
//! | [`state`] | 03, 5.3 and 5.5 | [`SessionState`]: the mirror of a server's state, with the streams of the user's room ([`VideoStream`]) and the user's shares ([`Share`]); [`Change`]; [`VoiceDiagnostics`] |
//! | [`chat`] | 03, 5.6; 08, 2 | [`Chat`]: the window of an open chat, as rows ([`ChatMessage`]); what is typed, read and sent ([`NewMessage`], [`Delivery`], [`ChatError`]); [`ChatDiagnostics`] |
//! | [`transfer`] | 03, 7 | [`Transfer`]: an upload or a download as a row, with its progress; [`NewUpload`], [`TransferError`]. [`transfer::inline`]: an attachment fetched into memory to be shown in place ([`InlineLookup`]), and the cache it is kept in |
//! | [`pictures`] | 13, 3 | Profile pictures by hash: [`PictureLookup`], the cache of the engine, the checks of the user's own picture |
//! | [`cache`] | 08, 2 and 6.4 | The pictures kept on disk behind the two caches in memory, within a limit, sealed with a key their server gives at sign-in and in a folder of that server: [`CacheControl`], which is [`Engine::picture_cache`], [`CacheUsage`] |
//! | [`audio`] | 08, 2 and 4 | [`AudioControl`], which is [`Engine::audio`]: devices, settings, push-to-talk, members' volumes, the input meter. [`AudioHost`]: where the devices come from |
//! | [`video`] | 08, 2 and 5; 03, 6.3 | [`VideoControl`], which is [`Engine::video`]: what can be shared, sharing and watching, the picture slots ([`VideoFrames`]). [`VideoHost`]: where sources and codecs come from. The pure parts: the state machine of a share, the subscriptions, the routing of frames |
//! | `voice` (private) | 03, 6; 08, 2 | The decisions of the voice path as pure logic: the owner of the microphone, the gating table, speaking with hysteresis, the datagram backlog gate, loss and order |
//! | [`diagnostics`] | 08, 6.4 and 9 | [`DiagnosticsControl`], which is [`Engine::diagnostics`]: what is sampled only while a diagnostics view is on show. [`SessionDiagnostics`]: the connection of a session and the counts of its audio tracks |
//! | [`request`] | 03, 5.1, 5.4 and 7 | [`Request`] and [`BulkRequest`]: every request of the protocol with its typed result |
//! | [`query`] | 03, 8; 04, 2 | [`QueryControl`], which is [`Engine::queries`]: how the saved parties are that the engine is not connected to, while somebody looks at them ([`QueryState`], [`Reach`]), and one-off queries for an address the user named ([`Lookups`]). [`QueryPolicy`]: its times |
//! | [`reconnect`] | 08, 2; 03, 10 | [`Reconnect`]: backoff and flap guard as a pure state machine, keyed off close codes |
//! | [`platform`] | 08, 2 | [`PlatformServices`]: the seam to the shell, with the audio devices and the video host |
//! | [`error`] | 02, 7 | [`RequestError`] (the status codes, typed), [`ConnectError`] |
//! | [`limits`] | | Every bound, and what happens when it is reached |
//!
//! # State out, commands in
//!
//! Each session is one tokio task, the single writer of that session's
//! state. Nothing else can change it:
//!
//! - **State out.** [`SessionReader::snapshot`] gives the whole state as an
//!   `Arc<SessionState>`: immutable, and cheap to take, because every
//!   collection shares its rows ([`Table`]). [`SessionReader::changes`]
//!   gives a [`ChangeStream`] of [`ChangeBatch`]es that name the rows that
//!   changed, collection by collection, so a list view updates rows and not
//!   whole lists. Snapshots travel on a `tokio::sync::watch` channel (the
//!   latest wins), changes on a bounded `tokio::sync::broadcast` channel.
//!   The session never waits for a reader: one that falls behind is told to
//!   read the snapshot again ([`Update::Resync`]).
//! - **Commands in.** [`Engine::request`] and [`Engine::fetch`] queue a
//!   command for the session's task and wait for the answer. The queue is
//!   bounded ([`limits`]).
//!
//! No lock is held across an `await`. The locks there are (the list of
//! sessions, the owner of the microphone, the client database, what is
//! wanted of the audio, the two ends of the audio worker's packet queues,
//! the picture cache, the picture slots of the video, the routes of
//! incoming frames, the budget of keyframe requests) guard plain data, and
//! the database is only touched on the blocking pool.
//!
//! # Chat, files and pictures
//!
//! The chat of a channel is state like the rest, and the calls that change
//! it are on the [`SessionHandle`].
//!
//! - **A chat is a window.** [`SessionHandle::open_chat`] puts a [`Chat`]
//!   into [`SessionState::chats`]: a bounded run of the channel's messages,
//!   newest page first, kept current row by row from the events of the
//!   server ([`Change::Message`]). [`SessionHandle::load_older`] pages
//!   back. A session has a bounded number of chats open; the events of
//!   every other channel only move its unread marker
//!   ([`SessionState::read_states`]).
//! - **A send is a row at once.** [`SessionHandle::send_message`] checks
//!   the text with the rules the server applies (`parties_proto::text`)
//!   and adds the message to the window as [`Delivery::Sending`]. The
//!   answer of the server replaces the row, a refusal or a timeout turns
//!   it to [`Delivery::Failed`] with the reason, and the event that
//!   announces the message to everybody never makes a second row,
//!   whichever arrives first. A server that says to wait (slow mode) is
//!   obeyed: [`Chat::send_blocked_until`].
//! - **Reading is debounced.** [`SessionHandle::mark_read`] moves the
//!   marker at once and tells the server after a short wait, once.
//! - **After a reconnect** every open window is brought up to date with
//!   the newest page: when it reaches back to what the window held the gap
//!   is closed, otherwise the page replaces the window.
//! - **Files move beside the session, not through it.** An upload or a
//!   download is a row of [`SessionState::transfers`]; its bytes go from
//!   disk to the stream and back in a task of its own, 64 KiB at a time,
//!   hashed on the way. A lost connection is resumed, a cancelled transfer
//!   leaves nothing, and a download gets the caller's path only when it is
//!   whole and has the hash of its attachment
//!   ([`SessionHandle::upload`], [`SessionHandle::download`]).
//! - **Pictures are asked for by hash.** [`SessionHandle::picture_of`]
//!   answers at once with the bytes or "not yet"; [`Change::Picture`] says
//!   when to ask again. The user's own picture is [`Engine::set_picture`].
//! - **An attachment that is shown in place is fetched into memory.**
//!   [`SessionHandle::inline_attachment`] answers at once with the file,
//!   "not yet" or "not to be had"; [`Change::Inline`] says when to ask
//!   again. Only a file of at most 8 MiB, each file once whatever the
//!   number of messages and servers that carry it, two at a time and never
//!   on a file stream an upload or a download of the user waits for, kept
//!   in a cache of 32 MiB that drops what was asked for longest ago
//!   ([`transfer::inline`]). The engine fetches only what it is asked for:
//!   which attachments are on show is the caller's to know.
//!
//! # Voice
//!
//! The user is in one voice room at a time, whatever the number of
//! servers. The session whose room that is has the microphone
//! ([`EngineState::microphone`]): it alone sends and plays. Joining a room
//! on another server moves the microphone, and the session that had it
//! leaves its room.
//!
//! ```text
//! microphone ─▶ audio worker (parties-audio): echo cancellation, suppression, gain, gate, Opus ─▶ session task ─▶ datagrams
//! speakers   ◀─ audio worker (parties-audio): jitter buffers, mixer   ◀─ session task ◀─ datagrams
//! ```
//!
//! - **One audio service per engine** ([`Engine::audio`]). It owns the
//!   devices and the audio worker of `parties-audio`; they run while the
//!   user is in a voice room and at no other time. Devices come from the
//!   platform ([`PlatformServices::audio_host`]); a client without one, and
//!   every test, runs on synthetic ones ([`AudioHost::synthetic`]).
//! - **The session task is still the single writer.** It asks the server
//!   for the microphone's track once it is in a room, takes encoded
//!   packets off the worker's queue, and hands received ones to it. One
//!   rule decides whether either flows: the user's mute and deafen, a
//!   moderator's, the room, the track, the input gate. A voice datagram
//!   leaves through the datagram backlog gate: voice that would be late is
//!   dropped, not queued.
//! - **Nothing a server sends is trusted here either.** A datagram that
//!   does not decode, a track the mirror does not list in the user's room,
//!   a track over its rate: dropped and counted
//!   ([`VoiceDiagnostics`]).
//! - **What the window needs** is state: who is speaking
//!   ([`SessionState::speaking`], [`Change::Speaking`]), the input meter
//!   ([`AudioControl::levels`]), the devices and what is wrong with them
//!   ([`AudioState`]), and per session the round-trip time and what became
//!   of its datagrams ([`SessionReader::voice_diagnostics`]). While a
//!   diagnostics view is on show ([`Engine::diagnostics`]), also the
//!   connection of each session and the counts of each track it receives
//!   ([`SessionReader::session_diagnostics`]), and what the jitter buffer
//!   of each track did ([`AudioControl::playout`]).
//! - **Mute and deafen** take effect at once and are the user's: the
//!   server is told, and a refusal puts them back
//!   ([`SessionHandle::set_muted`]). A reconnect returns to the room with
//!   them.
//!
//! # Video
//!
//! A share goes into the voice room the user is in, and the streams to
//! watch are those of that room ([`SessionState::streams`]).
//!
//! ```text
//! source ─▶ send pipeline (parties-video) ─▶ egress task ─▶ one stream per frame ─▶ server
//! server ─▶ one stream per frame ─▶ ingress task: route by track ─▶ receive pipeline (parties-video) ─▶ picture slot
//! ```
//!
//! - **One video service per engine** ([`Engine::video`]). Sources and
//!   codecs come from the platform ([`PlatformServices::video_host`]); a
//!   client without one, and every test, shares test patterns and runs on
//!   the software codecs ([`VideoHost::synthetic`]): no screen, no camera,
//!   no GPU. A share starts on the blocking pool, because a capture may
//!   take seconds to open; every start has a generation, and a start that
//!   was overtaken (the user stopped, the room changed) is dropped when
//!   it comes back.
//! - **One screen and one camera** at a time ([`ShareKind`]), with the
//!   settings of the share dialog ([`ShareSettings`]). The limits of the
//!   member's roles are applied before the server is asked and again when
//!   they change ([`Share::applied`]): the frame rate and the bitrate are
//!   clamped, the picture is scaled under the height; the server refuses
//!   a member without the permission, and one that shares as many streams
//!   as its roles allow. Whether the roles' height is why a share goes
//!   out smaller than it was captured is said from the diagnostics
//!   ([`Share::height_held_by_roles`], [`SentStream::captured`]).
//! - **A share whose frames the server refuses backs off.** The server
//!   holds the frames themselves to the limits, and tells the publisher
//!   of what it refused (`FramesRefused`, and the stop of the frame's
//!   stream when that arrives in time). The share then sends nothing for
//!   a second or more, goes on from one keyframe, and lowers the ceiling
//!   of its bitrate or of its frame rate to seven tenths; the ceiling
//!   rises again when the refusals stop, never above what the limits
//!   leave, and is in the diagnostics next to the configured one
//!   ([`ShareCeiling`]). A share that cannot get under the limit ends
//!   with [`ShareEnd::Limit`].
//! - **A format is announced before it is sent.** The first frame of an
//!   encoder names its codec and size; the session tells the server
//!   (`UpdateTrack`) and sends frames of that format only once the server
//!   has confirmed it.
//! - **Watching is the user's choice**, of at most
//!   [`MAX_WATCHED_STREAMS`](limits::MAX_WATCHED_STREAMS) streams
//!   ([`VideoControl::watch`]). The pictures of a watched stream are read
//!   from the latest-frame slot of `parties-video`
//!   ([`VideoControl::frames`]), without waiting. The user's own share is
//!   shown as it was captured, without the encoder and the network; a
//!   capture on the GPU as a small copy read back to memory, at most
//!   1280 x 720, at the frame rate of the share (`parties_video::preview`).
//! - **A screen is shared with its sound, and watching is hearing.** The
//!   sound of a shared screen or window is a track of its own, linked to
//!   the share's: captured by the platform
//!   ([`VideoHost::with_stream_audio`]), encoded as stereo Opus and sent
//!   as audio datagrams; a share goes on without it when it cannot be had
//!   ([`Share::sound`]). A viewer plays it through the playback chain of
//!   the engine's audio as a mix of its own (no gain control, a jitter
//!   buffer of 60 ms, in the reference of echo cancellation, silent while
//!   deafened), at the volume set for that stream
//!   ([`AudioControl::set_stream_volume`]). The pictures of a watched
//!   stream can be turned off while the sound goes on
//!   ([`VideoControl::set_pictures`]): the server then sends the sound
//!   alone, and nothing of a stream that has none.
//! - **Frames do not pass through the session task.** Two tasks per
//!   connection move them, each frame on a stream of its own, and report
//!   what became of every frame sent to its pipeline exactly once.
//! - **Nothing a server sends is trusted here either.** A frame of a track
//!   the user does not watch is turned away after its header; frames that
//!   are too long, too slow or more than the session holds are dropped.
//!   All of it is counted ([`VideoCounters`]), and the connection stays.
//! - **Nothing outlives its room or its connection**: leaving the room,
//!   a lost connection, the end of the session or of the engine stop
//!   every share and every subscription
//!   ([`Change::ShareEnded`]). After a reconnect the session is back in
//!   its room and lists the streams there; it shares and watches nothing
//!   until asked again.
//! - **A leave says who caused it.** The server does not name who took
//!   the user out of a room; the session reads it from its own requests
//!   and the order of the server's events: the user, a room of another
//!   party, a move, a removal, a deleted room ([`LeaveCause`],
//!   [`Change::LeftRoom`]). A share that ended with the room says the same
//!   ([`ShareEnd::LeftRoom`]).
//! - **What the window needs** is state: the streams of the room and
//!   whether the user watches them, the user's shares, who watches them
//!   ([`VideoStream::viewers`]), and per stream the statistics of its
//!   diagnostics card ([`SessionReader::video_diagnostics`]).
//!
//! # Server query
//!
//! A server answers one small signed datagram about itself to anybody who
//! asks, without a connection: its name, and when its operator allows it
//! how many are signed in, how many it admits and whether a new identity
//! needs a join credential
//! (`docs/architecture/03-protocol-v2.md` section 8).
//!
//! - **Two things are asked, and nothing else.** The saved parties the
//!   engine has no session with, while the host says that somebody looks
//!   at them ([`QueryControl::set_watching`]); and an address the user
//!   named, once ([`Lookups::ask`]). An engine that is not told that
//!   somebody looks sends nothing.
//! - **What the saved parties answered is state**
//!   ([`QueryState::parties`]): online with what the party told, silent,
//!   or answered with another key. A party the engine has a session with
//!   has no row: the session knows more.
//! - **An answer is trusted as far as its signature goes.** A saved party
//!   is asked with the key pinned for it, and only an answer that key
//!   signed is the party's ([`Reach::Online`]); anything else that
//!   answers at its address is [`Reach::WrongKey`], and nothing it said
//!   is kept. A party without a pin is not asked. An address without a
//!   key gets an answer nobody vouches for
//!   ([`ServerAnswer::verified`]): a line of text for a dialog, which
//!   pins nothing and stores nothing. The name in an answer is handed out
//!   only when it is a server's name by the rules of the protocol.
//! - **Bounded and paced** ([`limits`], "Server query"): so many queries
//!   under way, one a party a period, less and less often for a party
//!   that does not answer, a timeout, answers that expire, and so many
//!   lookups a minute for one dialog. The request is the protocol's 512
//!   bytes, an answer is taken only from the address asked and only with
//!   the token of its query, and a name is resolved on the blocking pool
//!   in bounded time. Its addresses are asked a few at most, staggered,
//!   within the query's time, as a connect tries them ([`Resolver`]).
//!
//! # Example
//!
//! ```no_run
//! use std::sync::Arc;
//!
//! use parties_core::{Connect, Engine, HeadlessPlatform, ServerRef, Update};
//! use parties_identity::JoinLink;
//! use parties_proto::v2;
//! use parties_store::Store;
//! use parties_transport::handshake::client::ClientInfo;
//!
//! # async fn example() -> Result<(), Box<dyn std::error::Error>> {
//! // The client database holds the identity; the platform holds the
//! // keystore with its secret.
//! let platform = Arc::new(HeadlessPlatform::in_memory(ClientInfo::default()));
//! let engine = Engine::new(platform, Store::open_in_memory()?)?;
//!
//! // A join code names the server's key by its hash: authenticated first
//! // contact. Its link is another spelling of it.
//! let link = JoinLink::read("parties://example.org:7800/j/7KQ2M-9X01T#h=...")?;
//! let session = match engine.connect(ServerRef::link(&link)?).await? {
//!     Connect::Connected(session) => session,
//!     // Without a code the user compares the six words first.
//!     Connect::TrustNeeded(prompt) => {
//!         println!("{}", prompt.words());
//!         prompt.accept(true).await?
//!     }
//! };
//!
//! // Changes first, then the snapshot they continue from.
//! let reader = engine.state().session(session).ok_or("the session is gone")?;
//! let mut changes = reader.changes();
//! let state = reader.snapshot();
//! println!("{} channels", state.channels.len());
//!
//! // A request returns its typed result, or a typed error.
//! let channel = engine
//!     .request(session, v2::CreateChannel { name: "lounge".into(), ..Default::default() })
//!     .await?;
//! println!("created channel {}", channel.id);
//!
//! while let Some(update) = changes.next().await {
//!     match update {
//!         Update::Batch(batch) if batch.revision > state.revision => { /* update rows */ }
//!         Update::Batch(_) => {}
//!         Update::Resync => { /* read the snapshot again */ }
//!     }
//! }
//! # Ok(())
//! # }
//! ```
//!
//! # Untrusted input
//!
//! A server is not trusted. Nothing it sends makes this crate panic: a
//! snapshot is taken as it is, an event about something the mirror does
//! not hold changes nothing, an answer without its result is
//! [`RequestError::MalformedResponse`]. A server that sends events out of
//! order, or more rows than a mirror may hold, has its connection closed
//! with `PROTOCOL_VIOLATION`. Text of a server (names, topics, reasons,
//! status messages, messages of the chat, file names) is kept as data and
//! never interpreted; it is not written to logs, and no path is made of a
//! file name.
//!
//! The text side adds input that is checked row by row. A message, an edit
//! or a reaction that breaks a rule of the protocol, a page with more
//! messages than were asked for, a picture that is not the bytes of its
//! hash, a download with other or more bytes than its attachment: each is
//! dropped and counted ([`ChatDiagnostics`]), the windows and caches stay
//! within their bounds ([`limits`]), and the connection stays open.
//!
//! # Not in these passes
//!
//! - Of video: the sound of a share and its pictures are on one clock (a
//!   picture is shown when the sound captured with it is played:
//!   `parties_video::receive::sound_sync`), measured on loopback and
//!   through an impaired relay with synthetic sources only: what a
//!   platform's capture stamps, and what an output device does with a
//!   sample after it took it, are not measured, and nothing delays the
//!   sound for pictures that come after it.
//!   A picture on the GPU is scaled on its device by the scaler
//!   its source gives ([`OpenedSource::scaler`](video::OpenedSource));
//!   one of a source without a scaler goes at its captured size, and a
//!   capture higher than the roles allow then ends when the server
//!   refuses its size ([`ShareEnd::Limit`]). The system's video host
//!   ([`VideoHost::system`]) shared a real screen and decoded it for a
//!   viewer with NVDEC; its cameras have not run. A bound on
//!   hardware decoders per device class. The small pictures of a share
//!   picker ([`Thumbnails`]) are taken with GDI on Windows and are the
//!   test patterns elsewhere; the pictures of real windows were not run.
//!   Keeping the share settings between runs. A freeze is said with what
//!   it was (the sender, the network, lost frames, the decoder:
//!   `parties_video::freeze`); a stall of the window that draws the
//!   pictures is not seen by the engine.
//! - Of audio: a sound board. Music is sent
//!   ([`VideoControl::share_music`]) and played with a volume and a mute
//!   of its own for each member ([`AudioControl::set_music_volume`]); it
//!   ran on the synthetic capture of the tests only, never on what a
//!   real machine plays, and it is not started again after a reconnect.
//!   Cues (the sounds of joining, leaving, muting). Per-member
//!   compression. The
//!   push-to-talk key and its release delay, which are the shell's
//!   ([`AudioControl::set_talking`] is what it calls). Echo cancellation
//!   and automatic gain are there ([`AudioSettings`]) and were never heard
//!   on real devices: the listening test of decision D-16 is still to be
//!   done.
//! - Of the diagnostics: the memory of the process is the platform's to
//!   say ([`PlatformServices::process_memory`]); the desktop shell says it
//!   on Windows, and no other platform does yet. What the echo canceller and the automatic gain do while
//!   they run (the delay found, the gain applied): `parties-audio` knows
//!   both on its worker's thread and publishes neither.
//! - Keeping the volumes of members and the local mutes: the client
//!   database has no row for them yet, so a caller sets them after it
//!   connects.
//! - Of the chat: keeping its text between runs. The client database has no
//!   place for drafts or for the history, so a chat starts from the
//!   server each time; only the pictures of members and the images that
//!   are shown in place are kept, on disk ([`cache`]), sealed, and only
//!   for an engine that was given a folder for them. Bringing a window up to date that does not follow
//!   its chat (one that was moved back in time) after a reconnect: it
//!   stays as it was until it is moved. Telling a message that was sent
//!   and whose answer was lost from one that never arrived: the protocol
//!   has no key to send a message twice with, so such a message fails and
//!   a retry may post it again. Holding a message back by the slow mode of
//!   its channel before the server says so. Notifications, which are the
//!   shell's.
//! - Of files: thumbnails. The protocol has none, so an image that is
//!   shown in place is fetched whole ([`transfer::inline`]), and decoding
//!   and scaling it is the caller's. The media type of an upload, which
//!   the caller names and the server finds for itself.
//! - Of pictures: decoding. The engine reads the header of a picture for
//!   its format and size and hands out the file.
//! - Validating the text of the requests outside the chat before they are
//!   sent (`parties_proto::text`): the server validates, and refuses with
//!   [`RequestError::Invalid`].
//! - Rotation statements: a client follows only the statements it holds
//!   before it connects, and nothing stores any yet.
//! - Hardware keys and keys in a passkey that is not unlocked on this
//!   device: the session signs in with the software key of the identity.
//! - The identity level: the counter of `Authenticate` is sent as 0.
//! - Of the server query: a browser of servers nobody named (the query
//!   asks the parties the user saved and the addresses they name; nothing
//!   lists others); asking a party the engine has a session with that is
//!   disconnected for good; keeping the name a verified answer carries on
//!   the party's record, which a connect does; verifying an unverified
//!   answer afterwards against the key the user accepts when they
//!   connect, for which the transport would have to hand out the
//!   signature.

#![warn(missing_docs)]

pub mod audio;
pub mod cache;
pub mod chat;
pub mod connect;
pub mod diagnostics;
pub mod engine;
pub mod error;
#[cfg(feature = "fuzzing")]
#[doc(hidden)]
pub mod fuzzing;
pub mod limits;
pub mod pictures;
pub mod platform;
pub mod query;
pub mod reconnect;
pub mod request;
mod resolve;
pub mod session;
pub mod state;
pub mod transfer;
pub mod video;
mod voice;

/// The allocator of the unit tests: the system's, which also counts what
/// is allocated inside a marked region. `session::media` marks the path
/// of a voice packet with it.
#[cfg(all(test, debug_assertions))]
#[global_allocator]
static ALLOCATOR: assert_no_alloc::AllocDisabler = assert_no_alloc::AllocDisabler;

pub use audio::{
    AudioControl, AudioError, AudioFault, AudioHost, AudioHostFactory, AudioLevels, AudioSettings,
    AudioState, DeviceChoice, DeviceError, DeviceId, DeviceInfo, DeviceProblem, DeviceState,
    InputMode, PlayedSource, Playout, UserAudio,
};
pub use cache::{CacheControl, CacheCounters, CacheUsage};
pub use chat::{
    Chat, ChatDiagnostics, ChatError, ChatMessage, ChatReaction, Delivery, HistoryLoad, MessageKey,
    NewMessage, SearchQuery, SearchResults,
};
pub use connect::{Connect, ServerRef, TrustPrompt};
pub use diagnostics::{DiagnosticsControl, LinkDiagnostics, SessionDiagnostics, TrackDiagnostics};
pub use engine::{Engine, EngineConfig, EngineState, SessionId, SessionSummary, StateReader};
pub use error::{ConnectError, EngineError, KeyChange, NamedKey, RequestError};
/// The local token of a running server, for
/// [`ServerRef::with_local_token`]: 32 bytes that wipe themselves when
/// dropped and stay out of `Debug`.
pub use parties_transport::handshake::client::LocalToken;
pub use pictures::{Picture, PictureError, PictureHash, PictureLookup, PictureUpdate};
pub use platform::{HeadlessPlatform, PlatformServices};
pub use query::{
    Lookups, QueryControl, QueryCounters, QueryFailure, QueryPolicy, QueryState, Reach,
    ServerAnswer, ServerDetails,
};
pub use reconnect::{Reconnect, ReconnectPolicy};
pub use request::{BulkRequest, Request};
pub use resolve::Resolver;
pub use session::{ChangeStream, SessionHandle, SessionReader, Update};
pub use state::{
    Change, ChangeBatch, ConnectionState, DisconnectReason, FormerNames, MAX_FORMER_NAMES, Removal,
    RemovalKind, Row, SessionState, Table, VoiceDiagnostics, VoiceIntent,
};
pub use transfer::inline::InlineLookup;
pub use transfer::{
    NewUpload, Transfer, TransferError, TransferId, TransferKind, TransferStatus, UploadSource,
};
pub use video::{
    AppliedSettings, Camera, CameraFormat, CameraPreviewState, EncoderSurvey, FramePicture,
    KeepingUp, Music, MusicEnd, MusicPhase, MusicSource, MusicTarget, ProbedEncoder, SentStream,
    Share, ShareCeiling, ShareEnd, ShareKind, SharePhase, SharePreview, ShareSettings, ShareSound,
    ShareSource, ShareTargets, SoundProblem, StreamPreview, SyntheticPattern, SyntheticTarget,
    Thumbnail, ThumbnailError, Thumbnails, VideoControl, VideoCounters, VideoDiagnostics,
    VideoError, VideoFrames, VideoHost, VideoSources, VideoStream, WatchState, WatchedStream,
};
pub use voice::departure::LeaveCause;
