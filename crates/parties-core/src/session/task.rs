//! The task of one session: the single writer of its state.
//!
//! The task is a loop over its inputs, and none of them makes it wait on
//! another:
//!
//! - frames of the server on the control stream: a response goes to the
//!   caller that waits for it, an event changes the mirror;
//! - commands of callers: a request is encoded and queued, never awaited;
//! - the transport taking queued bytes;
//! - timers: the deadline of the oldest request, the next reconnect
//!   attempt, the tick of the speaking rows;
//! - voice ([`super::media`]): datagrams of the server, the audio worker
//!   saying that it has encoded packets, and the microphone moving to or
//!   from this session;
//! - the chat ([`super::chat`]): pages of history arriving on their bulk
//!   streams, read markers that are due, typing rows that end;
//! - transfers ([`super::transfers`]): the steps of uploads and downloads
//!   ending, and the clock that samples how far they are;
//! - video ([`super::video`]): the start jobs of shares ending, an encoder
//!   settling on a format, and the clock that feeds the pipelines. The
//!   frames themselves never pass through here.
//!
//! What an input makes possible is started at the end of its round, in one
//! place ([`SessionTask::pump`]): a message whose uploads are complete is
//! sent, the next transfer starts, the next pictures are asked for.
//!
//! After every input that changed something it publishes one new snapshot
//! and one batch of changes.
//!
//! When the connection ends, [`Reconnect`] decides whether the session
//! comes back. While it is away the task goes on answering commands: a
//! request fails with [`RequestError::NotConnected`], mute and deafen are
//! remembered.
//!
//! The task holds the keys of the pictures its server's members keep on
//! disk ([`crate::cache`]): derived from what the server gave with its
//! snapshot, in memory only, for as long as the session lives. When the
//! session ends because the user is no member any more (kicked, banned, a
//! sign-in refused for it), the task removes what the disk holds of the
//! server and gives the keys up before it says that it is over.

use core::pin::pin;
use core::task::{Context, Poll, Waker};
use core::time::Duration;
use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;

use parties_encdec::CodecSet;
use parties_proto::bulk::BulkCollector;
use parties_proto::bytes::Bytes;
use parties_proto::codes::CloseCode;
use parties_proto::frame::FrameCodec;
use parties_proto::request::RequestKind;
use parties_proto::stream::StreamType;
use parties_proto::v2::{
    self, ClientFrame, Response, ServerFrame, StatusCode, TrackKind, client_frame::Body,
    response::Payload, server_frame::Kind,
};
use parties_store::{Store, StoreError, Timestamp};
use parties_transport::{
    ClientSession, Connection, ConnectionLost, FrameReadError, FrameReader, FrameWriteError,
    FrameWriter, OpenStreamError, ReceivedDatagram, StreamError,
};
use tokio::sync::{broadcast, mpsc, oneshot, watch};
use tokio::task::JoinSet;
use tokio::time::{Instant, MissedTickBehavior, interval, sleep_until, timeout};

use super::chat::{ChatEffect, ChatHub};
use super::inline::InlineJobs;
use super::link::{self, Credentials};
use super::media::Media;
use super::pictures::{OwnPicture, PictureJobs, PictureReply};
use super::transfers::Transfers;
use super::video::{SessionVideo, codec_set};
use super::{ChannelBinding, Command, Reply};
use crate::cache::DiskCache;
use crate::cache::seal::{CacheSecret, ServerKeys};
use crate::chat::{ChatDiagnostics, MessageKey};
use crate::diagnostics::{LinkDiagnostics, SessionDiagnostics};
use crate::engine::{EngineState, SessionId, Shared};
use crate::error::RequestError;
use crate::limits::{
    CODEC_ANNOUNCE_RETRY, CONTROL_END_GRACE, DATAGRAM_READ_BATCH, DIAGNOSTICS_INTERVAL,
    LEAVE_TIMEOUT, MAX_BULK_STREAMS, MAX_IN_FLIGHT_REQUESTS, MAX_QUEUED_BULK_REQUESTS,
    MAX_REQUEST_OUTBOX_BYTES, SPEAKING_TICK, TRANSFER_PROGRESS_INTERVAL, VIDEO_TICK,
};
use crate::pictures::PictureHash;
use crate::reconnect::{Reconnect, Step, Verdict, verdict_of_loss};
use crate::state::{
    Change, ChangeBatch, ConnectionState, DisconnectReason, EventFault, Row, SessionState,
    VoiceDiagnostics,
};
use crate::transfer::TransferId;
use crate::video::{ShareKind, VideoDiagnostics};
use crate::voice::departure::{Departure, LeaveCause};

/// Acknowledges a `Close` command once the session is gone.
type Done = Option<oneshot::Sender<()>>;

/// How serving a connection ended.
enum Ended {
    /// The session is over: the user disconnected, or the engine is gone.
    Shutdown(Done),
    /// The connection ended.
    Lost(Verdict),
}

/// What ended a wait while the session was not connected.
enum Idle {
    /// The session is over.
    Shutdown(Done),
    /// The user asked to connect now.
    Reconnect,
    /// The time of the next attempt has come.
    Due,
}

/// How a reconnect attempt ended.
enum Attempt {
    Shutdown(Done),
    Connected(Box<ClientSession>),
    Failed(Verdict),
}

/// What an OK response changes in the user's voice intent.
enum Effect {
    None,
    Joined {
        channel_id: u64,
        muted: bool,
        deafened: bool,
        codecs: Vec<i32>,
    },
    Left,
    /// The room was told again which video codecs this client decodes: a
    /// `JoinVoice` of the room the session is in, which keeps its seat,
    /// tracks and subscriptions.
    Announced {
        codecs: Vec<i32>,
    },
    Flags {
        muted: Option<bool>,
        deafened: Option<bool>,
    },
    /// A message of an open chat changed.
    Chat(ChatEffect),
}

impl Effect {
    fn of(body: &Body, answer: &Answer) -> Self {
        match body {
            Body::JoinVoice(join) if matches!(answer, Answer::Announce) => Self::Announced {
                codecs: join.decode_codecs.clone(),
            },
            Body::JoinVoice(join) => Self::Joined {
                channel_id: join.channel_id,
                muted: join.self_muted,
                deafened: join.self_deafened,
                codecs: join.decode_codecs.clone(),
            },
            Body::LeaveVoice(_) => Self::Left,
            Body::SetVoiceState(flags) => Self::Flags {
                muted: flags.self_muted,
                deafened: flags.self_deafened,
            },
            body => ChatEffect::of(body).map_or(Self::None, Self::Chat),
        }
    }
}

/// What a change of the mute and deafen flags replaced, to put it back
/// when the server refuses: for each flag that was set, the value before
/// and the value asked for.
#[derive(Clone, Copy, Default)]
pub(super) struct FlagsUndo {
    muted: Option<(bool, bool)>,
    deafened: Option<(bool, bool)>,
}

/// Who waits for a response.
pub(super) enum Answer {
    /// A caller of `request`.
    Caller(Reply<Response>),
    /// A caller of `set_muted` or `set_deafened`.
    Flags { reply: Reply<()>, undo: FlagsUndo },
    /// The session itself: the rejoin of a voice channel after a
    /// reconnect.
    Rejoin(u64),
    /// The session itself: the track of the microphone, asked for once
    /// the session is in a voice room.
    Publish,
    /// The session itself: the room told again which video codecs this
    /// client decodes, after a codec only hardware decodes was found or
    /// withdrawn (`video::capability`).
    Announce,
    /// The session itself: leaving the voice channel because the
    /// microphone went to another session.
    Yield,
    /// The session itself: a message of the user.
    ChatSend { channel_id: u64, key: MessageKey },
    /// The session itself: a read marker that went through the queue.
    ChatAck { channel_id: u64 },
    /// The session itself: the announcement of an upload.
    UploadBegin { id: TransferId, attempt: u64 },
    /// A caller who changed the user's picture.
    Profile {
        picture: Option<OwnPicture>,
        reply: PictureReply,
    },
    /// A caller who named a picture for the server.
    ServerPicture {
        picture: Option<OwnPicture>,
        reply: PictureReply,
    },
    /// The session itself: the track of a share.
    VideoPublish { kind: ShareKind, generation: u64 },
    /// The session itself: the codec and the size of a share's frames.
    VideoAnnounce {
        kind: ShareKind,
        generation: u64,
        format: u64,
    },
    /// The session itself: the track of a share's sound.
    VideoSound { kind: ShareKind, attempt: u64 },
    /// The session itself: the track of the music it shares.
    Music { attempt: u64 },
    /// The session itself: the subscription to a stream.
    VideoSubscribe { track_id: u32 },
    /// The session itself: a track or a subscription that is given back.
    /// `again` is the request, to send it once more when the server says
    /// to wait.
    VideoGiveBack { again: Box<Body>, attempt: u8 },
    /// Nobody: a typing notice, a read marker that did not go through the
    /// queue.
    Quiet,
}

