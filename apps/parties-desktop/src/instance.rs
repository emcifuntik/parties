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
//! as a join link ([`parties_shell::links::check`]) before the shell sees it. The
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
//! The installer uses the same pipe to ask a client to close before it
//! replaces its files ([`Handover::Close`],
//! [`parties_update::desktop::ask_to_close`]). It is a request: a client
//! whose user is in a call says so ([`Answer::Busy`]) and stays.
//!
//! The first client answers each handover with one byte: taken, or
//! "leaving" once its window closed and it is on its way out. A client
//! that is ending still owns the pipe for a while, and a start that handed
//! it something and ended would leave the user with nothing. So a start
//! that is told "leaving", or that reaches a pipe nobody answers on, waits
//! ([`claim_or_hand_over`]) until the pipe is free and becomes the first
//! client itself, for [`TAKEOVER_TIMEOUT`] at most; after that it says why
//! it could not start rather than end as if it had handed over.
//!
//! On macOS the pipe is a socket in the temporary directory of the user,
//! which no other account can enter, and the first client is the one that
//! holds the lock of a file beside it: the system lets the lock go with
//! the process, also after a crash, which leaves the socket behind. Both
//! ends ask the system for the account of the other.

use std::io;
use std::time::Duration;

use parties_shell::links;
pub use parties_update::desktop::pipe_name;
use parties_update::desktop::{
    ANSWER_BUSY, ANSWER_LEAVING, ANSWER_TAKEN, CLOSE_MESSAGE, HANDOVER_MAGIC as MAGIC,
};
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _};

/// The longest message a client reads: the two lines around a link of
/// `parties_identity::MAX_LINK_LEN` bytes, with room.
pub const MAX_HANDOVER_LEN: usize = 1024;

/// How long a client waits for a message once another process connected,
/// and how long a second start tries to deliver one.
pub const HANDOVER_TIMEOUT: Duration = Duration::from_secs(2);

/// How long a start waits for a client of its data directory that is
/// ending to let the directory go: longer than such a client takes to
/// stop its engine and its runtime.
pub const TAKEOVER_TIMEOUT: Duration = Duration::from_secs(15);

/// How often a start that waits for a client that is ending looks again.
pub const TAKEOVER_RETRY: Duration = Duration::from_millis(50);

/// What a second start hands to the first, or an installer asks of it.
#[derive(Clone, PartialEq, Eq)]
pub enum Handover {
    /// Come to the front: the user started the client again.
    Activate,
    /// Open this join link. It was checked: it is a join link.
    Link(String),
    /// Close: an installer is about to replace or remove the program.
    Close,
}

/// The link stays out of logs.
impl core::fmt::Debug for Handover {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(match self {
            Self::Activate => "Activate",
            Self::Link(_) => "Link(...)",
            Self::Close => "Close",
        })
    }
}

/// What the first client says to a handover.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    /// It took it.
    Taken,
    /// It is ending and takes nothing.
    Leaving,
    /// It does not close now: the user is in a call.
    Busy,
}

impl Answer {
    const fn byte(self) -> u8 {
        match self {
            Self::Taken => ANSWER_TAKEN,
            Self::Leaving => ANSWER_LEAVING,
            Self::Busy => ANSWER_BUSY,
        }
    }
}

/// What the first client answered to a handover.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Delivery {
    /// It took the handover: the start that sent it ends.
    Taken,
    /// It is ending and took nothing, or it closed the pipe without an
    /// answer.
    Leaving,
}

/// The outcome of [`claim_or_hand_over`].
#[derive(Debug)]
pub enum Start {
    /// This is the first client of the data directory now: it listens.
    Primary(Listener),
    /// The client that runs took the handover: this start ends.
    HandedOver,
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
        Handover::Close => format!("{MAGIC}\n{CLOSE_MESSAGE}\n"),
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
    if body == CLOSE_MESSAGE {
        return Ok(Handover::Close);
    }
    let link = body.strip_prefix("link ").ok_or(HandoverError::Malformed)?;
    links::check(link)
        .map(Handover::Link)
        .map_err(|_| HandoverError::NotALink)
}

