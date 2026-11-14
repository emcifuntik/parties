//! One session per server connection
//! (`docs/rust-rewrite/08-client-design.md` section 2,
//! `docs/rust-rewrite/02-target-architecture.md` section 6).
//!
//! A session is a task that owns the connection and is the only writer of
//! the session's state. Everything else talks to it through a
//! [`SessionHandle`]:
//!
//! - **Commands in.** A bounded queue of commands
//!   ([`COMMAND_QUEUE_CAPACITY`](crate::limits::COMMAND_QUEUE_CAPACITY)).
//!   Each request carries the one-shot channel its answer comes back on.
//! - **State out.** A `watch` channel holds the latest
//!   [`SessionState`] behind an `Arc`, and a `broadcast` channel carries
//!   the [`ChangeBatch`] of every input that changed something
//!   ([`SessionReader`], [`ChangeStream`]). The task publishes and never
//!   waits: a subscriber that falls behind loses the oldest batches and is
//!   told to read the snapshot again.
//!
//! No lock is held across an `await` anywhere, and the task holds no lock
//! at all: its state is its own.

pub(crate) mod link;
pub(crate) mod media;
pub(crate) mod task;

use std::sync::Arc;

use parties_proto::v2::{self, Response, VideoCodec, client_frame::Body};
use tokio::sync::{broadcast, mpsc, oneshot, watch};

use crate::engine::SessionId;
use crate::error::RequestError;
use crate::request::{BulkRequest, Request};
use crate::state::{ChangeBatch, SessionState, VoiceDiagnostics};

/// Where the answer to a command goes.
pub(crate) type Reply<T> = oneshot::Sender<Result<T, RequestError>>;

/// What a caller asks of a session task.
pub(crate) enum Command {
    /// Send a request on the control stream.
    Request {
        body: Body,
        reason: String,
        reply: Reply<Response>,
    },
    /// Run a request on a bulk stream of its own.
    Bulk { body: Body, reply: Reply<Response> },
    /// Change the user's mute and deafen flags, and tell the server when
    /// the session is in a voice channel.
    VoiceFlags {
        muted: Option<bool>,
        deafened: Option<bool>,
        reply: Reply<()>,
    },
    /// Leave the voice channel: the microphone went to a session on
    /// another server, and the user is in one voice room at a time.
    YieldVoice,
    /// Connect again now: skip the wait of a reconnect, or leave
    /// `Disconnected`.
    Reconnect,
    /// Disconnect and end the session.
    Close { done: oneshot::Sender<()> },
}

/// A handle to one session: requests in, state out. Cloning it is cheap.
pub struct SessionHandle {
    id: SessionId,
    commands: mpsc::Sender<Command>,
    reader: SessionReader,
}

impl Clone for SessionHandle {
    fn clone(&self) -> Self {
        Self {
            id: self.id,
            commands: self.commands.clone(),
            reader: self.reader.clone(),
        }
    }
}

impl core::fmt::Debug for SessionHandle {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("SessionHandle")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

impl SessionHandle {
    pub(crate) const fn new(
        id: SessionId,
        commands: mpsc::Sender<Command>,
        reader: SessionReader,
    ) -> Self {
        Self {
            id,
            commands,
            reader,
        }
    }

    /// The id of the session in its engine.
    #[must_use]
    pub const fn id(&self) -> SessionId {
        self.id
    }

    /// The state of the session right now.
    #[must_use]
    pub fn state(&self) -> Arc<SessionState> {
        self.reader.snapshot()
    }

    /// A reader of the session's state and of its changes.
    #[must_use]
    pub fn reader(&self) -> SessionReader {
        self.reader.clone()
    }

    /// Sends a request and waits for its typed result.
    ///
    /// # Errors
    ///
    /// A [`RequestError`]: what the server answered, or what went wrong on
    /// the way.
    pub async fn request<R: Request>(&self, request: R) -> Result<R::Response, RequestError> {
        self.request_with_reason(request, "").await
    }

    /// Sends an administrative request with the text the audit log keeps
    /// for it (`docs/rust-rewrite/07-server-management.md` section 5).
    ///
    /// # Errors
    ///
    /// As [`SessionHandle::request`].
    pub async fn request_with_reason<R: Request>(
        &self,
        request: R,
        reason: &str,
    ) -> Result<R::Response, RequestError> {
        let body = request.into_body();
        let reason = reason.to_owned();
        let response = self
            .ask(|reply| Command::Request {
                body,
                reason,
                reply,
            })
            .await?;
        R::result(response.payload)
    }

