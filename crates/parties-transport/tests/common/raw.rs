//! A peer written against the QUIC library directly, sharing no code with
//! the crate under test besides `parties-proto` and `parties-identity`.
//!
//! A [`connect`]ed raw client accepts any server certificate and verifies
//! the TLS handshake signature with the library's own WebPKI code, so every
//! test that uses it also shows that the self-signed certificate and the
//! handshake signature of the crate are what a standard TLS stack expects.
//! Beyond that it does whatever a test tells it: open a stream of any type,
//! send any bytes, sign anything.

use core::net::SocketAddr;
use std::sync::Arc;

use parties_identity::handshake::{
    EXPORTER_CONTEXT, EXPORTER_LABEL, Exporter, sign_server_proof, sign_user_auth,
};
use parties_identity::{PublicKey, SigningKey};
use parties_proto::bytes::{Bytes, BytesMut};
use parties_proto::frame::FrameCodec;
use parties_proto::prost::Message;
use parties_proto::v2::{
    AuthResult, Authenticate, ClientHandshake, Hello, HelloAck, IdentityKey, KeyAlgorithm, Ready,
    ServerHandshake, auth_result, server_handshake,
};
use parties_proto::varint::VarInt;
use parties_proto::version::{ALPN, PROTOCOL_MINOR};
use parties_transport::ServerIdentity;
use quinn::crypto::rustls::{QuicClientConfig, QuicServerConfig};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::CryptoProvider;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName, UnixTime};
use rustls::{DigitallySignedStruct, SignatureScheme};

use super::{loopback, soon};

/// Trusts every certificate, and still checks that the server holds the
/// certificate's key.
#[derive(Debug)]
struct AcceptAnyCertificate(Arc<CryptoProvider>);

impl ServerCertVerifier for AcceptAnyCertificate {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &self.0.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &self.0.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

fn provider() -> Arc<CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

/// A raw client connection. The endpoint has to live as long as the
/// connection is used.
pub struct Client {
    pub endpoint: quinn::Endpoint,
    pub connection: quinn::Connection,
}

/// Connects with the protocol's ALPN token.
pub async fn connect(server: SocketAddr) -> Client {
    connect_with_alpn(server, ALPN)
        .await
        .expect("the raw client connects")
}

/// Connects with any ALPN token and reports a failed TLS handshake.
pub async fn connect_with_alpn(
    server: SocketAddr,
    alpn: &[u8],
) -> Result<Client, quinn::ConnectionError> {
    connect_with(server, tls(alpn), quinn::TransportConfig::default()).await
}

/// Connects with the protocol's ALPN token and a transport configuration of
/// the test's choosing: a tiny receive window, no keep-alive.
pub async fn connect_with_transport(
    server: SocketAddr,
    transport: quinn::TransportConfig,
) -> Client {
    connect_with(server, tls(ALPN), transport)
        .await
        .expect("the raw client connects")
}

/// The TLS configuration of the raw client: TLS 1.3, any certificate, the
/// library's defaults otherwise, session resumption included.
pub fn tls(alpn: &[u8]) -> rustls::ClientConfig {
    let provider = provider();
    let mut crypto = rustls::ClientConfig::builder_with_provider(Arc::clone(&provider))
        .with_protocol_versions(&[&rustls::version::TLS13])
        .expect("the provider has TLS 1.3")
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(AcceptAnyCertificate(provider)))
        .with_no_client_auth();
    crypto.alpn_protocols = vec![alpn.to_vec()];
    crypto
}

/// Connects with a TLS and a transport configuration of the test's
/// choosing.
pub async fn connect_with(
    server: SocketAddr,
    crypto: rustls::ClientConfig,
    transport: quinn::TransportConfig,
) -> Result<Client, quinn::ConnectionError> {
    let mut config = quinn::ClientConfig::new(Arc::new(
        QuicClientConfig::try_from(crypto).expect("a QUIC cipher suite"),
    ));
    config.transport_config(Arc::new(transport));
    let endpoint = quinn::Endpoint::client(loopback()).expect("the socket is bound");
    let connecting = endpoint
        .connect_with(config, server, "localhost")
        .expect("valid parameters");
    let connection = soon(connecting).await?;
    Ok(Client {
        endpoint,
        connection,
    })
}

/// The application error code a peer closed the connection with.
pub async fn close_code(connection: &quinn::Connection) -> u64 {
    match soon(connection.closed()).await {
        quinn::ConnectionError::ApplicationClosed(close) => close.error_code.into_inner(),
        other => panic!("the peer did not close with an application code: {other}"),
    }
}

