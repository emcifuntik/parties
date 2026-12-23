//! The server side of the handshake
//! (`docs/architecture/03-protocol-v2.md` section 4,
//! `docs/architecture/04-connection-security.md` section 6.1).
//!
//! Until a connection has authenticated, it gets the budget of a stranger:
//!
//! | Control | How it is enforced here |
//! |---|---|
//! | Deadline, independent of keep-alives | A timer started when the attempt is accepted. It covers the TLS handshake and everything up to the decision to admit; on expiry the connection is closed with `AUTH_TIMEOUT` |
//! | One bidirectional stream, no unidirectional one | The connection's stream limits. The first stream must be the control stream; anything else ends the connection with `PROTOCOL_VIOLATION` |
//! | 4 KiB frames | The frame limit is checked on the length prefix, before the frame is buffered; a longer frame ends the connection with `PROTOCOL_VIOLATION` |
//! | No datagrams | Datagrams are taken out of the receive buffer and dropped without a look at them, until the decision to admit |
//! | Bounded memory | The connection's receive window starts at a few frames |
//! | Three `Authenticate` attempts | Only the refusal `JOIN_REQUIRED` leaves the connection open for another attempt; any other refusal, and the third one, closes it with `AUTH_FAILED` once the client has acknowledged the `AuthResult` or the linger time has passed |
//!
//! Whether a verified key is admitted is not decided here. The caller
//! supplies an [`AdmissionPolicy`]; it sees the key, the messages and the
//! channel binding, and answers with a refusal or with the session's
//! identifiers and its state snapshot.

use core::convert::Infallible;
use core::fmt;
use core::future::Future;
use core::net::SocketAddr;
use core::pin::pin;
use core::task::{Context, Poll, Waker};
use std::sync::Arc;

use parties_identity::handshake::{Exporter, sign_server_proof, verify_user_auth};
use parties_identity::{KeyError, PublicKey, Signature};
use parties_proto::bytes::Bytes;
use parties_proto::codes::{CloseCode, StreamResetCode};
use parties_proto::frame::{FrameCodec, FrameError};
use parties_proto::limits::{MAX_AUTH_ATTEMPTS, MAX_CONTROL_FRAME_LEN_PRE_AUTH};
use parties_proto::prost::Message;
use parties_proto::stream::StreamType;
use parties_proto::v2::{
    AuthOk, AuthResult, Authenticate, ClientFrame, ClientHandshake, Hello, HelloAck,
    JoinRequirements, KeyAlgorithm, ServerFrame, ServerHandshake, auth_result, client_handshake,
};
use parties_proto::version::{FEATURES, PROTOCOL_MINOR, negotiate_features, negotiate_minor};
use thiserror::Error;
use tokio::time::{Instant, sleep_until, timeout, timeout_at};

use super::{ExporterUnavailable, Interrupted, ProtocolViolation, Refusal, exporter};
use crate::close::{ConnectionLost, close, lost};
use crate::connection::{Connection, Side};
use crate::endpoint::ServerShared;
use crate::ready::ReadyFrames;
use crate::stream::{FrameReader, FrameWriter, RecvStream, SendStream, priority, read_stream_type};

/// What a server says about itself in `HelloAck`: its display name and what
/// a new identity needs to become a member. Both are runtime settings of
/// the server, so the caller passes them to every handshake.
#[derive(Clone, Debug, PartialEq)]
pub struct ServerInfo {
    server_name: String,
    join: JoinRequirements,
}

/// The server name and the join requirements are too long to be announced:
/// `HelloAck` would not fit the frame limit before authentication.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
#[error("HelloAck would have {len} bytes, more than the {max} of a frame before authentication")]
pub struct ServerInfoTooLong {
    /// The length `HelloAck` would have, in bytes.
    pub len: usize,
    /// The frame limit before authentication.
    pub max: usize,
}

