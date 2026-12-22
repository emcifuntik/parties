//! The QUIC layer of Parties protocol 2.0, for the server and the client.
//!
//! This crate turns `docs/rust-rewrite/03-protocol-v2.md` into connections:
//! it applies the transport profile, pins the server's key inside the TLS
//! handshake, runs the handshake of section 4 on the control stream, and
//! then hands out datagrams and typed streams. It is the only crate that
//! names the QUIC library (`quinn`, with `rustls` and the `ring` provider);
//! nothing of that library is part of this crate's interface.
//!
//! | Module | Document, section | What it holds |
//! |---|---|---|
//! | [`config`] | 03, 1 and 9 | The transport profile as configuration, with the documents' defaults |
//! | [`endpoint`] | 03, 1; 06, 3 | [`ServerEndpoint`], [`ClientEndpoint`], and [`Incoming`] for admission before any state exists |
//! | [`tls`] | 04, 4 | [`ServerIdentity`]: the self-signed certificate of an identity key. [`ServerTrust`]: the pin, or the hash of a join code, that a client checks the certificate's key against |
//! | [`handshake`] | 03, 4; 04, 6.1 | The handshake as [`handshake::client`] and [`handshake::server`]; [`Refusal`] |
//! | [`ready`] | 03, 5.3 | [`ReadyFrames`]: a state snapshot split into frames |
//! | [`connection`] | 03, 2 and 6 | [`Connection`]: datagrams, typed streams, video frame streams |
//! | [`congestion`] | 06, 6.3; 12, D-02 | [`CongestionControl`]: the library's controllers and this crate's media controller |
//! | [`stats`] | 06, 6.3 | [`ConnectionStats`]: round-trip times, window, packets and bytes sent, lost and acknowledged |
//! | [`stream`] | 03, 2 and 3 | [`SendStream`], [`RecvStream`], [`FrameWriter`], [`FrameReader`], stream priorities |
//! | [`close`] | 03, 10 | [`ConnectionLost`]: why a connection ended, as a close code |
//! | [`query`] | 03, 8 | Server query 2: the hook on the server's socket ([`ServerEndpoint::bind_with_queries`], [`QueryInbox`]) and the client's [`query_server`] |
//!
//! The messages, the framing, the media headers, the limits and the codes
//! are those of `parties-proto`; the proofs, the exporter label and the pin
//! check are those of `parties-identity`. This crate implements none of
//! them again.
//!
//! # A connection, from both ends
//!
//! ```no_run
//! use std::sync::Arc;
//!
//! use parties_identity::SigningKey;
//! use parties_proto::v2::{AuthOk, JoinPolicy, JoinRequirements, Ready};
//! use parties_transport::handshake::client::{ClientInfo, Login, ServerCheck};
//! use parties_transport::handshake::server::{Admission, AdmissionRequest, ServerInfo};
//! use parties_transport::{
//!     ClientConfig, ClientEndpoint, ReadyFrames, ServerConfig, ServerEndpoint, ServerIdentity,
//!     ServerTrust,
//! };
//!
//! # async fn example() -> Result<(), Box<dyn std::error::Error>> {
//! // The server: an identity key, its self-signed certificate, a socket.
//! let identity = ServerIdentity::self_signed(Arc::new(SigningKey::from_seed(&[1; 32])))?;
//! let server_key = *identity.public_key();
//! let server = ServerEndpoint::bind("127.0.0.1:0".parse()?, identity, ServerConfig::default())?;
//! let address = server.local_addr()?;
//!
//! let serving = tokio::spawn(async move {
//!     let info = ServerInfo::new(
//!         "Friday Night",
//!         JoinRequirements { policy: JoinPolicy::Open.into(), ..Default::default() },
//!     )?;
//!     // Admission before any state exists: accept, retry, refuse or ignore.
//!     let incoming = server.accept().await.ok_or("the endpoint is closed")?;
//!     // The policy belongs to the server: here everyone is admitted.
//!     let mut policy = |_request: AdmissionRequest| async {
//!         let ok = AuthOk { user_id: 1, session_id: 1, picture_wanted: false };
//!         match ReadyFrames::split(Ready::default()) {
//!             Ok(ready) => Admission::admit(ok, ready),
//!             Err(_) => Admission::Refuse(parties_transport::Refusal::ServerFull),
//!         }
//!     };
//!     let session = incoming.accept().handshake(&info, &mut policy).await?;
//!     Ok::<_, Box<dyn std::error::Error + Send + Sync>>(session)
//! });
//!
//! // The client: the pin comes from a join link.
//! let client = ClientEndpoint::bind("127.0.0.1:0".parse()?, ClientConfig::default())?;
//! let ServerCheck::Trusted(connection) =
//!     client.connect(address, &ServerTrust::pinned(server_key)).await?
//! else {
//!     unreachable!("a pinned key is trusted or the connection fails")
//! };
//! let greeted = connection.hello(&ClientInfo::default()).await?;
//! let user_key = SigningKey::from_seed(&[2; 32]);
//! let session = greeted.authenticate(&user_key, &Login::default()).await?.accepted()?;
//! assert_eq!(session.accepted.user_id, 1);
//! # let _ = serving.await;
//! # Ok(())
//! # }
//! ```
//!
//! # What ends a connection
//!
//! Every close this crate makes carries a
//! [`CloseCode`](parties_proto::codes::CloseCode), and a peer's close is
//! reported as one ([`ConnectionLost::ClosedByPeer`]):
//!
//! | Who | When | Code |
//! |---|---|---|
//! | Either end | A frame too long or one that does not decode, a message out of place | `PROTOCOL_VIOLATION` |
//! | Server | The deadline to authenticate passed | `AUTH_TIMEOUT` |
//! | Server | A login was refused for good | `AUTH_FAILED`, after the `AuthResult` that says why |
//! | Server | An admitted client did not read its state snapshot | `SLOW_CONSUMER` |
//! | Server | [`ServerEndpoint::shutdown`] | `SERVER_SHUTDOWN` |
//! | Either end | [`Connection::close`] | The code the caller gives |
//! | Either end | The last handle of a connection is dropped | `NORMAL` |
//!
//! # Untrusted input
//!
//! Everything a peer sends is parsed by the decoders of `parties-proto`,
//! which never panic. Nothing here indexes, unwraps or allocates on the
//! strength of a peer's bytes: a frame's length is checked before the frame
//! is buffered, a stream's header is read byte-exact, and every wait on a
//! peer before authentication is under the deadline.
//!
//! # Not in this pass
//!
//! - Answering the server query: [`query`] takes the queries off the socket
//!   and sends the replies; what a reply says, and whether there is one,
//!   is the server's.
//! - The network impairment relay of the test kit.
//! - Reconnecting: this crate reports why a connection ended; when to try
//!   again is the client core's decision.
//! - Bulk and file streams beyond opening and accepting them by type: what
//!   they carry, and how many may be open at once.
//! - Anything that decides who may do what: the admission policy, the
//!   state snapshot, rate limits, the outbox bound, per-track checks on
//!   media. This crate carries what the server decides.
//! - CA-issued certificates with WebPKI validation of a host name, rotation
//!   statements delivered by the server, hardware-key logins (refused with
//!   [`handshake::server::LoginError::HardwareKeyUnsupported`]), and the
//!   client sending `Authenticate` ahead of `HelloAck`.
//! - Logging: every failure is a typed error for the caller to log.