/// Whether a failed change of the flags is undone. After a refusal the
/// server holds the old flags, and after a request that was never sent it
/// does too: the user's flags follow. When the connection ended, or the
/// answer did not come, the flags stay as the user set them: the next
/// join carries them.
const fn undoes_flags(error: &RequestError) -> bool {
    !matches!(
        error,
        RequestError::Disconnected | RequestError::NotConnected | RequestError::TimedOut
    )
}

/// Whether a session that ended for this reason ended because the user
/// is no member of the server any more: removed by a moderator, or
/// refused at a sign-in for not being one.
fn ends_membership(reason: &DisconnectReason) -> bool {
    match reason {
        DisconnectReason::Closed(CloseCode::Kicked | CloseCode::Banned)
        | DisconnectReason::Removed(_) => true,
        DisconnectReason::Refused(refusal) => link::not_a_member(refusal),
        _ => false,
    }
}

/// A datagram that has arrived already, without waiting for one.
fn ready_datagram(connection: &Connection) -> Option<ReceivedDatagram> {
    let mut context = Context::from_waker(Waker::noop());
    match pin!(connection.read_datagram()).poll(&mut context) {
        Poll::Ready(Ok(datagram)) => Some(datagram),
        // None has arrived, or the connection is gone: the control
        // stream says so.
        Poll::Ready(Err(_)) | Poll::Pending => None,
    }
}

/// A request that waits for its response.
struct Pending {
    answer: Answer,
    effect: Effect,
    kind: RequestKind,
}

/// Who waits for the result of a bulk request.
pub(super) enum BulkAnswer {
    /// A caller of `fetch`.
    Caller(Reply<Response>),
    /// The session itself: a page of the history of an open chat.
    History { channel_id: u64 },
    /// The session itself: profile pictures.
    Pictures { request: v2::FetchPicture },
    /// The session itself: the preview picture of a stream.
    StreamPreview { track_id: u32 },
}

/// A bulk request that waits for a free stream.
pub(super) struct BulkJob {
    pub(super) body: Body,
    pub(super) answer: BulkAnswer,
}

/// The result of a bulk request of the session itself.
struct BulkDone {
    answer: BulkAnswer,
    result: Result<Response, RequestError>,
}

/// What belongs to one connection: the requests under way on it.
pub(super) struct Wire {
    /// At most [`MAX_IN_FLIGHT_REQUESTS`].
    pending: BTreeMap<u32, Pending>,
    /// When each pending request gives up, oldest first. An entry whose
    /// request was answered is skipped.
    deadlines: VecDeque<(Instant, u32)>,
    last_id: u32,
    /// At most [`MAX_BULK_STREAMS`] at once. A request of a caller answers
    /// the caller and returns nothing; one of the session returns its
    /// result.
    bulk: JoinSet<Option<BulkDone>>,
    /// At most [`MAX_QUEUED_BULK_REQUESTS`].
    queued: VecDeque<BulkJob>,
}

impl Wire {
    fn new() -> Self {
        Self {
            pending: BTreeMap::new(),
            deadlines: VecDeque::new(),
            last_id: 0,
            bulk: JoinSet::new(),
            queued: VecDeque::new(),
        }
    }

    /// A request id no request under way has. Ids are not reused until the
    /// counter wraps, so an answer that comes after its request gave up
    /// meets no other request.
    fn allocate(&mut self) -> u32 {
        loop {
            self.last_id = self.last_id.wrapping_add(1);
            if !self.pending.contains_key(&self.last_id) {
                return self.last_id;
            }
        }
    }

    /// When the oldest pending request gives up.
    fn next_deadline(&mut self) -> Option<Instant> {
        while let Some((deadline, id)) = self.deadlines.front() {
            if self.pending.contains_key(id) {
                return Some(*deadline);
            }
            self.deadlines.pop_front();
        }
        None
    }
}

/// One connection as the session task holds it: the connection, the
/// writing end of its control stream, and the requests under way.
pub(super) struct Live {
    pub(super) connection: Connection,
    control: FrameWriter<ClientFrame>,
    wire: Wire,
    /// The control stream failed while a request was queued: the
    /// connection is of no further use, and the session loop ends it.
    broken: Option<StreamError>,
}

/// Resolves when the engine is gone.
async fn stopped(shutdown: &mut watch::Receiver<bool>) {
    // An error means the sender is gone, which is the same news.
    let _ = shutdown.wait_for(|stop| *stop).await;
}

/// Queues one frame without waiting for the network: the frame is encoded
/// whole and the transport takes what it can right now. The session loop
/// flushes the rest.
fn push(
    control: &mut FrameWriter<ClientFrame>,
    frame: &ClientFrame,
) -> Result<(), FrameWriteError> {
    let mut context = Context::from_waker(Waker::noop());
    match pin!(control.send(frame)).poll(&mut context) {
        Poll::Ready(result) => result,
        // `send` is cancel-safe: the frame stays queued in the writer.
        Poll::Pending => Ok(()),
    }
}

/// Leaves the server (`docs/rust-rewrite/03-protocol-v2.md` section 10):
/// writes what is still queued on the control stream, finishes it, and
/// waits for the server to end its side, which it does once the session
/// is over there. Then the connection is closed with `NORMAL`. All of it
/// takes at most [`LEAVE_TIMEOUT`]; a server that does not answer in that
/// time is closed on all the same.
///
/// This end of the server's side is the answer to the leave, and only
/// here is it read so: an end of the control stream the session did not
/// ask for is the server's own stop, which the serve loop waits out
/// ([`CONTROL_END_GRACE`]).
async fn leave(live: &mut Live, control_rx: &mut FrameReader<ServerFrame>) {
    let answered = timeout(LEAVE_TIMEOUT, async {
        if live.control.flush().await.is_err() || live.control.stream_mut().finish().is_err() {
            // The stream is gone, and the connection with it.
            return false;
        }
        loop {
            match control_rx.next().await {
                // What the server still had queued: the session is
                // leaving, and its requests fail with `Disconnected`.
                Ok(Some(_)) => {}
                Ok(None) => return true,
                // The server closed the connection right after its end,
                // before the end was read: the session is over there too.
                Err(FrameReadError::Stream(StreamError::Connection(lost))) => {
                    return lost == ConnectionLost::ClosedByPeer(CloseCode::Normal);
                }
                Err(_) => return false,
            }
        }
    })
    .await
    .unwrap_or(false);
    tracing::debug!(answered, "the session left the server");
    live.connection.close(CloseCode::Normal);
}

/// The longest a timer of the session runs. A configured duration beyond
/// it (a timeout of `Duration::MAX`) is cut to it, so that no addition to
/// an instant can overflow.
const LONGEST_TIMER: Duration = Duration::from_secs(365 * 24 * 60 * 60);

/// The instant `duration` after `instant`.
fn after(instant: Instant, duration: Duration) -> Instant {
    instant + duration.min(LONGEST_TIMER)
}

/// The task of one session.
pub(crate) struct SessionTask {
    pub(super) id: SessionId,
    pub(super) shared: Arc<Shared>,
    commands: mpsc::Receiver<Command>,
    shutdown: watch::Receiver<bool>,
    /// The only copy of the state that changes.
    pub(super) state: SessionState,
    snapshot: watch::Sender<Arc<SessionState>>,
    changes: broadcast::Sender<ChangeBatch>,
    /// What changed since the last snapshot was published.
    pub(super) batch: Vec<Change>,
    reconnect: Reconnect,
    /// The session signed in with a credential that is good for one
    /// sign-in to one run of the server (a local token,
    /// [`ServerRef::with_local_token`](crate::ServerRef::with_local_token)):
    /// when its connection ends it is over, and never reconnects.
    signed_in_once: bool,
    /// Where the handles of the session read the channel binding of the
    /// connection it is on.
    binding: ChannelBinding,
    /// The origin of the clock the reconnect machine is given.
    origin: Instant,
    /// The video codecs the caller gave with the last `JoinVoice`, for the
    /// rejoin. What the room is told is adjusted to the host's hardware
    /// decoders (`video_decode_codecs`).
    pub(super) decode_codecs: Vec<i32>,
    /// The video codecs the room was last told, by an answered
    /// `JoinVoice` of this connection.
    pub(super) codecs_told: Option<CodecSet>,
    /// A `JoinVoice` that tells the room the codecs again is unanswered.
    pub(super) codecs_announcing: bool,
    /// One was refused: the next waits until then.
    pub(super) codecs_retry_at: Option<Instant>,
    /// Told when the host's hardware decoders change.
    offered: watch::Receiver<CodecSet>,
    /// The voice of the session on the media plane.
    pub(super) media: Media,
    /// Something the voice depends on changed since it was last brought
    /// in line: the microphone moved, a track was answered, a tick passed,
    /// a stream is watched or no longer watched.
    pub(super) media_stale: bool,
    /// The state of the engine: it says which session has the microphone.
    engine: watch::Receiver<Arc<EngineState>>,
    diagnostics: watch::Sender<VoiceDiagnostics>,
    /// The session was told to leave its voice channel for another
    /// session and the server has not answered yet.
    yielding: bool,
    /// Why the session left its voice room, read from its own requests
    /// and the order of the server's events.
    pub(super) departure: Departure,
    /// The open chats.
    pub(super) chat: ChatHub,
    /// The chats whose window fell behind the events while a page was
    /// fetched: the newest page is fetched again. At most one entry per
    /// open chat.
    pub(super) chat_stale: Vec<u64>,
    chat_diagnostics: watch::Sender<ChatDiagnostics>,
    /// The uploads and downloads.
    pub(super) transfers: Transfers,
    /// The profile pictures to fetch and to send.
    pub(super) pictures: PictureJobs,
    /// The attachments to fetch into memory.
    pub(super) inline: InlineJobs,
    /// The keys of what the cache on disk holds of this server, derived
    /// from the cache key the server gave at sign-in: `None` for an
    /// engine that keeps nothing on disk and for a server that gave no
    /// key. Never written anywhere and never shown.
    cache: Option<Arc<ServerKeys>>,
    /// The shares of the session and the streams it watches.
    pub(super) video: SessionVideo,
    pub(super) video_diagnostics: watch::Sender<Arc<VideoDiagnostics>>,
    /// Whether a diagnostics view is on show: the connection is sampled
    /// only then.
    diagnostics_wanted: watch::Receiver<bool>,
    session_diagnostics: watch::Sender<Arc<SessionDiagnostics>>,
}

