//! The client side of the handshake
//! (`docs/rust-rewrite/03-protocol-v2.md` section 4,
//! `docs/rust-rewrite/04-connection-security.md` section 4).
//!
//! The steps are types, so that none can be skipped:
//!
//! | Type | What has happened | What comes next |
//! |---|---|---|
//! | [`ServerCheck`] | TLS is done, the server's key is known, nothing has been sent | A pinned key is [`ServerCheck::Trusted`]; with no pin the user decides on an [`UnknownServer`] |
//! | [`TrustedServer`] | The key is the pin, or the user accepted it | [`TrustedServer::hello`] |
//! | [`Greeted`] | The server answered `Hello` and proved, bound to this connection, that it holds the key of its certificate | [`Greeted::authenticate`], up to three times |
//! | [`ClientSession`] | The server admitted the session and sent its state | Requests, datagrams, streams |

use core::net::SocketAddr;
use core::time::Duration;
use std::sync::Arc;

use parties_identity::handshake::{
    Exporter, KdfParamsError, PasswordKdfParams, PasswordProof, sign_user_auth, verify_server_proof,
};
use parties_identity::{JoinCode, PinCheck, PublicKey, Signature, SigningKey};
use parties_proto::bytes::{Bytes, BytesMut};
use parties_proto::codes::CloseCode;
use parties_proto::frame::{FrameCodec, FrameError};
use parties_proto::limits::{LOCAL_TOKEN_LEN, MAX_AUTH_ATTEMPTS, OWNER_CLAIM_TOKEN_LEN};
use parties_proto::snapshot::ReadyAssembler;
use parties_proto::stream::StreamType;
use parties_proto::v2::{
    self, AuthOk, Authenticate, ClientFrame, Hello, HelloAck, IdentityKey, JoinRequirements,
    KeyAlgorithm, Ready, ServerFrame, ServerHandshake, auth_result, authenticate, server_handshake,
};
use parties_proto::version::{FEATURES, negotiate_features};
use thiserror::Error;
use tokio::time::timeout;

use super::{ExporterUnavailable, Interrupted, ProtocolViolation, Refusal, exporter};
use crate::close::{ConnectionLost, close, lost};
use crate::config::ClientConfig;
use crate::connection::{Connection, Side};
use crate::stream::{FrameReader, FrameWriter, RecvStream, SendStream, priority};

/// The result of connecting: what the pin check said about the server's
/// key. Nothing has been sent to the server yet.
#[derive(Debug)]
pub enum ServerCheck {
    /// The server presented the pinned key, or a key the pinned one rotated
    /// to ([`TrustedServer::pin_check`] tells which).
    Trusted(TrustedServer),
    /// There is no pin. The caller shows the key to the user, as its six
    /// words, and continues or stops.
    Unknown(UnknownServer),
}

/// A connection to a server whose key nobody has vouched for yet. Nothing
/// can be sent on it until the user has accepted the key.
///
/// The server's deadline to authenticate runs meanwhile: a user who takes
/// longer finds the connection closed with `AUTH_TIMEOUT`, and the client
/// connects again with the key as its pin.
#[derive(Debug)]
pub struct UnknownServer {
    server: TrustedServer,
}

impl UnknownServer {
    pub(crate) const fn new(server: TrustedServer) -> Self {
        Self { server }
    }

    /// The key the server presented, to show to the user
    /// ([`PublicKey::fingerprint`] and its six words).
    #[must_use]
    pub const fn server_key(&self) -> &PublicKey {
        &self.server.server_key
    }

    /// The address of the server.
    #[must_use]
    pub fn remote_address(&self) -> SocketAddr {
        self.server.remote_address()
    }

    /// The user accepted the key: the handshake may go on. The caller
    /// stores the key as the pin of this server.
    #[must_use]
    pub fn trust(self) -> TrustedServer {
        self.server
    }

    /// The user turned the key down: the connection is closed with
    /// `NORMAL`, and the server has learned nothing about the client.
    pub fn reject(self) {
        close(&self.server.connection, CloseCode::Normal);
    }