#![warn(missing_docs)]

pub mod close;
pub mod config;
pub mod congestion;
pub mod connection;
pub mod endpoint;
pub mod handshake;
pub mod query;
pub mod ready;
mod socket;
pub mod stats;
pub mod stream;
pub mod tls;

pub use close::ConnectionLost;
pub use config::{ClientConfig, LossDetection, ServerConfig, TransportProfile};
pub use congestion::CongestionControl;
pub use connection::{
    Connection, IncomingStream, IncomingStreamError, IncomingVideoFrame, OpenStreamError,
    ReceivedDatagram, SendDatagramError, Side, VideoFrameReader, VideoFrameWriter,
};
pub use endpoint::{ClientEndpoint, ConnectError, EndpointError, Incoming, ServerEndpoint};
pub use handshake::client::{ClientHandshakeError, ClientSession};
pub use handshake::server::{ServerHandshakeError, ServerSession};
pub use handshake::{ExporterUnavailable, ProtocolViolation, Refusal};
pub use query::{
    QueryAnswer, QueryInbox, QueryKey, QueryReplyError, QueryStats, QueryStatsHandle, ServerQuery,
    ServerQueryError, query_server,
};
pub use ready::{ReadyFrames, SnapshotSplitError};
pub use stats::ConnectionStats;
pub use stream::{
    FrameReadError, FrameReader, FrameWriteError, FrameWriter, RecvStream, SendStream, StreamError,
};
pub use tls::{CertificateError, ServerIdentity, ServerTrust, certificate_key};
