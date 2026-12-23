//! TLS for the pinned-key mode
//! (`docs/architecture/04-connection-security.md` section 4, "Self-signed").
//!
//! A server presents a certificate that is self-signed with its identity
//! key. A client takes the Ed25519 key out of that certificate and compares
//! it with its pin through [`parties_identity::check_pin`]. Nothing else in
//! the certificate is checked: neither its names nor its validity period
//! nor its own signature, because none of them adds to what the pin and the
//! TLS handshake already prove. The handshake's `CertificateVerify`
//! signature shows that the peer holds the key, and it is verified with the
//! strict Ed25519 of `parties-identity`.
//!
//! TLS is 1.3 only, with the default AEAD suites of the `ring` provider.
//! There is no session resumption, no ticket and no 0-RTT in either
//! direction, and a client sends no server name: in this mode the name
//! means nothing.

use std::fmt;
use std::sync::{Arc, OnceLock};

use parties_identity::keys::{KeyError, PUBLIC_KEY_LEN};
use parties_identity::{
    KeyHash, PinCheck, PublicKey, RotationStatement, Signature, SigningKey, check_pin,
};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::server::ParsedCertificate;
use rustls::sign::{CertifiedKey, SingleCertAndKey};
use rustls::{DigitallySignedStruct, SignatureAlgorithm, SignatureScheme};
use thiserror::Error;

/// The DER encoding of an Ed25519 `SubjectPublicKeyInfo` up to the key:
/// `SEQUENCE { SEQUENCE { OID 1.3.101.112 }, BIT STRING (0 unused bits) }`
/// (RFC 8410 section 4).
const ED25519_SPKI_PREFIX: [u8; 12] = [
    0x30, 0x2a, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x03, 0x21, 0x00,
];

/// The common name of a self-signed server certificate. It identifies
/// nothing: a server is known by its key.
const CERTIFICATE_COMMON_NAME: &str = "Parties server";

/// The length of the serial number of a self-signed certificate, in bytes.
const SERIAL_LEN: usize = 16;

/// The name a client hands to the TLS library, which insists on one. It is
/// never sent and never compared.
pub(crate) const UNUSED_SERVER_NAME: &str = "parties.invalid";

/// Why a certificate cannot be made, or is not the certificate of a server
/// in the pinned-key mode.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum CertificateError {
    /// The bytes are not an X.509 certificate.
    #[error("not an X.509 certificate")]
    Malformed,
    /// The key of the certificate is not an Ed25519 key.
    #[error("the key of the certificate is not an Ed25519 key")]
    NotEd25519,
    /// The key of the certificate is not a usable identity key.
    #[error("the key of the certificate is not a valid identity key: {0}")]
    Key(#[from] KeyError),
    /// The certificate could not be generated.
    #[error("the certificate could not be generated: {0}")]
    Generation(String),
}

/// The Ed25519 key a certificate is issued for: the identity key of a
/// server in the pinned-key mode.
///
/// # Errors
///
/// A [`CertificateError`] when `der` is not a certificate or its key is not
/// a usable Ed25519 key.
pub fn certificate_key(der: &[u8]) -> Result<PublicKey, CertificateError> {
    let der = CertificateDer::from(der);
    let certificate = ParsedCertificate::try_from(&der).map_err(|_| CertificateError::Malformed)?;
    let spki = certificate.subject_public_key_info();
    let key = spki
        .as_ref()
        .strip_prefix(&ED25519_SPKI_PREFIX)
        .ok_or(CertificateError::NotEd25519)?;
    let key: &[u8; PUBLIC_KEY_LEN] = key.try_into().map_err(|_| CertificateError::NotEd25519)?;
    Ok(PublicKey::from_bytes(key)?)
}

/// A server's identity as TLS presents it: the identity key and the
/// self-signed certificate made from it.
///
/// The certificate is generated in memory and is the same every time for
/// the same key, so nothing but the key has to be stored. The key stays
/// inside its [`SigningKey`]: it signs the certificate, the TLS handshake
/// and the `server_proof` of `HelloAck`, and is never exported.
#[derive(Clone)]
pub struct ServerIdentity {
    key: Arc<SigningKey>,
    public_key: PublicKey,
    certificate: CertificateDer<'static>,
}