    /// Waits until the connection is gone and says why: the server's
    /// deadline, for a user who takes long.
    pub async fn closed(&self) -> ConnectionLost {
        self.server.closed().await
    }
}

/// A connection to a server whose key the client trusts. Nothing has been
/// sent on it yet.
#[derive(Debug)]
pub struct TrustedServer {
    connection: quinn::Connection,
    server_key: PublicKey,
    pin_check: PinCheck,
    config: Arc<ClientConfig>,
}

/// What a client says about itself in `Hello`. For the server's logs and
/// its statistics page; a server never trusts it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ClientInfo {
    /// The name of the client software.
    pub name: String,
    /// Its version.
    pub version: String,
    /// The platform it runs on.
    pub platform: String,
}

impl TrustedServer {
    pub(crate) const fn new(
        connection: quinn::Connection,
        server_key: PublicKey,
        pin_check: PinCheck,
        config: Arc<ClientConfig>,
    ) -> Self {
        Self {
            connection,
            server_key,
            pin_check,
            config,
        }
    }

    /// The identity key of the server: the key of its TLS certificate.
    #[must_use]
    pub const fn server_key(&self) -> &PublicKey {
        &self.server_key
    }

    /// How the key relates to the pin. [`PinCheck::Rotated`] means the
    /// server changed its key and a rotation statement vouches for the new
    /// one: the caller replaces its pin with [`TrustedServer::server_key`].
    /// [`PinCheck::Unknown`] means there was no pin and the user accepted
    /// the key.
    pub const fn pin_check(&self) -> PinCheck {
        self.pin_check
    }

    /// The address of the server.
    #[must_use]
    pub fn remote_address(&self) -> SocketAddr {
        self.connection.remote_address()
    }

    /// The channel binding of this connection
    /// (`docs/rust-rewrite/03-protocol-v2.md` section 4.1).
    ///
    /// # Errors
    ///
    /// [`ExporterUnavailable`] for a defect of the TLS library.
    pub fn exporter(&self) -> Result<Exporter, ExporterUnavailable> {
        exporter(&self.connection)
    }

    /// Waits until the connection is gone and says why.
    pub async fn closed(&self) -> ConnectionLost {
        lost(self.connection.closed().await)
    }

    /// Opens the control stream, sends `Hello` and reads `HelloAck`. The
    /// server's proof must verify on this connection, and the key it proves
    /// must be the key of the TLS certificate, which is the key the pin
    /// check accepted.
    ///
    /// # Errors
    ///
    /// A [`ClientHandshakeError`]; the connection is closed by then.
    pub async fn hello(self, client: &ClientInfo) -> Result<Greeted, ClientHandshakeError> {
        let connection = self.connection.clone();
        self.greet(client)
            .await
            .map_err(|error| fail(&connection, error))
    }

    async fn greet(self, client: &ClientInfo) -> Result<Greeted, ClientHandshakeError> {
        let Self {
            connection,
            server_key,
            config,
            ..
        } = self;
        let step = config.handshake_timeout;
        let exporter = exporter(&connection)?;

        let (send, recv) = within(step, connection.open_bi())
            .await?
            .map_err(|error| ClientHandshakeError::Connection(lost(error)))?;
        let send = SendStream::new(send);
        send.set_priority(priority::CONTROL);
        let mut writer = FrameWriter::new(send, FrameCodec::CONTROL_PRE_AUTH);
        let mut reader = FrameReader::new(
            RecvStream::new(recv, connection.clone()),
            FrameCodec::CONTROL_PRE_AUTH,
        );

        // The type of the stream and `Hello` leave together.
        let hello = Hello {
            protocol_minor: config.protocol_minor,
            features: FEATURES.iter().map(|&name| name.to_owned()).collect(),
            client_name: client.name.clone(),
            client_version: client.version.clone(),
            platform: client.platform.clone(),
        };
        let mut first = BytesMut::new();
        StreamType::Control.encode(&mut first);
        FrameCodec::CONTROL_PRE_AUTH
            .encode(&v2::ClientHandshake::from(hello), &mut first)
            .map_err(ClientHandshakeError::MessageTooLong)?;
        within(step, writer.send_encoded(&first))
            .await?
            .map_err(Interrupted::from)?;

        let hello_ack = match next_message(&mut reader, step).await? {
            server_handshake::Kind::HelloAck(hello_ack) => hello_ack,
            // A server that cannot serve this version refuses `Hello`.
            server_handshake::Kind::AuthResult(v2::AuthResult {
                outcome: Some(auth_result::Outcome::Refusal(refusal)),
            }) => {
                return Err(ClientHandshakeError::Refused(Refusal::from_message(
                    &refusal,
                )));
            }
            _ => return Err(ProtocolViolation::UnexpectedMessage.into()),
        };
        let server = check_hello_ack(hello_ack, &server_key, &exporter, config.protocol_minor)?;

        Ok(Greeted {
            connection,
            writer,
            reader,
            server,
            exporter,
            attempts: 0,
            config,
        })
    }
}

