//! Fetching from the feed.
//!
//! What fetches is behind [`Feed`], so that everything above it is tested
//! without a network. Nothing here trusts what it gets: the bounds on the
//! sizes are this side's, whatever the server says about the length, and
//! what the bytes are worth is decided by the signature and the hashes.

use std::io::Read;

/// Why a file of the feed could not be fetched.
#[derive(Debug, thiserror::Error)]
pub enum FeedError {
    /// The name is not a plain file name.
    #[error("the feed has no file of that name")]
    Name,
    /// The server answered something else than the file.
    #[error("the update server answered with status {0}")]
    Status(u16),
    /// The server could not be reached, or the connection broke.
    #[error("the update server could not be reached: {0}")]
    Unreachable(String),
    /// More bytes than the file may have.
    #[error("the update server sent more than {0} bytes")]
    TooLong(u64),
}

/// Where updates come from.
pub trait Feed: Send + Sync {
    /// Opens the file `name` of the feed for reading. Blocks.
    ///
    /// # Errors
    ///
    /// A [`FeedError`].
    fn open(&self, name: &str) -> Result<Box<dyn Read + Send>, FeedError>;
}

/// Reads a small file of the feed into memory: at most `limit` bytes.
///
/// # Errors
///
/// [`FeedError::TooLong`], or what [`Feed::open`] reports.
pub fn read_small(feed: &dyn Feed, name: &str, limit: u64) -> Result<Vec<u8>, FeedError> {
    let mut bytes = Vec::new();
    feed.open(name)?
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| FeedError::Unreachable(error.to_string()))?;
    if bytes.len() as u64 > limit {
        return Err(FeedError::TooLong(limit));
    }
    Ok(bytes)
}

#[cfg(feature = "https")]
pub use https::HttpsFeed;

#[cfg(feature = "https")]
mod https {
    use std::io::Read;
    use std::sync::Arc;
    use std::time::Duration;

    use ureq::Agent;
    use ureq::tls::{RootCerts, TlsConfig, TlsProvider};

    use super::{Feed, FeedError};
    use crate::config::FeedUrl;
    use crate::names;

    /// How long a connection may take to be made.
    const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
    /// How long the server may be silent.
    const SILENCE_TIMEOUT: Duration = Duration::from_secs(30);
    /// How long a whole file may take: the largest package at 1 Mbit/s and
    /// more than a usual one at a tenth of that.
    const FILE_TIMEOUT: Duration = Duration::from_secs(75 * 60);

    /// The feed on its server.
    ///
    /// Only `https`, only the address the build names: a redirect is not
    /// followed, wherever it leads. The certificate is checked by the
    /// operating system. The request says "Parties" and nothing else: no
    /// version, no name, no number of this installation.
    pub struct HttpsFeed {
        agent: Agent,
        url: FeedUrl,
    }