impl ServerIdentity {
    /// Makes the self-signed certificate of an identity key.
    ///
    /// # Errors
    ///
    /// [`CertificateError::Generation`] if the certificate cannot be
    /// encoded. That is a defect of this crate, not of the key.
    pub fn self_signed(key: Arc<SigningKey>) -> Result<Self, CertificateError> {
        let public_key = key.public_key();
        let signer = CertificateSigner {
            key: &key,
            public_key: public_key.to_bytes(),
        };

        let mut params = rcgen::CertificateParams::default();
        params.distinguished_name = rcgen::DistinguishedName::new();
        params
            .distinguished_name
            .push(rcgen::DnType::CommonName, CERTIFICATE_COMMON_NAME);
        // Derived from the key, so that the certificate is reproducible.
        // The top bit is cleared: a serial number is a positive integer.
        let mut serial = [0u8; SERIAL_LEN];
        serial.copy_from_slice(&public_key.fingerprint().as_bytes()[..SERIAL_LEN]);
        serial[0] &= 0x7f;
        params.serial_number = Some(rcgen::SerialNumber::from_slice(&serial));

        let certificate = params
            .self_signed(&signer)
            .map_err(|error| CertificateError::Generation(error.to_string()))?;
        Ok(Self {
            key,
            public_key,
            certificate: certificate.der().clone(),
        })
    }

    /// The identity key of the server: what clients pin.
    #[must_use]
    pub const fn public_key(&self) -> &PublicKey {
        &self.public_key
    }

    /// The certificate, DER-encoded.
    #[must_use]
    pub fn certificate_der(&self) -> &[u8] {
        &self.certificate
    }

    /// The key that signs `server_proof`.
    pub(crate) fn signing_key(&self) -> &SigningKey {
        &self.key
    }
}

impl fmt::Debug for ServerIdentity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ServerIdentity")
            .field("public_key", &self.public_key)
            .finish_non_exhaustive()
    }
}

/// Lets the certificate generator sign with the identity key.
struct CertificateSigner<'a> {
    key: &'a SigningKey,
    public_key: [u8; PUBLIC_KEY_LEN],
}

impl rcgen::PublicKeyData for CertificateSigner<'_> {
    fn der_bytes(&self) -> &[u8] {
        &self.public_key
    }

    fn algorithm(&self) -> &'static rcgen::SignatureAlgorithm {
        &rcgen::PKCS_ED25519
    }
}

impl rcgen::SigningKey for CertificateSigner<'_> {
    fn sign(&self, message: &[u8]) -> Result<Vec<u8>, rcgen::Error> {
        Ok(self.key.sign(message).to_bytes().to_vec())
    }
}

/// Lets the TLS library sign its handshake with the identity key.
struct TlsSigningKey(Arc<SigningKey>);

impl fmt::Debug for TlsSigningKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("TlsSigningKey(..)")
    }
}

impl rustls::sign::SigningKey for TlsSigningKey {
    fn choose_scheme(&self, offered: &[SignatureScheme]) -> Option<Box<dyn rustls::sign::Signer>> {
        offered
            .contains(&SignatureScheme::ED25519)
            .then(|| Box::new(Self(Arc::clone(&self.0))) as Box<dyn rustls::sign::Signer>)
    }

    fn algorithm(&self) -> SignatureAlgorithm {
        SignatureAlgorithm::ED25519
    }
}

impl rustls::sign::Signer for TlsSigningKey {
    fn sign(&self, message: &[u8]) -> Result<Vec<u8>, rustls::Error> {
        Ok(self.0.sign(message).to_bytes().to_vec())
    }

    fn scheme(&self) -> SignatureScheme {
        SignatureScheme::ED25519
    }
}

/// The cryptography both ends use: the `ring` provider of rustls.
fn provider() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