/// Verifies `HelloAck` and keeps what a client needs from it.
fn check_hello_ack(
    hello_ack: HelloAck,
    certificate_key: &PublicKey,
    exporter: &Exporter,
    offered_minor: u32,
) -> Result<ServerGreeting, ClientHandshakeError> {
    // The key the server claims must be the one TLS showed and the pin
    // check accepted. In the pinned-key mode there is no other key.
    let announced = PublicKey::from_slice(&hello_ack.server_identity).ok();
    if announced.as_ref() != Some(certificate_key) {
        return Err(ClientHandshakeError::ServerKeyMismatch);
    }
    let proof = Signature::from_slice(&hello_ack.server_proof)
        .map_err(|_| ClientHandshakeError::ServerProofInvalid)?;
    verify_server_proof(certificate_key, exporter, &proof)
        .map_err(|_| ClientHandshakeError::ServerProofInvalid)?;

    if hello_ack.protocol_minor > offered_minor {
        return Err(ProtocolViolation::BadNegotiation.into());
    }
    Ok(ServerGreeting {
        server_key: *certificate_key,
        protocol_minor: hello_ack.protocol_minor,
        // Only what this client offered counts as negotiated.
        features: negotiate_features(FEATURES, &hello_ack.features)
            .into_iter()
            .map(str::to_owned)
            .collect(),
        join: hello_ack.join.unwrap_or_default(),
        server_name: hello_ack.server_name,
    })
}

/// What a server said in `HelloAck`, after its proof has been verified.
#[derive(Clone, Debug, PartialEq)]
pub struct ServerGreeting {
    /// The identity key of the server, proven on this connection.
    pub server_key: PublicKey,
    /// The protocol minor version the connection uses: the lower of the two
    /// sides'.
    pub protocol_minor: u32,
    /// The optional features the connection uses.
    pub features: Vec<String>,
    /// What a new identity needs to become a member.
    pub join: JoinRequirements,
    /// The display name of the server; empty when it is hidden. Untrusted
    /// text.
    pub server_name: String,
}

impl ServerGreeting {
    /// The parameters of the join password's key derivation, when the
    /// server announced any. They come from a server that may be hostile,
    /// so they are accepted only within the bounds of `parties-identity`.
    ///
    /// # Errors
    ///
    /// A [`KdfParamsError`] for parameters outside the bounds: the client
    /// must not derive a key with them.
    pub fn password_kdf(&self) -> Result<Option<PasswordKdfParams>, KdfParamsError> {
        self.join
            .password_kdf
            .as_ref()
            .map(|kdf| {
                PasswordKdfParams::new(kdf.memory_kib, kdf.iterations, kdf.parallelism, &kdf.salt)
            })
            .transpose()
    }
}

/// The join credential of a login: at most one
/// (`docs/rust-rewrite/04-connection-security.md` section 5.3).
#[derive(Clone, Debug)]
pub enum JoinCredential {
    /// A join code.
    Code(JoinCode),
    /// The proof of knowledge of the join password, made for this
    /// connection with [`Greeted::exporter`].
    PasswordProof(PasswordProof),
    /// The ownership claim token a new server prints at its first start
    /// (`docs/rust-rewrite/12-decisions.md`, Q22).
    OwnerClaim(OwnerClaimToken),
    /// The local token of the running server, read from its data directory
    /// (`docs/rust-rewrite/07-server-management.md` section 7.1). A server
    /// accepts it only on a connection from a loopback address.
    Local(LocalToken),
}

