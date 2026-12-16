//! One client per data directory: a second start hands what it was started
//! with to the first and ends.
//!
//! The first client of a data directory owns a named pipe whose name is
//! made from the directory ([`pipe_name`]). A start that finds the pipe
//! taken writes one small message into it ([`Handover`]): "come to the
//! front", or "open this link". Two clients with different data
//! directories do not know of each other, so a trial with `--data-dir`
//! never talks to the installed client.
//!
//! What arrives on the pipe comes from another process and is treated
//! like anything from outside: it is bounded ([`MAX_HANDOVER_LEN`]), read
//! with a time limit ([`HANDOVER_TIMEOUT`]), and a link in it is checked
//! as a join link ([`crate::links::check`]) before the shell sees it. The
//! pipe refuses remote clients, and Windows gives other users of the
//! machine no write access to it.
//!
//! The other direction is checked too. The name of the pipe can be worked
//! out from the path of the data directory, so another account on the
//! machine can make the pipe first. A second start therefore asks the
//! system which process serves the pipe it opened and whether that
//! process runs as the same user, before it writes anything: a pipe of
//! another account ([`ClaimError::Foreign`]) is handed nothing, and the
//! client starts as the first of its own account, without the check.
//!
//! Only Windows has the pipe; elsewhere [`claim`] says
//! [`ClaimError::Unsupported`] and the client runs without the check. The
//! macOS shell will use a socket in the data directory behind the same
//! three functions.

use std::path::Path;
use std::time::Duration;

use crate::links;

/// The first line of a message: what this is, and its version.
const MAGIC: &str = "PARTIES-HANDOVER 1";

/// The longest message a client reads: the two lines around a link of
/// `parties_identity::MAX_LINK_LEN` bytes, with room.
pub const MAX_HANDOVER_LEN: usize = 1024;

/// How long a client waits for a message once another process connected,
/// and how long a second start tries to deliver one.
pub const HANDOVER_TIMEOUT: Duration = Duration::from_secs(2);

/// What a second start hands to the first.
#[derive(Clone, PartialEq, Eq)]
pub enum Handover {
    /// Come to the front: the user started the client again.
    Activate,
    /// Open this join link. It was checked: it is a join link.
    Link(String),
}

/// The link stays out of logs.
impl core::fmt::Debug for Handover {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(match self {
            Self::Activate => "Activate",
            Self::Link(_) => "Link(...)",
        })
    }
}

/// Why a message is not a handover.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum HandoverError {
    /// Longer than [`MAX_HANDOVER_LEN`].
    #[error("the message is too long")]
    TooLong,
    /// Not the two lines of a handover of this version.
    #[error("the message is not a handover")]
    Malformed,
    /// It carries something that is not a join link.
    #[error("the message does not carry a join link")]
    NotALink,
}

/// A handover as the bytes that go through the pipe.
#[must_use]
pub fn encode(handover: &Handover) -> Vec<u8> {
    match handover {
        Handover::Activate => format!("{MAGIC}\nactivate\n"),
        Handover::Link(link) => format!("{MAGIC}\nlink {link}\n"),
    }
    .into_bytes()
}

/// Reads a handover.
///
/// # Errors
///
/// A [`HandoverError`]; nothing of the message is kept then.
pub fn decode(bytes: &[u8]) -> Result<Handover, HandoverError> {
    if bytes.len() > MAX_HANDOVER_LEN {
        return Err(HandoverError::TooLong);
    }
    let text = core::str::from_utf8(bytes).map_err(|_| HandoverError::Malformed)?;
    let mut lines = text.split('\n');
    let (Some(MAGIC), Some(body), Some(""), None) =
        (lines.next(), lines.next(), lines.next(), lines.next())
    else {
        return Err(HandoverError::Malformed);
    };
    if body == "activate" {
        return Ok(Handover::Activate);
    }
    let link = body.strip_prefix("link ").ok_or(HandoverError::Malformed)?;
    links::check(link)
        .map(Handover::Link)
        .map_err(|_| HandoverError::NotALink)
}

/// The name of the pipe of the client whose data directory is `root`:
/// `\\.\pipe\parties-` and sixteen hexadecimal digits made of the
/// directory's path. The same directory gives the same name in every
/// process and every version of the client.
#[must_use]
pub fn pipe_name(root: &Path) -> String {
    // The path as the file system resolves it, so that two spellings of
    // one directory are one client; as given when it does not exist yet.
    let path = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_owned());
    let mut text = path.to_string_lossy().into_owned();
    if cfg!(windows) {
        // Windows paths do not tell upper from lower case.
        text = text.to_lowercase();
    }
    format!(r"\\.\pipe\parties-{:016x}", fnv1a(text.as_bytes()))
}