/// Why the pipe could not be claimed or reached.
#[derive(Debug, thiserror::Error)]
pub enum ClaimError {
    /// The pipe is served by a process of another account, or by one the
    /// system does not let this client ask about. Nothing was written
    /// into it.
    #[error("the pipe of the client is held by another account")]
    Foreign,
    /// The system refused.
    #[error("the pipe of the client could not be used: {0}")]
    Io(#[from] std::io::Error),
    /// The client of the data directory neither took the handover nor
    /// let the directory go in this time.
    #[error("the client that runs neither took this start nor ended within {0:?}")]
    Stuck(Duration),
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

/// Whether the bytes read so far hold a whole handover: its two lines
/// ended. The pipe stays open for the answer, so the end of the message
/// is not the end of the stream.
fn complete(bytes: &[u8]) -> bool {
    bytes.iter().filter(|byte| **byte == b'\n').count() >= 2
}

/// Becomes the first client of the data directory whose pipe is `name`,
/// or hands `handover` to the client that is. A client that is ending
/// answers that it takes nothing, or no longer answers at all: then this
/// start waits until the pipe is free and takes it, for `limit` at most.
/// Must be called inside a tokio runtime.
///
/// # Errors
///
/// [`ClaimError::Stuck`] when the client that runs neither took the
/// handover nor let the pipe go within `limit`; [`ClaimError::Foreign`]
/// when another account holds the pipe; [`ClaimError::Io`] when the pipe
/// can neither be made nor reached at the first try.
pub async fn claim_or_hand_over(
    name: &str,
    handover: &Handover,
    limit: Duration,
) -> Result<Start, ClaimError> {
    let deadline = tokio::time::Instant::now() + limit;
    // Once a client was found, a pipe that cannot be reached is one that
    // is being taken down: it is tried again.
    let mut found = false;
    loop {
        match claim(name) {
            Ok(Claim::Primary(listener)) => return Ok(Start::Primary(listener)),
            Ok(Claim::Running) => {
                found = true;
                match hand_over(name, handover).await {
                    Ok(Delivery::Taken) => return Ok(Start::HandedOver),
                    Err(error @ ClaimError::Foreign) => return Err(error),
                    Ok(Delivery::Leaving) | Err(ClaimError::Io(_) | ClaimError::Stuck(_)) => {}
                }
            }
            Err(ClaimError::Io(_)) if found => {}
            Err(error) => return Err(error),
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(ClaimError::Stuck(limit));
        }
        tokio::time::sleep(TAKEOVER_RETRY).await;
    }
}

/// Writes `handover` to the first client and reads its answer: one byte. A
/// client that closes its end without one ended before it could take
/// anything.
async fn deliver(
    client: &mut (impl AsyncRead + AsyncWrite + Unpin),
    handover: &Handover,
) -> io::Result<Delivery> {
    client.write_all(&encode(handover)).await?;
    let mut answer = [0_u8; 1];
    match client.read(&mut answer).await {
        Ok(1) if answer[0] == ANSWER_TAKEN => Ok(Delivery::Taken),
        Ok(_) => Ok(Delivery::Leaving),
        Err(error) if is_closed(&error) => Ok(Delivery::Leaving),
        Err(error) => Err(error),
    }
}

/// Reads what a second start wrote, gives it to `on` if it is a handover,
/// and answers; for [`HANDOVER_TIMEOUT`] at most.
async fn take(
    connected: &mut (impl AsyncRead + AsyncWrite + Unpin),
    on: impl Fn(Handover) -> Answer,
) {
    let served = async {
        match read(connected).await {
            // A start that only looked whether a client runs.
            Ok(bytes) if bytes.is_empty() => {}
            Ok(bytes) => match decode(&bytes) {
                Ok(handover) => {
                    let answer = on(handover).byte();
                    // A start that went away meanwhile needs no answer.
                    let _ = connected.write_all(&[answer]).await;
                }
                Err(error) => tracing::warn!(%error, "a handover was refused"),
            },
            Err(error) => tracing::warn!(%error, "a handover could not be read"),
        }
    };
    if tokio::time::timeout(HANDOVER_TIMEOUT, served)
        .await
        .is_err()
    {
        tracing::warn!("a handover took too long");
    }
}

/// What a client writes until its message is whole or it closes its end,
/// up to one byte more than a handover may have.
async fn read(pipe: &mut (impl AsyncRead + Unpin)) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::with_capacity(MAX_HANDOVER_LEN + 1);
    let mut chunk = [0_u8; 256];
    while !complete(&bytes) && bytes.len() <= MAX_HANDOVER_LEN {
        match pipe.read(&mut chunk).await {
            Ok(0) => break,
            Ok(count) => bytes.extend_from_slice(&chunk[..count]),
            // A client that closed its end: what it wrote is all there is.
            Err(error) if is_closed(&error) => break,
            Err(error) => return Err(error),
        }
    }
    Ok(bytes)
}

/// Whether the other end is gone.
fn is_closed(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::BrokenPipe | io::ErrorKind::ConnectionReset
    )
}