/// Where a session task publishes: the sending ends of what a
/// [`SessionReader`](super::SessionReader) reads.
pub(crate) struct Outputs {
    /// The latest state.
    pub snapshot: watch::Sender<Arc<SessionState>>,
    /// What changed, batch by batch.
    pub changes: broadcast::Sender<ChangeBatch>,
    /// The diagnostics of the voice.
    pub diagnostics: watch::Sender<VoiceDiagnostics>,
    /// What a server sent about the chat that was not kept.
    pub chat_diagnostics: watch::Sender<ChatDiagnostics>,
    /// The diagnostics of the video.
    pub video_diagnostics: watch::Sender<Arc<VideoDiagnostics>>,
    /// The connection and the counts of the tracks, for a diagnostics
    /// view.
    pub session_diagnostics: watch::Sender<Arc<SessionDiagnostics>>,
}

impl SessionTask {
    pub(crate) fn new(
        id: SessionId,
        shared: Arc<Shared>,
        commands: mpsc::Receiver<Command>,
        state: SessionState,
        outputs: Outputs,
    ) -> Self {
        let Outputs {
            snapshot,
            changes,
            diagnostics,
            chat_diagnostics,
            video_diagnostics,
            session_diagnostics,
        } = outputs;
        let shutdown = shared.shutdown();
        let diagnostics_wanted = shared.diagnostics_wanted();
        let reconnect = Reconnect::new(shared.config.reconnect, Duration::ZERO);
        let media = Media::new(id, shared.config.transport.profile.datagram_send_buffer);
        let engine = shared.engine_state();
        let offered = shared.video.host().offer.subscribe();
        Self {
            id,
            shared,
            commands,
            shutdown,
            state,
            snapshot,
            changes,
            batch: Vec::new(),
            reconnect,
            signed_in_once: false,
            binding: ChannelBinding::default(),
            origin: Instant::now(),
            decode_codecs: Vec::new(),
            codecs_told: None,
            codecs_announcing: false,
            codecs_retry_at: None,
            offered,
            media,
            media_stale: true,
            engine,
            diagnostics,
            yielding: false,
            departure: Departure::default(),
            chat: ChatHub::new(),
            chat_stale: Vec::new(),
            chat_diagnostics,
            transfers: Transfers::new(),
            pictures: PictureJobs::new(),
            inline: InlineJobs::new(),
            cache: None,
            video: SessionVideo::new(),
            video_diagnostics,
            diagnostics_wanted,
            session_diagnostics,
        }
    }

    /// Gives the task the place its handles read the channel binding
    /// from.
    pub(crate) fn with_binding(mut self, binding: ChannelBinding) -> Self {
        self.binding = binding;
        self
    }

    /// Gives the task the cache key the server sent with the snapshot of
    /// the first connection.
    pub(crate) fn with_cache_key(mut self, key: Option<CacheSecret>) -> Self {
        self.enter_cache(key);
        self
    }

    /// The server gave its cache key with a snapshot, or gave none: from
    /// now on the pictures of this server are read and written on disk
    /// with the keys derived from it, or not at all.
    fn enter_cache(&mut self, key: Option<CacheSecret>) {
        self.cache = match (&self.shared.pictures.disk, key) {
            (Some(disk), Some(key)) => disk.enter(&key, &self.state.server_key),
            _ => None,
        };
    }

    /// The cache on disk and the keys of this server's files in it, when
    /// the session reads and writes there: the engine keeps pictures on
    /// disk, the server gave a key, and the keys were not given up.
    pub(super) fn kept(&self) -> Option<(Arc<DiskCache>, Arc<ServerKeys>)> {
        let disk = self.shared.pictures.disk.as_ref()?;
        let keys = self.cache.as_ref().filter(|keys| !keys.revoked())?;
        Some((Arc::clone(disk), Arc::clone(keys)))
    }

    /// Writes bytes this server sent, which passed their checks, to the
    /// cache on disk. Nobody waits for it.
    pub(super) fn keep_on_disk(&self, files: Vec<(PictureHash, Bytes)>) {
        if let Some((_, keys)) = self.kept() {
            self.shared.keep_on_disk(&keys, files);
        }
    }

    /// The session is over because the user is no member of the server
    /// any more: what the disk holds of the server goes, and so do the
    /// keys. Returns when the files are gone.
    async fn membership_ended(&mut self) {
        self.cache = None;
        let server = self.state.server_key;
        self.shared.forget_server(&server).await;
    }

    /// Says that the session signed in with a credential that is good for
    /// one sign-in: it never reconnects. When its connection ends the
    /// session is over, disconnected with the reason another session would
    /// have retried on.
    pub(crate) const fn signed_in_once(mut self) -> Self {
        self.signed_in_once = true;
        self
    }

    /// Runs the session until the user disconnects it or the engine is
    /// gone. `first` is the connection that signed in; its snapshot is
    /// already in the state.
    pub(crate) async fn run(mut self, first: ClientSession) {
        let done = self.life(first).await;
        if !matches!(self.state.connection, ConnectionState::Disconnected(_)) {
            self.set_connection(ConnectionState::Disconnected(DisconnectReason::Local));
        }
        // The session is over for good: nothing of it moves any more, and
        // the uploads of messages that were never sent go with it.
        self.transfers_shutdown();
        self.video_shutdown();
        self.publish();
        self.shared.unregister(self.id);
        if let Some(done) = done {
            // The caller may have stopped waiting.
            let _ = done.send(());
        }
    }

    /// The monotonic clock of the reconnect machine.
    fn now(&self) -> Duration {
        self.origin.elapsed()
    }

    async fn life(&mut self, first: ClientSession) -> Done {
        let mut link = first;
        // The snapshot of the first connection was applied before the task
        // started; every later one replaces the mirror.
        let mut fresh_snapshot = false;
        loop {
            let ended = self.serve(link, fresh_snapshot).await;
            // The connection is over, and so is what was bound to it.
            self.binding.set(None);
            let verdict = match ended {
                Ended::Shutdown(done) => return done,
                Ended::Lost(verdict) => verdict,
            };
            if self.signed_in_once {
                // The credential of this session was good for one sign-in
                // and is gone: there is nothing to come back with, by
                // itself or when asked. The session is over, and says why.
                let reason = match verdict {
                    Verdict::Stop(reason) => reason,
                    // `ended` has named the reason already.
                    Verdict::Retry | Verdict::RetryAfterDelay => DisconnectReason::Internal,
                };
                let reason = self.with_removal(reason);
                if ends_membership(&reason) {
                    self.membership_ended().await;
                }
                self.set_connection(ConnectionState::Disconnected(reason));
                self.publish();
                return None;
            }
            let mut step = self.reconnect.lost(self.now(), verdict);
            link = loop {
                match step {
                    Step::Stop(reason) => {
                        let reason = self.with_removal(reason);
                        if ends_membership(&reason) {
                            // Before anybody is told that the session is
                            // over: when they look, the files are gone.
                            self.membership_ended().await;
                        }
                        self.set_connection(ConnectionState::Disconnected(reason));
                        self.publish();
                        match self.idle(None).await {
                            Idle::Shutdown(done) => return done,
                            Idle::Reconnect | Idle::Due => {
                                step = self.reconnect.retry_now(self.now());
                            }
                        }
                    }
                    Step::Wait { until, attempt } => {
                        self.set_connection(ConnectionState::Reconnecting {
                            attempt,
                            retry_in: until.saturating_sub(self.now()),
                        });
                        self.publish();
                        if let Idle::Shutdown(done) = self.idle(Some(until)).await {
                            return done;
                        }
                        self.reconnect.attempt_started();
                        self.set_connection(ConnectionState::Reconnecting {
                            attempt,
                            retry_in: Duration::ZERO,
                        });
                        self.publish();
                        match self.attempt().await {
                            Attempt::Shutdown(done) => return done,
                            Attempt::Connected(session) => break *session,
                            Attempt::Failed(verdict) => {
                                step = self.reconnect.attempt_failed(self.now(), verdict);
                            }
                        }
                    }
                }
            };
            fresh_snapshot = true;
        }
    }