/// FNV-1a, 64 bits: a hash that is the same in every build, which the one
/// of the standard library does not promise.
fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

/// Why the pipe could not be claimed or reached.
#[derive(Debug, thiserror::Error)]
pub enum ClaimError {
    /// This system has no implementation yet.
    #[error("the single-instance check is not available on this system")]
    Unsupported,
    /// The pipe is served by a process of another account, or by one the
    /// system does not let this client ask about. Nothing was written
    /// into it.
    #[error("the pipe of the client is held by another account")]
    Foreign,
    /// The system refused.
    #[error("the pipe of the client could not be used: {0}")]
    Io(#[from] std::io::Error),
}

/// The outcome of [`claim`].
#[derive(Debug)]
pub enum Claim {
    /// This is the first client of the data directory: it listens.
    Primary(Listener),
    /// Another client of the data directory runs.
    Running,
}

pub use platform::{Listener, claim, hand_over};

#[cfg(windows)]
mod platform {
    use std::io;

    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    use tokio::net::windows::named_pipe::{ClientOptions, NamedPipeServer, ServerOptions};

    use super::{Claim, ClaimError, HANDOVER_TIMEOUT, Handover, MAX_HANDOVER_LEN, decode, encode};
    use crate::os::windows::win32::pipe_server_is_this_user;

    /// `ERROR_PIPE_BUSY`: every instance of the pipe is taken right now.
    const PIPE_BUSY: i32 = 231;
    /// How long a client waits before it tries a busy pipe again.
    const BUSY_RETRY: core::time::Duration = core::time::Duration::from_millis(20);

    /// The listening end of the first client.
    #[derive(Debug)]
    pub struct Listener {
        name: String,
        server: NamedPipeServer,
    }

    /// Claims the pipe `name`. Must be called inside a tokio runtime.
    ///
    /// # Errors
    ///
    /// [`ClaimError::Io`] when the pipe can neither be made nor reached,
    /// [`ClaimError::Foreign`] when another account holds it.
    pub fn claim(name: &str) -> Result<Claim, ClaimError> {
        let first = ServerOptions::new()
            .first_pipe_instance(true)
            .reject_remote_clients(true)
            .create(name);
        match first {
            Ok(server) => Ok(Claim::Primary(Listener {
                name: name.to_owned(),
                server,
            })),
            Err(taken) => match ClientOptions::new().open(name) {
                // Someone answers: another client owns the pipe. Whether
                // it is a client of this user, the system says.
                Ok(client) if pipe_server_is_this_user(&client) => Ok(Claim::Running),
                Ok(_) => Err(ClaimError::Foreign),
                // Busy: [`hand_over`] asks before it writes.
                Err(error) if error.raw_os_error() == Some(PIPE_BUSY) => Ok(Claim::Running),
                Err(_) => Err(ClaimError::Io(taken)),
            },
        }
    }

    /// Delivers `handover` to the client that owns the pipe `name`.
    ///
    /// # Errors
    ///
    /// [`ClaimError::Io`] when nobody takes it within [`HANDOVER_TIMEOUT`],
    /// [`ClaimError::Foreign`] when the pipe is another account's: nothing
    /// is written then.
    pub async fn hand_over(name: &str, handover: &Handover) -> Result<(), ClaimError> {
        let deliver = async {
            let mut client = loop {
                match ClientOptions::new().open(name) {
                    Ok(client) => break client,
                    Err(error) if error.raw_os_error() == Some(PIPE_BUSY) => {
                        tokio::time::sleep(BUSY_RETRY).await;
                    }
                    Err(error) => return Err(error),
                }
            };
            // A link is a credential: it goes to a client of this user
            // or nowhere.
            if !pipe_server_is_this_user(&client) {
                return Ok(false);
            }
            client.write_all(&encode(handover)).await?;
            client.shutdown().await?;
            Ok(true)
        };
        match tokio::time::timeout(HANDOVER_TIMEOUT, deliver).await {
            Ok(Ok(true)) => Ok(()),
            Ok(Ok(false)) => Err(ClaimError::Foreign),
            Ok(Err(error)) => Err(ClaimError::Io(error)),
            Err(_) => Err(ClaimError::Io(io::ErrorKind::TimedOut.into())),
        }
    }