/// What came of a delivery that had [`HANDOVER_TIMEOUT`]; `None` is a pipe
/// of another account.
fn delivered(
    outcome: Result<io::Result<Option<Delivery>>, tokio::time::error::Elapsed>,
) -> Result<Delivery, ClaimError> {
    match outcome {
        Ok(Ok(Some(delivery))) => Ok(delivery),
        Ok(Ok(None)) => Err(ClaimError::Foreign),
        Ok(Err(error)) => Err(ClaimError::Io(error)),
        Err(_) => Err(ClaimError::Io(io::ErrorKind::TimedOut.into())),
    }
}

#[cfg(windows)]
mod platform {
    use tokio::net::windows::named_pipe::{ClientOptions, NamedPipeServer, ServerOptions};

    use super::{
        Answer, Claim, ClaimError, Delivery, HANDOVER_TIMEOUT, Handover, deliver, delivered, take,
    };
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

    /// Delivers `handover` to the client that owns the pipe `name`, and
    /// says what it answered.
    ///
    /// # Errors
    ///
    /// [`ClaimError::Io`] when nobody takes it within [`HANDOVER_TIMEOUT`],
    /// [`ClaimError::Foreign`] when the pipe is another account's: nothing
    /// is written then.
    pub async fn hand_over(name: &str, handover: &Handover) -> Result<Delivery, ClaimError> {
        let attempt = async {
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
                return Ok(None);
            }
            deliver(&mut client, handover).await.map(Some)
        };
        delivered(tokio::time::timeout(HANDOVER_TIMEOUT, attempt).await)
    }

    impl Listener {
        /// Takes handovers until the task is dropped: each one that reads
        /// as a handover goes to `on`, and who sent it is told what that
        /// answered; anything else is dropped. One client is served at
        /// a time, each within [`HANDOVER_TIMEOUT`].
        pub async fn serve(mut self, on: impl Fn(Handover) -> Answer + Send + Sync) {
            loop {
                if self.server.connect().await.is_err() {
                    tracing::warn!("the single-instance pipe stopped listening");
                    return;
                }
                // The next client finds an instance while this one is read.
                let next = ServerOptions::new()
                    .reject_remote_clients(true)
                    .create(&self.name);
                let mut connected = match next {
                    Ok(next) => core::mem::replace(&mut self.server, next),
                    Err(error) => {
                        tracing::warn!(%error, "the single-instance pipe could not be renewed");
                        return;
                    }
                };
                take(&mut connected, &on).await;
            }
        }
    }
}

#[cfg(unix)]
mod platform {
    use std::fs::{File, TryLockError, remove_file};
    use std::io;
    use std::path::{Path, PathBuf};

    use tokio::net::{UnixListener, UnixStream};

    use super::{
        Answer, Claim, ClaimError, Delivery, HANDOVER_TIMEOUT, Handover, deliver, delivered, take,
    };

    /// The listening end of the first client.
    #[derive(Debug)]
    pub struct Listener {
        socket: UnixListener,
        path: PathBuf,
        /// Held for as long as this is the first client.
        _lock: File,
    }

    impl Drop for Listener {
        fn drop(&mut self) {
            // Before the lock goes: the next client finds nothing here, or
            // its own.
            let _ = remove_file(&self.path);
        }
    }

