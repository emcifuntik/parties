//! The client engine of Parties 2.0.
//!
//! This crate is the middle layer of
//! `docs/rust-rewrite/08-client-design.md` section 1: the shell knows the
//! operating system, the UI knows how things look, the core knows
//! everything else. It has no UI dependency and runs headless: the window,
//! the test kit's bot and `partiesctl` are all "a client that drives an
//! [`Engine`]".
//!
//! Two passes are in it: the control plane, and voice. With them a client
//! without a window can sit in a voice room, send its microphone and hear
//! the others. Video, the chat and file transfers come with their own
//! passes.
//!
//! | Module | Document, section | What it holds |
//! |---|---|---|
//! | [`engine`] | 08, 2 | [`Engine`]: the sessions, the microphone owner, [`StateReader`] |
//! | [`connect`] | 04, 4 | [`ServerRef`], [`Connect`], [`TrustPrompt`]: which key is trusted, and what is pinned |
//! | [`session`] | 08, 2; 02, 6; 03, 6 | One task per server connection; [`SessionHandle`], [`SessionReader`], [`ChangeStream`]. The task also sends and receives the session's voice datagrams |
//! | [`state`] | 03, 5.3 and 5.5 | [`SessionState`]: the mirror of a server's state; [`Change`]; [`VoiceDiagnostics`] |
//! | [`audio`] | 08, 2 and 4 | [`AudioControl`], which is [`Engine::audio`]: devices, settings, push-to-talk, members' volumes, the input meter. [`AudioHost`]: where the devices come from |
//! | `voice` (private) | 03, 6; 08, 2 | The decisions of the voice path as pure logic: the owner of the microphone, the gating table, speaking with hysteresis, the datagram backlog gate, loss and order |
//! | [`request`] | 03, 5.1, 5.4 and 7 | [`Request`] and [`BulkRequest`]: every request with its typed result |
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
//! wanted of the audio, the two ends of the audio worker's packet queues)
//! guard plain data, and the database is only touched on the blocking
//! pool.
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
//! status messages) is kept as data and never interpreted; it is not
//! written to logs.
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
//! - The chat: its requests, its state and its history; file transfers and
//!   pictures. The chat events are passed on unread ([`Change::Event`]),
//!   and the unread markers follow new messages.
//! - Validating text before it is sent (`parties_proto::text`): the server
//!   validates, and refuses with [`RequestError::Invalid`].
//! - Rotation statements: a client follows only the statements it holds
//!   before it connects, and nothing stores any yet.
//! - Hardware keys and keys in a passkey that is not unlocked on this
//!   device: the session signs in with the software key of the identity.
//! - The identity level: the counter of `Authenticate` is sent as 0.
//! - The server query and the server browser.

#![warn(missing_docs)]

pub mod audio;
pub mod connect;
pub mod engine;
pub mod error;
pub mod limits;
pub mod platform;
pub mod reconnect;
pub mod request;
pub mod session;
pub mod state;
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
pub use connect::{Connect, ServerRef, TrustPrompt};
pub use engine::{Engine, EngineConfig, EngineState, SessionId, SessionSummary, StateReader};
pub use error::{ConnectError, EngineError, KeyChange, RequestError};
pub use platform::{HeadlessPlatform, PlatformServices};
pub use reconnect::{Reconnect, ReconnectPolicy};
pub use request::{BulkRequest, Request};
pub use session::{ChangeStream, SessionHandle, SessionReader, Update};
pub use state::{
    Change, ChangeBatch, ConnectionState, DisconnectReason, Removal, RemovalKind, Row,
    SessionState, Table, VoiceDiagnostics, VoiceIntent,
};