    impl core::fmt::Debug for HttpsFeed {
        fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
            f.debug_struct("HttpsFeed")
                .field("url", &self.url)
                .finish_non_exhaustive()
        }
    }

    impl HttpsFeed {
        /// The feed at `url`. Opens no connection.
        #[must_use]
        pub fn new(url: FeedUrl) -> Self {
            Self::with_roots(url, RootCerts::PlatformVerifier)
        }

        pub(super) fn with_roots(url: FeedUrl, roots: RootCerts) -> Self {
            let tls = TlsConfig::builder()
                .provider(TlsProvider::Rustls)
                .root_certs(roots)
                .unversioned_rustls_crypto_provider(Arc::new(
                    rustls::crypto::ring::default_provider(),
                ))
                .build();
            let agent = Agent::config_builder()
                .https_only(true)
                .max_redirects(0)
                .max_redirects_will_error(false)
                .http_status_as_error(false)
                .tls_config(tls)
                .user_agent("Parties")
                .timeout_connect(Some(CONNECT_TIMEOUT))
                .timeout_recv_response(Some(SILENCE_TIMEOUT))
                .timeout_per_read(Some(SILENCE_TIMEOUT))
                .timeout_global(Some(FILE_TIMEOUT))
                .build()
                .new_agent();
            Self { agent, url }
        }
    }

    impl Feed for HttpsFeed {
        fn open(&self, name: &str) -> Result<Box<dyn Read + Send>, FeedError> {
            if !names::is_file_name(name) {
                return Err(FeedError::Name);
            }
            let response = self
                .agent
                .get(self.url.file(name))
                .call()
                .map_err(|error| FeedError::Unreachable(error.to_string()))?;
            match response.status().as_u16() {
                200 => Ok(Box::new(response.into_body().into_reader())),
                status => Err(FeedError::Status(status)),
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use std::io::{BufRead as _, BufReader, Write as _};
        use std::net::TcpListener;

        use ed25519_dalek::{Signer as _, SigningKey};
        use ureq::tls::Certificate;

        use super::super::read_small;
        use super::*;

        /// The key of the server of these tests.
        struct ServerKey(SigningKey, [u8; 32]);

        impl rcgen::PublicKeyData for ServerKey {
            fn der_bytes(&self) -> &[u8] {
                &self.1
            }

            fn algorithm(&self) -> &'static rcgen::SignatureAlgorithm {
                &rcgen::PKCS_ED25519
            }
        }

        impl rcgen::SigningKey for ServerKey {
            fn sign(&self, message: &[u8]) -> Result<Vec<u8>, rcgen::Error> {
                Ok(self.0.sign(message).to_bytes().to_vec())
            }
        }

        /// The DER in front of the 32 bytes of an Ed25519 key in PKCS #8.
        const PKCS8_ED25519: [u8; 16] = [
            0x30, 0x2e, 0x02, 0x01, 0x00, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x04, 0x22,
            0x04, 0x20,
        ];

        /// A server of this test on the loopback interface that answers
        /// every connection with what `answer` makes of the path.
        fn serve(answer: fn(&str) -> Vec<u8>) -> (u16, RootCerts) {
            let key = SigningKey::from_bytes(&[3; 32]);
            let key = ServerKey(key.clone(), key.verifying_key().to_bytes());
            let mut params =
                rcgen::CertificateParams::new(vec!["localhost".to_owned()]).expect("a name");
            params.serial_number = Some(rcgen::SerialNumber::from_slice(&[1]));
            let der = params
                .self_signed(&key)
                .expect("a certificate")
                .der()
                .clone();
            let pkcs8 = [&PKCS8_ED25519[..], key.0.as_bytes()].concat();
            let provider = Arc::new(rustls::crypto::ring::default_provider());
            let config = rustls::ServerConfig::builder_with_provider(provider)
                .with_safe_default_protocol_versions()
                .expect("versions")
                .with_no_client_auth()
                .with_single_cert(
                    vec![der.clone()],
                    rustls::pki_types::PrivateKeyDer::try_from(pkcs8).expect("a key"),
                )
                .expect("a server");
            let config = Arc::new(config);
            // By the name the client will use: Windows takes seconds to say
            // that nobody listens on the address family it tries first.
            let listener = TcpListener::bind("localhost:0").expect("a port");
            let port = listener.local_addr().expect("bound").port();
            // The thread ends with the test process; a connection that
            // fails its handshake is the client refusing.
            std::thread::spawn(move || {
                for stream in listener.incoming().flatten() {
                    let session =
                        rustls::ServerConnection::new(Arc::clone(&config)).expect("a session");
                    let mut stream = rustls::StreamOwned::new(session, stream);
                    let mut request = String::new();
                    let mut reader = BufReader::new(&mut stream);
                    loop {
                        let mut line = String::new();
                        match reader.read_line(&mut line) {
                            Ok(0) | Err(_) => break,
                            Ok(_) if line == "\r\n" => break,
                            Ok(_) => request.push_str(&line),
                        }
                    }
                    let path = request.split(' ').nth(1).unwrap_or_default().to_owned();
                    let _ = stream.write_all(&answer(&path));
                    stream.conn.send_close_notify();
                    let _ = stream.flush();
                }
            });
            let root = Certificate::from_der(&der).to_owned();
            (port, RootCerts::new_with_certs(&[root]))
        }

        fn feed(port: u16, roots: RootCerts) -> HttpsFeed {
            let url = FeedUrl::parse(&format!("https://localhost:{port}/parties")).expect("a feed");
            HttpsFeed::with_roots(url, roots)
        }

        fn answer(path: &str) -> Vec<u8> {
            match path {
                "/parties/small" => b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello".to_vec(),
                // No length given: the bound is this side's.
                "/parties/endless" => {
                    let mut bytes = b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n".to_vec();
                    bytes.resize(100_000, b'x');
                    bytes
                }
                // Says five and stops at two.
                "/parties/short" => b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhe".to_vec(),
                "/parties/moved" => {
                    b"HTTP/1.1 302 Found\r\nLocation: /parties/small\r\nContent-Length: 0\r\n\r\n"
                        .to_vec()
                }
                _ => b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n".to_vec(),
            }
        }

        #[test]
        fn files_come_over_https_within_their_bound() {
            let (port, roots) = serve(answer);
            let feed = feed(port, roots);
            assert_eq!(read_small(&feed, "small", 5).expect("fetched"), b"hello");
            assert!(matches!(
                read_small(&feed, "small", 4),
                Err(FeedError::TooLong(4))
            ));
            assert!(matches!(
                read_small(&feed, "endless", 1000),
                Err(FeedError::TooLong(1000))
            ));
            assert!(matches!(
                read_small(&feed, "short", 100),
                Err(FeedError::Unreachable(_))
            ));
            assert!(matches!(
                read_small(&feed, "missing", 100),
                Err(FeedError::Status(404))
            ));
        }

        #[test]
        fn a_redirect_is_not_followed() {
            let (port, roots) = serve(answer);
            assert!(matches!(
                read_small(&feed(port, roots), "moved", 100),
                Err(FeedError::Status(302))
            ));
        }

        #[test]
        fn a_certificate_nobody_vouches_for_is_refused() {
            let (port, _) = serve(answer);
            // The system's own judgement: it does not know this one.
            let url = FeedUrl::parse(&format!("https://localhost:{port}/parties")).expect("a feed");
            assert!(matches!(
                read_small(&HttpsFeed::new(url), "small", 100),
                Err(FeedError::Unreachable(_))
            ));
        }

        #[test]
        fn a_name_that_is_no_name_is_not_asked_for() {
            // Port 9 has no server: the name is refused before a connection.
            let url = FeedUrl::parse("https://localhost:9").expect("a feed");
            let feed = HttpsFeed::new(url);
            for name in ["", "../x", "a/b", "a?b", "a#b"] {
                assert!(matches!(feed.open(name), Err(FeedError::Name)), "{name:?}");
            }
        }
    }
}