impl ServerInfo {
    /// What the server announces. `server_name` is empty when the name is
    /// hidden.
    ///
    /// # Errors
    ///
    /// [`ServerInfoTooLong`] when a `HelloAck` with these values could not
    /// be sent. A value of this type always can.
    pub fn new(
        server_name: impl Into<String>,
        join: JoinRequirements,
    ) -> Result<Self, ServerInfoTooLong> {
        let info = Self {
            server_name: server_name.into(),
            join,
        };
        // The longest `HelloAck` these values can end up in.
        let len = ServerHandshake::from(info.hello_ack(u32::MAX, &[0; 32], &[0; 64])).encoded_len();
        if len > MAX_CONTROL_FRAME_LEN_PRE_AUTH {
            return Err(ServerInfoTooLong {
                len,
                max: MAX_CONTROL_FRAME_LEN_PRE_AUTH,
            });
        }
        Ok(info)
    }

    /// The display name of the server; empty when it is hidden.
    #[must_use]
    pub fn server_name(&self) -> &str {
        &self.server_name
    }

    /// What a new identity needs to become a member.
    #[must_use]
    pub const fn join(&self) -> &JoinRequirements {
        &self.join
    }

    fn hello_ack(&self, protocol_minor: u32, identity: &[u8; 32], proof: &[u8; 64]) -> HelloAck {
        HelloAck {
            protocol_minor,
            // Every feature this version knows: the most a negotiation can
            // yield.
            features: FEATURES.iter().map(|&name| name.to_owned()).collect(),
            server_identity: Bytes::copy_from_slice(identity),
            server_proof: Bytes::copy_from_slice(proof),
            join: Some(self.join.clone()),
            server_name: self.server_name.clone(),
        }
    }
}

/// A login whose signature has been verified, for the policy to decide on.
///
/// The transport has checked that `authenticate.signature` is the
/// signature of `user_key` over this connection and this server. It has
/// looked at nothing else in `authenticate`: the join credential, the
/// identity level counter, the reserved identity chain, the display name
/// and the picture hash are the policy's.
#[derive(Clone)]
pub struct AdmissionRequest {
    /// The address the connection comes from.
    pub remote_address: SocketAddr,
    /// The identity key that signed in.
    pub user_key: PublicKey,
    /// The channel binding of the connection: what a `password_proof` is
    /// verified against.
    pub exporter: Exporter,
    /// What the client said about itself. Never trusted.
    pub hello: Hello,
    /// The login message.
    pub authenticate: Authenticate,
    /// Which attempt of the connection this is, counted from 1.
    pub attempt: u32,
}

/// The join credential and the proofs stay out of logs.
impl fmt::Debug for AdmissionRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AdmissionRequest")
            .field("remote_address", &self.remote_address)
            .field("user_key", &self.user_key)
            .field("attempt", &self.attempt)
            .finish_non_exhaustive()
    }
}

/// An admitted session: its identifiers and its state snapshot.
#[derive(Clone, Debug, PartialEq)]
pub struct Admit {
    /// The `AuthResult` the client gets: user id, session id and whether
    /// the server wants the bytes of the profile picture.
    pub ok: AuthOk,
    /// The state snapshot, already split into frames.
    pub ready: ReadyFrames,
}

/// What the policy decided about a verified login.
#[derive(Clone, Debug, PartialEq)]
pub enum Admission {
    /// Admit the session.
    Admit(Box<Admit>),
    /// Refuse the login. After [`Refusal::JoinRequired`] the client may try
    /// again on the same connection; any other refusal ends it.
    Refuse(Refusal),
}

impl Admission {
    /// Admits a session with its identifiers and its snapshot.
    #[must_use]
    pub fn admit(ok: AuthOk, ready: ReadyFrames) -> Self {
        Self::Admit(Box::new(Admit { ok, ready }))
    }
}

/// Decides whether a verified key is admitted. The future server implements
/// this with its world state; a closure works too.
///
/// The future may be dropped before it completes: when the deadline to
/// authenticate passes, or when the connection is lost. An implementation
/// must not leave anything half done at an `await`.
pub trait AdmissionPolicy: Send {
    /// Decides on one login.
    fn admit(&mut self, request: AdmissionRequest) -> impl Future<Output = Admission> + Send;
}