    /// Claims the socket `name`. Must be called inside a tokio runtime.
    ///
    /// # Errors
    ///
    /// [`ClaimError::Io`] when the socket or its lock cannot be made,
    /// [`ClaimError::Foreign`] when another account holds it.
    pub fn claim(name: &str) -> Result<Claim, ClaimError> {
        let path = Path::new(name);
        let lock = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(path.with_extension("lock"))
            .map_err(|error| match error.kind() {
                io::ErrorKind::PermissionDenied => ClaimError::Foreign,
                _ => ClaimError::Io(error),
            })?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => return Ok(Claim::Running),
            Err(TryLockError::Error(error)) => return Err(ClaimError::Io(error)),
        }
        // What a client that crashed left behind.
        match remove_file(path) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => {
                return Err(ClaimError::Io(error));
            }
            _ => {}
        }
        Ok(Claim::Primary(Listener {
            socket: UnixListener::bind(path)?,
            path: path.to_owned(),
            _lock: lock,
        }))
    }

    /// Delivers `handover` to the client that owns the socket `name`, and
    /// says what it answered.
    ///
    /// # Errors
    ///
    /// [`ClaimError::Io`] when nobody takes it within [`HANDOVER_TIMEOUT`],
    /// [`ClaimError::Foreign`] when the socket is another account's:
    /// nothing is written then.
    pub async fn hand_over(name: &str, handover: &Handover) -> Result<Delivery, ClaimError> {
        let attempt = async {
            let mut client = UnixStream::connect(name).await?;
            // A link is a credential: it goes to a client of this user
            // or nowhere.
            if !is_this_user(&client)? {
                return Ok(None);
            }
            deliver(&mut client, handover).await.map(Some)
        };
        delivered(tokio::time::timeout(HANDOVER_TIMEOUT, attempt).await)
    }

    /// Whether the other end of `stream` is a process of the user of this
    /// one: a socket that is connected to itself says who that is.
    fn is_this_user(stream: &UnixStream) -> io::Result<bool> {
        let (own, _other) = UnixStream::pair()?;
        Ok(stream.peer_cred()?.uid() == own.peer_cred()?.uid())
    }

    impl Listener {
        /// Takes handovers until the task is dropped: each one that reads
        /// as a handover goes to `on`, and who sent it is told what that
        /// answered; anything else is dropped. One client is served at
        /// a time, each within [`HANDOVER_TIMEOUT`].
        pub async fn serve(self, on: impl Fn(Handover) -> Answer + Send + Sync) {
            loop {
                let mut connected = match self.socket.accept().await {
                    Ok((connected, _)) => connected,
                    Err(error) => {
                        tracing::warn!(%error, "the single-instance socket stopped listening");
                        return;
                    }
                };
                if !is_this_user(&connected).unwrap_or(false) {
                    tracing::warn!("a handover of another account was refused");
                    continue;
                }
                take(&mut connected, &on).await;
            }
        }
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
        for handover in [Handover::Activate, Handover::Link(link()), Handover::Close] {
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
            b"PARTIES-HANDOVER 1\nclose now\n",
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
                Answer::Taken
            })
        });

        // The probe of `claim` above connected and said nothing: dropped.
        // Then three starts, one after the other, and garbage in between.
        assert_eq!(
            hand_over(&name, &Handover::Activate).await.expect("taken"),
            Delivery::Taken
        );
        each.recv().await.expect("the first arrived");
        {
            #[cfg(windows)]
            let mut rogue = loop {
                match tokio::net::windows::named_pipe::ClientOptions::new().open(&name) {
                    Ok(client) => break client,
                    Err(_) => tokio::time::sleep(Duration::from_millis(10)).await,
                }
            };
            #[cfg(unix)]
            let mut rogue = tokio::net::UnixStream::connect(&name)
                .await
                .expect("the socket listens");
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

    #[cfg(unix)]
    #[tokio::test]
    async fn what_a_crash_left_behind_is_in_nobodys_way() {
        let temp = tempfile::tempdir().expect("a directory");
        let name = pipe_name(temp.path());
        // The socket of a client whose lock went with its process.
        drop(std::os::unix::net::UnixListener::bind(&name).expect("bound"));
        assert!(std::path::Path::new(&name).exists());
        let Claim::Primary(listener) = claim(&name).expect("claimed") else {
            panic!("nobody has this directory");
        };
        drop(listener);
        assert!(!std::path::Path::new(&name).exists());
    }

    #[test]
    fn a_message_is_whole_once_its_two_lines_end() {
        let message = encode(&Handover::Activate);
        assert!(complete(&message));
        for part in 0..message.len() {
            assert!(!complete(&message[..part]), "{part}");
        }
    }

    /// A first client on its own pipe that answers `answer`, with
    /// what it was handed and the task that serves it.
    fn first_client(
        name: &str,
        answer: Answer,
    ) -> (
        std::sync::Arc<std::sync::Mutex<Vec<Handover>>>,
        tokio::task::JoinHandle<()>,
    ) {
        use std::sync::{Arc, Mutex};

        let Claim::Primary(listener) = claim(name).expect("claimed") else {
            panic!("nobody else has this directory");
        };
        let got = Arc::new(Mutex::new(Vec::new()));
        let serving = tokio::spawn({
            let got = Arc::clone(&got);
            listener.serve(move |handover| {
                got.lock().expect("the list").push(handover);
                answer
            })
        });
        (got, serving)
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_start_hands_over_to_a_client_that_takes_it() {
        let temp = tempfile::tempdir().expect("a directory");
        let name = pipe_name(temp.path());
        let (got, serving) = first_client(&name, Answer::Taken);
        let start = claim_or_hand_over(&name, &Handover::Link(link()), TAKEOVER_TIMEOUT)
            .await
            .expect("an outcome");
        assert!(matches!(start, Start::HandedOver), "{start:?}");
        assert_eq!(*got.lock().expect("the list"), [Handover::Link(link())]);
        serving.abort();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_start_waits_for_a_client_that_is_ending_and_takes_its_place() {
        let temp = tempfile::tempdir().expect("a directory");
        let name = pipe_name(temp.path());
        // The window of the first client closed: it takes nothing, and it
        // lets the pipe go a while later.
        let (got, serving) = first_client(&name, Answer::Leaving);
        let ending = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(400)).await;
            serving.abort();
            let _ = serving.await;
        });
        let start = claim_or_hand_over(&name, &Handover::Activate, TAKEOVER_TIMEOUT)
            .await
            .expect("an outcome");
        // Before the fix the start ended here, as if it had handed over.
        let Start::Primary(listener) = start else {
            panic!("the start ended with a client that was ending: {start:?}");
        };
        assert!(
            !got.lock().expect("the list").is_empty(),
            "the ending client was asked first"
        );
        ending.await.expect("ended");
        drop(listener);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_client_that_neither_takes_a_start_nor_ends_is_not_waited_for_forever() {
        let temp = tempfile::tempdir().expect("a directory");
        let name = pipe_name(temp.path());
        let (_got, serving) = first_client(&name, Answer::Leaving);
        let limit = Duration::from_millis(300);
        let outcome = claim_or_hand_over(&name, &Handover::Activate, limit).await;
        assert!(
            matches!(outcome, Err(ClaimError::Stuck(waited)) if waited == limit),
            "{outcome:?}"
        );
        serving.abort();
    }

    #[cfg(windows)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_installer_asks_and_the_client_answers() {
        use parties_update::desktop::{Asked, ask_to_close};

        for (answer, asked) in [
            (Answer::Taken, Asked::Closing),
            (Answer::Leaving, Asked::Closing),
            (Answer::Busy, Asked::InCall),
        ] {
            let temp = tempfile::tempdir().expect("a directory");
            let name = pipe_name(temp.path());
            let (got, serving) = first_client(&name, answer);
            let heard =
                tokio::task::spawn_blocking(move || ask_to_close(&name, Duration::from_secs(10)))
                    .await
                    .expect("asked");
            assert_eq!(heard, asked);
            assert_eq!(*got.lock().expect("the list"), [Handover::Close]);
            serving.abort();
        }
    }

    #[cfg(windows)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_installer_does_not_wait_forever_for_a_client_that_hangs() {
        use parties_update::desktop::{Asked, ask_to_close};

        let temp = tempfile::tempdir().expect("a directory");
        let name = pipe_name(temp.path());
        // The pipe is there and nobody reads it.
        let Claim::Primary(listener) = claim(&name).expect("claimed") else {
            panic!("nobody else has this directory");
        };
        let heard =
            tokio::task::spawn_blocking(move || ask_to_close(&name, Duration::from_millis(200)))
                .await
                .expect("asked");
        assert_eq!(heard, Asked::Nobody);
        drop(listener);
    }
}