/// The channel binding of a raw connection.
pub fn exporter(connection: &quinn::Connection) -> Exporter {
    let mut value = [0; 32];
    connection
        .export_keying_material(&mut value, EXPORTER_LABEL, EXPORTER_CONTEXT)
        .expect("an established connection exports");
    Exporter::from_bytes(value)
}

/// A bidirectional stream with frames on it, both halves in raw form.
pub struct Control {
    pub send: quinn::SendStream,
    pub recv: quinn::RecvStream,
    buffer: BytesMut,
}

impl Control {
    /// Opens a stream and writes the type of the control stream.
    pub async fn open(connection: &quinn::Connection) -> Self {
        Self::open_with_type(connection, 0x00).await
    }

    /// Opens a stream that starts with any type number.
    pub async fn open_with_type(connection: &quinn::Connection, stream_type: u32) -> Self {
        let (send, recv) = soon(connection.open_bi()).await.expect("a stream opens");
        let mut control = Self::new(send, recv);
        let mut prefix = BytesMut::new();
        VarInt::from_u32(stream_type).encode(&mut prefix);
        control.write(&prefix).await;
        control
    }

    pub fn new(send: quinn::SendStream, recv: quinn::RecvStream) -> Self {
        Self {
            send,
            recv,
            buffer: BytesMut::new(),
        }
    }

    /// Writes bytes as they are.
    pub async fn write(&mut self, bytes: &[u8]) {
        soon(self.send.write_all(bytes))
            .await
            .expect("the stream takes the bytes");
    }

    /// Writes one frame, whatever its size.
    pub async fn send<M: Message>(&mut self, message: &M) {
        assert!(self.try_send(message).await, "the stream takes the frame");
    }

    /// Writes one frame, and says whether the stream took it: a peer that
    /// has closed the connection takes nothing.
    pub async fn try_send<M: Message>(&mut self, message: &M) -> bool {
        let mut frame = BytesMut::new();
        FrameCodec::new(usize::MAX >> 4)
            .encode(message, &mut frame)
            .expect("no limit applies");
        soon(self.send.write_all(&frame)).await.is_ok()
    }

    /// Reads one frame. `None` when the stream or the connection ended
    /// first.
    pub async fn receive<M: Message + Default>(&mut self) -> Option<M> {
        let codec = FrameCodec::new(usize::MAX >> 4);
        loop {
            if let Some(message) = codec
                .decode_message(&mut self.buffer)
                .expect("the peer sends well-formed frames")
            {
                return Some(message);
            }
            match soon(self.recv.read_chunk(64 * 1024, true)).await {
                Ok(Some(chunk)) => self.buffer.extend_from_slice(&chunk.bytes),
                Ok(None) | Err(_) => return None,
            }
        }
    }
}

/// A `Hello` as the raw client sends it.
pub fn hello() -> ClientHandshake {
    Hello {
        protocol_minor: PROTOCOL_MINOR,
        features: Vec::new(),
        client_name: "raw".to_owned(),
        client_version: "0".to_owned(),
        platform: "test".to_owned(),
    }
    .into()
}

/// An `Authenticate` of an Ed25519 key with any signature bytes.
pub fn authenticate_with(user_key: &PublicKey, signature: &[u8]) -> ClientHandshake {
    Authenticate {
        user_key: Some(IdentityKey {
            algorithm: KeyAlgorithm::Ed25519.into(),
            public_key: Bytes::copy_from_slice(user_key.as_bytes()),
        }),
        signature: Bytes::copy_from_slice(signature),
        display_name: "Raw".to_owned(),
        ..Authenticate::default()
    }
    .into()
}

/// A valid `Authenticate` for this connection and this server.
pub fn authenticate(
    connection: &quinn::Connection,
    user: &SigningKey,
    server_key: &PublicKey,
) -> ClientHandshake {
    let signature = sign_user_auth(user, &exporter(connection), server_key);
    authenticate_with(&user.public_key(), signature.as_bytes())
}

/// The outcome of an `AuthResult` frame: whether the login was accepted,
/// or the reason number of the refusal.
pub async fn auth_result(control: &mut Control) -> Result<(), i32> {
    let message: ServerHandshake = control.receive().await.expect("an AuthResult arrives");
    match message.kind {
        Some(server_handshake::Kind::AuthResult(AuthResult {
            outcome: Some(auth_result::Outcome::Ok(_)),
        })) => Ok(()),
        Some(server_handshake::Kind::AuthResult(AuthResult {
            outcome: Some(auth_result::Outcome::Refusal(refusal)),
        })) => Err(refusal.reason),
        other => panic!("not an AuthResult: {other:?}"),
    }
}