impl<F, Fut> AdmissionPolicy for F
where
    F: FnMut(AdmissionRequest) -> Fut + Send,
    Fut: Future<Output = Admission> + Send,
{
    fn admit(&mut self, request: AdmissionRequest) -> impl Future<Output = Admission> + Send {
        self(request)
    }
}

/// Why a login does not verify. The client is told `BAD_SIGNATURE` in every
/// case: a verifier does not say which check failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum LoginError {
    /// `Authenticate` names no key.
    #[error("the login names no key")]
    MissingKey,
    /// The key is a hardware-backed WebAuthn key. Verifying those is not
    /// part of this pass
    /// (`docs/architecture/13-profiles-access-and-hardware-keys.md`
    /// section 6).
    #[error("hardware keys are not supported")]
    HardwareKeyUnsupported,
    /// The key has an algorithm this version does not know.
    #[error("unknown key algorithm {0}")]
    UnknownKeyAlgorithm(i32),
    /// The key is not a usable Ed25519 public key.
    #[error("the key is not valid: {0}")]
    InvalidKey(KeyError),
    /// The signature does not have 64 bytes.
    #[error("the signature does not have 64 bytes")]
    MalformedSignature,
    /// The signature was made by another key, for another server or for
    /// another connection.
    #[error("the signature does not verify")]
    InvalidSignature,
}