/// The TLS configuration of a server: TLS 1.3 only, the self-signed
/// certificate, no client certificate, no resumption and no 0-RTT.
pub(crate) fn server_config(
    identity: &ServerIdentity,
    alpn_protocols: &[Vec<u8>],
) -> Result<rustls::ServerConfig, rustls::Error> {
    let certified = CertifiedKey::new(
        vec![identity.certificate.clone()],
        Arc::new(TlsSigningKey(Arc::clone(&identity.key))),
    );
    let mut config = rustls::ServerConfig::builder_with_provider(provider())
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .with_no_client_auth()
        .with_cert_resolver(Arc::new(SingleCertAndKey::from(certified)));
    config.alpn_protocols = alpn_protocols.to_vec();
    // No resumption: no session is stored and no ticket is sent. No 0-RTT:
    // without a ticket there is nothing to resume from, and early data is
    // refused besides.
    config.session_storage = Arc::new(rustls::server::NoServerSessionStorage {});
    config.send_tls13_tickets = 0;
    config.max_early_data_size = 0;
    Ok(config)
}

/// The TLS configuration of one outgoing connection: TLS 1.3 only, the pin
/// check as the certificate verifier, no resumption, no 0-RTT, no server
/// name.
pub(crate) fn client_config(
    alpn_protocols: &[Vec<u8>],
    verifier: Arc<PinVerifier>,
) -> Result<rustls::ClientConfig, rustls::Error> {
    let mut config = rustls::ClientConfig::builder_with_provider(provider())
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .dangerous()
        .with_custom_certificate_verifier(verifier)
        .with_no_client_auth();
    config.alpn_protocols = alpn_protocols.to_vec();
    config.resumption = rustls::client::Resumption::disabled();
    config.enable_early_data = false;
    config.enable_sni = false;
    Ok(config)
}

/// What a client knows about the key of the server it connects to.
///
/// ```
/// use parties_identity::{KeyHash, SigningKey};
/// use parties_transport::ServerTrust;
///
/// let server_key = SigningKey::from_seed(&[1; 32]).public_key();
/// // From the server's record in the client.
/// let pinned = ServerTrust::pinned(server_key);
/// assert_eq!(pinned.pin(), Some(&server_key));
/// // From a join code: it names the key by its hash.
/// let named = ServerTrust::key_hash(KeyHash::of(&server_key));
/// assert_eq!(named.pin(), None);
/// assert_eq!(named.hash(), Some(&KeyHash::of(&server_key)));
/// // First contact without a code: the user will be asked.
/// assert_eq!(ServerTrust::unknown().pin(), None);
/// ```
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ServerTrust {
    expected: Expected,
    rotations: Vec<RotationStatement>,
}

/// The key a server must present.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Expected {
    /// Any: the caller decides afterwards.
    #[default]
    Any,
    /// This key: a pin.
    Key(PublicKey),
    /// A key with this hash: what a join code names.
    Hash(KeyHash),
}

impl ServerTrust {
    /// The server must present this key, or a key that rotation statements
    /// lead to from it.
    #[must_use]
    pub const fn pinned(key: PublicKey) -> Self {
        Self {
            expected: Expected::Key(key),
            rotations: Vec::new(),
        }
    }

    /// The server must present a key with this hash: the key a join code
    /// names. Any other key is refused inside the TLS handshake, exactly
    /// as a key that is not the pin is, and
    /// [`ConnectError::PinMismatch`](crate::ConnectError::PinMismatch)
    /// tells which key was presented. A key with the hash is trusted as a
    /// pinned key is ([`PinCheck::Match`]), and
    /// [`TrustedServer::server_key`](crate::handshake::client::TrustedServer::server_key)
    /// is the whole key: what the caller pins from then on. Rotation
    /// statements are not followed from a hash: they lead from a key, and
    /// a code is made for the key a server has now.
    #[must_use]
    pub const fn key_hash(hash: KeyHash) -> Self {
        Self {
            expected: Expected::Hash(hash),
            rotations: Vec::new(),
        }
    }

    /// There is no pin. The TLS handshake completes with whatever key the
    /// server presents, nothing is sent, and the caller decides.
    #[must_use]
    pub const fn unknown() -> Self {
        Self {
            expected: Expected::Any,
            rotations: Vec::new(),
        }
    }