    /// Runs a bulk request on a stream of its own and returns its page,
    /// put together from the frames of the stream.
    ///
    /// # Errors
    ///
    /// As [`SessionHandle::request`].
    pub async fn fetch<B: BulkRequest>(&self, request: B) -> Result<B::Page, RequestError> {
        let body = request.into_body();
        let response = self.ask(|reply| Command::Bulk { body, reply }).await?;
        B::page(response.payload)
    }

    /// The diagnostics of the session's voice, as last sampled.
    #[must_use]
    pub fn voice_diagnostics(&self) -> VoiceDiagnostics {
        self.reader.voice_diagnostics()
    }

    /// Joins a voice channel, leaving the current one, with the user's
    /// mute and deafen flags as they are
    /// ([`SessionState::voice`](crate::SessionState::voice)).
    /// `decode_codecs` are the video codecs this client can decode; the
    /// session remembers them for the rejoin after a reconnect.
    ///
    /// Once the server has confirmed the join the session has the
    /// microphone
    /// ([`EngineState::microphone`](crate::EngineState::microphone)): it
    /// asks the server for the microphone's track by itself, sends the
    /// microphone and plays the room. A session on another server that was
    /// in a voice room leaves it.
    ///
    /// # Errors
    ///
    /// As [`SessionHandle::request`].
    pub async fn join_voice(
        &self,
        channel_id: u64,
        decode_codecs: &[VideoCodec],
    ) -> Result<(), RequestError> {
        let voice = self.state().voice.clone();
        self.request(v2::JoinVoice {
            channel_id,
            decode_codecs: decode_codecs.iter().map(|codec| *codec as i32).collect(),
            self_muted: voice.muted,
            self_deafened: voice.deafened,
        })
        .await
    }

    /// Leaves the voice channel.
    ///
    /// # Errors
    ///
    /// As [`SessionHandle::request`].
    pub async fn leave_voice(&self) -> Result<(), RequestError> {
        self.request(v2::LeaveVoice {}).await
    }

    /// Mutes or unmutes the user. The flag is the user's: it is kept
    /// while the session is in no voice channel and across reconnects, and
    /// the server is told whenever the session is in one.
    ///
    /// The flag takes effect at once: the microphone stops, or starts,
    /// before the server has answered.
    ///
    /// # Errors
    ///
    /// As [`SessionHandle::request`], when the server was told. When it
    /// refused, or the request could not be sent, the flag is back to
    /// what it was: the user and the server agree again. A connection
    /// that is lost before the answer leaves the flag set; the rejoin
    /// carries it.
    pub async fn set_muted(&self, muted: bool) -> Result<(), RequestError> {
        self.ask(|reply| Command::VoiceFlags {
            muted: Some(muted),
            deafened: None,
            reply,
        })
        .await
    }

    /// Deafens or undeafens the user; see [`SessionHandle::set_muted`]. A
    /// deafened user hears nothing and, as in 1.x, sends nothing.
    ///
    /// # Errors
    ///
    /// As [`SessionHandle::set_muted`].
    pub async fn set_deafened(&self, deafened: bool) -> Result<(), RequestError> {
        self.ask(|reply| Command::VoiceFlags {
            muted: None,
            deafened: Some(deafened),
            reply,
        })
        .await
    }

    /// Asks the session to connect again now.
    pub(crate) async fn reconnect(&self) -> bool {
        self.commands.send(Command::Reconnect).await.is_ok()
    }

    /// Tells the session to leave its voice channel: the microphone went
    /// to another session.
    pub(crate) async fn yield_voice(&self) {
        // An error means the session has ended, which leaves the channel
        // too.
        let _ = self.commands.send(Command::YieldVoice).await;
    }

    /// Disconnects and ends the session; returns once it is gone.
    pub(crate) async fn close(&self) {
        let (done, gone) = oneshot::channel();
        if self.commands.send(Command::Close { done }).await.is_ok() {
            // An error means the task ended without answering: gone too.
            let _ = gone.await;
        }
    }

