//! Fetching from the feed.
//!
//! What fetches is behind [`Feed`], so that everything above it is tested
//! without a network. Nothing here trusts what it gets: the bounds on the
//! sizes are this side's, whatever the server says about the length, and
//! what the bytes are worth is decided by the signature and the hashes.

use std::io::Read;

use crate::channel::Channel;
use crate::names;

/// The name of the manifest in the folder of a channel.
const MANIFEST: &str = "manifest";
/// The name of the list of features.
const FEATURES: &str = "features";

/// A file of the feed, and with that how the feed is laid out:
///
/// ```text
/// <feed>/features                                        the list to choose a feature from
/// <feed>/stable/manifest                                 what is offered on a channel
/// <feed>/stable/Parties-2.0.1-windows-x86_64-setup.exe   the packages it names, beside it
/// <feed>/new-mixer/manifest                              a feature is a channel like the others
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FeedFile<'a> {
    /// The list of features ([`crate::features`]).
    Features,
    /// The manifest of a channel ([`crate::manifest`]).
    Manifest(&'a Channel),
    /// A package of a channel, by the name its manifest gives it.
    Package(&'a Channel, &'a str),
}

impl FeedFile<'_> {
    /// Where the file is below the address of the feed: plain names with a
    /// slash between them. `None` for a package whose name is none, or the
    /// one of the manifest.
    #[must_use]
    pub fn path(&self) -> Option<String> {
        match self {
            Self::Features => Some(FEATURES.to_owned()),
            Self::Manifest(channel) => Some(format!("{channel}/{MANIFEST}")),
            Self::Package(_, name) if *name == MANIFEST || !names::is_file_name(name) => None,
            Self::Package(channel, name) => Some(format!("{channel}/{name}")),
        }
    }
}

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

impl FeedError {
    /// Whether the server said that the file was there and is not any more:
    /// "gone", and not "not found". That one is also the answer of a server
    /// that was set up wrongly.
    #[must_use]
    pub fn is_gone(&self) -> bool {
        matches!(self, Self::Status(410))
    }
}

/// Where updates come from.
pub trait Feed: Send + Sync {
    /// Opens a file of the feed for reading. Blocks.
    ///
    /// # Errors
    ///
    /// A [`FeedError`].
    fn open(&self, file: FeedFile<'_>) -> Result<Box<dyn Read + Send>, FeedError>;
}

/// Reads a small file of the feed into memory: at most `limit` bytes.
///
/// # Errors
///
/// [`FeedError::TooLong`], or what [`Feed::open`] reports.
pub fn read_small(feed: &dyn Feed, file: FeedFile<'_>, limit: u64) -> Result<Vec<u8>, FeedError> {
    let mut bytes = Vec::new();
    feed.open(file)?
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

    use super::{Feed, FeedError, FeedFile};
    use crate::config::FeedUrl;

    /// How long a connection may take to be made.
    const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
    /// How long the server may be silent.
    const SILENCE_TIMEOUT: Duration = Duration::from_secs(30);
    /// How long a whole package may take: the largest at 1 Mbit/s and more
    /// than a usual one at a tenth of that.
    const PACKAGE_TIMEOUT: Duration = Duration::from_secs(75 * 60);
    /// How long the list or a manifest may take, from the connection to the
    /// last byte: a user may be waiting for it, in front of a dialog.
    const SMALL_FILE_TIMEOUT: Duration = Duration::from_secs(20);

    /// The feed on its server.
    ///
    /// Only `https`, only the address the build names: a redirect is not
    /// followed, wherever it leads. The certificate is checked by the
    /// operating system. The request says "Parties" and nothing else: no
    /// version, no name, no number of this installation.
    pub struct HttpsFeed {
        agent: Agent,
        url: FeedUrl,
        small_file_timeout: Duration,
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
                .build()
                .new_agent();
            Self {
                agent,
                url,
                small_file_timeout: SMALL_FILE_TIMEOUT,
            }
        }
    }