/// The 32 bytes of the local token of a running server. A credential:
/// wiped when dropped, and left out of `Debug`.
#[derive(Clone)]
pub struct LocalToken(parties_identity::Zeroizing<[u8; LOCAL_TOKEN_LEN]>);

impl LocalToken {
    /// The token of these bytes.
    #[must_use]
    pub fn new(bytes: [u8; LOCAL_TOKEN_LEN]) -> Self {
        Self(parties_identity::Zeroizing::new(bytes))
    }

    /// The bytes of the token, to send them.
    #[must_use]
    pub fn expose(&self) -> &[u8; LOCAL_TOKEN_LEN] {
        &self.0
    }
}

impl core::fmt::Debug for LocalToken {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("LocalToken(..)")
    }
}

/// The 32 bytes of an ownership claim token. A credential: wiped when
/// dropped, and left out of `Debug`.
#[derive(Clone)]
pub struct OwnerClaimToken(parties_identity::Zeroizing<[u8; OWNER_CLAIM_TOKEN_LEN]>);

impl OwnerClaimToken {
    /// The token of these bytes.
    #[must_use]
    pub fn new(bytes: [u8; OWNER_CLAIM_TOKEN_LEN]) -> Self {
        Self(parties_identity::Zeroizing::new(bytes))
    }

    /// The bytes of the token, to send them.
    #[must_use]
    pub fn expose(&self) -> &[u8; OWNER_CLAIM_TOKEN_LEN] {
        &self.0
    }
}

impl core::fmt::Debug for OwnerClaimToken {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("OwnerClaimToken(..)")
    }
}

/// What a login carries besides the signature.
#[derive(Clone, Debug, Default)]
pub struct Login {
    /// The display name of a new member, or a new default display name.
    pub display_name: String,
    /// SHA-512 of the user's profile picture; empty for no picture.
    pub picture_sha512: Bytes,
    /// The counter of the identity level's proof of work.
    pub identity_level_counter: u64,
    /// The join credential. A member needs none.
    pub join: Option<JoinCredential>,
}

/// A connection on which the server has answered `Hello` and proven its
/// identity. The client may sign in.
#[derive(Debug)]
pub struct Greeted {
    connection: quinn::Connection,
    writer: FrameWriter<v2::ClientHandshake>,
    reader: FrameReader<ServerHandshake>,
    server: ServerGreeting,
    exporter: Exporter,
    attempts: u32,
    config: Arc<ClientConfig>,
}

/// The outcome of one `Authenticate`.
#[derive(Debug)]
pub enum Authentication {
    /// The server admitted the session and sent its state.
    Accepted(Box<ClientSession>),
    /// The server refused the login.
    Refused(Refused),
}

/// A refused login.
#[derive(Debug)]
pub struct Refused {
    /// Why the server refused.
    pub refusal: Refusal,
    /// The connection, when it is still good for another attempt: after
    /// [`Refusal::JoinRequired`], while attempts are left. Otherwise the
    /// server closes the connection with `AUTH_FAILED`.
    pub retry: Option<Box<Greeted>>,
}

impl Authentication {
    /// The session, or the refusal as an error.
    ///
    /// # Errors
    ///
    /// [`ClientHandshakeError::Refused`] when the login was refused; a
    /// connection that could have tried again is dropped.
    pub fn accepted(self) -> Result<ClientSession, ClientHandshakeError> {
        match self {
            Self::Accepted(session) => Ok(*session),
            Self::Refused(refused) => Err(ClientHandshakeError::Refused(refused.refusal)),
        }
    }
}

impl Greeted {
    /// What the server said in `HelloAck`.
    #[must_use]
    pub const fn server(&self) -> &ServerGreeting {
        &self.server
    }

    /// The channel binding of this connection: what a `password_proof` is
    /// made for.
    #[must_use]
    pub const fn exporter(&self) -> &Exporter {
        &self.exporter
    }