    /// Adds rotation statements the caller already holds. They are verified
    /// values, so holding them is enough to follow them.
    #[must_use]
    pub fn with_rotations(mut self, rotations: Vec<RotationStatement>) -> Self {
        self.rotations = rotations;
        self
    }

    /// The pinned key, if there is one.
    #[must_use]
    pub const fn pin(&self) -> Option<&PublicKey> {
        match &self.expected {
            Expected::Key(key) => Some(key),
            Expected::Any | Expected::Hash(_) => None,
        }
    }

    /// The hash the server's key must have, if the key is named by one.
    #[must_use]
    pub const fn hash(&self) -> Option<&KeyHash> {
        match &self.expected {
            Expected::Hash(hash) => Some(hash),
            Expected::Any | Expected::Key(_) => None,
        }
    }

    /// What this trust says about the key a server presented.
    fn check(&self, presented: &PublicKey) -> PinCheck {
        match &self.expected {
            Expected::Any => check_pin(None, presented, &self.rotations),
            Expected::Key(pin) => check_pin(Some(pin), presented, &self.rotations),
            Expected::Hash(hash) if hash.matches(presented) => PinCheck::Match,
            Expected::Hash(_) => PinCheck::Mismatch,
        }
    }
}

/// What the pin check said about the certificate of one connection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Verdict {
    /// The handshake may go on: the key matches the pin, was rotated to
    /// from it, has the hash a join code names, or there is no pin.
    Accepted { key: PublicKey, check: PinCheck },
    /// The key differs from the pin and nothing vouches for it, or it has
    /// another hash than the one a join code names.
    Mismatch { presented: PublicKey },
    /// The certificate has no usable Ed25519 key.
    BadCertificate(CertificateError),
}

/// The certificate verifier of one outgoing connection. It records its
/// verdict, because the TLS library reports a refusal only as an alert.
#[derive(Debug)]
pub(crate) struct PinVerifier {
    trust: ServerTrust,
    verdict: OnceLock<Verdict>,
}

impl PinVerifier {
    pub(crate) fn new(trust: ServerTrust) -> Self {
        Self {
            trust,
            verdict: OnceLock::new(),
        }
    }

    /// The verdict, once the server's certificate has been seen.
    pub(crate) fn verdict(&self) -> Option<&Verdict> {
        self.verdict.get()
    }

    fn record(&self, verdict: Verdict) {
        // A handshake presents one certificate; a second verdict would be a
        // defect of the TLS library and is ignored.
        let _ = self.verdict.set(verdict);
    }
}

impl ServerCertVerifier for PinVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        let key = match certificate_key(end_entity) {
            Ok(key) => key,
            Err(error) => {
                self.record(Verdict::BadCertificate(error));
                return Err(rustls::Error::InvalidCertificate(
                    rustls::CertificateError::BadEncoding,
                ));
            }
        };
        match self.trust.check(&key) {
            PinCheck::Mismatch => {
                self.record(Verdict::Mismatch { presented: key });
                Err(rustls::Error::InvalidCertificate(
                    rustls::CertificateError::ApplicationVerificationFailure,
                ))
            }
            check @ (PinCheck::Match | PinCheck::Unknown | PinCheck::Rotated) => {
                self.record(Verdict::Accepted { key, check });
                Ok(ServerCertVerified::assertion())
            }
        }
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Err(rustls::Error::General("TLS 1.2 is not offered".to_owned()))
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        let bad_signature =
            || rustls::Error::InvalidCertificate(rustls::CertificateError::BadSignature);
        if dss.scheme != SignatureScheme::ED25519 {
            return Err(bad_signature());
        }
        let key = certificate_key(cert).map_err(|_| bad_signature())?;
        let signature = Signature::from_slice(dss.signature()).map_err(|_| bad_signature())?;
        key.verify(message, &signature)
            .map_err(|_| bad_signature())?;
        Ok(HandshakeSignatureValid::assertion())
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        vec![SignatureScheme::ED25519]
    }
}