    // -----------------------------------------------------------------
    // Not connected
    // -----------------------------------------------------------------

    /// Waits while the session is not connected: until `until` on the
    /// reconnect clock, or without end for `None`.
    async fn idle(&mut self, until: Option<Duration>) -> Idle {
        // Evaluated for `None` too, where the branch is disabled.
        let due = after(self.origin, until.unwrap_or_default());
        loop {
            tokio::select! {
                () = stopped(&mut self.shutdown) => return Idle::Shutdown(None),
                () = sleep_until(due), if until.is_some() => return Idle::Due,
                command = self.commands.recv() => match command {
                    None => return Idle::Shutdown(None),
                    Some(command) => {
                        if let Some(end) = self.offline(command) {
                            return end;
                        }
                    }
                },
                Some(output) = self.transfers.workers.join_next(), if !self.transfers.workers.is_empty() => {
                    self.worker_ended(output);
                }
                // The start job of a share that the connection did not
                // outlive: what it started is stopped.
                Some(done) = self.video.jobs.join_next(), if !self.video.jobs.is_empty() => {
                    self.video_job_done(done);
                }
            }
            self.pump(None);
            self.publish();
            self.video_answer();
        }
    }

    /// A step of a transfer ended, or was aborted.
    fn worker_ended(
        &mut self,
        output: Result<super::transfers::WorkerOutput, tokio::task::JoinError>,
    ) {
        // An aborted step reports nothing: its transfer was removed.
        if let Ok(output) = output {
            self.transfer_output(output);
        }
    }

    /// Starts what the last input made possible: the next steps of the
    /// transfers, the messages whose uploads are complete, the next
    /// request for pictures. Without a connection only a file can be
    /// read; a message that waits for nothing but the connection fails.
    fn pump(&mut self, mut live: Option<&mut Live>) {
        self.transfers_pump(live.as_deref_mut());
        self.chat_pump(live.as_deref_mut());
        // What is kept on disk is read with or without a connection, with
        // the keys the session holds.
        self.pictures_look();
        self.inline_look();
        if let Some(live) = live {
            self.pictures_pump(live);
            // After the transfers: they take the file streams first.
            self.inline_pump(live);
            self.video_pump(live);
        }
    }

    /// One attempt to come back: connect with the session's key as the
    /// pin, sign in as the member the session is.
    async fn attempt(&mut self) -> Attempt {
        let shared = Arc::clone(&self.shared);
        let address = self.state.address.clone();
        let pin = self.state.server_key;
        let mut connecting = pin!(async move {
            let server = link::open_pinned(&shared, &address, pin).await?;
            link::sign_in(&shared, server, &Credentials::default()).await
        });
        loop {
            tokio::select! {
                () = stopped(&mut self.shutdown) => return Attempt::Shutdown(None),
                result = &mut connecting => return match result {
                    Ok(signed_in) => Attempt::Connected(Box::new(signed_in.session)),
                    Err(error) => {
                        // The verdict is logged, not the error: a refusal
                        // carries the server's name, which is the server's
                        // text.
                        let verdict = error.verdict();
                        tracing::debug!(session = self.id.get(), ?verdict, "a reconnect attempt failed");
                        Attempt::Failed(verdict)
                    }
                },
                command = self.commands.recv() => match command {
                    None => return Attempt::Shutdown(None),
                    Some(command) => match self.offline(command) {
                        Some(Idle::Shutdown(done)) => return Attempt::Shutdown(done),
                        // The attempt is under way already.
                        Some(Idle::Reconnect | Idle::Due) | None => {}
                    },
                },
                Some(output) = self.transfers.workers.join_next(), if !self.transfers.workers.is_empty() => {
                    self.worker_ended(output);
                }
                // The start job of a share that the connection did not
                // outlive: what it started is stopped.
                Some(done) = self.video.jobs.join_next(), if !self.video.jobs.is_empty() => {
                    self.video_job_done(done);
                }
            }
            self.pump(None);
            self.publish();
            self.video_answer();
        }
    }

    /// Answers a command while the session is not connected.
    fn offline(&mut self, command: Command) -> Option<Idle> {
        match command {
            Command::Request { reply, .. } | Command::Bulk { reply, .. } => {
                let _ = reply.send(Err(RequestError::NotConnected));
                None
            }
            // The chat goes on without a connection as far as it can: a
            // chat opens empty, a read marker moves and is sent later, a
            // message fails.
            Command::Chat(command) => {
                self.chat_command(None, command);
                None
            }
            Command::Transfer(command) => {
                self.transfer_command(command);
                None
            }
            // Nothing is shared or watched without a connection.
            Command::Video(command) => {
                self.video_command(None, command);
                None
            }
            Command::FetchPicture(hash) => {
                self.picture_wanted(hash);
                None
            }
            // Kept for the next connection.
            Command::FetchInline(wanted) => {
                self.inline_wanted(wanted);
                None
            }
            Command::OwnPicture { picture, reply } => {
                self.own_picture(None, picture, reply);
                None
            }
            Command::ServerPicture { picture, reply } => {
                self.server_picture(None, picture, reply);
                None
            }
            Command::VoiceFlags {
                muted,
                deafened,
                reply,
            } => {
                // The flags are the user's: they are kept for the rejoin.
                self.set_flags(muted, deafened);
                self.publish();
                let _ = reply.send(Ok(()));
                None
            }
            Command::YieldVoice => {
                // Nothing to tell a server that is not there: the session
                // simply does not come back to its room.
                self.set_voice_channel(None);
                self.publish();
                None
            }
            Command::Reconnect => Some(Idle::Reconnect),
            Command::Close { done } => Some(Idle::Shutdown(Some(done))),
        }
    }

    // -----------------------------------------------------------------
    // Connected
    // -----------------------------------------------------------------