    /// How many `Authenticate` attempts the connection has left.
    #[must_use]
    pub const fn attempts_left(&self) -> u32 {
        MAX_AUTH_ATTEMPTS.saturating_sub(self.attempts)
    }

    /// Signs in: sends `Authenticate` with the signature of `user_key` over
    /// this connection and this server, and reads the answer. When the
    /// server admits the session, its state snapshot is read and put
    /// together too.
    ///
    /// # Errors
    ///
    /// A [`ClientHandshakeError`] when the handshake broke; the connection
    /// is closed by then. A refusal is not an error here: see
    /// [`Authentication::Refused`].
    pub async fn authenticate(
        self,
        user_key: &SigningKey,
        login: &Login,
    ) -> Result<Authentication, ClientHandshakeError> {
        let connection = self.connection.clone();
        self.sign_in(user_key, login)
            .await
            .map_err(|error| fail(&connection, error))
    }

    async fn sign_in(
        mut self,
        user_key: &SigningKey,
        login: &Login,
    ) -> Result<Authentication, ClientHandshakeError> {
        let step = self.config.handshake_timeout;
        let signature = sign_user_auth(user_key, &self.exporter, &self.server.server_key);
        let message = Authenticate {
            user_key: Some(IdentityKey {
                algorithm: KeyAlgorithm::Ed25519.into(),
                public_key: Bytes::copy_from_slice(user_key.public_key().as_bytes()),
            }),
            signature: Bytes::copy_from_slice(signature.as_bytes()),
            webauthn: None,
            identity_chain: Vec::new(),
            identity_level_counter: login.identity_level_counter,
            join_credential: login.join.as_ref().map(|credential| match credential {
                JoinCredential::Code(code) => authenticate::JoinCredential::JoinCode(
                    code.expose_compact().as_str().to_owned(),
                ),
                JoinCredential::PasswordProof(proof) => {
                    authenticate::JoinCredential::PasswordProof(Bytes::copy_from_slice(
                        proof.as_bytes(),
                    ))
                }
                JoinCredential::OwnerClaim(token) => authenticate::JoinCredential::OwnerClaimToken(
                    Bytes::copy_from_slice(token.expose()),
                ),
                JoinCredential::Local(token) => {
                    authenticate::JoinCredential::LocalToken(Bytes::copy_from_slice(token.expose()))
                }
            }),
            display_name: login.display_name.clone(),
            picture_sha512: login.picture_sha512.clone(),
        };
        within(step, self.writer.send(&message.into()))
            .await?
            .map_err(Interrupted::from)?;
        self.attempts += 1;

        let accepted = match next_message(&mut self.reader, step).await? {
            server_handshake::Kind::AuthResult(v2::AuthResult {
                outcome: Some(auth_result::Outcome::Ok(accepted)),
            }) => accepted,
            server_handshake::Kind::AuthResult(v2::AuthResult {
                outcome: Some(auth_result::Outcome::Refusal(refusal)),
            }) => {
                let refusal = Refusal::from_message(&refusal);
                let retry = (refusal.allows_retry() && self.attempts < MAX_AUTH_ATTEMPTS)
                    .then(|| Box::new(self));
                return Ok(Authentication::Refused(Refused { refusal, retry }));
            }
            _ => return Err(ProtocolViolation::UnexpectedMessage.into()),
        };

        // Authenticated: the snapshot may use the frame size of a member.
        self.reader.set_max_len(FrameCodec::CONTROL.max_len());
        let mut assembler = ReadyAssembler::new();
        let ready = loop {
            let server_handshake::Kind::Ready(part) = next_message(&mut self.reader, step).await?
            else {
                return Err(ProtocolViolation::UnexpectedMessage.into());
            };
            if let Some(ready) = assembler.push(part).map_err(ProtocolViolation::Snapshot)? {
                break ready;
            }
        };

        Ok(Authentication::Accepted(Box::new(ClientSession {
            connection: Connection::new(self.connection, Side::Client),
            control_tx: self.writer.retype(FrameCodec::CONTROL),
            control_rx: self.reader.retype(FrameCodec::CONTROL),
            server: self.server,
            accepted,
            ready,
        })))
    }
}

