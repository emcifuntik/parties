//! Server and client endpoints: the transport profile of
//! `docs/architecture/03-protocol-v2.md` section 1 applied to the QUIC
//! library.
//!
//! | Item of the profile | Where it is set |
//! |---|---|
//! | QUIC v1 with datagrams | The library's default version; datagram buffers on both ends |
//! | ALPN `parties/2` | [`TransportProfile::alpn_protocols`] |
//! | TLS 1.3, no 0-RTT, no resumption | [`crate::tls`]; the server also hands out no address-validation token |
//! | Idle timeout 30 s, keep-alive every 10 s from the client | [`TransportProfile::idle_timeout`], [`ClientConfig::keep_alive_interval`] |
//! | Streams before authentication: 1 bidirectional, 0 unidirectional | The server's initial stream limits; raised when the handshake succeeds |
//! | Streams after authentication: 16 bidirectional, 64 unidirectional | Granted by the server to its client. A client grants its server 64 unidirectional streams and no bidirectional one: a server only opens video frame streams |
//! | Unidirectional stream receive window 4 MiB | [`TransportProfile::stream_receive_window`] |
//! | Socket buffers of 4 MiB on the server, 1 MiB on a client | The module `socket` |
//! | Stream limits after authentication | [`TransportProfile::max_uni_streams`], [`ServerConfig::max_bidi_streams`] |
//! | Congestion control, loss detection | [`TransportProfile::congestion_control`], [`TransportProfile::loss_detection`]; see [`crate::congestion`] |
//!
//! An endpoint must be created inside a Tokio runtime.

use core::net::SocketAddr;
use std::sync::Arc;

use parties_identity::PublicKey;
use parties_proto::codes::CloseCode;
use parties_proto::limits::{MAX_BIDI_STREAMS_PRE_AUTH, MAX_UNI_STREAMS_PRE_AUTH};
use quinn::crypto::rustls::{QuicClientConfig, QuicServerConfig};
use thiserror::Error;
use tokio::time::Instant;

use crate::close::{ConnectionLost, lost};
use crate::config::{ClientConfig, ServerConfig, TransportProfile};
use crate::congestion;
use crate::handshake::client::{ServerCheck, TrustedServer, UnknownServer};
use crate::handshake::server::Unauthenticated;
use crate::query::{QueryInbox, QuerySocket};
use crate::socket;
use crate::tls::{self, CertificateError, PinVerifier, ServerIdentity, ServerTrust, Verdict};

/// The TLS alert `no_application_protocol` (RFC 7301): the two ends share
/// no ALPN protocol, so they speak different major versions.
const ALERT_NO_APPLICATION_PROTOCOL: u8 = 120;

/// The QUIC transport error code `CONNECTION_REFUSED`.
const CONNECTION_REFUSED: u64 = 0x2;