/// Why the handshake of a connection failed. The connection is closed, with
/// [`ServerHandshakeError::close_code`] where the server closed it.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum ServerHandshakeError {
    /// The TLS handshake failed: the client turned the server's key down,
    /// speaks another major version, or went away.
    #[error("the connection was not established: {0}")]
    NotEstablished(ConnectionLost),
    /// The connection did not authenticate within the deadline.
    #[error("the connection did not authenticate within the deadline")]
    Deadline,
    /// The client broke the handshake.
    #[error("protocol violation: {0}")]
    Violation(#[from] ProtocolViolation),
    /// The client speaks a protocol minor version below the one this server
    /// serves; it was told `UNSUPPORTED_VERSION` in answer to its `Hello`.
    #[error("the client speaks protocol minor version {client_minor}, which is not served")]
    UnsupportedVersion {
        /// The minor version in the client's `Hello`.
        client_minor: u32,
    },
    /// The login did not verify; the client was told `BAD_SIGNATURE`.
    #[error("the login does not verify: {0}")]
    BadLogin(LoginError),
    /// The policy refused the login, for the last time on this connection.
    #[error("the login was refused: {refusal}")]
    Refused {
        /// What the client was told.
        refusal: Refusal,
        /// The key that signed in.
        user_key: PublicKey,
        /// How many attempts the connection made.
        attempts: u32,
    },
    /// The admitted client did not read `AuthResult` and the state snapshot
    /// in time.
    #[error("the client did not read the state snapshot in time")]
    SlowConsumer,
    /// A defect on this end: the channel binding could not be derived.
    #[error(transparent)]
    Exporter(#[from] ExporterUnavailable),
    /// A defect on this end: a handshake message did not fit its frame.
    #[error("a handshake message does not fit its frame: {0}")]
    MessageTooLong(FrameError),
    /// The connection was lost.
    #[error(transparent)]
    Connection(ConnectionLost),
}

impl ServerHandshakeError {
    /// The code the server closed the connection with. `None` when the
    /// client went away first, and for a defect on this end, where dropping
    /// the connection closes it with `NORMAL`.
    #[must_use]
    pub const fn close_code(&self) -> Option<CloseCode> {
        match self {
            Self::Deadline => Some(CloseCode::AuthTimeout),
            Self::Violation(_) => Some(CloseCode::ProtocolViolation),
            Self::UnsupportedVersion { .. } | Self::BadLogin(_) | Self::Refused { .. } => {
                Some(CloseCode::AuthFailed)
            }
            Self::SlowConsumer => Some(CloseCode::SlowConsumer),
            Self::NotEstablished(_)
            | Self::Exporter(_)
            | Self::MessageTooLong(_)
            | Self::Connection(_) => None,
        }
    }

    /// Whether this is a failed authentication, which counts against the
    /// source address (`docs/architecture/04-connection-security.md`
    /// section 6.1): a login that does not verify, and a refusal that says
    /// the peer is not who or what the server lets in
    /// ([`Refusal::is_failed_authentication`]). A refusal for a state of
    /// the server ("full", "too many sessions") is none: the next peer
    /// behind the same address has done nothing wrong.
    #[must_use]
    pub const fn is_failed_authentication(&self) -> bool {
        match self {
            Self::BadLogin(_) => true,
            Self::Refused { refusal, .. } => refusal.is_failed_authentication(),
            _ => false,
        }
    }

    /// Whether a login was made and turned down, for whatever reason: one
    /// that does not verify, or one the policy refused. The network part
    /// counts these apart from handshakes that were given up.
    #[must_use]
    pub const fn is_refused_login(&self) -> bool {
        matches!(self, Self::BadLogin(_) | Self::Refused { .. })
    }
}

impl From<Interrupted> for ServerHandshakeError {
    fn from(interrupted: Interrupted) -> Self {
        match interrupted {
            Interrupted::Violation(violation) => Self::Violation(violation),
            Interrupted::Connection(lost) => Self::Connection(lost),
            Interrupted::TooLong(error) => Self::MessageTooLong(error),
        }
    }
}

/// An authenticated session on the server: the connection with its limits
/// raised, and the control stream in its envelope types.
#[derive(Debug)]
pub struct ServerSession {
    /// The connection: datagrams and typed streams.
    pub connection: Connection,
    /// The sending half of the control stream: responses and events.
    pub control_tx: FrameWriter<ServerFrame>,
    /// The receiving half of the control stream: requests.
    pub control_rx: FrameReader<ClientFrame>,
    /// The identity key that signed in.
    pub user_key: PublicKey,
    /// What the client said about itself. Never trusted.
    pub hello: Hello,
    /// How many `Authenticate` attempts the connection needed.
    pub attempts: u32,
    /// How many datagrams arrived before authentication and were dropped
    /// unread.
    pub discarded_datagrams: u64,
}

/// A connection the server accepted that has not authenticated yet.
#[derive(Debug)]
pub struct Unauthenticated {
    /// The connection in the making, or why the attempt could not become
    /// one.
    connecting: Result<quinn::Connecting, ConnectionLost>,
    deadline: Instant,
    remote_address: SocketAddr,
    shared: Arc<ServerShared>,
}

/// What authentication hands to the last step of the handshake.
struct Admitted {
    writer: FrameWriter<ServerHandshake>,
    reader: FrameReader<ClientHandshake>,
    user_key: PublicKey,
    hello: Hello,
    attempts: u32,
    admit: Box<Admit>,
}

impl Unauthenticated {
    pub(crate) const fn new(
        connecting: Result<quinn::Connecting, ConnectionLost>,
        remote_address: SocketAddr,
        deadline: Instant,
        shared: Arc<ServerShared>,
    ) -> Self {
        Self {
            connecting,
            deadline,
            remote_address,
            shared,
        }
    }

    /// The address the connection comes from.
    #[must_use]
    pub const fn remote_address(&self) -> SocketAddr {
        self.remote_address
    }

    /// Runs the handshake: finishes TLS, reads `Hello`, proves the server's
    /// identity, verifies the login and asks `policy`. On admission the
    /// limits of the connection are raised and `AuthResult` and the state
    /// snapshot are sent.
    ///
    /// # Errors
    ///
    /// A [`ServerHandshakeError`]. The connection is closed by then, and
    /// the client was told why where the protocol has a way to say it.
    pub async fn handshake<P>(
        self,
        info: &ServerInfo,
        policy: &mut P,
    ) -> Result<ServerSession, ServerHandshakeError>
    where
        P: AdmissionPolicy + ?Sized,
    {
        self.handshake_until(info, policy, core::future::pending())
            .await
    }

    /// As [`Unauthenticated::handshake`], for a server that may need the
    /// place of this client for another: when `cut_short` is ready before
    /// the login is decided, the deadline is over at once.
    ///
    /// # Errors
    ///
    /// As [`Unauthenticated::handshake`].
    pub async fn handshake_until<P>(
        self,
        info: &ServerInfo,
        policy: &mut P,
        cut_short: impl Future<Output = ()>,
    ) -> Result<ServerSession, ServerHandshakeError>
    where
        P: AdmissionPolicy + ?Sized,
    {
        let Self {
            connecting,
            deadline,
            remote_address,
            shared,
        } = self;

        // Dropping the attempt at the deadline aborts the TLS handshake.
        let connecting = connecting.map_err(ServerHandshakeError::NotEstablished)?;
        let mut cut_short = core::pin::pin!(cut_short);
        let connected = tokio::select! {
            connected = connecting => connected,
            () = sleep_until(deadline) => return Err(ServerHandshakeError::Deadline),
            () = &mut cut_short => return Err(ServerHandshakeError::Deadline),
        };
        let connection =
            connected.map_err(|error| ServerHandshakeError::NotEstablished(lost(error)))?;

        let mut discarded_datagrams = 0;
        let authenticated = tokio::select! {
            biased;
            result = authenticate(&connection, &shared, remote_address, deadline, info, policy) => result,
            () = sleep_until(deadline) => Err(ServerHandshakeError::Deadline),
            () = &mut cut_short => Err(ServerHandshakeError::Deadline),
            never = discard_datagrams(&connection, &mut discarded_datagrams) => match never {},
        };
        let admitted = match authenticated {
            Ok(admitted) => admitted,
            Err(error) => {
                if let Some(code) = error.close_code() {
                    close(&connection, code);
                }
                return Err(error);
            }
        };
        // What arrived while the policy decided was sent before the client
        // could know it is admitted.
        discarded_datagrams += discard_buffered_datagrams(&connection);

        let Admitted {
            mut writer,
            reader,
            user_key,
            hello,
            attempts,
            admit,
        } = admitted;

        // The connection is authenticated: it gets the limits of a member.
        let config = &shared.config;
        connection.set_max_concurrent_bi_streams(clamp(config.max_bidi_streams));
        connection.set_max_concurrent_uni_streams(clamp(config.profile.max_uni_streams));
        connection.set_receive_window(clamp(config.profile.receive_window));
        writer.set_max_len(FrameCodec::CONTROL.max_len());

        let Admit { ok, ready } = *admit;
        let answer = async {
            let accepted = AuthResult {
                outcome: Some(auth_result::Outcome::Ok(ok)),
            };
            writer.send(&accepted.into()).await?;
            for frame in ready.frames() {
                writer.send_encoded(frame).await?;
            }
            Ok::<(), crate::stream::FrameWriteError>(())
        };
        match timeout(config.ready_timeout, answer).await {
            Err(_) => {
                close(&connection, CloseCode::SlowConsumer);
                return Err(ServerHandshakeError::SlowConsumer);
            }
            Ok(Err(error)) => return Err(Interrupted::from(error).into()),
            Ok(Ok(())) => {}
        }

        Ok(ServerSession {
            connection: Connection::new(connection, Side::Server),
            control_tx: writer.retype(FrameCodec::CONTROL),
            control_rx: reader.retype(FrameCodec::CONTROL),
            user_key,
            hello,
            attempts,
            discarded_datagrams,
        })
    }
}

/// A limit as the QUIC library takes it.
fn clamp(value: u64) -> quinn::VarInt {
    quinn::VarInt::from_u64(value).unwrap_or(quinn::VarInt::MAX)
}

/// Takes every datagram out of the receive buffer as it arrives and drops
/// it unread. Never returns; on a lost connection it waits to be dropped,
/// and the handshake reports the loss.
async fn discard_datagrams(connection: &quinn::Connection, discarded: &mut u64) -> Infallible {
    loop {
        match connection.read_datagram().await {
            Ok(_) => *discarded += 1,
            Err(_) => core::future::pending::<()>().await,
        }
    }
}

/// Drops the datagrams that are in the receive buffer right now, without
/// waiting for more. Returns how many there were.
fn discard_buffered_datagrams(connection: &quinn::Connection) -> u64 {
    let mut context = Context::from_waker(Waker::noop());
    let mut discarded = 0;
    loop {
        let next = pin!(connection.read_datagram());
        match next.poll(&mut context) {
            Poll::Ready(Ok(_)) => discarded += 1,
            Poll::Ready(Err(_)) | Poll::Pending => return discarded,
        }
    }
}

/// Everything from the control stream being opened to the policy admitting
/// the session. A refusal that ends the connection is an error here.
async fn authenticate<P>(
    connection: &quinn::Connection,
    shared: &ServerShared,
    remote_address: SocketAddr,
    deadline: Instant,
    info: &ServerInfo,
    policy: &mut P,
) -> Result<Admitted, ServerHandshakeError>
where
    P: AdmissionPolicy + ?Sized,
{
    let (mut writer, mut reader) = accept_control_stream(connection).await?;

    // Hello.
    let hello = match next_message(&mut reader).await? {
        client_handshake::Kind::Hello(hello) => hello,
        client_handshake::Kind::Authenticate(_) => {
            return Err(ProtocolViolation::UnexpectedMessage.into());
        }
    };
    if hello.protocol_minor < shared.config.min_protocol_minor {
        // A server that cannot serve the client's version answers `Hello`
        // with the refusal directly.
        refuse(&mut writer, Refusal::UnsupportedVersion).await?;
        linger(&mut writer, shared, deadline).await;
        return Err(ServerHandshakeError::UnsupportedVersion {
            client_minor: hello.protocol_minor,
        });
    }

    // HelloAck: the server proves its identity on this connection.
    let exporter = exporter(connection)?;
    let identity = &shared.identity;
    let proof = sign_server_proof(identity.signing_key(), &exporter);
    let mut hello_ack = info.hello_ack(
        negotiate_minor(hello.protocol_minor, PROTOCOL_MINOR),
        identity.public_key().as_bytes(),
        proof.as_bytes(),
    );
    hello_ack.features = negotiate_features(FEATURES, &hello.features)
        .into_iter()
        .map(str::to_owned)
        .collect();
    writer
        .send(&hello_ack.into())
        .await
        .map_err(Interrupted::from)?;

    // Authenticate, at most three times.
    let mut attempts = 0;
    loop {
        let authenticate = match next_message(&mut reader).await? {
            client_handshake::Kind::Authenticate(authenticate) => authenticate,
            client_handshake::Kind::Hello(_) => {
                return Err(ProtocolViolation::UnexpectedMessage.into());
            }
        };
        attempts += 1;

        let user_key = match verify_login(&authenticate, &exporter, identity.public_key()) {
            Ok(user_key) => user_key,
            Err(error) => {
                refuse(&mut writer, Refusal::BadSignature).await?;
                linger(&mut writer, shared, deadline).await;
                return Err(ServerHandshakeError::BadLogin(error));
            }
        };

        let request = AdmissionRequest {
            remote_address,
            user_key,
            exporter,
            hello: hello.clone(),
            authenticate,
            attempt: attempts,
        };
        let refusal = match policy.admit(request).await {
            Admission::Admit(admit) => {
                return Ok(Admitted {
                    writer,
                    reader,
                    user_key,
                    hello,
                    attempts,
                    admit,
                });
            }
            Admission::Refuse(refusal) => refusal,
        };
        refuse(&mut writer, refusal).await?;
        if refusal.allows_retry() && attempts < MAX_AUTH_ATTEMPTS {
            continue;
        }
        linger(&mut writer, shared, deadline).await;
        return Err(ServerHandshakeError::Refused {
            refusal,
            user_key,
            attempts,
        });
    }
}

/// Accepts the one stream an unauthenticated connection may open and makes
/// sure it is the control stream.
async fn accept_control_stream(
    connection: &quinn::Connection,
) -> Result<(FrameWriter<ServerHandshake>, FrameReader<ClientHandshake>), ServerHandshakeError> {
    let (send, recv) = connection
        .accept_bi()
        .await
        .map_err(|error| ServerHandshakeError::Connection(lost(error)))?;
    let mut send = SendStream::new(send);
    let mut recv = RecvStream::new(recv, connection.clone());

    let refusal = match read_stream_type(&mut recv)
        .await
        .map_err(Interrupted::from)?
    {
        Some(Ok(StreamType::Control)) => None,
        // Known, and not allowed before authentication.
        Some(Ok(_)) => Some(StreamResetCode::NotAllowed),
        Some(Err(_)) => Some(StreamResetCode::UnknownStreamType),
        None => return Err(ProtocolViolation::ControlStreamEnded.into()),
    };
    if let Some(code) = refusal {
        send.reset(code);
        recv.stop(code);
        return Err(ProtocolViolation::NotControlStream.into());
    }

    send.set_priority(priority::CONTROL);
    Ok((
        FrameWriter::new(send, FrameCodec::CONTROL_PRE_AUTH),
        FrameReader::new(recv, FrameCodec::CONTROL_PRE_AUTH),
    ))
}

/// Reads the next handshake message of the client.
async fn next_message(
    reader: &mut FrameReader<ClientHandshake>,
) -> Result<client_handshake::Kind, ServerHandshakeError> {
    match reader.next().await.map_err(Interrupted::from)? {
        Some(ClientHandshake { kind: Some(kind) }) => Ok(kind),
        // A frame that holds no message this version knows.
        Some(ClientHandshake { kind: None }) => Err(ProtocolViolation::UnexpectedMessage.into()),
        None => Err(ProtocolViolation::ControlStreamEnded.into()),
    }
}

/// Sends a refusal.
async fn refuse(
    writer: &mut FrameWriter<ServerHandshake>,
    refusal: Refusal,
) -> Result<(), ServerHandshakeError> {
    let result = AuthResult {
        outcome: Some(auth_result::Outcome::Refusal(refusal.to_message())),
    };
    Ok(writer
        .send(&result.into())
        .await
        .map_err(Interrupted::from)?)
}

/// Gives a refused client the time to receive its `AuthResult`: closing a
/// connection drops what was not delivered yet. Waits until the client has
/// acknowledged the control stream, for at most the linger time and never
/// past the deadline.
async fn linger(
    writer: &mut FrameWriter<ServerHandshake>,
    shared: &ServerShared,
    deadline: Instant,
) {
    let stream = writer.stream_mut();
    if stream.finish().is_err() {
        return;
    }
    let until = deadline.min(Instant::now() + shared.config.refusal_linger);
    let _ = timeout_at(until, stream.acknowledged()).await;
}

/// Checks the key and the signature of a login.
fn verify_login(
    authenticate: &Authenticate,
    exporter: &Exporter,
    server_identity: &PublicKey,
) -> Result<PublicKey, LoginError> {
    let key = authenticate
        .user_key
        .as_ref()
        .ok_or(LoginError::MissingKey)?;
    match KeyAlgorithm::try_from(key.algorithm) {
        Ok(KeyAlgorithm::Ed25519) => {}
        Ok(KeyAlgorithm::WebauthnEs256 | KeyAlgorithm::WebauthnEd25519) => {
            return Err(LoginError::HardwareKeyUnsupported);
        }
        Ok(KeyAlgorithm::Unspecified) | Err(_) => {
            return Err(LoginError::UnknownKeyAlgorithm(key.algorithm));
        }
    }
    let user_key = PublicKey::from_slice(&key.public_key).map_err(LoginError::InvalidKey)?;
    let signature = Signature::from_slice(&authenticate.signature)
        .map_err(|_| LoginError::MalformedSignature)?;
    verify_user_auth(&user_key, exporter, server_identity, &signature)
        .map_err(|_| LoginError::InvalidSignature)?;
    Ok(user_key)
}