    impl Listener {
        /// Takes handovers until the task is dropped: each one that reads
        /// as a handover goes to `on`; anything else is dropped. One
        /// client is served at a time, each within [`HANDOVER_TIMEOUT`].
        pub async fn serve(mut self, on: impl Fn(Handover) + Send + Sync) {
            loop {
                if self.server.connect().await.is_err() {
                    tracing::warn!("the single-instance pipe stopped listening");
                    return;
                }
                // The next client finds an instance while this one is read.
                let next = ServerOptions::new()
                    .reject_remote_clients(true)
                    .create(&self.name);
                let connected = match next {
                    Ok(next) => core::mem::replace(&mut self.server, next),
                    Err(error) => {
                        tracing::warn!(%error, "the single-instance pipe could not be renewed");
                        return;
                    }
                };
                match tokio::time::timeout(HANDOVER_TIMEOUT, read(connected)).await {
                    // A start that only looked whether a client runs.
                    Ok(Ok(bytes)) if bytes.is_empty() => {}
                    Ok(Ok(bytes)) => match decode(&bytes) {
                        Ok(handover) => on(handover),
                        Err(error) => tracing::warn!(%error, "a handover was refused"),
                    },
                    Ok(Err(error)) => tracing::warn!(%error, "a handover could not be read"),
                    Err(_) => tracing::warn!("a handover took too long"),
                }
            }
        }
    }

    /// Everything a client writes before it closes its end, up to one
    /// byte more than a handover may have.
    async fn read(pipe: NamedPipeServer) -> io::Result<Vec<u8>> {
        let mut bytes = Vec::with_capacity(MAX_HANDOVER_LEN + 1);
        let mut limited = pipe.take(MAX_HANDOVER_LEN as u64 + 1);
        match limited.read_to_end(&mut bytes).await {
            Ok(_) => Ok(bytes),
            // A client that closed its end: what it wrote is all there is.
            Err(error) if error.kind() == io::ErrorKind::BrokenPipe => Ok(bytes),
            Err(error) => Err(error),
        }
    }
}

#[cfg(not(windows))]
mod platform {
    use super::{Claim, ClaimError, Handover};

    /// The listening end of the first client. Never made on this system.
    #[derive(Debug)]
    pub struct Listener(());

    /// There is no single-instance check on this system yet.
    ///
    /// # Errors
    ///
    /// Always [`ClaimError::Unsupported`].
    pub fn claim(_name: &str) -> Result<Claim, ClaimError> {
        Err(ClaimError::Unsupported)
    }

    /// There is no single-instance check on this system yet.
    ///
    /// # Errors
    ///
    /// Always [`ClaimError::Unsupported`].
    pub async fn hand_over(_name: &str, _handover: &Handover) -> Result<(), ClaimError> {
        Err(ClaimError::Unsupported)
    }

