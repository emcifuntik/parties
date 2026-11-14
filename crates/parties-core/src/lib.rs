//! The client engine of Parties 2.0.
//!
//! This crate is the middle layer of
//! `docs/rust-rewrite/08-client-design.md` section 1: the shell knows the
//! operating system, the UI knows how things look, the core knows
//! everything else. It has no UI dependency and runs headless: the window,
//! the test kit's bot and `partiesctl` are all "a client that drives an
//! [`Engine`]".
//!
//! Three passes are in it: the control plane, voice, and the text side.
//! With them a client without a window can sit in a voice room, send its
//! microphone and hear the others, read and write the chat of a channel,
//! search it, send and fetch files, and show profile pictures. Video comes
//! with its own pass.
//!
//! | Module | Document, section | What it holds |
//! |---|---|---|
//! | [`engine`] | 08, 2 | [`Engine`]: the sessions, the microphone owner, [`StateReader`] |
//! | [`connect`] | 04, 4 | [`ServerRef`], [`Connect`], [`TrustPrompt`]: which key is trusted, and what is pinned |
//! | [`session`] | 08, 2; 02, 6; 03, 6 | One task per server connection; [`SessionHandle`], [`SessionReader`], [`ChangeStream`]. The task also sends and receives the session's voice datagrams |
//! | [`state`] | 03, 5.3 and 5.5 | [`SessionState`]: the mirror of a server's state; [`Change`]; [`VoiceDiagnostics`] |
//! | [`chat`] | 03, 5.6; 08, 2 | [`Chat`]: the window of an open chat, as rows ([`ChatMessage`]); what is typed, read and sent ([`NewMessage`], [`Delivery`], [`ChatError`]); [`ChatDiagnostics`] |
//! | [`transfer`] | 03, 7 | [`Transfer`]: an upload or a download as a row, with its progress; [`NewUpload`], [`TransferError`] |
//! | [`pictures`] | 13, 3 | Profile pictures by hash: [`PictureLookup`], the cache of the engine, the checks of the user's own picture |
//! | [`audio`] | 08, 2 and 4 | [`AudioControl`], which is [`Engine::audio`]: devices, settings, push-to-talk, members' volumes, the input meter. [`AudioHost`]: where the devices come from |
//! | `voice` (private) | 03, 6; 08, 2 | The decisions of the voice path as pure logic: the owner of the microphone, the gating table, speaking with hysteresis, the datagram backlog gate, loss and order |
//! | [`request`] | 03, 5.1, 5.4 and 7 | [`Request`] and [`BulkRequest`]: every request of the protocol with its typed result |
//! | [`reconnect`] | 08, 2; 03, 10 | [`Reconnect`]: backoff and flap guard as a pure state machine, keyed off close codes |
//! | [`platform`] | 08, 2 | [`PlatformServices`]: the seam to the shell |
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
//! the picture cache) guard plain data, and the database is only touched
//! on the blocking pool.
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
//! microphone ─▶ audio worker (parties-audio): suppression, gate, Opus ─▶ session task ─▶ datagrams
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
//!   of its datagrams ([`SessionReader::voice_diagnostics`]).
//! - **Mute and deafen** take effect at once and are the user's: the
//!   server is told, and a refusal puts them back
//!   ([`SessionHandle::set_muted`]). A reconnect returns to the room with
//!   them.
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
//! // A join link names the server's key: authenticated first contact.
//! let link: JoinLink = "parties://example.org:7800/j/7KQ2M-9X01T#k=...".parse()?;
//! let session = match engine.connect(ServerRef::link(&link)?).await? {
//!     Connect::Connected(session) => session,
//!     // Without a link the user compares the six words first.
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
//! - Video: `Engine::video()` of the design, publishing and subscribing,
//!   the sound of a shared screen. Keyframe requests that arrive as
//!   datagrams are counted and ignored.
//! - Of audio: sending auxiliary audio (music, a sound board); received
//!   auxiliary tracks are played, at the output volume. Cues (the sounds
//!   of joining, leaving, muting). Echo cancellation and automatic gain,
//!   which wait for decision D-16. Per-member compression. The
//!   push-to-talk key and its release delay, which are the shell's
//!   ([`AudioControl::set_talking`] is what it calls).
//! - Of the diagnostics: the depth of the jitter buffers and what they
//!   concealed. `parties-audio` counts both on its worker's thread and
//!   does not publish them.
//! - Keeping the volumes of members and the local mutes: the client
//!   database has no row for them yet, so a caller sets them after it
//!   connects.
//! - Of the chat: keeping anything between runs. The client database has no
//!   place for drafts, for the history or for the pictures of other
//!   members, so a chat starts from the server each time and the picture
//!   cache is in memory. Bringing a window up to date that does not follow
//!   its chat (one that was moved back in time) after a reconnect: it
//!   stays as it was until it is moved. Telling a message that was sent
//!   and whose answer was lost from one that never arrived: the protocol
//!   has no key to send a message twice with, so such a message fails and
//!   a retry may post it again. Holding a message back by the slow mode of
//!   its channel before the server says so. Notifications, which are the
//!   shell's.
//! - Of files: previews and thumbnails; the media type of an upload, which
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
//! - The server query and the server browser.

#![warn(missing_docs)]

pub mod audio;
pub mod chat;
pub mod connect;
pub mod engine;
pub mod error;
pub mod limits;
pub mod pictures;
pub mod platform;
pub mod reconnect;
pub mod request;
pub mod session;
pub mod state;
pub mod transfer;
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
    InputMode, UserAudio,
};
pub use chat::{
    Chat, ChatDiagnostics, ChatError, ChatMessage, ChatReaction, Delivery, HistoryLoad, MessageKey,
    NewMessage, SearchQuery, SearchResults,
};
pub use connect::{Connect, ServerRef, TrustPrompt};
pub use engine::{Engine, EngineConfig, EngineState, SessionId, SessionSummary, StateReader};
pub use error::{ConnectError, EngineError, KeyChange, RequestError};
/// The ownership claim token of a new server, for
/// [`ServerRef::with_owner_claim`]: 32 bytes that wipe themselves when
/// dropped and stay out of `Debug`.
pub use parties_transport::handshake::client::OwnerClaimToken;
pub use pictures::{Picture, PictureError, PictureHash, PictureLookup, PictureUpdate};
pub use platform::{HeadlessPlatform, PlatformServices};
pub use reconnect::{Reconnect, ReconnectPolicy};
pub use request::{BulkRequest, Request};
pub use session::{ChangeStream, SessionHandle, SessionReader, Update};
pub use state::{
    Change, ChangeBatch, ConnectionState, DisconnectReason, Removal, RemovalKind, Row,
    SessionState, Table, VoiceDiagnostics, VoiceIntent,
};
pub use transfer::{
    NewUpload, Transfer, TransferError, TransferId, TransferKind, TransferStatus, UploadSource,
};