    /// Serves one connection until it ends.
    async fn serve(&mut self, link: ClientSession, fresh_snapshot: bool) -> Ended {
        let ClientSession {
            connection,
            control_tx,
            mut control_rx,
            accepted,
            mut ready,
            ..
        } = link;
        // What a proof made for this connection names, until it ends.
        self.binding.set(connection.exporter().ok());
        let mut live = Live {
            connection,
            control: control_tx,
            wire: Wire::new(),
            broken: None,
        };
        self.reconnect.signed_in(self.now());

        if fresh_snapshot {
            // The key is taken out before the snapshot goes anywhere.
            // The first connection's was, before the task started.
            let key = CacheSecret::take(&mut ready);
            self.enter_cache(key);
            self.state.install(ready, &accepted);
            self.batch.push(Change::Reset);
            self.batch.push(Change::Connection);
            self.record_connected();
            self.rejoin(&mut live);
            // The open chats are brought up to date, and the read markers
            // the server did not confirm are sent again.
            self.chat_reconnected(&mut live);
        }
        if accepted.picture_wanted {
            // The server does not hold the picture the session signed in
            // with (docs/rust-rewrite/13 section 3.2).
            self.picture_requested();
        }
        self.publish();

        // The voice of this connection.
        let shared = Arc::clone(&self.shared);
        let audio = &shared.audio;
        let mut ticker = interval(SPEAKING_TICK);
        ticker.set_missed_tick_behavior(MissedTickBehavior::Delay);
        // How far the transfers are, sampled while bytes move.
        let mut progress = interval(TRANSFER_PROGRESS_INTERVAL);
        progress.set_missed_tick_behavior(MissedTickBehavior::Delay);
        // Turned off when reading a datagram fails: the connection is
        // gone, and the control stream says why.
        let mut datagrams = true;
        self.media_stale = true;
        self.sync_media(&mut live);
        // The video of this connection: its frame streams are accepted.
        let mut video_ticker = interval(VIDEO_TICK);
        video_ticker.set_missed_tick_behavior(MissedTickBehavior::Delay);
        // The connection as a diagnostics view shows it: read only while
        // one is on show.
        let mut link_ticker = interval(DIAGNOSTICS_INTERVAL);
        link_ticker.set_missed_tick_behavior(MissedTickBehavior::Delay);
        self.video_connected(&live.connection);
        self.video_sync(true);
        self.pump(Some(&mut live));
        if let Some(error) = live.broken.take() {
            let lost = write_failed(&live.connection, &FrameWriteError::Stream(error));
            return self.ended(Ended::Lost(lost), live);
        }
        self.publish();
        self.video_answer();

        let ended = loop {
            let deadline = live.wire.next_deadline();
            let chat_timer = self.chat.next_timer();
            let departure_due = self.departure.deadline().map(|due| after(self.origin, due));
            tokio::select! {
                () = stopped(&mut self.shutdown) => {
                    leave(&mut live, &mut control_rx).await;
                    break Ended::Shutdown(None);
                }
                frame = control_rx.next() => match frame {
                    Ok(Some(frame)) => {
                        if let Err(fault) = self.incoming(frame, &mut live) {
                            tracing::warn!(session = self.id.get(), ?fault, "the server sent events that cannot be applied");
                            live.connection.close(CloseCode::ProtocolViolation);
                            break Ended::Lost(Verdict::Stop(DisconnectReason::ServerFault));
                        }
                    }
                    // The server ended the control stream: it has said its
                    // last and is closing the connection, and the code it
                    // closes with says what this is (a stop of the server,
                    // which the session comes back from, or a removal,
                    // which it does not). The end of the stream alone says
                    // nothing, so the close is waited for. A server that
                    // ends the stream and keeps the connection is at fault.
                    // (The session did not ask to leave: the answer to a
                    // leave is read in `leave`, never here.)
                    Ok(None) => {
                        let closed =
                            tokio::time::timeout(CONTROL_END_GRACE, live.connection.closed());
                        break match closed.await {
                            Ok(lost) => Ended::Lost(verdict_of_loss(&lost)),
                            Err(_) => {
                                live.connection.close(CloseCode::ProtocolViolation);
                                Ended::Lost(Verdict::Stop(DisconnectReason::ServerFault))
                            }
                        };
                    }
                    Err(error) => break Ended::Lost(read_failed(&live.connection, &error)),
                },
                flushed = live.control.flush(), if live.control.pending_len() > 0 => {
                    if let Err(error) = flushed {
                        break Ended::Lost(write_failed(&live.connection, &error));
                    }
                }
                command = self.commands.recv() => match command {
                    None => {
                        leave(&mut live, &mut control_rx).await;
                        break Ended::Shutdown(None);
                    }
                    Some(Command::Close { done }) => {
                        leave(&mut live, &mut control_rx).await;
                        break Ended::Shutdown(Some(done));
                    }
                    // Connected already.
                    Some(Command::Reconnect) => {}
                    Some(Command::Request { body, reason, reply }) => {
                        self.send(&mut live, body, reason, Answer::Caller(reply));
                    }
                    Some(Command::Bulk { body, reply }) => {
                        self.bulk(&mut live, BulkJob { body, answer: BulkAnswer::Caller(reply) });
                    }
                    Some(Command::VoiceFlags { muted, deafened, reply }) => {
                        let voice = &self.state.voice;
                        let undo = FlagsUndo {
                            muted: muted.map(|wanted| (voice.muted, wanted)),
                            deafened: deafened.map(|wanted| (voice.deafened, wanted)),
                        };
                        // The user hears the effect at once: the voice
                        // follows the flags at the end of this round, and
                        // does not wait for the server.
                        self.set_flags(muted, deafened);
                        // In a voice channel, or on the way into one: the
                        // server is told. The join that is under way was
                        // queued before, so it is answered first.
                        if self.state.voice.channel_id.is_some() {
                            let flags = Body::SetVoiceState(v2::SetVoiceState {
                                self_muted: muted,
                                self_deafened: deafened,
                            });
                            self.send(&mut live, flags, String::new(), Answer::Flags { reply, undo });
                        } else {
                            // The state says so before the caller hears.
                            self.publish();
                            let _ = reply.send(Ok(()));
                        }
                    }
                    Some(Command::YieldVoice) => {
                        // The microphone went to a session on another
                        // server: this one leaves its room.
                        if self.state.voice.channel_id.is_some() {
                            self.yielding = true;
                            let leave = Body::LeaveVoice(v2::LeaveVoice {});
                            self.send(&mut live, leave, String::new(), Answer::Yield);
                        }
                    }
                    Some(Command::Chat(command)) => self.chat_command(Some(&mut live), command),
                    Some(Command::Transfer(command)) => self.transfer_command(command),
                    Some(Command::Video(command)) => self.video_command(Some(&mut live), command),
                    Some(Command::FetchPicture(hash)) => self.picture_wanted(hash),
                    Some(Command::FetchInline(wanted)) => self.inline_wanted(wanted),
                    Some(Command::OwnPicture { picture, reply }) => {
                        self.own_picture(Some(&mut live), picture, reply);
                    }
                    Some(Command::ServerPicture { picture, reply }) => {
                        self.server_picture(Some(&mut live), picture, reply);
                    }
                },
                // Evaluated without a deadline too, where the branch is
                // disabled.
                () = sleep_until(deadline.unwrap_or_else(Instant::now)), if deadline.is_some() => {
                    self.expire(&mut live.wire);
                }
                Some(joined) = live.wire.bulk.join_next(), if !live.wire.bulk.is_empty() => {
                    // A request of the session itself hands its result
                    // back; one that was aborted has none.
                    if let Ok(Some(done)) = joined {
                        self.bulk_done(done);
                    }
                    if let Some(job) = live.wire.queued.pop_front() {
                        self.bulk(&mut live, job);
                    }
                }
                datagram = live.connection.read_datagram(), if datagrams => match datagram {
                    Ok(datagram) => {
                        self.datagram(datagram.bytes(), audio);
                        // Whatever else has arrived, up to a bound: the
                        // other inputs get their turn.
                        for _ in 1..DATAGRAM_READ_BATCH {
                            match ready_datagram(&live.connection) {
                                Some(datagram) => self.datagram(datagram.bytes(), audio),
                                None => break,
                            }
                        }
                    }
                    Err(_) => datagrams = false,
                },
                // The audio worker has encoded packets. Only the session
                // that has the microphone waits for this.
                () = audio.packets_ready(), if self.media.drains() => {
                    self.media.pump(&live.connection, audio, self.state.server_session_id);
                }
                _ = ticker.tick(), if self.media.in_room() || self.media.speaking_pending() => {
                    self.media.tick();
                    // A local mute may have changed, which no input of
                    // this task says.
                    self.media_stale = true;
                    if let Some(sample) = self.media.diagnostics(Some(&live.connection), audio, false) {
                        self.report(sample);
                    }
                }
                // The microphone moved to this session or away from it.
                Ok(()) = self.engine.changed() => {
                    self.media_stale = true;
                }
                // A read marker is due, or a typing row ends.
                () = sleep_until(chat_timer.unwrap_or_else(Instant::now)), if chat_timer.is_some() => {
                    self.chat_timers(Some(&mut live));
                }
                // A leave or the end of a share's track waited long enough
                // for the server to say why: the round's sync tells it.
                () = sleep_until(departure_due.unwrap_or_else(Instant::now)), if departure_due.is_some() => {
                    self.video.stale = true;
                }
                // A step of a transfer ended.
                Some(output) = self.transfers.workers.join_next(), if !self.transfers.workers.is_empty() => {
                    self.worker_ended(output);
                }
                _ = progress.tick(), if self.transfers.moving() => {
                    self.transfer_progress();
                }
                // The start job of a share ended.
                Some(done) = self.video.jobs.join_next(), if !self.video.jobs.is_empty() => {
                    self.video_job_done(done);
                }
                // A step of a preview picture of a share ended.
                Some(done) = self.video.still_jobs.join_next(), if !self.video.still_jobs.is_empty() => {
                    self.video_still_done(done);
                }
                // The encoder of a share makes frames of a new format.
                () = self.video.wake.notified() => {
                    self.video_announce(&mut live);
                }
                // The sound of a share: packets its encoder handed over.
                // The task holds a sender itself, so the queue never ends.
                Some(packet) = self.video.sound_rx.recv() => {
                    self.video_sound_send(&live, packet);
                }
                _ = video_ticker.tick(), if self.video.active() => {
                    self.video_tick(&mut live);
                }
                // A probe found a hardware decoder, or one was withdrawn:
                // the room is told below.
                Ok(()) = self.offered.changed() => {}
                // A diagnostics view is on show: it reads the connection.
                _ = link_ticker.tick(), if *self.diagnostics_wanted.borrow() => {
                    self.sample_link(Some(&live.connection));
                }
                // One came on show, or the last one left: the tick above
                // follows, and the first sample does not wait for it.
                Ok(()) = self.diagnostics_wanted.changed() => {
                    if *self.diagnostics_wanted.borrow_and_update() {
                        link_ticker.reset();
                        self.sample_link(Some(&live.connection));
                    }
                }
            }
            self.sync_media(&mut live);
            self.video_sync(true);
            self.video_codecs(&mut live);
            self.pump(Some(&mut live));
            if let Some(error) = live.broken.take() {
                break Ended::Lost(write_failed(
                    &live.connection,
                    &FrameWriteError::Stream(error),
                ));
            }
            self.publish();
            self.video_answer();
        };
        self.ended(ended, live)
    }