    impl Listener {
        /// Never called: there is no listener on this system.
        pub async fn serve(self, _on: impl Fn(Handover) + Send + Sync) {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn link() -> String {
        let server = parties_identity::SigningKey::from_seed(&[5; 32]).public_key();
        let hash = parties_identity::KeyHash::of(&server);
        format!("parties://voice.example.org:7800/j/7KQ2M-9X01T#h={hash}")
    }

    #[test]
    fn a_handover_reads_back() {
        for handover in [Handover::Activate, Handover::Link(link())] {
            assert_eq!(decode(&encode(&handover)), Ok(handover));
        }
    }

    #[test]
    fn what_is_not_a_handover_is_refused() {
        let good = encode(&Handover::Activate);
        for bytes in [
            &b""[..],
            b"activate\n",
            b"PARTIES-HANDOVER 2\nactivate\n",
            b"PARTIES-HANDOVER 1\nactivate",
            b"PARTIES-HANDOVER 1\nactivate\n\n",
            b"PARTIES-HANDOVER 1\nactivate\nlink x\n",
            b"PARTIES-HANDOVER 1\nquit\n",
            b"PARTIES-HANDOVER 1\n\xff\n",
        ] {
            assert_eq!(decode(bytes), Err(HandoverError::Malformed), "{bytes:?}");
        }
        assert_eq!(decode(&good), Ok(Handover::Activate));
        assert_eq!(
            decode(b"PARTIES-HANDOVER 1\nlink https://example.org/\n"),
            Err(HandoverError::NotALink)
        );
        assert_eq!(
            decode(b"PARTIES-HANDOVER 1\nlink parties://nokey.example.org:7800\n"),
            Err(HandoverError::NotALink)
        );
        let long = vec![b'x'; MAX_HANDOVER_LEN + 1];
        assert_eq!(decode(&long), Err(HandoverError::TooLong));
    }

    #[test]
    fn a_whole_link_fits_a_handover() {
        // The longest link the identity crate takes still fits.
        assert!(parties_identity::join::MAX_LINK_LEN + MAGIC.len() + 8 <= MAX_HANDOVER_LEN);
        assert!(encode(&Handover::Link(link())).len() <= MAX_HANDOVER_LEN);
    }

    #[test]
    fn the_link_is_never_printed() {
        let printed = format!("{:?}", Handover::Link(link()));
        assert_eq!(printed, "Link(...)");
    }

    #[test]
    fn a_directory_has_one_name_and_two_have_two() {
        let temp = tempfile::tempdir().expect("a directory");
        let one = temp.path().join("one");
        let two = temp.path().join("two");
        std::fs::create_dir_all(&one).expect("made");
        std::fs::create_dir_all(&two).expect("made");
        let name = pipe_name(&one);
        assert!(name.starts_with(r"\\.\pipe\parties-"), "{name}");
        assert_eq!(name.len(), r"\\.\pipe\parties-".len() + 16);
        assert_eq!(name, pipe_name(&one));
        assert_eq!(name, pipe_name(&one.join("..").join("one")));
        assert_ne!(name, pipe_name(&two));
        if cfg!(windows) {
            let shouting = one.to_string_lossy().to_uppercase();
            assert_eq!(name, pipe_name(Path::new(&shouting)));
        }
    }

    #[test]
    fn the_hash_is_the_published_one() {
        // Test vectors of FNV-1a 64.
        assert_eq!(fnv1a(b""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(fnv1a(b"a"), 0xaf63_dc4c_8601_ec8c);
        assert_eq!(fnv1a(b"foobar"), 0x85944171f73967e8);
    }

    #[cfg(windows)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_second_start_reaches_the_first_through_the_pipe() {
        use std::sync::{Arc, Mutex};

        let temp = tempfile::tempdir().expect("a directory");
        let name = pipe_name(temp.path());
        let Claim::Primary(listener) = claim(&name).expect("claimed") else {
            panic!("nobody else has this directory");
        };
        assert!(
            matches!(claim(&name).expect("answered"), Claim::Running),
            "the second start sees the first"
        );

        let got = Arc::new(Mutex::new(Vec::new()));
        let (seen, mut each) = tokio::sync::mpsc::unbounded_channel();
        let serving = tokio::spawn({
            let got = Arc::clone(&got);
            listener.serve(move |handover| {
                got.lock().expect("the list").push(handover);
                let _ = seen.send(());
            })
        });

        // The probe of `claim` above connected and said nothing: dropped.
        // Then three starts, one after the other, and garbage in between.
        hand_over(&name, &Handover::Activate).await.expect("taken");
        each.recv().await.expect("the first arrived");
        {
            use tokio::io::AsyncWriteExt as _;
            use tokio::net::windows::named_pipe::ClientOptions;
            let mut rogue = loop {
                match ClientOptions::new().open(&name) {
                    Ok(client) => break client,
                    Err(_) => tokio::time::sleep(Duration::from_millis(10)).await,
                }
            };
            rogue
                .write_all(&vec![b'z'; MAX_HANDOVER_LEN * 4])
                .await
                .ok();
        }
        hand_over(&name, &Handover::Link(link()))
            .await
            .expect("taken");
        each.recv().await.expect("the link arrived");
        hand_over(&name, &Handover::Activate).await.expect("taken");
        each.recv().await.expect("the last arrived");

        assert_eq!(
            *got.lock().expect("the list"),
            [
                Handover::Activate,
                Handover::Link(link()),
                Handover::Activate
            ]
        );
        // The first client ends: the directory is free again.
        serving.abort();
        let _ = serving.await;
        let again = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if let Ok(Claim::Primary(listener)) = claim(&name) {
                    break listener;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the pipe is free once its owner is gone");
        drop(again);
    }
}