    /// Queues a command and waits for its answer. When the queue is full
    /// this waits for room; the task takes commands without waiting on the
    /// network, so room comes soon.
    async fn ask<T>(&self, command: impl FnOnce(Reply<T>) -> Command) -> Result<T, RequestError> {
        let (reply, answer) = oneshot::channel();
        self.commands
            .send(command(reply))
            .await
            .map_err(|_| RequestError::NoSuchSession)?;
        // The task dropped the reply: the connection or the session ended.
        answer.await.map_err(|_| RequestError::Disconnected)?
    }
}

/// Reads the state of one session.
///
/// To follow a collection row by row: take a [`ChangeStream`] first, then
/// the snapshot, and apply every batch whose
/// [`revision`](ChangeBatch::revision) is greater than the snapshot's.
pub struct SessionReader {
    snapshot: watch::Receiver<Arc<SessionState>>,
    /// Never read: new subscribers are made from it.
    changes: broadcast::Receiver<ChangeBatch>,
    diagnostics: watch::Receiver<VoiceDiagnostics>,
}

impl Clone for SessionReader {
    fn clone(&self) -> Self {
        Self {
            snapshot: self.snapshot.clone(),
            changes: self.changes.resubscribe(),
            diagnostics: self.diagnostics.clone(),
        }
    }
}

impl core::fmt::Debug for SessionReader {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("SessionReader").finish_non_exhaustive()
    }
}

impl SessionReader {
    pub(crate) const fn new(
        snapshot: watch::Receiver<Arc<SessionState>>,
        changes: broadcast::Receiver<ChangeBatch>,
        diagnostics: watch::Receiver<VoiceDiagnostics>,
    ) -> Self {
        Self {
            snapshot,
            changes,
            diagnostics,
        }
    }

    /// The diagnostics of the session's voice, as last sampled: the
    /// round-trip time and what became of the voice datagrams. They are
    /// not part of the snapshot, and a change of them is not a change of
    /// the state: a view that shows them asks here.
    #[must_use]
    pub fn voice_diagnostics(&self) -> VoiceDiagnostics {
        *self.diagnostics.borrow()
    }

    /// Waits for diagnostics newer than the last ones this reader
    /// returned from here. They change at most every
    /// [`DIAGNOSTICS_INTERVAL`](crate::limits::DIAGNOSTICS_INTERVAL), and
    /// only while the session is in a voice room. `None` once the session
    /// has ended.
    pub async fn voice_diagnostics_changed(&mut self) -> Option<VoiceDiagnostics> {
        self.diagnostics.changed().await.ok()?;
        Some(*self.diagnostics.borrow_and_update())
    }

    /// The state right now. After the session ended it is the last state
    /// it had.
    #[must_use]
    pub fn snapshot(&self) -> Arc<SessionState> {
        Arc::clone(&self.snapshot.borrow())
    }

    /// Waits for a state newer than the last one this reader returned from
    /// here. `None` once the session has ended.
    pub async fn changed(&mut self) -> Option<Arc<SessionState>> {
        self.snapshot.changed().await.ok()?;
        Some(Arc::clone(&self.snapshot.borrow_and_update()))
    }

    /// Waits until the state satisfies `wanted` and returns it. `None`
    /// when the session ended first.
    pub async fn wait_for(
        &mut self,
        mut wanted: impl FnMut(&SessionState) -> bool,
    ) -> Option<Arc<SessionState>> {
        let state = self.snapshot.wait_for(|state| wanted(state)).await.ok()?;
        Some(Arc::clone(&state))
    }

    /// The changes from now on.
    #[must_use]
    pub fn changes(&self) -> ChangeStream {
        ChangeStream {
            receiver: self.changes.resubscribe(),
        }
    }
}

/// What a [`ChangeStream`] yields.
#[derive(Clone, Debug, PartialEq)]
pub enum Update {
    /// The changes of one input.
    Batch(ChangeBatch),
    /// The subscriber fell more than
    /// [`CHANGE_STREAM_CAPACITY`](crate::limits::CHANGE_STREAM_CAPACITY)
    /// batches behind and the oldest ones are gone. Read the snapshot
    /// again; the stream goes on from the oldest batch still held.
    Resync,
}

/// The changes of one session's state, in order.
#[derive(Debug)]
pub struct ChangeStream {
    receiver: broadcast::Receiver<ChangeBatch>,
}

impl ChangeStream {
    /// Waits for the next batch. `None` once the session has ended and
    /// everything it published was read. Cancel-safe.
    pub async fn next(&mut self) -> Option<Update> {
        match self.receiver.recv().await {
            Ok(batch) => Some(Update::Batch(batch)),
            Err(broadcast::error::RecvError::Lagged(_)) => Some(Update::Resync),
            Err(broadcast::error::RecvError::Closed) => None,
        }
    }
}