    /// The connection is over: what belonged to it goes.
    fn ended(&mut self, ended: Ended, live: Live) -> Ended {
        // A session that signed in with a local token does not come back:
        // what another session would retry on is where this one stops.
        let ended = match ended {
            Ended::Lost(Verdict::Retry | Verdict::RetryAfterDelay) if self.signed_in_once => {
                Ended::Lost(Verdict::Stop(reason_of_loss(
                    live.connection.close_reason().as_ref(),
                )))
            }
            ended => ended,
        };
        // Dropping the wire drops every reply: the callers that wait get
        // `Disconnected`, and the bulk streams are abandoned. A rejoin
        // that was under way is tried again on the next connection.
        drop(live);
        // What the session itself had under way has no reply to drop:
        // messages that were on their way fail, pages are not coming,
        // transfers wait for the next connection.
        self.chat_disconnected();
        self.transfers_disconnected();
        self.pictures_disconnected();
        if core::mem::take(&mut self.yielding) {
            // The leave went down with the connection. The session does
            // not come back to a room it was on its way out of.
            self.set_voice_channel(None);
        }
        // Nothing is shared or watched without a connection.
        self.video_disconnected();
        // The rejoin tells the next connection's room the codecs anew.
        self.codecs_told = None;
        self.codecs_announcing = false;
        self.codecs_retry_at = None;
        // Nobody speaks in a room the session is not connected to, and
        // nothing is sent or played.
        let shared = Arc::clone(&self.shared);
        self.media.disconnected(&shared.audio);
        self.apply_spoken();
        if let Some(sample) = self.media.diagnostics(None, &shared.audio, true) {
            self.report(sample);
        }
        // A diagnostics view that is on show says that the connection is
        // gone; otherwise the next one finds out when it samples.
        if *self.diagnostics_wanted.borrow() {
            self.sample_link(None);
        }
        self.publish();
        self.video_answer();
        ended
    }

    /// Brings the voice in line with the mirror, the flags and the owner
    /// of the microphone, when any of them changed in this round, and
    /// asks for the microphone's track when the session is in a voice
    /// room without one.
    fn sync_media(&mut self, live: &mut Live) {
        if !self.media_stale && self.batch.is_empty() {
            return;
        }
        self.media_stale = false;
        let owner = self.engine.borrow().microphone == Some(self.id);
        let shared = Arc::clone(&self.shared);
        // The sound of the streams the session watches is routed with the
        // voices.
        let (generation, watched) = self.video.watched();
        let publish = self
            .media
            .sync(&self.state, &shared.audio, owner, true, generation, watched);
        // A stream was muted or unmuted: what its subscription carries
        // may change with it.
        let users = shared.audio.users_generation();
        if self.video.users_seen != users {
            self.video.users_seen = users;
            self.video.stale = true;
        }
        self.apply_spoken();
        if publish {
            self.media.publish_requested();
            let request = Body::PublishTrack(v2::PublishTrack {
                kind: TrackKind::Voice as i32,
                ..v2::PublishTrack::default()
            });
            self.send(live, request, String::new(), Answer::Publish);
        }
    }

    /// A datagram of the server: audio for the voice, a keyframe request
    /// for a share.
    fn datagram(&mut self, datagram: &[u8], audio: &crate::audio::service::AudioService) {
        if let Some(request) = self.media.received(datagram, audio) {
            self.video_keyframe_requested(request);
        }
    }

    /// Moves the speaking rows that changed into the state.
    fn apply_spoken(&mut self) {
        for (session_id, speaking) in self.media.take_spoken() {
            let changed = if speaking {
                !self.state.speaking.contains(&session_id)
            } else {
                self.state.speaking.contains(&session_id)
            };
            if !changed {
                continue;
            }
            let rows = Arc::make_mut(&mut self.state.speaking);
            if speaking {
                rows.insert(session_id);
            } else {
                rows.remove(&session_id);
            }
            self.batch.push(Change::Speaking {
                session_id,
                speaking,
            });
        }
    }

    /// Samples what a diagnostics view shows of the session beyond its
    /// voice and its video: the statistics of the connection, and what
    /// became of the audio of each track of the room. Called only while
    /// such a view is on show ([`crate::diagnostics`]).
    fn sample_link(&self, connection: Option<&Connection>) {
        let link = connection.map(|connection| LinkDiagnostics {
            remote: connection.remote_address(),
            stats: connection.stats(),
            datagrams_queued: self.media.datagrams_queued(),
            datagram_space: connection.datagram_send_buffer_space(),
        });
        let tracks = self.media.track_diagnostics();
        self.session_diagnostics.send_modify(|current| {
            *current = Arc::new(SessionDiagnostics {
                samples: current.samples.saturating_add(1),
                link,
                tracks,
            });
        });
    }

    /// Publishes a sample of the diagnostics, when it differs from the
    /// last one.
    fn report(&self, sample: VoiceDiagnostics) {
        self.diagnostics.send_if_modified(|current| {
            let changed = *current != sample;
            *current = sample;
            changed
        });
    }

    /// One frame of the server.
    fn incoming(&mut self, frame: ServerFrame, live: &mut Live) -> Result<(), EventFault> {
        match frame.kind {
            Some(Kind::Response(response)) => self.answered(response, &mut live.wire),
            Some(Kind::Event(event)) => {
                let before = self.own_channel();
                let first = self.batch.len();
                self.state.apply(event, &mut self.batch)?;
                self.after_event(first);
                // The session's own voice state says where the user is: a
                // moderator may have moved or disconnected them.
                let now = self.own_channel();
                if now != before {
                    self.set_voice_channel(now);
                }
            }
            // A kind of frame a later version added.
            None => {}
        }
        Ok(())
    }

    /// What an event means beyond the mirror: the chat events change the
    /// chats that are open, and a channel that is gone closes its chat.
    fn after_event(&mut self, first: usize) {
        let mut events = Vec::new();
        let mut gone = Vec::new();
        for change in self.batch.iter().skip(first) {
            match change {
                Change::Event(body) => events.push(Arc::clone(body)),
                Change::Channel(Row::Removed(channel_id)) => gone.push(*channel_id),
                _ => {}
            }
        }
        for channel_id in gone {
            self.chat_channel_gone(channel_id);
        }
        for body in events {
            self.chat_event(&body);
            self.video_event(&body);
        }
    }

    fn own_channel(&self) -> Option<u64> {
        self.state.own_voice_state().map(|own| own.channel_id)
    }

    /// The time since the origin of the task's clock: what the pure
    /// machines of the task are given as now.
    pub(super) fn since_origin(&self) -> Duration {
        Instant::now().saturating_duration_since(self.origin)
    }

    /// The response to a request.
    fn answered(&mut self, response: Response, wire: &mut Wire) {
        let Some(pending) = wire.pending.remove(&response.request_id) else {
            // The request gave up before, or there never was one. Harmless
            // either way.
            tracing::debug!(
                session = self.id.get(),
                "a response without a waiting request was ignored"
            );
            return;
        };
        let refused = response
            .status
            .as_ref()
            .filter(|status| status.code != StatusCode::Ok as i32)
            .map(|status| RequestError::from_status(status, pending.kind));
        if matches!(pending.effect, Effect::Joined { .. } | Effect::Left) {
            self.video.moving = false;
            // Its events came before the answer.
            self.departure.own_answered();
        }
        let result = match refused {
            Some(error) => Err(error),
            None => {
                self.apply_effect(pending.effect, &pending.answer);
                // A request of the chat a caller sent by itself: the
                // message it returns is the newest version of its row.
                if matches!(pending.answer, Answer::Caller(_)) {
                    self.chat_response(&response);
                }
                Ok(response)
            }
        };
        // What the answer changed is published before the caller hears of
        // it: a caller that reads the state next finds it there.
        self.publish();
        self.deliver(pending.answer, result);
    }