/// Why an endpoint could not be created.
#[derive(Debug, Error)]
pub enum EndpointError {
    /// The UDP socket could not be bound, or there is no Tokio runtime.
    #[error("the socket could not be set up: {0}")]
    Io(#[from] std::io::Error),
    /// A value of the configuration is out of the range QUIC can express.
    #[error("the configuration value `{0}` is out of range")]
    OutOfRange(&'static str),
    /// The TLS library refused the configuration.
    #[error("the TLS configuration was refused: {0}")]
    Tls(String),
}

/// The Tokio runtime this is called in.
fn runtime() -> std::io::Result<Arc<dyn quinn::Runtime>> {
    quinn::default_runtime().ok_or_else(|| std::io::Error::other("there is no Tokio runtime"))
}

/// A value of the configuration as a QUIC variable-length integer.
fn varint(name: &'static str, value: u64) -> Result<quinn::VarInt, EndpointError> {
    quinn::VarInt::from_u64(value).map_err(|_| EndpointError::OutOfRange(name))
}

/// Makes the connection ids of a server: 8 random bytes.
///
/// quinn's default has 3 random bytes and 5 that follow from them, and
/// `Endpoint::retry` does not look whether the id it names is taken. With a
/// thousand members, who hold several ids each, one Retry in some thousands
/// named the id of somebody else's connection: everything the client sent
/// from then on went to that connection, and it signed in to nobody until it
/// timed out.
///
/// The default can tell an id that is not its own, which these cannot. So a
/// stray packet may be answered with a stateless reset, which is shorter
/// than the packet and goes out at most every 20 ms.
fn server_ids() -> Box<dyn quinn::ConnectionIdGenerator> {
    Box::new(quinn_proto::RandomConnectionIdGenerator::new(8))
}

/// What the endpoint of a server sets differently from quinn.
fn server_endpoint_config() -> quinn::EndpointConfig {
    let mut config = quinn::EndpointConfig::default();
    config.cid_generator(server_ids);
    config
}

/// What both ends set the same way.
fn transport(profile: &TransportProfile) -> Result<quinn::TransportConfig, EndpointError> {
    let mut transport = quinn::TransportConfig::default();
    let idle_timeout = quinn::IdleTimeout::try_from(profile.idle_timeout)
        .map_err(|_| EndpointError::OutOfRange("idle_timeout"))?;
    let loss = profile.loss_detection;
    // RFC 9002 section 6.1: a packet threshold below 3 or a time threshold
    // below one round trip declares packets lost that are merely reordered.
    if loss.packet_threshold < 3 {
        return Err(EndpointError::OutOfRange("loss_detection.packet_threshold"));
    }
    if loss.time_threshold_permille < 1000 {
        return Err(EndpointError::OutOfRange(
            "loss_detection.time_threshold_permille",
        ));
    }
    varint("max_uni_streams", profile.max_uni_streams)?;
    transport
        .max_idle_timeout(Some(idle_timeout))
        .stream_receive_window(varint(
            "stream_receive_window",
            profile.stream_receive_window,
        )?)
        .datagram_receive_buffer_size(Some(profile.datagram_receive_buffer))
        .datagram_send_buffer_size(profile.datagram_send_buffer)
        .packet_threshold(loss.packet_threshold)
        .time_threshold(f32::from(loss.time_threshold_permille) / 1000.0)
        .congestion_controller_factory(congestion::factory(profile.congestion_control));
    Ok(transport)
}

/// What a server endpoint shares with the connections it accepts.
#[derive(Debug)]
pub(crate) struct ServerShared {
    pub(crate) identity: ServerIdentity,
    pub(crate) config: ServerConfig,
}

/// The listening end: one UDP socket, the server's identity and the
/// transport profile.
#[derive(Debug)]
pub struct ServerEndpoint {
    endpoint: quinn::Endpoint,
    shared: Arc<ServerShared>,
}

impl ServerEndpoint {
    /// Binds a UDP socket and starts listening.
    ///
    /// # Errors
    ///
    /// An [`EndpointError`] when the socket cannot be bound or the
    /// configuration is unusable.
    pub fn bind(
        address: SocketAddr,
        identity: ServerIdentity,
        config: ServerConfig,
    ) -> Result<Self, EndpointError> {
        let server = Self::quic_config(&identity, &config)?;
        let endpoint = quinn::Endpoint::new(
            server_endpoint_config(),
            Some(server),
            socket::server(address)?,
            runtime()?,
        )?;
        Ok(Self {
            endpoint,
            shared: Arc::new(ServerShared { identity, config }),
        })
    }

    /// Binds a UDP socket and starts listening, like [`ServerEndpoint::bind`],
    /// and hands the server query datagrams that arrive on the socket to the
    /// returned inbox instead of the QUIC library (see [`crate::query`]).
    ///
    /// # Errors
    ///
    /// An [`EndpointError`] when the socket cannot be bound or the
    /// configuration is unusable.
    pub fn bind_with_queries(
        address: SocketAddr,
        identity: ServerIdentity,
        config: ServerConfig,
    ) -> Result<(Self, QueryInbox), EndpointError> {
        let server = Self::quic_config(&identity, &config)?;
        let runtime: Arc<dyn quinn::Runtime> = Arc::new(quinn::TokioRuntime);
        let socket = runtime.wrap_udp_socket(socket::server(address)?)?;
        let (socket, inbox) = QuerySocket::wrap(socket);
        let endpoint = quinn::Endpoint::new_with_abstract_socket(
            server_endpoint_config(),
            Some(server),
            socket,
            runtime,
        )?;
        Ok((
            Self {
                endpoint,
                shared: Arc::new(ServerShared { identity, config }),
            },
            inbox,
        ))
    }

    /// The library's server configuration for `identity` and `config`.
    fn quic_config(
        identity: &ServerIdentity,
        config: &ServerConfig,
    ) -> Result<quinn::ServerConfig, EndpointError> {
        let crypto = tls::server_config(identity, &config.profile.alpn_protocols)
            .map_err(|error| EndpointError::Tls(error.to_string()))?;
        let crypto = QuicServerConfig::try_from(crypto)
            .map_err(|error| EndpointError::Tls(error.to_string()))?;

        // A connection starts with the budget of an unauthenticated one
        // (`docs/architecture/04-connection-security.md` section 6.1): one
        // bidirectional stream and a small receive window. The handshake
        // raises both.
        let mut transport = transport(&config.profile)?;
        varint("max_bidi_streams", config.max_bidi_streams)?;
        transport
            .max_concurrent_bidi_streams(varint("bidi streams", MAX_BIDI_STREAMS_PRE_AUTH)?)
            .max_concurrent_uni_streams(varint("uni streams", MAX_UNI_STREAMS_PRE_AUTH)?)
            .receive_window(varint(
                "pre_auth_receive_window",
                config.pre_auth_receive_window,
            )?);

        let mut server = quinn::ServerConfig::with_crypto(Arc::new(crypto));
        server
            .transport_config(Arc::new(transport))
            // What may arrive for an attempt before it is accepted or
            // refused. A client has nothing to send by then but its first
            // packet again.
            .incoming_buffer_size(config.pre_auth_receive_window);
        // No address-validation tokens for later connections: like a
        // resumption ticket, a token is state a client would have to keep.
        // Address validation by Retry does not depend on them.
        let mut tokens = quinn::ValidationTokenConfig::default();
        tokens.sent(0);
        server.validation_token_config(tokens);
        Ok(server)
    }

    /// The address the socket is bound to.
    ///
    /// # Errors
    ///
    /// The error of the operating system.
    pub fn local_addr(&self) -> std::io::Result<SocketAddr> {
        self.endpoint.local_addr()
    }

    /// The identity key of the server: what clients pin.
    #[must_use]
    pub fn public_key(&self) -> &PublicKey {
        self.shared.identity.public_key()
    }

    /// Waits for the next connection attempt. Nothing has been allocated
    /// for it yet and nothing has been answered: the caller decides with
    /// the methods of [`Incoming`]. Returns `None` once the endpoint is
    /// closed.
    pub async fn accept(&self) -> Option<Incoming> {
        let incoming = self.endpoint.accept().await?;
        Some(Incoming {
            incoming,
            shared: Arc::clone(&self.shared),
        })
    }

    /// How many connections are open, authenticated or not.
    #[must_use]
    pub fn open_connections(&self) -> usize {
        self.endpoint.open_connections()
    }

    /// Closes every connection with `code` and refuses new ones.
    pub fn close(&self, code: CloseCode) {
        self.endpoint
            .close(quinn::VarInt::from_u32(code.code()), &[]);
    }

    /// A graceful stop: closes every connection with `SERVER_SHUTDOWN` and
    /// waits until the closes have gone out.
    pub async fn shutdown(&self) {
        self.close(CloseCode::ServerShutdown);
        self.endpoint.wait_idle().await;
    }
}

/// A connection attempt, before the server has spent anything on it
/// (`docs/architecture/06-server-design.md` section 3). The four ways to
/// dispose of it are those of the admission diagram; dropping it refuses
/// it.
#[derive(Debug)]
pub struct Incoming {
    incoming: quinn::Incoming,
    shared: Arc<ServerShared>,
}

impl Incoming {
    /// The address the attempt comes from. It is proven only when
    /// [`Incoming::address_validated`] says so.
    #[must_use]
    pub fn remote_address(&self) -> SocketAddr {
        self.incoming.remote_address()
    }

    /// Whether the sender has shown that it receives packets at its source
    /// address, by answering a Retry.
    #[must_use]
    pub fn address_validated(&self) -> bool {
        self.incoming.remote_address_validated()
    }

    /// Accepts the attempt. The deadline to authenticate starts now.
    ///
    /// An attempt that cannot become a connection, for example one that
    /// offers no ALPN protocol of this server, is accepted like any other:
    /// [`Unauthenticated::handshake`] reports the failure, so that a caller
    /// has one place to look.
    #[must_use]
    pub fn accept(self) -> Unauthenticated {
        let deadline = Instant::now() + self.shared.config.auth_deadline;
        let remote_address = self.incoming.remote_address();
        let connecting = self.incoming.accept().map_err(lost);
        Unauthenticated::new(connecting, remote_address, deadline, self.shared)
    }

    /// Asks the sender to prove its source address first (QUIC Retry). The
    /// client connects again by itself, and that attempt is validated.
    ///
    /// # Errors
    ///
    /// The attempt itself when its address is validated already: it can
    /// only be accepted, refused or ignored.
    pub fn retry(self) -> Result<(), Box<Self>> {
        let Self { incoming, shared } = self;
        incoming.retry().map_err(|error| {
            Box::new(Self {
                incoming: error.into_incoming(),
                shared,
            })
        })
    }

    /// Refuses the attempt: the client learns at once that the server will
    /// not talk to it.
    pub fn refuse(self) {
        self.incoming.refuse();
    }

    /// Drops the attempt without an answer: for a banned source address.
    pub fn ignore(self) {
        self.incoming.ignore();
    }
}

/// Why a client could not connect.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum ConnectError {
    /// The server presented a key that differs from the pin, and no
    /// rotation statement leads to it; or a key that does not have the
    /// hash a join code names ([`ServerTrust::key_hash`]). A hard failure:
    /// nothing was sent, and there is no way to go on with this
    /// connection.
    #[error("the server presented a key that is not the pinned one")]
    PinMismatch {
        /// The key the server presented.
        presented: PublicKey,
    },
    /// The server's certificate carries no usable Ed25519 key.
    #[error("the server's certificate is not acceptable: {0}")]
    Certificate(CertificateError),
    /// The server speaks no major version of the protocol this client
    /// speaks: the ALPN negotiation failed.
    #[error("the server does not speak this major version of the protocol")]
    ProtocolMismatch,
    /// The server refused the connection before the TLS handshake.
    #[error("the server refused the connection")]
    Refused,
    /// The TLS handshake did not finish within the handshake timeout.
    #[error("the server did not answer in time")]
    Timeout,
    /// The connection could not be started with these parameters.
    #[error("the connection could not be started: {0}")]
    Invalid(String),
    /// The connection failed for another reason.
    #[error(transparent)]
    Connection(ConnectionLost),
}

/// The connecting end: one UDP socket for any number of connections.
#[derive(Debug)]
pub struct ClientEndpoint {
    endpoint: quinn::Endpoint,
    transport: Arc<quinn::TransportConfig>,
    config: Arc<ClientConfig>,
}

impl ClientEndpoint {
    /// Binds a UDP socket to connect from. `0.0.0.0:0` or `[::]:0` lets
    /// the operating system choose.
    ///
    /// # Errors
    ///
    /// An [`EndpointError`] when the socket cannot be bound or the
    /// configuration is unusable.
    pub fn bind(local: SocketAddr, config: ClientConfig) -> Result<Self, EndpointError> {
        let mut transport = transport(&config.profile)?;
        transport
            .keep_alive_interval(Some(config.keep_alive_interval))
            .receive_window(varint("receive_window", config.profile.receive_window)?)
            // A server opens video frame streams toward its viewers and
            // nothing else.
            .max_concurrent_bidi_streams(quinn::VarInt::from_u32(0))
            .max_concurrent_uni_streams(varint("max_uni_streams", config.profile.max_uni_streams)?);
        let endpoint = quinn::Endpoint::new(
            quinn::EndpointConfig::default(),
            None,
            socket::client(local)?,
            runtime()?,
        )?;
        Ok(Self {
            endpoint,
            transport: Arc::new(transport),
            config: Arc::new(config),
        })
    }