    impl Feed for HttpsFeed {
        fn open(&self, file: FeedFile<'_>) -> Result<Box<dyn Read + Send>, FeedError> {
            let address = self.url.file(file).ok_or(FeedError::Name)?;
            let timeout = match file {
                FeedFile::Features | FeedFile::Manifest(_) => self.small_file_timeout,
                FeedFile::Package(..) => PACKAGE_TIMEOUT,
            };
            let response = self
                .agent
                .get(address)
                .config()
                .timeout_global(Some(timeout))
                .build()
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
        use crate::Channel;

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
                    let answer = answer(&path);
                    // A server that never falls silent and never ends.
                    let pieces = answer.chunks(if path.contains("/slow/") { 1 } else { 1 << 20 });
                    for piece in pieces {
                        if stream
                            .write_all(piece)
                            .and_then(|()| stream.flush())
                            .is_err()
                        {
                            break;
                        }
                        if path.contains("/slow/") {
                            std::thread::sleep(Duration::from_millis(5));
                        }
                    }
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
                "/parties/stable/small" => b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello".to_vec(),
                // No length given: the bound is this side's.
                "/parties/stable/endless" => {
                    let mut bytes = b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n".to_vec();
                    bytes.resize(100_000, b'x');
                    bytes
                }
                // Says five and stops at two.
                "/parties/stable/short" => b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhe".to_vec(),
                "/parties/stable/moved" => {
                    b"HTTP/1.1 302 Found\r\nLocation: /parties/stable/small\r\nContent-Length: 0\r\n\r\n"
                        .to_vec()
                }
                "/parties/features" => b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\n\r\nlist".to_vec(),
                "/parties/new-mixer/manifest" => {
                    b"HTTP/1.1 200 OK\r\nContent-Length: 6\r\n\r\nsigned".to_vec()
                }
                "/parties/slow/manifest" | "/parties/slow/package" => {
                    let mut bytes = b"HTTP/1.1 200 OK\r\nContent-Length: 200\r\n\r\n".to_vec();
                    bytes.resize(bytes.len() + 200, b'x');
                    bytes
                }
                _ => b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n".to_vec(),
            }
        }

        #[test]
        fn files_come_over_https_within_their_bound() {
            let (port, roots) = serve(answer);
            let feed = feed(port, roots);
            let read =
                |name, limit| read_small(&feed, FeedFile::Package(&Channel::Stable, name), limit);
            assert_eq!(read("small", 5).expect("fetched"), b"hello");
            assert!(matches!(read("small", 4), Err(FeedError::TooLong(4))));
            assert!(matches!(
                read("endless", 1000),
                Err(FeedError::TooLong(1000))
            ));
            assert!(matches!(read("short", 100), Err(FeedError::Unreachable(_))));
            assert!(matches!(read("missing", 100), Err(FeedError::Status(404))));
        }

        #[test]
        fn every_file_of_the_feed_has_its_place() {
            let (port, roots) = serve(answer);
            let feed = feed(port, roots);
            let list = read_small(&feed, FeedFile::Features, 100);
            assert_eq!(list.expect("fetched"), b"list");
            let mixer = Channel::parse("new-mixer").expect("a channel");
            let manifest = read_small(&feed, FeedFile::Manifest(&mixer), 100);
            assert_eq!(manifest.expect("fetched"), b"signed");
        }

        #[test]
        fn a_small_file_has_little_time_and_a_package_has_much() {
            let (port, roots) = serve(answer);
            let mut feed = feed(port, roots);
            assert_eq!(feed.small_file_timeout, SMALL_FILE_TIMEOUT);
            // The whole answer takes a second or more, a byte at a time.
            feed.small_file_timeout = Duration::from_millis(400);
            let slow = Channel::parse("slow").expect("a channel");
            let started = std::time::Instant::now();
            assert!(matches!(
                read_small(&feed, FeedFile::Manifest(&slow), 1000),
                Err(FeedError::Unreachable(_))
            ));
            assert!(started.elapsed() < SMALL_FILE_TIMEOUT / 2);
            let package = read_small(&feed, FeedFile::Package(&slow, "package"), 1000);
            assert_eq!(package.expect("fetched").len(), 200);
        }

        #[test]
        fn a_redirect_is_not_followed() {
            let (port, roots) = serve(answer);
            assert!(matches!(
                read_small(
                    &feed(port, roots),
                    FeedFile::Package(&Channel::Stable, "moved"),
                    100
                ),
                Err(FeedError::Status(302))
            ));
        }

        #[test]
        fn a_certificate_nobody_vouches_for_is_refused() {
            let (port, _) = serve(answer);
            // The system's own judgement: it does not know this one.
            let url = FeedUrl::parse(&format!("https://localhost:{port}/parties")).expect("a feed");
            assert!(matches!(
                read_small(
                    &HttpsFeed::new(url),
                    FeedFile::Package(&Channel::Stable, "small"),
                    100
                ),
                Err(FeedError::Unreachable(_))
            ));
        }

        #[test]
        fn a_name_that_is_no_name_is_not_asked_for() {
            // Port 9 has no server: the name is refused before a connection.
            let url = FeedUrl::parse("https://localhost:9").expect("a feed");
            let feed = HttpsFeed::new(url);
            for name in ["", "../x", "a/b", "a?b", "a#b", "manifest"] {
                let refused = feed.open(FeedFile::Package(&Channel::Stable, name));
                assert!(matches!(refused, Err(FeedError::Name)), "{name:?}");
            }
        }
    }
}