    /// Hands the outcome of a request to whoever waits for it.
    fn deliver(&mut self, answer: Answer, result: Result<Response, RequestError>) {
        match answer {
            // A caller that stopped waiting is not an error.
            Answer::Caller(reply) => {
                let _ = reply.send(result);
            }
            Answer::Flags { reply, undo } => {
                let result = result.map(|_| ());
                if result.as_ref().is_err_and(undoes_flags) {
                    self.undo_flags(undo);
                    // The state says so before the caller hears.
                    self.publish();
                }
                let _ = reply.send(result);
            }
            Answer::Rejoin(channel_id) => {
                let result = result.map(|_| ());
                if result.is_err() {
                    self.set_voice_channel(None);
                }
                self.batch.push(Change::Rejoin { channel_id, result });
            }
            Answer::Publish => {
                // A refusal leaves the session listening: a member
                // without `Speak` is in the room all the same.
                let track = match result {
                    Ok(Response {
                        payload: Some(Payload::PublishTrack(published)),
                        ..
                    }) => published.track.map(|track| track.id),
                    Ok(_) | Err(_) => None,
                };
                self.media.published(track);
                self.media_stale = true;
            }
            // Left, or not: either way the microphone is elsewhere and
            // this session neither sends nor plays.
            Answer::Yield => self.yielding = false,
            Answer::Announce => {
                self.codecs_announcing = false;
                // Refused (the rate limit, most likely): tried again a
                // little later, from the round's check.
                if result.is_err() {
                    self.codecs_retry_at = Some(after(Instant::now(), CODEC_ANNOUNCE_RETRY));
                }
            }
            Answer::ChatSend { channel_id, key } => self.chat_sent(channel_id, key, result),
            Answer::ChatAck { channel_id } => self.chat_acked(channel_id, &result),
            Answer::UploadBegin { id, attempt } => self.upload_announced(id, attempt, result),
            Answer::Profile { picture, reply } => self.profile_answered(picture, reply, result),
            Answer::ServerPicture { picture, reply } => {
                self.server_picture_answered(picture, reply, result);
            }
            Answer::VideoPublish { kind, generation } => {
                self.video_published(kind, generation, result);
            }
            Answer::VideoAnnounce {
                kind,
                generation,
                format,
            } => self.video_announced(kind, generation, format, result),
            Answer::VideoSound { kind, attempt } => {
                self.video_sound_published(kind, attempt, result);
            }
            Answer::Music { attempt } => self.music_published(attempt, result),
            Answer::VideoSubscribe { track_id } => self.video_subscribed(track_id, result),
            Answer::VideoGiveBack { again, attempt } => {
                self.video_gave_back(again, attempt, &result);
            }
            Answer::Quiet => {}
        }
    }

    /// Puts the flags back that a refused request had changed. A flag
    /// that was changed again meanwhile is left alone.
    fn undo_flags(&mut self, undo: FlagsUndo) {
        let voice = &self.state.voice;
        let restore = |current: bool, change: Option<(bool, bool)>| match change {
            Some((before, wanted)) if current == wanted => Some(before),
            _ => None,
        };
        let muted = restore(voice.muted, undo.muted);
        let deafened = restore(voice.deafened, undo.deafened);
        self.set_flags(muted, deafened);
    }

    /// What a request the server carried out means for the voice intent.
    fn apply_effect(&mut self, effect: Effect, answer: &Answer) {
        match effect {
            Effect::None => {}
            Effect::Joined {
                channel_id,
                muted,
                deafened,
                codecs,
            } => {
                self.codecs_told = Some(codec_set(&codecs));
                // What the session itself adjusted (a rejoin) keeps what
                // the caller gave.
                if !matches!(answer, Answer::Rejoin(_)) {
                    self.decode_codecs = codecs;
                }
                self.set_flags(Some(muted), Some(deafened));
                self.set_voice_channel(Some(channel_id));
            }
            Effect::Announced { codecs } => self.codecs_told = Some(codec_set(&codecs)),
            Effect::Left => self.set_voice_channel(None),
            Effect::Flags { muted, deafened } => self.set_flags(muted, deafened),
            Effect::Chat(effect) => self.chat_effect(effect),
        }
    }

    /// Queues a request. Nothing here waits for the network.
    ///
    /// When the control stream failed, the request is answered with
    /// `Disconnected` and the connection is marked as broken: the session
    /// loop ends it after this round.
    pub(super) fn send(&mut self, live: &mut Live, body: Body, reason: String, answer: Answer) {
        if live.wire.pending.len() >= MAX_IN_FLIGHT_REQUESTS
            || live.control.pending_len() >= MAX_REQUEST_OUTBOX_BYTES
        {
            self.deliver(answer, Err(RequestError::Busy));
            return;
        }
        let kind = RequestKind::of(&body);
        let effect = Effect::of(&body, &answer);
        if matches!(effect, Effect::Joined { .. } | Effect::Left) {
            // The session is on its way to another room, or out of its
            // room: what it shares there ends with that.
            self.video.moving = true;
            self.departure
                .own_request(if matches!(answer, Answer::Yield) {
                    LeaveCause::OtherParty
                } else {
                    LeaveCause::User
                });
        }
        let request_id = live.wire.allocate();
        let frame = ClientFrame {
            request_id,
            reason,
            body: Some(body),
        };
        match push(&mut live.control, &frame) {
            Ok(()) => {
                let deadline = after(Instant::now(), self.shared.config.request_timeout);
                live.wire.deadlines.push_back((deadline, request_id));
                live.wire.pending.insert(
                    request_id,
                    Pending {
                        answer,
                        effect,
                        kind,
                    },
                );
            }
            // Longer than a frame may be: nothing was queued.
            Err(FrameWriteError::Frame(_)) => {
                self.deliver(answer, Err(RequestError::TooLarge));
            }
            Err(FrameWriteError::Stream(error)) => {
                self.deliver(answer, Err(RequestError::Disconnected));
                live.broken.get_or_insert(error);
            }
        }
    }

    /// Gives up on the requests whose time is over. An answer that still
    /// comes is ignored.
    fn expire(&mut self, wire: &mut Wire) {
        let now = Instant::now();
        while let Some((deadline, request_id)) = wire.deadlines.front().copied() {
            if deadline > now {
                break;
            }
            wire.deadlines.pop_front();
            if let Some(pending) = wire.pending.remove(&request_id) {
                if matches!(pending.effect, Effect::Joined { .. } | Effect::Left) {
                    self.departure.own_answered();
                }
                self.deliver(pending.answer, Err(RequestError::TimedOut));
            }
        }
    }

    /// Starts a bulk request, or queues it while every stream is taken.
    pub(super) fn bulk(&mut self, live: &mut Live, job: BulkJob) {
        if live.wire.bulk.len() >= MAX_BULK_STREAMS {
            if live.wire.queued.len() >= MAX_QUEUED_BULK_REQUESTS {
                self.bulk_answer(job.answer, Err(RequestError::Busy));
            } else {
                live.wire.queued.push_back(job);
            }
            return;
        }
        let frame = ClientFrame {
            // The stream tells the answers apart; the id is echoed.
            request_id: live.wire.allocate(),
            reason: String::new(),
            body: Some(job.body),
        };
        let connection = live.connection.clone();
        let limit = self.shared.config.bulk_timeout;
        let answer = job.answer;
        live.wire.bulk.spawn(async move {
            let result = timeout(limit, bulk_exchange(&connection, &frame))
                .await
                .unwrap_or(Err(RequestError::TimedOut));
            match answer {
                BulkAnswer::Caller(reply) => {
                    // A caller that stopped waiting is not an error.
                    let _ = reply.send(result);
                    None
                }
                answer => Some(BulkDone { answer, result }),
            }
        });
    }

    /// Hands the result of a bulk request to whoever waits for it.
    fn bulk_answer(&mut self, answer: BulkAnswer, result: Result<Response, RequestError>) {
        match answer {
            BulkAnswer::Caller(reply) => {
                let _ = reply.send(result);
            }
            BulkAnswer::History { channel_id } => self.chat_page(channel_id, result),
            BulkAnswer::Pictures { request } => self.pictures_fetched(&request, result),
            BulkAnswer::StreamPreview { track_id } => self.video_preview_fetched(track_id, result),
        }
    }

    /// A bulk request of the session itself ended.
    fn bulk_done(&mut self, done: BulkDone) {
        self.bulk_answer(done.answer, done.result);
    }

    /// After a reconnect: joins the voice channel the user was in, with
    /// the mute and deafen flags as the user left them.
    fn rejoin(&mut self, live: &mut Live) {
        let Some(channel_id) = self.state.voice.channel_id else {
            return;
        };
        if !self.state.is_voice_channel(channel_id) {
            // The channel is gone, or the member may no longer view it.
            self.set_voice_channel(None);
            self.batch.push(Change::Rejoin {
                channel_id,
                result: Err(RequestError::NotFound {
                    message: String::new(),
                }),
            });
            return;
        }
        let join = Body::JoinVoice(v2::JoinVoice {
            channel_id,
            decode_codecs: self.video_decode_codecs(),
            self_muted: self.state.voice.muted,
            self_deafened: self.state.voice.deafened,
        });
        self.send(live, join, String::new(), Answer::Rejoin(channel_id));
    }

    // -----------------------------------------------------------------
    // State
    // -----------------------------------------------------------------

    fn set_connection(&mut self, connection: ConnectionState) {
        if self.state.connection != connection {
            self.state.connection = connection;
            self.batch.push(Change::Connection);
        }
    }

    fn set_flags(&mut self, muted: Option<bool>, deafened: Option<bool>) {
        let voice = &mut self.state.voice;
        let before = (voice.muted, voice.deafened);
        voice.muted = muted.unwrap_or(voice.muted);
        voice.deafened = deafened.unwrap_or(voice.deafened);
        if before != (voice.muted, voice.deafened) {
            self.batch.push(Change::Voice);
        }
    }

