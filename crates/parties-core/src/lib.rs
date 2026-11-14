//! The client engine of Parties 2.0.
//!
//! This crate is the middle layer of
//! `docs/rust-rewrite/08-client-design.md` section 1: the shell knows the
//! operating system, the UI knows how things look, the core knows
//! everything else. It has no UI dependency and runs headless: the window,
//! the test kit's bot and `partiesctl` are all "a client that drives an
//! [`Engine`]".
//!
//! This is the first pass: the control plane. Audio, video, the chat and
//! file transfers come with their own passes.
//!
//! | Module | Document, section | What it holds |
//! |---|---|---|
//! | [`engine`] | 08, 2 | [`Engine`]: the sessions, the microphone owner, [`StateReader`] |
//! | [`connect`] | 04, 4 | [`ServerRef`], [`Connect`], [`TrustPrompt`]: which key is trusted, and what is pinned |
//! | [`session`] | 08, 2; 02, 6 | One task per server connection; [`SessionHandle`], [`SessionReader`], [`ChangeStream`] |
//! | [`state`] | 03, 5.3 and 5.5 | [`SessionState`]: the mirror of a server's state; [`Change`] |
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
//! No lock is held across an `await`. The two locks there are (the list of
//! sessions, the client database) guard plain data, and the database is
//! only touched on the blocking pool.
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
//! # Not in this pass
//!
//! - Audio and video: `Engine::audio()` and `Engine::video()` of the
//!   design, devices, tracks on the media plane. The microphone owner is a
//!   flag.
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

pub mod connect;
pub mod engine;
pub mod error;
pub mod limits;
pub mod platform;
pub mod reconnect;
pub mod request;
pub mod session;
pub mod state;

pub use connect::{Connect, ServerRef, TrustPrompt};
pub use engine::{Engine, EngineConfig, EngineState, SessionId, SessionSummary, StateReader};
pub use error::{ConnectError, EngineError, KeyChange, RequestError};
pub use platform::{HeadlessPlatform, PlatformServices};
pub use reconnect::{Reconnect, ReconnectPolicy};
pub use request::{BulkRequest, Request};
pub use session::{ChangeStream, SessionHandle, SessionReader, Update};
pub use state::{
    Change, ChangeBatch, ConnectionState, DisconnectReason, Removal, RemovalKind, Row,
    SessionState, Table, VoiceIntent,
};