/// An authenticated session on the client: the connection, the control
/// stream in its envelope types, and the state the server sent.
#[derive(Debug)]
pub struct ClientSession {
    /// The connection: datagrams and typed streams.
    pub connection: Connection,
    /// The sending half of the control stream: requests.
    pub control_tx: FrameWriter<ClientFrame>,
    /// The receiving half of the control stream: responses and events.
    pub control_rx: FrameReader<ServerFrame>,
    /// What the server said in `HelloAck`.
    pub server: ServerGreeting,
    /// The user id and the session id the server assigned, and whether it
    /// wants the bytes of the profile picture.
    pub accepted: AuthOk,
    /// The state snapshot, put together from its frames.
    pub ready: Ready,
}

/// Why the handshake failed on the client. The connection is closed.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum ClientHandshakeError {
    /// The server did not answer a step within the handshake timeout.
    #[error("the server did not answer in time")]
    Timeout,
    /// The server broke the handshake.
    #[error("protocol violation: {0}")]
    Violation(#[from] ProtocolViolation),
    /// `HelloAck` names another identity key than the one of the server's
    /// TLS certificate.
    #[error("the server announced another key than the one of its certificate")]
    ServerKeyMismatch,
    /// The server's proof does not verify on this connection.
    #[error("the server's proof of its identity does not verify")]
    ServerProofInvalid,
    /// The server refused, for good.
    #[error("the server refused: {0}")]
    Refused(Refusal),
    /// A message of this client does not fit its frame: a name in
    /// [`ClientInfo`] or [`Login`] is far too long.
    #[error("a handshake message does not fit its frame: {0}")]
    MessageTooLong(FrameError),
    /// A defect on this end: the channel binding could not be derived.
    #[error(transparent)]
    Exporter(#[from] ExporterUnavailable),
    /// The connection was lost. A server that closed it gave a code:
    /// [`ConnectionLost::close_code`].
    #[error(transparent)]
    Connection(ConnectionLost),
}

impl ClientHandshakeError {
    /// Whether the server did something the protocol forbids. The client
    /// then closes the connection with `PROTOCOL_VIOLATION`; in every other
    /// case dropping the connection closes it with `NORMAL`.
    #[must_use]
    pub const fn is_server_fault(&self) -> bool {
        matches!(
            self,
            Self::Violation(_) | Self::ServerKeyMismatch | Self::ServerProofInvalid
        )
    }
}

impl From<Interrupted> for ClientHandshakeError {
    fn from(interrupted: Interrupted) -> Self {
        match interrupted {
            Interrupted::Violation(violation) => Self::Violation(violation),
            Interrupted::Connection(lost) => Self::Connection(lost),
            Interrupted::TooLong(error) => Self::MessageTooLong(error),
        }
    }
}

/// Closes the connection the way the error asks for, and hands the error
/// on.
fn fail(connection: &quinn::Connection, error: ClientHandshakeError) -> ClientHandshakeError {
    if error.is_server_fault() {
        close(connection, CloseCode::ProtocolViolation);
    }
    error
}

/// One step of the handshake, bounded by the handshake timeout.
async fn within<T>(
    step: Duration,
    future: impl Future<Output = T>,
) -> Result<T, ClientHandshakeError> {
    timeout(step, future)
        .await
        .map_err(|_| ClientHandshakeError::Timeout)
}

/// Reads the next handshake message of the server.
async fn next_message(
    reader: &mut FrameReader<ServerHandshake>,
    step: Duration,
) -> Result<server_handshake::Kind, ClientHandshakeError> {
    match within(step, reader.next())
        .await?
        .map_err(Interrupted::from)?
    {
        Some(ServerHandshake { kind: Some(kind) }) => Ok(kind),
        // A frame that holds no message this version knows.
        Some(ServerHandshake { kind: None }) => Err(ProtocolViolation::UnexpectedMessage.into()),
        None => Err(ProtocolViolation::ControlStreamEnded.into()),
    }
}
