//! The server of Parties 2.0: storage, the world, and the network part.
//!
//! Everything a server knows and decides, as code that runs without a
//! network: `docs/rust-rewrite/06-server-design.md` sections 5 and 7, with
//! the permissions of `05-permissions-and-roles.md`, the admission of
//! `03-protocol-v2.md` section 4 and `04-connection-security.md` sections
//! 5.3 and 6, the chat of `03-protocol-v2.md` sections 5.6 and 7, the
//! management of `07-server-management.md`, and the members, pictures and
//! join codes of `13-profiles-access-and-hardware-keys.md`. The network
//! part ([`net`]: connection tasks on `parties-transport`, media
//! forwarding, the file store) is built on top of it and calls what is
//! here; the executable is `apps/parties-serverd`.
//!
//! | Module | Document, section | What it holds |
//! |---|---|---|
//! | [`world`] | 06, 5; 02, 5 | [`World`]: the single writer. Admission, the handlers of all 60 requests, events, time |
//! | [`gate`] | 05, 7.1 | [`gate::requirement`]: what every request needs, as one exhaustive `match` |
//! | [`routing`] | 06, 5.3 | [`routing::RoutingTable`]: the immutable snapshot media forwarding reads; [`routing::AddressBans`] for the accept loop |
//! | [`outcome`] | 06, 5.2 | What a call hands back: events with their recipients, sessions to close, a new routing table, files to delete |
//! | [`storage`] | 06, 7.1 | [`Storage`]: SQLite, forward-only migrations, one writer, transactions; the chat with its full-text index |
//! | [`model`] | 06, 5.1 and 7.1 | [`model::Durable`]: what is in the database and in memory, as one value |
//! | [`settings`] | 06, 8 | [`settings::Settings`] (runtime, in the database) and [`settings::WorldConfig`] (fixed by the host) |
//! | [`audit`] | 07, 6 | The audit log: one entry for every administrative request that is carried out |
//! | [`local`] | 07, 7 | The local token of `partiesctl --local`: made at every start, recognised from a loopback address only, a wrong one counted like a wrong join credential |
//! | [`ids`] | 03, 5.2 | Time-sortable identifiers and track ids |
//! | [`bounds`] | 02, 2 | The bounds of the world that are not part of the protocol, by name |
//! | [`net`] | 06, 2 to 4 and 6; 04, 6 and 8 | [`net::Server`]: the world's own task, connections and their outboxes, rate limits, admission by address and join lockout, voice and video forwarding, the file store and the transfer streams |
//! | [`import_v1`] | 10, 5; 05, 12 | [`import_v1::plan`] and [`import_v1::run`]: the data of a 1.x server as a new 2.0 data directory, with the mapping report |
//!
//! Every authorization decision is made by `parties-perm`: this crate
//! builds the views that engine reads and maps its refusals to wire
//! statuses, and implements no rule of its own.
//!
//! # What comes from the schema crate
//!
//! `parties-proto` has the catalogue of requests, the rules for text, the
//! paging of bulk results and the split of the state snapshot, and this
//! crate uses them as they are:
//!
//! - [`gate::RequestKind`] is `parties_proto::request::RequestKind`, with
//!   its area, its rate class and whether it travels on a bulk stream. What
//!   this crate adds are three questions the catalogue cannot answer,
//!   because they are about this server: [`gate::is_administrative`] (does
//!   it write an audit entry), [`gate::served_by_connection`] and
//!   [`gate::completed_by_connection`].
//! - Text is validated with `parties_proto::text`, once, where a request
//!   enters; there is no second set of rules here.
//! - The pages of bulk requests are split with `parties_proto::bulk::split`
//!   and the snapshot with `parties_proto::snapshot::ReadyFrames`.
//! - The bounds the protocol states are `parties_proto::limits`; [`bounds`]
//!   holds only the ones that are the server's own.
//!
//! One type stays the server's: [`audit::AuditTarget`] is an enum over
//! typed identifiers where the wire has a kind and a number, so that an
//! entry cannot name a channel with the id of a role.
//!
//! # The boundary to the network part
//!
//! [`World`] is a plain value: no thread, no socket, no clock. One task
//! owns it, calls it with the current time, one call at a time, and carries
//! out what each call returns. That task holds the outboxes of the
//! connections; the world only says what goes where.
//!
//! | What happens | Call | Returns |
//! |---|---|---|
//! | The server starts | [`World::open`] with a migrated [`Storage`] and the host's [`settings::WorldConfig`] | The world, or why the database cannot be used |
//! | A connection is about to get `HelloAck` | [`World::hello_info`] | The server name and the join requirements |
//! | The transport verified a login | [`World::admit`] with the transport's `AdmissionRequest` | [`outcome::Admitted`]: `AuthOk`, the snapshot as `ReadyFrames`, the new session; or [`outcome::Refused`] |
//! | A session sent a request on the control stream | [`World::handle`] with the decoded `ClientFrame` | [`outcome::Handled`]: the `Response`, and the [`outcome::Outcome`] |
//! | A session opened a bulk stream | [`World::handle_bulk`] with the decoded `ClientFrame` | [`outcome::BulkHandled`]: the `Response` frames to write before the stream is finished, and the [`outcome::Outcome`] |
//! | A connection closed | [`World::session_ended`] | An [`outcome::Outcome`] |
//! | Time passed | [`World::tick`], no later than [`World::next_deadline`] | An [`outcome::Outcome`] |
//! | A picture upload stream ended | [`World::picture_wanted`] before it is read, [`World::picture_stored`] with the bytes | A result and an [`outcome::Outcome`] |
//! | An upload stream opened | [`World::upload_ticket`] with the token | [`world::UploadTicket`]: which file, how long, which hash; or the status to refuse with |
//! | An upload stream ended | [`World::upload_completed`], [`World::upload_interrupted`] or [`World::upload_cancelled`] | The attachment for `UploadCompleted`, or an [`outcome::Outcome`] |
//! | A download stream opened | [`World::download_ticket`] | [`world::DownloadTicket`]: which file, how long, which hash; or the status to refuse with |
//! | The host moderates | [`World::kick`], [`World::ban`], [`World::unban`], [`World::set_timeout`], [`World::set_server_mute`], [`World::set_server_deafen`] | A result and an [`outcome::Outcome`] |
//! | The host starts a server without an owner | [`World::issue_owner_code`], then [`World::join_link`] with it | The join code that makes its bearer the owner |
//! | A login presented the local token of this run from a loopback address ([`local::local_login`]) | [`World::admit_local`] | As [`World::admit`]; the session stands where the owner stands while it lasts |
//!
//! An [`outcome::Outcome`] is what the network part acts on:
//!
//! - `events`: each event with the sessions that may see it. Visibility is
//!   already applied; the network part writes each event to its recipients'
//!   outboxes in the order given and decides nothing. For the session that
//!   made a request, the events come before the response.
//! - `closes`: sessions to close, with the close code, after their events
//!   have been written. The world has already forgotten them.
//! - `routing`: the new [`routing::RoutingTable`], when routing changed.
//! - `address_bans`: the new [`routing::AddressBans`], when they changed.
//! - `hello`: what `HelloAck` announces from now on, when it changed.
//! - `removed_attachments`: attachments and uploads whose records are gone.
//!   The network part deletes the files and stops a stream that still
//!   carries one of them.
//! - `storage_error`: the database failed; the call changed nothing.
//!
//! What stays with the network part, by request:
//!
//! - Before the world sees a request, the connection task charges it to
//!   its rate class ([`gate::RequestKind::rate_class`]).
//! - `LinkReport` is answered by the connection task alone
//!   ([`gate::served_by_connection`]); the world answers it `UNSUPPORTED`.
//! - `FetchServerStats` is answered by the world with the figures it knows.
//!   The connection task fills in `unauthenticated_connections`,
//!   `ingress_bps` and `egress_bps` before it sends the response
//!   ([`gate::completed_by_connection`]).
//!
//! # Where bytes live
//!
//! Profile pictures are in the database: at most 128 KiB each, one row per
//! distinct hash, written in the transaction that makes a picture a
//! member's and removed in the one that drops its last reference. The
//! network part receives a picture on its upload stream, checks from the
//! image header that it is an image of the stated format and of the
//! dimensions of a profile picture, and hands the bytes to [`World::picture_stored`],
//! which checks the length and the hash. `FetchPicture` reads them back.
//!
//! Attachments are files of the network part, one per attachment, named by
//! the attachment's id. The world keeps the record: who announced what for
//! which channel, the token, whether the file is complete, which message
//! names it. The network part checks what needs the bytes (the length, the
//! hash, the media type found in the content); the world decides everything
//! else.
//!
//! # Visibility
//!
//! A member never receives the name, the members, the activity or a message
//! of a channel it may not view, in the snapshot, in an event, in a page of
//! history or of a search, and not its identifier either. This holds by
//! construction, not by a filter: the handlers cannot address a session or
//! build the wire form of anything that belongs to a channel. They say what
//! happened by identifier; one module decides who hears of it, from what
//! each session has been told. See the documentation of the `view` module
//! in `src/world/view.rs`.
//!
//! # Example
//!
//! ```
//! use parties_identity::SigningKey;
//! use parties_identity::handshake::Exporter;
//! use parties_perm::Timestamp;
//! use parties_proto::v2::{self, client_frame::Body, response::Payload};
//! use parties_server::settings::WorldConfig;
//! use parties_server::{Storage, World};
//! use parties_transport::handshake::server::AdmissionRequest;
//!
//! // The host: a database, the server's identity key, the owner's key.
//! let owner_key = SigningKey::from_seed(&[1; 32]);
//! let mut config = WorldConfig::new(SigningKey::from_seed(&[9; 32]).public_key());
//! config.owner_key = Some(owner_key.public_key());
//! let now = Timestamp(1_780_000_000_000);
//! let mut world = World::open(Storage::open_in_memory()?, config, now)?;
//!
//! // The transport verified a login; the world decides whether it is
//! // admitted. The owner's key is, whatever the join policy.
//! let login = AdmissionRequest {
//!     remote_address: "192.0.2.1:50000".parse()?,
//!     user_key: owner_key.public_key(),
//!     exporter: Exporter::from_bytes([7; 32]),
//!     hello: v2::Hello::default(),
//!     authenticate: v2::Authenticate { display_name: "Ada".into(), ..Default::default() },
//!     attempt: 1,
//! };
//! let admitted = world.admit(&login, now).map_err(|refused| refused.refusal)?;
//! assert!(!admitted.ready.is_empty(), "the state snapshot, ready to send");
//! let session = admitted.session;
//!
//! // A request of that session: the response, and the events with the
//! // sessions that may see each.
//! let frame = v2::ClientFrame {
//!     request_id: 1,
//!     reason: "a place to talk".into(),
//!     body: Some(Body::CreateChannel(v2::CreateChannel {
//!         kind: v2::ChannelKind::Text as i32,
//!         name: "lounge".into(),
//!         ..Default::default()
//!     })),
//! };
//! let handled = world.handle(session, frame, now);
//! let Some(Payload::CreateChannel(created)) = handled.response.payload else {
//!     panic!("carried out: the response carries the channel");
//! };
//! let lounge = created.channel.expect("the owner sees it").id;
//! assert_eq!(handled.outcome.events[0].recipients, [session]);
//! // The request was administrative: it is in the audit log.
//! assert_eq!(world.storage().audit_log(1)?[0].reason, "a place to talk");
//!
//! // A message, and the history read back on a bulk stream.
//! let say = v2::ClientFrame {
//!     request_id: 2,
//!     body: Some(Body::SendMessage(v2::SendMessage {
//!         channel_id: lounge,
//!         text: "hello".into(),
//!         ..Default::default()
//!     })),
//!     ..Default::default()
//! };
//! assert!(world.handle(session, say, now).response.status.is_none());
//! let read = v2::ClientFrame {
//!     request_id: 3,
//!     body: Some(Body::FetchHistory(v2::FetchHistory {
//!         channel_id: lounge,
//!         ..Default::default()
//!     })),
//!     ..Default::default()
//! };
//! let frames = world.handle_bulk(session, read, now).frames;
//! let Some(Payload::FetchHistory(page)) = &frames[0].payload else {
//!     panic!("a page of history");
//! };
//! assert_eq!(page.messages[0].text, "hello");
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! # Not in this crate yet
//!
//! - A reliable word to a video publisher whose frame was refused by a role
//!   limit ([`net::police`]): the stream is stopped with `LimitExceeded`,
//!   which the publisher sees only while the frame is not yet acknowledged;
//!   a field in the protocol would say it always.
//! - The approval queue of the join policy "approval" (`join_requests`): a
//!   new identity is told that it waits, and nothing records it.
//! - Hardware keys: only software Ed25519 keys sign in and are linked, and
//!   the role flag "requires a hardware key" cannot be set.
//! - Temporary speak grants, and moving idle participants to the AFK
//!   channel.

#![warn(missing_docs)]

pub mod audit;
pub mod bounds;
pub mod gate;
pub mod ids;
pub mod import_v1;
pub mod local;
pub mod model;
pub mod net;
pub mod outcome;
pub mod routing;
pub mod settings;
pub mod storage;
pub mod world;

pub use storage::{Storage, StorageError};
pub use world::{World, WorldError};