    /// The address the socket is bound to.
    ///
    /// # Errors
    ///
    /// The error of the operating system.
    pub fn local_addr(&self) -> std::io::Result<SocketAddr> {
        self.endpoint.local_addr()
    }

    /// Connects to a server and checks the key it presents against
    /// `trust`, inside the TLS handshake.
    ///
    /// With a pin, a server that presents the pinned key gives
    /// [`ServerCheck::Trusted`], and so does, with the hash of a join
    /// code, a server that presents a key with that hash: the whole key is
    /// then [`TrustedServer::server_key`]. With no pin, the TLS handshake
    /// completes with whatever key the server has and the result is
    /// [`ServerCheck::Unknown`]: nothing has been sent, and the caller
    /// shows the key to the user. Nothing is trusted silently.
    ///
    /// # Errors
    ///
    /// [`ConnectError::PinMismatch`] when the server presents another key
    /// than the pinned one, or a key with another hash than the one named. The client aborts the TLS handshake at the
    /// server's certificate, before it has sent a byte of its own. Other
    /// variants for failures of the network and of the negotiation.
    pub async fn connect(
        &self,
        server: SocketAddr,
        trust: &ServerTrust,
    ) -> Result<ServerCheck, ConnectError> {
        let verifier = Arc::new(PinVerifier::new(trust.clone()));
        let crypto = tls::client_config(&self.config.profile.alpn_protocols, Arc::clone(&verifier))
            .map_err(|error| ConnectError::Invalid(error.to_string()))?;
        let crypto = QuicClientConfig::try_from(crypto)
            .map_err(|error| ConnectError::Invalid(error.to_string()))?;
        let mut config = quinn::ClientConfig::new(Arc::new(crypto));
        config
            .transport_config(Arc::clone(&self.transport))
            // The server sends no address-validation token, and none is
            // kept.
            .token_store(Arc::new(quinn::NoneTokenStore));

        let connecting = self
            .endpoint
            .connect_with(config, server, tls::UNUSED_SERVER_NAME)
            .map_err(|error| ConnectError::Invalid(error.to_string()))?;
        let established = tokio::time::timeout(self.config.handshake_timeout, connecting).await;

        // The verifier knows why it refused; the TLS library only reports
        // an alert.
        let connection = match (established, verifier.verdict()) {
            (_, Some(Verdict::Mismatch { presented })) => {
                return Err(ConnectError::PinMismatch {
                    presented: *presented,
                });
            }
            (_, Some(Verdict::BadCertificate(error))) => {
                return Err(ConnectError::Certificate(error.clone()));
            }
            (Err(_), _) => return Err(ConnectError::Timeout),
            (Ok(Err(error)), _) => return Err(classify(lost(error))),
            (Ok(Ok(connection)), _) => connection,
        };
        let Some(Verdict::Accepted { key, check }) = verifier.verdict() else {
            // The TLS library finished a handshake without showing the
            // certificate to the verifier. Trust nothing.
            return Err(ConnectError::Invalid(
                "the server's certificate was not verified".to_owned(),
            ));
        };
        let trusted = TrustedServer::new(connection, *key, *check, Arc::clone(&self.config));
        Ok(match check {
            parties_identity::PinCheck::Unknown => {
                ServerCheck::Unknown(UnknownServer::new(trusted))
            }
            _ => ServerCheck::Trusted(trusted),
        })
    }

    /// Waits until every connection of this endpoint is gone and its last
    /// packets, the closes included, have been sent.
    pub async fn wait_idle(&self) {
        self.endpoint.wait_idle().await;
    }
}

/// Names the failures of connecting that have a meaning of their own.
fn classify(lost: ConnectionLost) -> ConnectError {
    if lost.tls_alert() == Some(ALERT_NO_APPLICATION_PROTOCOL) {
        return ConnectError::ProtocolMismatch;
    }
    match lost {
        ConnectionLost::Transport {
            code: CONNECTION_REFUSED,
            by_peer: true,
            ..
        } => ConnectError::Refused,
        ConnectionLost::TimedOut => ConnectError::Timeout,
        other => ConnectError::Connection(other),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    #[test]
    fn the_ids_of_a_server_do_not_repeat() {
        // With 3 random bytes about 300 of them would.
        const IDS: usize = 100_000;
        let mut ids = server_ids();
        let made: HashSet<_> = (0..IDS).map(|_| ids.generate_cid()).collect();
        assert_eq!(made.len(), IDS);
        assert_eq!(ids.cid_len(), 8);
    }
}