    /// The voice channel the user is in, and the one a reconnect joins
    /// again. The client database remembers it too.
    fn set_voice_channel(&mut self, channel_id: Option<u64>) {
        // The user is in one voice room at a time: the session that is in
        // it has the microphone. Said every time, also for the room the
        // session is in already: joining it again takes the microphone
        // back from a hold.
        match channel_id {
            // A join that was answered while the session is on its way
            // out takes nothing: the leave behind it undoes it.
            Some(_) if self.yielding => {}
            Some(_) => self.shared.voice_joined(self.id),
            None => self.shared.voice_left(self.id),
        }
        if self.state.voice.channel_id == channel_id {
            return;
        }
        self.state.voice.channel_id = channel_id;
        self.batch.push(Change::Voice);
        if let Some(party) = self.state.party {
            self.record(move |store, _| store.set_last_voice_room(party, channel_id));
        }
    }

    /// A removal the server announced gives the reason of the close that
    /// follows it.
    fn with_removal(&mut self, reason: DisconnectReason) -> DisconnectReason {
        match (&reason, self.state.removal.take()) {
            (DisconnectReason::Closed(CloseCode::Kicked | CloseCode::Banned), Some(removal)) => {
                DisconnectReason::Removed(removal)
            }
            _ => reason,
        }
    }

    /// Publishes what changed since the last call: one snapshot, one
    /// batch. Never waits: a subscriber that is behind loses the oldest
    /// batches.
    pub(super) fn publish(&mut self) {
        let counted = self.chat.diagnostics;
        self.chat_diagnostics.send_if_modified(|current| {
            let changed = *current != counted;
            *current = counted;
            changed
        });
        if self.batch.is_empty() {
            return;
        }
        self.state.revision += 1;
        self.snapshot.send_replace(Arc::new(self.state.clone()));
        self.shared.update_summary(self.id, |summary| {
            summary.connection = self.state.connection.clone();
            summary.party = self.state.party;
            if summary.name != self.state.server_name() {
                self.state.server_name().clone_into(&mut summary.name);
            }
        });
        // An error means nobody is subscribed.
        let _ = self.changes.send(ChangeBatch {
            revision: self.state.revision,
            changes: self.batch.drain(..).collect(),
        });
    }

    /// Records a successful reconnect.
    fn record_connected(&self) {
        if let Some(party) = self.state.party {
            self.record(move |store, now| store.record_connected(party, now));
        }
    }

    /// Writes to the client database in the background, with the wall
    /// clock's time. A failure is logged: nothing the session does depends
    /// on these records.
    fn record(
        &self,
        write: impl FnOnce(&mut Store, Timestamp) -> Result<(), StoreError> + Send + 'static,
    ) {
        let shared = Arc::clone(&self.shared);
        let session = self.id.get();
        self.shared.runtime.spawn(async move {
            let written = shared
                .with_store(move |store, platform| write(store, platform.now()))
                .await;
            if let Some(Err(error)) = written {
                tracing::warn!(session, %error, "a record of the session was not written");
            }
        });
    }
}

/// Why a session that does not come back is disconnected, when its
/// connection ended in a way another session would retry on: the close
/// code of the server (`SERVER_SHUTDOWN`, `RATE_LIMITED`, ...) where it
/// sent one. A connection that ended without a word (it timed out, the
/// server lost its state) has no reason of its own among
/// [`DisconnectReason`], because every other session comes back from it;
/// it is reported as [`DisconnectReason::Internal`], "the connection
/// failed".
fn reason_of_loss(lost: Option<&ConnectionLost>) -> DisconnectReason {
    match lost {
        Some(ConnectionLost::ClosedByPeer(code)) => DisconnectReason::Closed(*code),
        Some(ConnectionLost::ClosedByPeerUnknown(code)) => DisconnectReason::UnknownClose(*code),
        Some(ConnectionLost::ClosedLocally) => DisconnectReason::Local,
        Some(ConnectionLost::VersionMismatch) => DisconnectReason::Incompatible,
        Some(
            ConnectionLost::TimedOut | ConnectionLost::Reset | ConnectionLost::Transport { .. },
        )
        | None => DisconnectReason::Internal,
    }
}

/// What a failed read of the control stream means.
fn read_failed(connection: &Connection, error: &FrameReadError) -> Verdict {
    match error {
        FrameReadError::Stream(StreamError::Connection(lost)) => verdict_of_loss(lost),
        // A frame too long or one that does not decode: the transport has
        // closed the connection with `PROTOCOL_VIOLATION`.
        FrameReadError::Frame(_) | FrameReadError::Truncated => {
            Verdict::Stop(DisconnectReason::ServerFault)
        }
        // The server reset the control stream and kept the connection.
        FrameReadError::Stream(_) => {
            connection.close(CloseCode::ProtocolViolation);
            Verdict::Stop(DisconnectReason::ServerFault)
        }
    }
}

/// What a failed write on the control stream means.
fn write_failed(connection: &Connection, error: &FrameWriteError) -> Verdict {
    match error {
        FrameWriteError::Stream(StreamError::Connection(lost)) => verdict_of_loss(lost),
        // The server asked this end to stop sending on the control
        // stream.
        FrameWriteError::Stream(_) => {
            connection.close(CloseCode::ProtocolViolation);
            Verdict::Stop(DisconnectReason::ServerFault)
        }
        // Flushing encodes nothing.
        FrameWriteError::Frame(_) => Verdict::Stop(DisconnectReason::Internal),
    }
}

/// Runs one bulk request on a stream of its own
/// (`docs/rust-rewrite/03-protocol-v2.md` section 7): one framed request,
/// the frames of the result, the end of the stream.
async fn bulk_exchange(
    connection: &Connection,
    request: &ClientFrame,
) -> Result<Response, RequestError> {
    // The collector holds the server to the number of entries the request
    // allows.
    let mut collector = BulkCollector::new(request).map_err(|_| RequestError::BadRequest)?;
    let kind = request
        .body
        .as_ref()
        .map(RequestKind::of)
        .ok_or(RequestError::BadRequest)?;

    let (send, recv) =
        connection
            .open_stream(StreamType::Bulk)
            .await
            .map_err(|error| match error {
                OpenStreamError::Stream(error) => stream_failed(&error),
                OpenStreamError::NotAllowed(_) => RequestError::BadRequest,
            })?;
    let mut writer = FrameWriter::<ClientFrame>::new(send, FrameCodec::BULK);
    writer.send(request).await.map_err(|error| match error {
        FrameWriteError::Frame(_) => RequestError::TooLarge,
        FrameWriteError::Stream(error) => stream_failed(&error),
    })?;
    writer
        .stream_mut()
        .finish()
        .map_err(|error| stream_failed(&error))?;

    let mut reader = FrameReader::<Response>::new(recv, FrameCodec::BULK);
    loop {
        match reader.next().await {
            // A frame that does not belong to the result: dropping the
            // reader stops the stream with `CANCELLED`.
            Ok(Some(frame)) => collector
                .push(frame)
                .map_err(|_| RequestError::MalformedResponse)?,
            Ok(None) => break,
            Err(FrameReadError::Stream(error)) => return Err(stream_failed(&error)),
            // The transport has closed the connection for the violation.
            Err(FrameReadError::Frame(_) | FrameReadError::Truncated) => {
                return Err(RequestError::MalformedResponse);
            }
        }
    }
    let response = collector
        .finish()
        .map_err(|_| RequestError::MalformedResponse)?;
    match &response.status {
        Some(status) if status.code != StatusCode::Ok as i32 => {
            Err(RequestError::from_status(status, kind))
        }
        _ => Ok(response),
    }
}

/// What a failed bulk stream means for its request.
fn stream_failed(error: &StreamError) -> RequestError {
    match error {
        StreamError::Reset(code) | StreamError::Stopped(code) => {
            RequestError::Aborted { code: Some(*code) }
        }
        StreamError::ResetUnknown(_) | StreamError::StoppedUnknown(_) => {
            RequestError::Aborted { code: None }
        }
        StreamError::TooLarge { .. } => RequestError::MalformedResponse,
        StreamError::Closed | StreamError::Connection(_) => RequestError::Disconnected,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_session_that_does_not_come_back_says_what_ended_its_connection() {
        // A close code of the server, whatever a client does after it.
        for code in [
            CloseCode::ServerShutdown,
            CloseCode::RateLimited,
            CloseCode::SlowConsumer,
            CloseCode::AuthTimeout,
        ] {
            assert_eq!(
                reason_of_loss(Some(&ConnectionLost::ClosedByPeer(code))),
                DisconnectReason::Closed(code)
            );
        }
        assert_eq!(
            reason_of_loss(Some(&ConnectionLost::ClosedByPeerUnknown(99))),
            DisconnectReason::UnknownClose(99)
        );
        // A connection that ended without a word has no reason of its own.
        for silent in [
            Some(ConnectionLost::TimedOut),
            Some(ConnectionLost::Reset),
            Some(ConnectionLost::Transport {
                code: 1,
                reason: String::new(),
                by_peer: true,
            }),
            None,
        ] {
            assert_eq!(reason_of_loss(silent.as_ref()), DisconnectReason::Internal);
        }
    }
}
