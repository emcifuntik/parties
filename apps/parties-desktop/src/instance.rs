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
//! Only Windows has the pipe; elsewhere [`claim`] says
//! [`ClaimError::Unsupported`] and the client runs without the check. The
//! macOS shell will use a socket in the data directory behind the same
//! three functions.

use std::time::Duration;

pub use parties_update::desktop::pipe_name;
#[cfg(windows)]
use parties_update::desktop::{ANSWER_BUSY, ANSWER_LEAVING, ANSWER_TAKEN};
use parties_update::desktop::{CLOSE_MESSAGE, HANDOVER_MAGIC as MAGIC};

use crate::links;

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

#[cfg(windows)]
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
#[cfg(any(windows, test))]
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
/// when another account holds the pipe; [`ClaimError::Unsupported`]
/// where there is no pipe; [`ClaimError::Io`] when the pipe can neither
/// be made nor reached at the first try.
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
                    Err(error @ (ClaimError::Foreign | ClaimError::Unsupported)) => {
                        return Err(error);
                    }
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

#[cfg(windows)]
mod platform {
    use std::io;

    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    use tokio::net::windows::named_pipe::{ClientOptions, NamedPipeServer, ServerOptions};

    use super::{
        ANSWER_TAKEN, Answer, Claim, ClaimError, Delivery, HANDOVER_TIMEOUT, Handover,
        MAX_HANDOVER_LEN, complete, decode, encode,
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
                return Ok(None);
            }
            client.write_all(&encode(handover)).await?;
            // One byte back. A client that closes its end without one
            // ended before it could take anything.
            let mut answer = [0_u8; 1];
            let delivery = match client.read(&mut answer).await {
                Ok(1) if answer[0] == ANSWER_TAKEN => Delivery::Taken,
                Ok(_) => Delivery::Leaving,
                Err(error) if error.kind() == io::ErrorKind::BrokenPipe => Delivery::Leaving,
                Err(error) => return Err(error),
            };
            Ok(Some(delivery))
        };
        match tokio::time::timeout(HANDOVER_TIMEOUT, deliver).await {
            Ok(Ok(Some(delivery))) => Ok(delivery),
            Ok(Ok(None)) => Err(ClaimError::Foreign),
            Ok(Err(error)) => Err(ClaimError::Io(error)),
            Err(_) => Err(ClaimError::Io(io::ErrorKind::TimedOut.into())),
        }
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
                let served = async {
                    match read(&mut connected).await {
                        // A start that only looked whether a client runs.
                        Ok(bytes) if bytes.is_empty() => {}
                        Ok(bytes) => match decode(&bytes) {
                            Ok(handover) => {
                                let answer = on(handover).byte();
                                // A start that went away meanwhile needs
                                // no answer.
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
        }
    }

    /// What a client writes until its message is whole or it closes its
    /// end, up to one byte more than a handover may have.
    async fn read(pipe: &mut NamedPipeServer) -> io::Result<Vec<u8>> {
        let mut bytes = Vec::with_capacity(MAX_HANDOVER_LEN + 1);
        let mut chunk = [0_u8; 256];
        while !complete(&bytes) && bytes.len() <= MAX_HANDOVER_LEN {
            match pipe.read(&mut chunk).await {
                Ok(0) => break,
                Ok(count) => bytes.extend_from_slice(&chunk[..count]),
                // A client that closed its end: what it wrote is all there
                // is.
                Err(error) if error.kind() == io::ErrorKind::BrokenPipe => break,
                Err(error) => return Err(error),
            }
        }
        Ok(bytes)
    }
}

#[cfg(not(windows))]
mod platform {
    use super::{Answer, Claim, ClaimError, Delivery, Handover};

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
    pub async fn hand_over(_name: &str, _handover: &Handover) -> Result<Delivery, ClaimError> {
        Err(ClaimError::Unsupported)
    }

    impl Listener {
        /// Never called: there is no listener on this system.
        pub async fn serve(self, _on: impl Fn(Handover) -> Answer + Send + Sync) {}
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
    #[cfg(windows)]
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

    #[cfg(windows)]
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

    #[cfg(windows)]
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

    #[cfg(windows)]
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