/// Sends `Hello` and reads `HelloAck`.
pub async fn greet(control: &mut Control) -> HelloAck {
    control.send(&hello()).await;
    let message: ServerHandshake = control.receive().await.expect("a HelloAck arrives");
    match message.kind {
        Some(server_handshake::Kind::HelloAck(hello_ack)) => hello_ack,
        other => panic!("not a HelloAck: {other:?}"),
    }
}

/// The whole handshake by hand: returns the control stream after the last
/// `Ready` frame.
pub async fn sign_in(connection: &quinn::Connection, user: &SigningKey) -> Control {
    let mut control = Control::open(connection).await;
    let hello_ack = greet(&mut control).await;
    let server_key = PublicKey::from_slice(&hello_ack.server_identity).expect("a key");
    control
        .send(&authenticate(connection, user, &server_key))
        .await;
    auth_result(&mut control)
        .await
        .expect("the login is accepted");
    loop {
        let message: ServerHandshake = control.receive().await.expect("a Ready arrives");
        match message.kind {
            Some(server_handshake::Kind::Ready(Ready { more: true, .. })) => {}
            Some(server_handshake::Kind::Ready(_)) => return control,
            other => panic!("not a Ready: {other:?}"),
        }
    }
}

/// A raw server: an endpoint that completes TLS with the self-signed
/// certificate of an identity key and then does what a test tells it.
pub struct Server {
    pub endpoint: quinn::Endpoint,
    pub address: SocketAddr,
    pub key: SigningKey,
}

/// The PKCS#8 encoding of an Ed25519 private key up to the seed (RFC 8410
/// section 7).
const ED25519_PKCS8_PREFIX: [u8; 16] = [
    0x30, 0x2e, 0x02, 0x01, 0x00, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x04, 0x22, 0x04, 0x20,
];

impl Server {
    /// Starts a raw server whose identity key has the given seed.
    pub fn start(seed: u8) -> Self {
        let key = SigningKey::from_seed(&[seed; 32]);
        // The certificate comes from the crate under test; the private key
        // is handed to the TLS library the ordinary way.
        let identity = ServerIdentity::self_signed(Arc::new(SigningKey::from_seed(&[seed; 32])))
            .expect("a certificate is generated");
        let certificate = CertificateDer::from(identity.certificate_der().to_vec());
        let mut pkcs8 = ED25519_PKCS8_PREFIX.to_vec();
        pkcs8.extend_from_slice(&[seed; 32]);

        let mut crypto = rustls::ServerConfig::builder_with_provider(provider())
            .with_protocol_versions(&[&rustls::version::TLS13])
            .expect("the provider has TLS 1.3")
            .with_no_client_auth()
            .with_single_cert(
                vec![certificate],
                PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(pkcs8)),
            )
            .expect("the key matches the certificate");
        crypto.alpn_protocols = vec![ALPN.to_vec()];
        let config = quinn::ServerConfig::with_crypto(Arc::new(
            QuicServerConfig::try_from(crypto).expect("a QUIC cipher suite"),
        ));
        let endpoint = quinn::Endpoint::server(config, loopback()).expect("the socket is bound");
        let address = endpoint
            .local_addr()
            .expect("a bound socket has an address");
        Self {
            endpoint,
            address,
            key,
        }
    }

    /// Accepts one connection and its control stream, and reads `Hello`.
    pub async fn accept(&self) -> (quinn::Connection, Control) {
        let incoming = soon(self.endpoint.accept())
            .await
            .expect("the endpoint is open");
        let connecting = incoming.accept().expect("the attempt is valid");
        let connection = soon(connecting).await.expect("TLS completes");
        let (send, mut recv) = soon(connection.accept_bi())
            .await
            .expect("the control stream");
        let mut stream_type = [0; 1];
        soon(recv.read_exact(&mut stream_type))
            .await
            .expect("the stream type");
        assert_eq!(
            stream_type,
            [0x00],
            "the first stream is the control stream"
        );
        let mut control = Control::new(send, recv);
        let hello: ClientHandshake = control.receive().await.expect("a Hello arrives");
        assert!(hello.kind.is_some());
        (connection, control)
    }

    /// The `HelloAck` an honest server sends on this connection.
    pub fn hello_ack(&self, connection: &quinn::Connection) -> HelloAck {
        let proof = sign_server_proof(&self.key, &exporter(connection));
        HelloAck {
            protocol_minor: PROTOCOL_MINOR,
            server_identity: Bytes::copy_from_slice(self.key.public_key().as_bytes()),
            server_proof: Bytes::copy_from_slice(proof.as_bytes()),
            server_name: "Raw".to_owned(),
            ..HelloAck::default()
        }
    }
}
