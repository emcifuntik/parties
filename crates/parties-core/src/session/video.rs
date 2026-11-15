//! The video of one session: its shares, the streams it watches, and what
//! moves their frames (`docs/rust-rewrite/03-protocol-v2.md` sections 5.4
//! and 6.3, `docs/rust-rewrite/08-client-design.md` section 2).
//!
//! The session task owns everything here and is its single writer; the
//! decisions are the pure parts of [`crate::video`]. Frames do not pass
//! through the task:
//!
//! ```text
//! out: send pipeline ─ [VIDEO_EGRESS_QUEUE] ─▶ egress task ─▶ one stream per frame, at most MAX_FRAMES_IN_FLIGHT
//! in:  ingress task ◀─ one stream per frame, at most MAX_INCOMING_FRAMES ─ route by track ─▶ receive pipeline
//! ```
//!
//! # Sending
//!
//! A share is announced before it is sent. `PublishTrack` gives the track
//! with no codec and no size; the first frame the encoder makes says both
//! in its header, and the session sends `UpdateTrack` with them. Until the
//! server has confirmed that, the frames are not sent: the server never
//! sees a frame it was not told the format of, and a size the member's
//! roles do not allow is refused before a picture of it leaves. The same
//! holds whenever the encoder changes its codec or size. A frame that is
//! not sent is reported to its pipeline as failed, which makes the next
//! one a keyframe.
//!
//! Every frame is one unidirectional stream. Its
//! [`FrameCompletion`](parties_video::FrameCompletion) is resolved exactly
//! once: delivered when the peer acknowledged the whole stream, failed
//! otherwise (the stream was refused or reset, the connection ended, the
//! acknowledgement did not come within
//! [`VIDEO_SEND_TIMEOUT`], the frame was shed before a stream was opened).
//! The type makes "once" hold: resolving consumes it, and dropping it
//! unresolved is a failure.
//!
//! # Receiving
//!
//! The header of a frame stream names its track. A track the user watches
//! has a receive pipeline; anything else is turned away after the header,
//! which is all it cost: a stream of the room the user does not watch
//! (what was on its way when a subscription ended, or a server that
//! forwards what nobody asked for), and a track no stream of the room has.
//! The bytes of frames that are not whole yet are counted against
//! [`VIDEO_INGRESS_BYTES`]; a frame beyond it is turned away. Nothing a
//! server sends on this plane closes the connection: every such frame is
//! dropped and counted ([`VideoCounters`]), as the voice pass decided for
//! datagrams.
//!
//! # Keyframe requests
//!
//! Both directions keep the discipline of the pipelines. A request of the
//! server for a share goes to its send pipeline, which forces at most one
//! keyframe a second. A request of a receive pipeline, already paced with
//! its backoff, leaves as a datagram, at most as many of a session as the
//! protocol allows (4 a second): one over that is not sent, and the
//! pipeline asks again.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use parties_encdec::CodecSet;
use parties_media::{ConnectionStatsSample, TokenBucket, VIDEO_ADAPT_MIN_BITRATE};
use parties_perm::LimitKind;
use parties_proto::bytes::{Bytes, BytesMut};
use parties_proto::codes::StreamResetCode;
use parties_proto::ids::TrackId;
use parties_proto::limits::RATE_KEYFRAME_REQUEST;
use parties_proto::media::{KeyframeRequest, VideoFrameHeader};
use parties_proto::v2::{self, Response, TrackKind, client_frame::Body, event, response::Payload};
use parties_transport::{Connection, IncomingStreamError, IncomingVideoFrame, StreamError};
use parties_video::clock::now_us;
use parties_video::send::CAMERA_MIN_BITRATE_BPS;
use parties_video::stream_audio::{StreamAudioCapture, StreamAudioScope};
use parties_video::{
    FrameTransport, KeyframeRequestSink, OutgoingFrame, ReceiveConfig, ReceiveInput,
    ReceivePipeline, SendConfig, SendPipeline, StartError,
};
use tokio::sync::{Notify, OwnedSemaphorePermit, Semaphore, mpsc, oneshot};
use tokio::task::{AbortHandle, JoinError, JoinSet};
use tokio::time::{Instant, timeout};

use super::task::{Answer, Live, SessionTask};
use crate::error::RequestError;
use crate::limits::{
    ANNOUNCE_RETRY, GIVE_BACK_RETRY_MAX, GIVE_BACK_RETRY_MIN, MAX_COUNTED_VIEWERS,
    MAX_FRAMES_IN_FLIGHT, MAX_GIVE_BACK_ATTEMPTS, MAX_INCOMING_FRAMES, MAX_QUEUED_VIDEO_REQUESTS,
    MAX_STREAM_ROWS, MAX_WATCHED_STREAMS, VIDEO_DIAGNOSTICS_INTERVAL, VIDEO_EGRESS_QUEUE,
    VIDEO_FRAME_TIMEOUT, VIDEO_HEADER_TIMEOUT, VIDEO_INGRESS_BYTES, VIDEO_SEND_TIMEOUT,
};
use crate::state::{Change, Row, Table};
use crate::video::preview::PreviewTee;
use crate::video::share::{
    Phase, Published, ShareMachine, Started, Stopped, apply_limits, codec_of_wire, encode_box,
    preferred_codec, room_codecs,
};
use crate::video::watch::{Added, RouteTable, Routed, WatchRefusal, WatchSet, Watching};
use crate::video::{
    AppliedSettings, PreviewSlot, SentStream, Share, ShareEnd, ShareKind, SharePhase,
    ShareSettings, ShareSource, VideoCounters, VideoDiagnostics, VideoError, VideoFrames,
    VideoHost, VideoStream, WatchState, WatchedStream,
};

/// Where the answer to a video command goes.
pub(crate) type VideoReply = oneshot::Sender<Result<(), VideoError>>;

/// What a caller asks of a session's video.
pub(crate) enum VideoCommand {
    /// Share a source into the room.
    Share {
        source: ShareSource,
        settings: ShareSettings,
        reply: VideoReply,
    },
    /// Change the settings of a share.
    Update {
        kind: ShareKind,
        settings: ShareSettings,
        reply: VideoReply,
    },
    /// Stop a share.
    Stop { kind: ShareKind, reply: VideoReply },
    /// Watch a stream of the room.
    Watch { track_id: u32, reply: VideoReply },
    /// Stop watching a stream.
    Unwatch { track_id: u32, reply: VideoReply },
}

/// Takes a lock that only guards plain data. A panic while it was held
/// left that data whole, so the lock is taken regardless.
fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The counters of a session's video, written by the tasks and threads
/// that move its frames.
#[derive(Debug, Default)]
struct Counters {
    frames_delivered: AtomicU64,
    frames_failed: AtomicU64,
    frames_refused: AtomicU64,
    frames_shed: AtomicU64,
    frames_unannounced: AtomicU64,
    frames_received: AtomicU64,
    frames_aborted: AtomicU64,
    frames_unsubscribed: AtomicU64,
    frames_unknown: AtomicU64,
    frames_malformed: AtomicU64,
    frames_too_large: AtomicU64,
    frames_over_budget: AtomicU64,
    keyframe_requests_received: AtomicU64,
    keyframe_requests_unknown: AtomicU64,
    keyframe_requests_sent: AtomicU64,
    keyframe_requests_limited: AtomicU64,
}

fn bump(counter: &AtomicU64) {
    counter.fetch_add(1, Ordering::Relaxed);
}

impl Counters {
    fn snapshot(&self) -> VideoCounters {
        let read = |counter: &AtomicU64| counter.load(Ordering::Relaxed);
        VideoCounters {
            frames_delivered: read(&self.frames_delivered),
            frames_failed: read(&self.frames_failed),
            frames_refused: read(&self.frames_refused),
            frames_shed: read(&self.frames_shed),
            frames_unannounced: read(&self.frames_unannounced),
            frames_received: read(&self.frames_received),
            frames_aborted: read(&self.frames_aborted),
            frames_unsubscribed: read(&self.frames_unsubscribed),
            frames_unknown: read(&self.frames_unknown),
            frames_malformed: read(&self.frames_malformed),
            frames_too_large: read(&self.frames_too_large),
            frames_over_budget: read(&self.frames_over_budget),
            keyframe_requests_received: read(&self.keyframe_requests_received),
            keyframe_requests_unknown: read(&self.keyframe_requests_unknown),
            keyframe_requests_sent: read(&self.keyframe_requests_sent),
            keyframe_requests_limited: read(&self.keyframe_requests_limited),
        }
    }
}

// ---------------------------------------------------------------------
// Sending
// ---------------------------------------------------------------------

/// The codec and the size of a frame as one number, for an atomic: 0 is
/// "none", and every format a header can carry differs from it.
fn format_key(header: &VideoFrameHeader) -> u64 {
    1 << 48
        | u64::from(header.codec.0) << 32
        | u64::from(header.width) << 16
        | u64::from(header.height)
}

/// The codec, the width and the height of a [`format_key`].
const fn format_of(key: u64) -> (i32, u32, u32) {
    (
        ((key >> 32) & 0xFF) as i32,
        ((key >> 16) & 0xFFFF) as u32,
        (key & 0xFFFF) as u32,
    )
}

/// What a share's frames are announced as. Shared by the session task and
/// the encode thread of the share's pipeline.
#[derive(Debug)]
struct Announcement {
    /// The format the server confirmed: frames of it are sent.
    confirmed: AtomicU64,
    /// The format of the last frame the encoder made that is not
    /// confirmed.
    seen: AtomicU64,
    /// Wakes the session task when `seen` changes.
    wake: Arc<Notify>,
}

/// Where a send pipeline puts its frames: a bounded queue to the egress
/// task of its share. Called on the encode thread; never waits.
struct Egress {
    frames: mpsc::Sender<OutgoingFrame>,
    announcement: Arc<Announcement>,
    counters: Arc<Counters>,
}

impl FrameTransport for Egress {
    fn send_frame(&mut self, frame: OutgoingFrame) {
        let key = format_key(&frame.header);
        if self.announcement.confirmed.load(Ordering::Acquire) != key {
            // Not announced yet: the session is told, and the frame is not
            // sent. The failure makes the next frame a keyframe.
            if self.announcement.seen.swap(key, Ordering::AcqRel) != key {
                self.announcement.wake.notify_one();
            }
            bump(&self.counters.frames_unannounced);
            frame.completion.failed();
            return;
        }
        if let Err(refused) = self.frames.try_send(frame) {
            // The connection does not keep up, or the share is over.
            bump(&self.counters.frames_shed);
            let (mpsc::error::TrySendError::Full(frame) | mpsc::error::TrySendError::Closed(frame)) =
                refused;
            frame.completion.failed();
        }
    }
}

/// Sends the frames of one share, each on a stream of its own, until the
/// pipeline is gone. Frames under way then are abandoned: their streams
/// are reset, and nobody waits for their fate any more.
async fn egress(
    connection: Connection,
    mut frames: mpsc::Receiver<OutgoingFrame>,
    counters: Arc<Counters>,
) {
    let mut flights = JoinSet::new();
    loop {
        tokio::select! {
            frame = frames.recv() => {
                let Some(frame) = frame else { break };
                if flights.len() >= MAX_FRAMES_IN_FLIGHT {
                    bump(&counters.frames_shed);
                    frame.completion.failed();
                    continue;
                }
                flights.spawn(send_frame(connection.clone(), frame, Arc::clone(&counters)));
            }
            Some(_) = flights.join_next(), if !flights.is_empty() => {}
        }
    }
}

/// Sends one frame and reports its fate, once.
async fn send_frame(connection: Connection, frame: OutgoingFrame, counters: Arc<Counters>) {
    let OutgoingFrame {
        header,
        prefix,
        payload,
        completion,
        ..
    } = frame;
    let sent = timeout(VIDEO_SEND_TIMEOUT, async {
        let mut writer = connection
            .forward_video_frame(prefix, header.is_keyframe())
            .await?;
        writer.write(payload).await?;
        writer.finish()?;
        writer.acknowledged().await
    })
    .await;
    if matches!(sent, Ok(Ok(()))) {
        bump(&counters.frames_delivered);
        completion.delivered();
    } else {
        // Dropping the writer resets the stream.
        bump(&counters.frames_failed);
        if matches!(
            sent,
            Ok(Err(StreamError::Stopped(StreamResetCode::LimitExceeded)))
        ) {
            // The server holds the share to a limit of the user's roles
            // and this frame was over it. Counted apart: it is not the
            // network's doing.
            bump(&counters.frames_refused);
        }
        completion.failed();
    }
}

// ---------------------------------------------------------------------
// Receiving
// ---------------------------------------------------------------------

/// What the session task and the ingress task of a connection share.
#[derive(Debug, Default)]
struct Ingress {
    routes: Mutex<RouteTable<ReceiveInput>>,
}

/// Accepts the frame streams of a connection until it ends, at most
/// [`MAX_INCOMING_FRAMES`] at once: the server cannot open more, because
/// the client grants it that many streams.
async fn ingress(connection: Connection, shared: Arc<Ingress>, counters: Arc<Counters>) {
    let budget = Arc::new(Semaphore::new(VIDEO_INGRESS_BYTES));
    let mut frames = JoinSet::new();
    loop {
        tokio::select! {
            incoming = connection.accept_video_frame(), if frames.len() < MAX_INCOMING_FRAMES => {
                let Ok(incoming) = incoming else { break };
                frames.spawn(receive_frame(
                    incoming,
                    Arc::clone(&shared),
                    Arc::clone(&counters),
                    Arc::clone(&budget),
                ));
            }
            Some(_) = frames.join_next(), if !frames.is_empty() => {}
        }
    }
}

/// Why a frame did not arrive whole.
enum Broken {
    TooLarge,
    OverBudget,
    Aborted,
}

/// Reads one frame stream and hands the frame to the pipeline of its
/// track. Nothing in the stream is trusted.
async fn receive_frame(
    incoming: IncomingVideoFrame,
    shared: Arc<Ingress>,
    counters: Arc<Counters>,
    budget: Arc<Semaphore>,
) {
    // A stream that is dropped is stopped: the sender is told.
    let mut reader = match timeout(VIDEO_HEADER_TIMEOUT, incoming.read_header()).await {
        Ok(Ok(reader)) => reader,
        // The server took the frame back before it said what it is: it
        // gave up on a viewer that fell behind. The pipeline of its track
        // sees the gap in the sequence of the frames that follow.
        Ok(Err(IncomingStreamError::Stream(_))) => {
            bump(&counters.frames_aborted);
            return;
        }
        Ok(Err(_)) | Err(_) => {
            bump(&counters.frames_malformed);
            return;
        }
    };
    let header = *reader.header();
    let routed = lock(&shared.routes).route(header.track.0);
    let input = match routed {
        Routed::Deliver(input) => input,
        Routed::Unsubscribed => {
            bump(&counters.frames_unsubscribed);
            reader.reject(StreamResetCode::Cancelled);
            return;
        }
        Routed::Unknown => {
            bump(&counters.frames_unknown);
            reader.reject(StreamResetCode::NotAllowed);
            return;
        }
    };
    input.on_frame_started(&header.frame);
    let read = async {
        // A frame of one chunk, the common case, is not copied.
        let mut first: Option<Bytes> = None;
        let mut rest = BytesMut::new();
        let mut held: Option<OwnedSemaphorePermit> = None;
        loop {
            match reader.read_chunk().await {
                Ok(Some(chunk)) => {
                    let permit = u32::try_from(chunk.len())
                        .ok()
                        .and_then(|len| Arc::clone(&budget).try_acquire_many_owned(len).ok());
                    let Some(permit) = permit else {
                        reader.reject(StreamResetCode::FrameDropped);
                        return Err(Broken::OverBudget);
                    };
                    match held.as_mut() {
                        Some(held) => held.merge(permit),
                        None => held = Some(permit),
                    }
                    match &first {
                        None => first = Some(chunk),
                        Some(first) => {
                            if rest.is_empty() {
                                rest.extend_from_slice(first);
                            }
                            rest.extend_from_slice(&chunk);
                        }
                    }
                }
                Ok(None) => {
                    let payload = if rest.is_empty() {
                        first.unwrap_or_default()
                    } else {
                        rest.freeze()
                    };
                    return Ok((payload, held));
                }
                // The transport stopped the stream with `TOO_LARGE`.
                Err(StreamError::TooLarge { .. }) => return Err(Broken::TooLarge),
                Err(_) => return Err(Broken::Aborted),
            }
        }
    };
    match timeout(VIDEO_FRAME_TIMEOUT, read).await {
        Ok(Ok((payload, held))) => {
            bump(&counters.frames_received);
            input.on_frame(&header.frame, payload);
            // The pipeline has the frame, with its own bounds.
            drop(held);
        }
        Ok(Err(broken)) => {
            bump(match broken {
                Broken::TooLarge => &counters.frames_too_large,
                Broken::OverBudget => &counters.frames_over_budget,
                Broken::Aborted => &counters.frames_aborted,
            });
            input.on_frame_aborted(Some(header.frame.frame_seq));
        }
        // Too slow: the reader went with the read, which stops the stream.
        Err(_) => {
            bump(&counters.frames_aborted);
            input.on_frame_aborted(Some(header.frame.frame_seq));
        }
    }
}

/// Where a receive pipeline puts its keyframe requests: the session's
/// connection, through the session's budget. Called on the pipeline's
/// router thread; never waits.
struct KeyframeSink {
    connection: Connection,
    budget: Arc<Mutex<TokenBucket>>,
    counters: Arc<Counters>,
}

impl KeyframeRequestSink for KeyframeSink {
    fn send_keyframe_request(&mut self, request: KeyframeRequest) {
        let allowed = lock(&self.budget).try_take(now_us());
        if allowed && self.connection.send_keyframe_request(request).is_ok() {
            bump(&self.counters.keyframe_requests_sent);
        } else {
            bump(&self.counters.keyframe_requests_limited);
        }
    }
}

// ---------------------------------------------------------------------
// What the session task holds
// ---------------------------------------------------------------------

/// Aborts a task when dropped.
struct AbortOnDrop(AbortHandle);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// What belongs to one connection.
struct Link {
    connection: Connection,
    /// The keyframe requests of the session: 4 a second
    /// (`docs/rust-rewrite/03-protocol-v2.md` section 9).
    keyframe_budget: Arc<Mutex<TokenBucket>>,
    _ingress: AbortOnDrop,
}

/// A share that runs: what the start job made.
pub(crate) struct Running {
    pipeline: SendPipeline,
    preview: Arc<PreviewSlot>,
    audio: Option<Box<dyn StreamAudioCapture>>,
}

/// How a start job ended.
pub(crate) struct JobDone {
    kind: ShareKind,
    generation: u64,
    result: Result<Running, VideoError>,
}

/// What a send pipeline was last told, so that it is told only what
/// changed: a new size or a new codec makes a new encoder.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Told {
    applied: AppliedSettings,
    scale: parties_video::sizing::Scale,
    preferred: parties_encdec::Codec,
    allowed: CodecSet,
}

/// One share of the session: its state machine, and what runs for it.
struct ShareSlot {
    machine: ShareMachine,
    /// What is shared, with what settings, while a share is under way.
    wanted: Option<(ShareSource, ShareSettings)>,
    applied: AppliedSettings,
    /// The caller that waits for the share to go live.
    reply: Option<VideoReply>,
    running: Option<Running>,
    /// What the frames are announced as, from the start job on.
    announcement: Option<Arc<Announcement>>,
    /// The format `UpdateTrack` was last sent for.
    asked: u64,
    /// When a format whose announcement did not get through is announced
    /// again.
    retry_at: Option<Instant>,
    /// Whether the mirror has listed the track: one that is listed and
    /// then is not was ended by the server.
    listed: bool,
    told: Option<Told>,
}

/// An answer to a caller, held until the state it is about is published.
type Answered = (VideoReply, Result<(), VideoError>);

impl ShareSlot {
    const fn new() -> Self {
        Self {
            machine: ShareMachine::new(),
            wanted: None,
            applied: AppliedSettings {
                fps: 0,
                bitrate_bps: 0,
                max_height: 0,
            },
            reply: None,
            running: None,
            announcement: None,
            asked: 0,
            retry_at: None,
            listed: false,
            told: None,
        }
    }
}

/// What of the mirror the video was last brought in line with: the rows
/// are built again when any of it changes.
struct Seen {
    connected: bool,
    session: u64,
    limits: parties_perm::RoleLimits,
    tracks: Table<u32, v2::Track>,
    voice_states: Table<u64, v2::VoiceState>,
    channels: Table<u64, v2::Channel>,
}

/// A stream the session watches.
struct Watch {
    pipeline: ReceivePipeline,
    /// The caller that waits for the subscription.
    reply: Option<VideoReply>,
}

/// The video of one session. See the module documentation.
pub(crate) struct SessionVideo {
    slots: [ShareSlot; 2],
    watches: WatchSet,
    /// The receive pipelines by track: one per entry of `watches`.
    pipelines: BTreeMap<u32, Watch>,
    ingress: Arc<Ingress>,
    counters: Arc<Counters>,
    /// The start jobs under way: at most one per share that is starting,
    /// and those of shares that ended meanwhile.
    pub(super) jobs: JoinSet<JobDone>,
    /// Told when a share's encoder makes frames of a format that is not
    /// announced.
    pub(super) wake: Arc<Notify>,
    link: Option<Link>,
    /// The voice room the shares and subscriptions belong to.
    channel: Option<u64>,
    seen: Option<Seen>,
    /// The sessions that watch each of the user's shares, by track: at
    /// most [`MAX_COUNTED_VIEWERS`] each.
    viewers: BTreeMap<u32, BTreeSet<u64>>,
    /// Requests nobody waits for, sent at the end of the round, with how
    /// often each was sent before: at most [`MAX_QUEUED_VIDEO_REQUESTS`].
    requests: Vec<(Body, u8)>,
    /// Those of them the server said to send later, with when: at most
    /// [`MAX_QUEUED_VIDEO_REQUESTS`].
    retries: Vec<(Instant, Body, u8)>,
    /// The session asked to join or to leave a voice room and the server
    /// has not answered: a track of a share that ends now ended with its
    /// room.
    pub(super) moving: bool,
    /// Something the rows depend on changed since they were last built.
    pub(super) stale: bool,
    /// The answers of this round: a caller hears once the state says what
    /// its answer is about. At most one per command and per share.
    answers: Vec<Answered>,
    sampled_at: Instant,
}

impl SessionVideo {
    pub(crate) fn new() -> Self {
        Self {
            slots: [ShareSlot::new(), ShareSlot::new()],
            watches: WatchSet::new(MAX_WATCHED_STREAMS),
            pipelines: BTreeMap::new(),
            ingress: Arc::default(),
            counters: Arc::default(),
            jobs: JoinSet::new(),
            wake: Arc::new(Notify::new()),
            link: None,
            channel: None,
            seen: None,
            viewers: BTreeMap::new(),
            requests: Vec::new(),
            retries: Vec::new(),
            moving: false,
            stale: true,
            answers: Vec::new(),
            sampled_at: Instant::now(),
        }
    }

    /// Whether the session shares or watches anything: its pipelines are
    /// fed the connection's statistics and its diagnostics are sampled.
    pub(super) fn active(&self) -> bool {
        !self.pipelines.is_empty()
            || !self.retries.is_empty()
            || self.slots.iter().any(|slot| slot.machine.is_active())
    }

    /// Answers the caller that waits for a share, if one does, at the end
    /// of the round.
    fn answer_share(&mut self, kind: ShareKind, result: Result<(), VideoError>) {
        if let Some(reply) = self.slots[kind.index()].reply.take() {
            self.answers.push((reply, result));
        }
    }

    /// Answers the caller that waits for a subscription, if one does, at
    /// the end of the round.
    fn answer_watch(&mut self, track_id: u32, result: Result<(), VideoError>) {
        if let Some(reply) = self
            .pipelines
            .get_mut(&track_id)
            .and_then(|watch| watch.reply.take())
        {
            self.answers.push((reply, result));
        }
    }

    /// Queues a request nobody waits for.
    fn tell(&mut self, body: Body) {
        // Beyond the bound the request is not sent. The server ends a
        // session's tracks and subscriptions with its room anyway.
        if self.requests.len() < MAX_QUEUED_VIDEO_REQUESTS {
            self.requests.push((body, 0));
        }
    }
}

/// The kind of track a share is published as.
const fn track_kind(kind: ShareKind) -> TrackKind {
    match kind {
        ShareKind::Screen => TrackKind::Screen,
        ShareKind::Camera => TrackKind::Camera,
    }
}

/// The kind of share a track is, if it is video.
fn share_kind(kind: i32) -> Option<ShareKind> {
    match TrackKind::try_from(kind) {
        Ok(TrackKind::Screen) => Some(ShareKind::Screen),
        Ok(TrackKind::Camera) => Some(ShareKind::Camera),
        _ => None,
    }
}

/// The sound that goes with a source.
const fn audio_scope(source: &ShareSource) -> Option<StreamAudioScope> {
    match source {
        ShareSource::Screen { .. } => Some(StreamAudioScope::System),
        ShareSource::Window { process_id, .. } => Some(StreamAudioScope::ProcessTree {
            process_id: *process_id,
        }),
        ShareSource::Synthetic(pattern) => match pattern.kind {
            ShareKind::Screen => Some(StreamAudioScope::System),
            ShareKind::Camera => None,
        },
        ShareSource::Camera { .. } => None,
    }
}

/// What a start job needs.
struct StartJob {
    host: Arc<VideoHost>,
    source: ShareSource,
    settings: ShareSettings,
    config: SendConfig,
    egress: Egress,
}

impl StartJob {
    /// Opens the source and starts the pipeline. Runs on the blocking
    /// pool: a capture may take seconds to open.
    fn run(self) -> Result<Running, VideoError> {
        let opened = self.host.sources.open(&self.source)?;
        let (source, preview) = PreviewTee::new(opened.source);
        let config = SendConfig {
            device: opened.device,
            ..self.config
        };
        let pipeline = SendPipeline::start(
            config,
            Box::new(source),
            self.host.codecs.clone(),
            Box::new(self.egress),
        )
        .map_err(|error| match error {
            StartError::Source(error) => VideoError::Source(error),
            StartError::Thread(error) => VideoError::Pipeline(error.to_string()),
        })?;
        // A share goes on without its sound when that cannot be captured.
        let audio = match (&self.host.stream_audio, audio_scope(&self.source)) {
            (Some(provider), Some(scope)) if self.settings.audio => provider.start(scope).ok(),
            _ => None,
        };
        Ok(Running {
            pipeline,
            preview,
            audio,
        })
    }
}

impl SessionTask {
    // -----------------------------------------------------------------
    // The connection
    // -----------------------------------------------------------------

    /// A connection is there: its frame streams are accepted from now on.
    pub(super) fn video_connected(&mut self, connection: &Connection) {
        let ingress = self.shared.runtime.spawn(ingress(
            connection.clone(),
            Arc::clone(&self.video.ingress),
            Arc::clone(&self.video.counters),
        ));
        self.video.link = Some(Link {
            connection: connection.clone(),
            keyframe_budget: Arc::new(Mutex::new(TokenBucket::from_rate_limit(
                RATE_KEYFRAME_REQUEST,
            ))),
            _ingress: AbortOnDrop(ingress.abort_handle()),
        });
        self.video.stale = true;
    }

    /// The connection is gone, and every share and subscription with it.
    /// A reconnect brings neither back.
    pub(super) fn video_disconnected(&mut self) {
        self.video_end_all(&ShareEnd::Disconnected);
        self.video.link = None;
        self.video.channel = None;
        self.video.requests.clear();
        self.video.retries.clear();
        self.video.moving = false;
        self.video_rows(None);
        self.video_report(true);
    }

    /// The session is over for good.
    pub(super) fn video_shutdown(&mut self) {
        self.video_disconnected();
        // Jobs that still run hand their pipelines to nobody: each is
        // dropped where its job ends.
        self.video.jobs.detach_all();
        self.shared.video.forget_session(self.id);
        self.publish();
        self.video_answer();
    }

    // -----------------------------------------------------------------
    // Commands
    // -----------------------------------------------------------------

    /// Carries out a command of a caller. Without a connection nothing
    /// can be shared or watched.
    pub(super) fn video_command(&mut self, live: Option<&mut Live>, command: VideoCommand) {
        self.video.stale = true;
        let Some(live) = live else {
            let (VideoCommand::Share { reply, .. }
            | VideoCommand::Update { reply, .. }
            | VideoCommand::Stop { reply, .. }
            | VideoCommand::Watch { reply, .. }
            | VideoCommand::Unwatch { reply, .. }) = command;
            self.video
                .answers
                .push((reply, Err(VideoError::NotConnected)));
            return;
        };
        // The room the command is about is the one the mirror says now.
        self.video_sync(true);
        match command {
            VideoCommand::Share {
                source,
                settings,
                reply,
            } => self.video_share(live, source, settings, reply),
            VideoCommand::Update {
                kind,
                settings,
                reply,
            } => {
                let updated = self.video_update(kind, settings);
                self.video.answers.push((reply, updated));
            }
            VideoCommand::Stop { kind, reply } => {
                let stopped = self.video_stop(kind);
                self.video.answers.push((reply, stopped));
            }
            VideoCommand::Watch { track_id, reply } => self.video_watch(live, track_id, reply),
            VideoCommand::Unwatch { track_id, reply } => {
                let unwatched = self.video_unwatch(track_id);
                self.video.answers.push((reply, unwatched));
            }
        }
        self.video.stale = true;
    }

    /// The limits the server applies to the member in the room.
    fn video_limits(&self, channel: u64) -> parties_perm::RoleLimits {
        self.state.limits_in(channel)
    }

    fn video_share(
        &mut self,
        live: &mut Live,
        source: ShareSource,
        settings: ShareSettings,
        reply: VideoReply,
    ) {
        let kind = source.kind();
        let begun = (|| {
            let channel = self.video.channel.ok_or(VideoError::NotInRoom)?;
            let applied =
                apply_limits(&settings, &self.video_limits(channel)).map_err(VideoError::Limit)?;
            let slot = &mut self.video.slots[kind.index()];
            let generation = slot.machine.begin().map_err(|_| VideoError::Busy)?;
            Ok((applied, generation))
        })();
        let (applied, generation) = match begun {
            Ok(begun) => begun,
            Err(error) => {
                self.video.answers.push((reply, Err(error)));
                return;
            }
        };
        let slot = &mut self.video.slots[kind.index()];
        slot.wanted = Some((source, settings));
        slot.applied = applied;
        slot.reply = Some(reply);
        slot.listed = false;
        // No codec and no size yet: the encoder does not exist. The
        // announcement follows with its first frame.
        let publish = Body::PublishTrack(v2::PublishTrack {
            kind: track_kind(kind) as i32,
            ..v2::PublishTrack::default()
        });
        self.send(
            live,
            publish,
            String::new(),
            Answer::VideoPublish { kind, generation },
        );
    }

    fn video_update(&mut self, kind: ShareKind, settings: ShareSettings) -> Result<(), VideoError> {
        let channel = self.video.channel.ok_or(VideoError::NotSharing)?;
        let limits = self.video_limits(channel);
        let slot = &mut self.video.slots[kind.index()];
        if !slot.machine.is_active() {
            return Err(VideoError::NotSharing);
        }
        let applied = apply_limits(&settings, &limits).map_err(VideoError::Limit)?;
        if let Some((_, current)) = &mut slot.wanted {
            // Whether the sound goes with the share was decided when it
            // started.
            *current = ShareSettings {
                audio: current.audio,
                ..settings
            };
        }
        slot.applied = applied;
        self.video_tell_pipeline(kind);
        Ok(())
    }

    fn video_stop(&mut self, kind: ShareKind) -> Result<(), VideoError> {
        let slot = &mut self.video.slots[kind.index()];
        let track = slot.machine.track();
        match slot.machine.stop() {
            Stopped::Nothing => Err(VideoError::NotSharing),
            Stopped::Withdrawing => {
                self.video_end_slot(kind, None, None);
                Ok(())
            }
            Stopped::Unpublish { track: published } => {
                self.video.tell(Body::UnpublishTrack(v2::UnpublishTrack {
                    track_id: published,
                }));
                self.video_end_slot(kind, track, None);
                Ok(())
            }
        }
    }

    fn video_watch(&mut self, live: &mut Live, track_id: u32, reply: VideoReply) {
        let started = (|| {
            let stream = self
                .state
                .streams
                .get(track_id)
                .ok_or(VideoError::NoSuchStream)?;
            if stream.own {
                return Err(VideoError::OwnStream);
            }
            let link = self.video.link.as_ref().ok_or(VideoError::NotConnected)?;
            match self.video.watches.add(track_id) {
                Err(WatchRefusal::Full) => return Err(VideoError::TooManyWatched),
                Ok(Added::Already(_)) => return Ok(false),
                Ok(Added::New) => {}
            }
            let sink = KeyframeSink {
                connection: link.connection.clone(),
                budget: Arc::clone(&link.keyframe_budget),
                counters: Arc::clone(&self.video.counters),
            };
            let host = self.shared.video.host();
            // Two threads; neither a device nor a decoder yet.
            let pipeline = ReceivePipeline::start(
                ReceiveConfig::new(TrackId(track_id)),
                host.codecs.clone(),
                Box::new(sink),
            )
            .map_err(|error| {
                self.video.watches.remove(track_id);
                VideoError::Pipeline(error.to_string())
            })?;
            // The route is there before the server is asked: its first
            // frame may come before its answer.
            lock(&self.video.ingress.routes).watch(track_id, pipeline.input());
            self.shared.video.set_frames(
                self.id,
                track_id,
                VideoFrames::received_from(pipeline.latest()),
            );
            self.video.pipelines.insert(
                track_id,
                Watch {
                    pipeline,
                    reply: None,
                },
            );
            Ok(true)
        })();
        match started {
            Err(error) => self.video.answers.push((reply, Err(error))),
            // Watched already, or on its way: nothing more to do.
            Ok(false) => self.video.answers.push((reply, Ok(()))),
            Ok(true) => {
                if let Some(watch) = self.video.pipelines.get_mut(&track_id) {
                    watch.reply = Some(reply);
                }
                let subscribe = Body::Subscribe(v2::Subscribe { track_id });
                self.send(
                    live,
                    subscribe,
                    String::new(),
                    Answer::VideoSubscribe { track_id },
                );
            }
        }
    }

    fn video_unwatch(&mut self, track_id: u32) -> Result<(), VideoError> {
        if !self.video.watches.remove(track_id) {
            return Err(VideoError::NoSuchStream);
        }
        self.video_drop_watch(track_id);
        self.video
            .tell(Body::Unsubscribe(v2::Unsubscribe { track_id }));
        Ok(())
    }

    // -----------------------------------------------------------------
    // Answers of the server
    // -----------------------------------------------------------------

    /// The server answered the `PublishTrack` of a share.
    pub(super) fn video_published(
        &mut self,
        kind: ShareKind,
        generation: u64,
        result: Result<Response, RequestError>,
    ) {
        self.video.stale = true;
        let track = match &result {
            Ok(Response {
                payload: Some(Payload::PublishTrack(published)),
                ..
            }) => published.track.as_ref().map(|track| track.id),
            Ok(_) | Err(_) => None,
        };
        let slot = &mut self.video.slots[kind.index()];
        match slot.machine.published(generation, track) {
            Published::Start { track } => self.video_start(kind, generation, track),
            Published::Refused => {
                let error = match result {
                    Err(error) => VideoError::Request(error),
                    // An answer without the track it is about.
                    Ok(_) => VideoError::Request(RequestError::MalformedResponse),
                };
                self.video.answer_share(kind, Err(error));
                self.video_end_slot(kind, None, None);
            }
            Published::Withdrawn(track) => {
                if let Some(track_id) = track {
                    self.video
                        .tell(Body::UnpublishTrack(v2::UnpublishTrack { track_id }));
                }
            }
        }
    }

    /// Starts the source and the pipeline of a share, on the blocking
    /// pool.
    fn video_start(&mut self, kind: ShareKind, generation: u64, track: u32) {
        let allowed = self.video_room_codecs();
        let slot = &mut self.video.slots[kind.index()];
        let (Some(link), Some((source, settings))) = (&self.video.link, slot.wanted.clone()) else {
            // An answer arrives on the connection it was asked on, and a
            // share under way has its settings: this does not happen.
            if slot.machine.started(generation, false) != Started::Stale {
                self.video.answer_share(kind, Err(VideoError::NotConnected));
                self.video_end_slot(kind, Some(track), None);
            }
            return;
        };
        let announcement = Arc::new(Announcement {
            confirmed: AtomicU64::new(0),
            seen: AtomicU64::new(0),
            wake: Arc::clone(&self.video.wake),
        });
        let (frames, queued) = mpsc::channel(VIDEO_EGRESS_QUEUE);
        self.shared.runtime.spawn(egress(
            link.connection.clone(),
            queued,
            Arc::clone(&self.video.counters),
        ));
        let preferred = preferred_codec(settings.codec, allowed);
        let applied = slot.applied;
        slot.announcement = Some(Arc::clone(&announcement));
        slot.asked = 0;
        slot.retry_at = None;
        slot.told = Some(Told {
            applied,
            scale: settings.scale,
            preferred,
            allowed,
        });
        let job = StartJob {
            host: self.shared.video.host(),
            config: SendConfig {
                fps: applied.fps,
                target_bitrate_bps: applied.bitrate_bps,
                min_bitrate_bps: match kind {
                    ShareKind::Screen => VIDEO_ADAPT_MIN_BITRATE,
                    ShareKind::Camera => CAMERA_MIN_BITRATE_BPS,
                },
                preferred_codec: preferred,
                allowed_codecs: allowed,
                scale: settings.scale,
                max_size: Some(encode_box(&applied)),
                ..SendConfig::new(TrackId(track))
            },
            source,
            settings,
            egress: Egress {
                frames,
                announcement,
                counters: Arc::clone(&self.video.counters),
            },
        };
        self.video.jobs.spawn_blocking_on(
            move || JobDone {
                kind,
                generation,
                result: job.run(),
            },
            &self.shared.runtime,
        );
    }

    /// A start job ended.
    pub(super) fn video_job_done(&mut self, done: Result<JobDone, JoinError>) {
        self.video.stale = true;
        let Ok(done) = done else {
            // The job panicked, which the pipelines do not do. A share
            // that waits for a job then waits for nothing: it failed.
            for kind in ShareKind::ALL {
                let slot = &mut self.video.slots[kind.index()];
                if let Phase::Starting { track } = slot.machine.phase()
                    && self.video.jobs.is_empty()
                {
                    let generation = slot.machine.generation();
                    slot.machine.started(generation, false);
                    self.video.answer_share(
                        kind,
                        Err(VideoError::Pipeline("the start job failed".into())),
                    );
                    self.video
                        .tell(Body::UnpublishTrack(v2::UnpublishTrack { track_id: track }));
                    self.video_end_slot(kind, Some(track), None);
                }
            }
            return;
        };
        let JobDone {
            kind,
            generation,
            result,
        } = done;
        let slot = &mut self.video.slots[kind.index()];
        match (slot.machine.started(generation, result.is_ok()), result) {
            (Started::Live { track }, Ok(running)) => {
                self.shared.video.set_frames(
                    self.id,
                    track,
                    VideoFrames::preview_of(Arc::clone(&running.preview)),
                );
                slot.running = Some(running);
                self.video.answer_share(kind, Ok(()));
                // What changed while the source opened.
                self.video_tell_pipeline(kind);
            }
            (Started::Failed { track }, Err(error)) => {
                self.video.answer_share(kind, Err(error));
                self.video
                    .tell(Body::UnpublishTrack(v2::UnpublishTrack { track_id: track }));
                self.video_end_slot(kind, Some(track), None);
            }
            // The share ended while the source opened: what the job
            // started is nobody's.
            (_, Ok(running)) => self.video_retire(running),
            (_, Err(_)) => {}
        }
    }

    /// The server answered the `Subscribe` of a stream.
    pub(super) fn video_subscribed(
        &mut self,
        track_id: u32,
        result: Result<Response, RequestError>,
    ) {
        self.video.stale = true;
        match result {
            Ok(_) => {
                self.video.watches.confirm(track_id);
                self.video.answer_watch(track_id, Ok(()));
            }
            Err(error) => {
                // Unless the user took the subscription back meanwhile.
                if self.video.watches.get(track_id) == Some(Watching::Subscribing) {
                    self.video
                        .answer_watch(track_id, Err(VideoError::Request(error)));
                    self.video.watches.remove(track_id);
                    self.video_drop_watch(track_id);
                }
            }
        }
    }

    /// The server answered the `UpdateTrack` that announces a format.
    pub(super) fn video_announced(
        &mut self,
        kind: ShareKind,
        generation: u64,
        format: u64,
        result: Result<Response, RequestError>,
    ) {
        let slot = &mut self.video.slots[kind.index()];
        if slot.machine.generation() != generation || slot.asked != format {
            return;
        }
        match result {
            Ok(_) => {
                if let Some(announcement) = &slot.announcement {
                    announcement.confirmed.store(format, Ordering::Release);
                }
            }
            // The size is over what the member's roles allow, and the
            // pipeline could not bring it under: a picture on the GPU is
            // not scaled yet.
            Err(RequestError::LimitExceeded { .. }) => {
                self.video_end_share(kind, ShareEnd::Limit(LimitKind::MaxVideoHeight));
            }
            // The announcement did not get through: it is made again.
            Err(RequestError::RateLimited { .. } | RequestError::TimedOut | RequestError::Busy) => {
                slot.retry_at = Some(Instant::now() + ANNOUNCE_RETRY)
            }
            // Refused for good: the frames of this format never leave. The
            // share stays until the user stops it or the encoder changes.
            Err(_) => {}
        }
    }

    /// Announces the formats the encoders settled on.
    pub(super) fn video_announce(&mut self, live: &mut Live) {
        for kind in ShareKind::ALL {
            let slot = &mut self.video.slots[kind.index()];
            let (Some(track_id), Some(announcement)) = (slot.machine.track(), &slot.announcement)
            else {
                continue;
            };
            let seen = announcement.seen.load(Ordering::Acquire);
            if seen == 0
                || seen == slot.asked
                || seen == announcement.confirmed.load(Ordering::Acquire)
            {
                continue;
            }
            slot.asked = seen;
            slot.retry_at = None;
            let (codec, width, height) = format_of(seen);
            let generation = slot.machine.generation();
            let update = Body::UpdateTrack(v2::UpdateTrack {
                track_id,
                codec,
                width,
                height,
            });
            self.send(
                live,
                update,
                String::new(),
                Answer::VideoAnnounce {
                    kind,
                    generation,
                    format: seen,
                },
            );
        }
    }

    /// The server asks a share for a keyframe.
    pub(super) fn video_keyframe_requested(&mut self, request: KeyframeRequest) {
        let share = self.video.slots.iter().find_map(|slot| {
            (slot.machine.track() == Some(request.track.0))
                .then_some(slot.running.as_ref())
                .flatten()
        });
        match share {
            Some(running) => {
                bump(&self.video.counters.keyframe_requests_received);
                // The pipeline forces at most one keyframe a second.
                let _ = running.pipeline.request_keyframe();
            }
            None => bump(&self.video.counters.keyframe_requests_unknown),
        }
    }

    /// An event the mirror keeps no state for: who watches the user's
    /// shares.
    pub(super) fn video_event(&mut self, body: &event::Body) {
        let event::Body::SubscriberChanged(changed) = body else {
            return;
        };
        let own = self
            .video
            .slots
            .iter()
            .any(|slot| slot.machine.track() == Some(changed.track_id));
        if !own {
            return;
        }
        let viewers = self.video.viewers.entry(changed.track_id).or_default();
        if !changed.subscribed {
            viewers.remove(&changed.session_id);
        } else if viewers.len() < MAX_COUNTED_VIEWERS {
            viewers.insert(changed.session_id);
        }
        self.video.stale = true;
    }

    // -----------------------------------------------------------------
    // Ending things
    // -----------------------------------------------------------------

    /// Drops something that joins threads when dropped, away from the
    /// session's task.
    fn video_retire<T: Send + 'static>(&self, retired: T) {
        self.shared.runtime.spawn_blocking(move || drop(retired));
    }

    /// What runs for a share stops and its slot is free. The machine has
    /// moved on already; `track` is the track the share had.
    fn video_end_slot(&mut self, kind: ShareKind, track: Option<u32>, reason: Option<ShareEnd>) {
        self.video.answer_share(kind, Err(VideoError::Stopped));
        let slot = &mut self.video.slots[kind.index()];
        slot.wanted = None;
        slot.announcement = None;
        slot.asked = 0;
        slot.retry_at = None;
        slot.listed = false;
        slot.told = None;
        if let Some(mut running) = slot.running.take() {
            if let Some(audio) = &mut running.audio {
                audio.stop();
            }
            self.video_retire(running);
        }
        if let Some(track) = track {
            self.shared.video.clear_frames(self.id, track);
            self.video.viewers.remove(&track);
        }
        if let Some(reason) = reason {
            self.batch.push(Change::ShareEnded { kind, reason });
        }
        self.video.stale = true;
    }

    /// Ends a share that the user did not stop, and gives its track back.
    fn video_end_share(&mut self, kind: ShareKind, reason: ShareEnd) {
        let slot = &mut self.video.slots[kind.index()];
        let track = slot.machine.track();
        match slot.machine.stop() {
            Stopped::Nothing => return,
            Stopped::Withdrawing => {}
            Stopped::Unpublish { track: track_id } => {
                self.video
                    .tell(Body::UnpublishTrack(v2::UnpublishTrack { track_id }));
            }
        }
        self.video_end_slot(kind, track, Some(reason));
    }

    /// What runs for a watched stream stops. The set has let it go
    /// already.
    fn video_drop_watch(&mut self, track_id: u32) {
        lock(&self.video.ingress.routes).unwatch(track_id);
        self.shared.video.clear_frames(self.id, track_id);
        self.video.answer_watch(track_id, Err(VideoError::Stopped));
        if let Some(watch) = self.video.pipelines.remove(&track_id) {
            self.video_retire(watch.pipeline);
        }
        self.video.stale = true;
    }

    /// The room or the connection is gone: every share and every
    /// subscription ends. The server ended its side of them already.
    fn video_end_all(&mut self, reason: &ShareEnd) {
        for kind in ShareKind::ALL {
            let slot = &mut self.video.slots[kind.index()];
            let track = slot.machine.track();
            let announced = slot.machine.reset().then(|| reason.clone());
            self.video_end_slot(kind, track, announced);
        }
        for track_id in self.video.watches.clear() {
            self.video_drop_watch(track_id);
        }
        lock(&self.video.ingress.routes).clear();
        self.video.viewers.clear();
    }

    // -----------------------------------------------------------------
    // Following the mirror
    // -----------------------------------------------------------------

    /// The codecs every other member of the room can decode.
    fn video_room_codecs(&self) -> CodecSet {
        match self.video.channel {
            Some(channel) => room_codecs(
                self.state.voice_states.values().map(|state| &**state),
                channel,
                self.state.server_session_id,
            ),
            None => CodecSet::ALL,
        }
    }

    /// Tells the pipeline of a share what changed of its settings.
    fn video_tell_pipeline(&mut self, kind: ShareKind) {
        let allowed = self.video_room_codecs();
        let slot = &mut self.video.slots[kind.index()];
        let Some((_, settings)) = &slot.wanted else {
            return;
        };
        let now = Told {
            applied: slot.applied,
            scale: settings.scale,
            preferred: preferred_codec(settings.codec, allowed),
            allowed,
        };
        // While the source opens the pipeline has no handle yet: it is
        // told when it has.
        let (Some(running), Some(told)) = (&slot.running, slot.told) else {
            return;
        };
        let pipeline = &running.pipeline;
        if now.applied.bitrate_bps != told.applied.bitrate_bps {
            pipeline.set_target_bitrate(now.applied.bitrate_bps);
        }
        if now.applied.fps != told.applied.fps {
            pipeline.set_frame_rate(now.applied.fps);
        }
        if now.scale != told.scale || now.applied.max_height != told.applied.max_height {
            pipeline.set_scale(now.scale, Some(encode_box(&now.applied)));
        }
        if now.preferred != told.preferred || now.allowed != told.allowed {
            pipeline.set_codecs(now.preferred, now.allowed);
        }
        slot.told = Some(now);
    }

    /// Brings the video in line with the mirror: the room, the tracks
    /// that ended, the limits and the codecs of the shares, and the rows.
    pub(super) fn video_sync(&mut self, connected: bool) {
        if !self.video.stale && self.batch.is_empty() {
            return;
        }
        // Most rounds change nothing the video depends on: a message of
        // the chat, a member's presence.
        let current = self.video.seen.as_ref().is_some_and(|seen| {
            seen.connected == connected
                && seen.session == self.state.server_session_id
                && seen.limits == self.state.limits
                && seen.tracks.same(&self.state.tracks)
                && seen.voice_states.same(&self.state.voice_states)
                && seen.channels.same(&self.state.channels)
        });
        if !self.video.stale && current {
            return;
        }
        self.video.stale = false;
        if !current {
            self.video.seen = Some(Seen {
                connected,
                session: self.state.server_session_id,
                limits: self.state.limits,
                tracks: self.state.tracks.clone(),
                voice_states: self.state.voice_states.clone(),
                channels: self.state.channels.clone(),
            });
        }
        let channel = if connected {
            self.state.own_voice_state().map(|own| own.channel_id)
        } else {
            None
        };
        if channel != self.video.channel {
            // A share goes into the room the user is in, and stays there.
            self.video_end_all(&ShareEnd::LeftRoom);
            self.video.channel = channel;
            self.video.moving = false;
        }

        // A share whose track the server ended.
        for kind in ShareKind::ALL {
            let slot = &mut self.video.slots[kind.index()];
            let Some(track) = slot.machine.track() else {
                continue;
            };
            if self.state.tracks.contains(track) {
                slot.listed = true;
            } else if slot.listed && slot.machine.ended(track) {
                // The server ends the tracks of a session before it says
                // that the session left its room.
                let reason = if self.video.moving {
                    ShareEnd::LeftRoom
                } else {
                    ShareEnd::Unpublished
                };
                self.video_end_slot(kind, Some(track), Some(reason));
            }
        }

        // Streams that ended: their publisher stopped or left.
        let tracks = &self.state.tracks;
        let gone = self.video.watches.retain(|track_id| {
            tracks.get(track_id).is_some_and(|track| {
                Some(track.channel_id) == channel && share_kind(track.kind).is_some()
            })
        });
        for track_id in gone {
            self.video_drop_watch(track_id);
        }

        // The limits of the member's roles, and the codecs of the room.
        if let Some(channel) = channel {
            let limits = self.video_limits(channel);
            for kind in ShareKind::ALL {
                let slot = &mut self.video.slots[kind.index()];
                let (true, Some((_, settings))) = (slot.machine.is_active(), &slot.wanted) else {
                    continue;
                };
                match apply_limits(settings, &limits) {
                    Ok(applied) => {
                        slot.applied = applied;
                        self.video_tell_pipeline(kind);
                    }
                    Err(limit) => self.video_end_share(kind, ShareEnd::Limit(limit)),
                }
            }
        }

        self.video_rows(channel);
    }

    /// Builds the rows of the streams and of the shares, and names the
    /// ones that changed.
    fn video_rows(&mut self, channel: Option<u64>) {
        let own_session = self.state.server_session_id;
        let mut wanted: BTreeMap<u32, VideoStream> = BTreeMap::new();
        let mut sound: BTreeMap<u32, u32> = BTreeMap::new();
        if let Some(channel) = channel {
            for (track_id, track) in self.state.tracks.iter() {
                if track.channel_id != channel {
                    continue;
                }
                if track.kind == TrackKind::ScreenAudio as i32 {
                    sound.insert(track.linked_track_id, track_id);
                    continue;
                }
                let Some(kind) = share_kind(track.kind) else {
                    continue;
                };
                if wanted.len() >= MAX_STREAM_ROWS {
                    continue;
                }
                let own = track.session_id == own_session;
                let codec = codec_of_wire(track.codec);
                wanted.insert(
                    track_id,
                    VideoStream {
                        track_id,
                        kind,
                        user_id: track.user_id,
                        session_id: track.session_id,
                        own,
                        codec,
                        width: track.width,
                        height: track.height,
                        live: codec.is_some() && track.width > 0 && track.height > 0,
                        audio_track: None,
                        viewers: own.then(|| {
                            let viewers = self.video.viewers.get(&track_id);
                            u32::try_from(viewers.map_or(0, BTreeSet::len)).unwrap_or(u32::MAX)
                        }),
                        watch: match self.video.watches.get(track_id) {
                            None => WatchState::NotWatching,
                            Some(Watching::Subscribing) => WatchState::Subscribing,
                            Some(Watching::Confirmed) => WatchState::Watching,
                        },
                    },
                );
            }
        }
        for (screen, audio) in sound {
            if let Some(stream) = wanted.get_mut(&screen) {
                stream.audio_track = Some(audio);
            }
        }
        lock(&self.video.ingress.routes).set_known(
            wanted
                .values()
                .filter(|stream| !stream.own)
                .map(|stream| stream.track_id),
        );

        let ended: Vec<u32> = self
            .state
            .streams
            .ids()
            .filter(|track_id| !wanted.contains_key(track_id))
            .collect();
        for track_id in ended {
            self.state.streams.remove(track_id);
            self.batch.push(Change::Stream(Row::Removed(track_id)));
        }
        for (track_id, stream) in wanted {
            // At most `MAX_STREAM_ROWS` rows: the table is never full.
            if let Ok(Some(row)) = self.state.streams.upsert(track_id, stream) {
                self.batch
                    .push(Change::Stream(Row::Upserted(track_id, row)));
            }
        }

        for kind in ShareKind::ALL {
            let slot = &self.video.slots[kind.index()];
            let share = match (&slot.wanted, slot.machine.is_active()) {
                (Some((source, settings)), true) => Some(Share {
                    kind,
                    source: source.clone(),
                    settings: *settings,
                    applied: slot.applied,
                    phase: match slot.machine.phase() {
                        Phase::Live { .. } => SharePhase::Live,
                        _ => SharePhase::Starting,
                    },
                    track_id: slot.machine.track(),
                    audio: slot
                        .running
                        .as_ref()
                        .is_some_and(|running| running.audio.is_some()),
                }),
                _ => None,
            };
            match share {
                Some(share) => {
                    if let Ok(Some(row)) = self.state.shares.upsert(kind, share) {
                        self.batch.push(Change::Share(Row::Upserted(kind, row)));
                    }
                }
                None => {
                    if self.state.shares.remove(kind) {
                        self.batch.push(Change::Share(Row::Removed(kind)));
                    }
                }
            }
        }
    }

    // -----------------------------------------------------------------
    // The clock
    // -----------------------------------------------------------------

    /// Lets the callers of this round hear their answers. Called once the
    /// round's state is published: a caller that reads the state next
    /// finds there what its answer says.
    pub(super) fn video_answer(&mut self) {
        for (reply, result) in self.video.answers.drain(..) {
            // A caller that stopped waiting is not an error.
            let _ = reply.send(result);
        }
    }

    /// Sends the requests nobody waits for.
    pub(super) fn video_pump(&mut self, live: &mut Live) {
        for (body, attempt) in core::mem::take(&mut self.video.requests) {
            let again = Box::new(body.clone());
            self.send(
                live,
                body,
                String::new(),
                Answer::VideoGiveBack { again, attempt },
            );
        }
    }

    /// The server answered a request that gives a track or a subscription
    /// back. One it said to send later is sent later: a track the server
    /// keeps would stay a row in every mirror, and a subscription would
    /// keep its frames coming.
    pub(super) fn video_gave_back(
        &mut self,
        again: Box<Body>,
        attempt: u8,
        result: &Result<Response, RequestError>,
    ) {
        let wait = match result {
            Err(RequestError::RateLimited { retry_after, .. }) => {
                (*retry_after).clamp(GIVE_BACK_RETRY_MIN, GIVE_BACK_RETRY_MAX)
            }
            Err(RequestError::Busy) => GIVE_BACK_RETRY_MIN,
            // Done, or refused for good: the track or the subscription is
            // gone at the server either way.
            Ok(_) | Err(_) => return,
        };
        if attempt >= MAX_GIVE_BACK_ATTEMPTS
            || self.video.retries.len() >= MAX_QUEUED_VIDEO_REQUESTS
        {
            return;
        }
        self.video
            .retries
            .push((Instant::now() + wait, *again, attempt + 1));
    }

    /// Every [`VIDEO_TICK`](crate::limits::VIDEO_TICK) while the session
    /// shares or watches: the pipelines get the connection's statistics, a
    /// source that ended ends its share, and the diagnostics are sampled.
    pub(super) fn video_tick(&mut self, live: &mut Live) {
        let stats = live.connection.stats();
        let rtt_us = u32::try_from(stats.rtt.as_micros()).unwrap_or(u32::MAX);
        let sample = ConnectionStatsSample {
            rtt_us,
            suspected_lost_packets: stats.lost_packets,
            // The transport does not say which losses were spurious.
            spurious_lost_packets: 0,
            sent_packets: stats.sent_packets,
        };
        let now = Instant::now();
        // What the server said to send later is due.
        let mut waiting = Vec::new();
        for (due, body, attempt) in core::mem::take(&mut self.video.retries) {
            if due <= now {
                self.video.requests.push((body, attempt));
            } else {
                waiting.push((due, body, attempt));
            }
        }
        self.video.retries = waiting;
        for kind in ShareKind::ALL {
            let slot = &mut self.video.slots[kind.index()];
            if slot.retry_at.is_some_and(|at| at <= now) {
                // The announcement that did not get through is due again.
                slot.retry_at = None;
                slot.asked = 0;
                self.video.wake.notify_one();
            }
            let Some(running) = &slot.running else {
                continue;
            };
            running.pipeline.on_connection_stats(sample);
            if let Some(error) = running.pipeline.source_error() {
                self.video_end_share(kind, ShareEnd::Source(error));
            }
        }
        for watch in self.video.pipelines.values() {
            watch.pipeline.set_rtt(rtt_us);
        }
        self.video_report(false);
    }

    /// Publishes the diagnostics when they are due: at most every
    /// [`VIDEO_DIAGNOSTICS_INTERVAL`], or at once with `force`.
    fn video_report(&mut self, force: bool) {
        let now = Instant::now();
        if !force
            && now.saturating_duration_since(self.video.sampled_at) < VIDEO_DIAGNOSTICS_INTERVAL
        {
            return;
        }
        self.video.sampled_at = now;
        let sent = ShareKind::ALL
            .into_iter()
            .filter_map(|kind| {
                let slot = &self.video.slots[kind.index()];
                Some(SentStream {
                    track_id: slot.machine.track()?,
                    kind,
                    stats: slot.running.as_ref()?.pipeline.stats(),
                })
            })
            .collect();
        let watched = self
            .video
            .pipelines
            .iter()
            .filter_map(|(track_id, watch)| {
                let stream = self.state.streams.get(*track_id)?;
                Some(WatchedStream {
                    track_id: *track_id,
                    kind: stream.kind,
                    user_id: stream.user_id,
                    stats: watch.pipeline.stats(),
                })
            })
            .collect();
        let sample = VideoDiagnostics {
            sent,
            watched,
            counters: self.video.counters.snapshot(),
        };
        self.video_diagnostics.send_if_modified(|current| {
            if **current == sample {
                return false;
            }
            *current = Arc::new(sample);
            true
        });
    }
}

#[cfg(test)]
mod tests {
    use parties_proto::media::{VideoCodecId, VideoFlags, VideoLayer};
    use parties_video::FrameCompletion;

    use super::*;

    fn header(codec: VideoCodecId, width: u16, height: u16) -> VideoFrameHeader {
        VideoFrameHeader {
            frame_seq: 1,
            capture_ts_ms: 0,
            flags: VideoFlags::KEYFRAME,
            layer: VideoLayer::BASE,
            codec,
            width,
            height,
        }
    }

    fn frame(header: VideoFrameHeader) -> OutgoingFrame {
        OutgoingFrame {
            track: TrackId(5),
            header,
            prefix: Bytes::from_static(b"prefix"),
            payload: Bytes::from_static(b"payload"),
            completion: FrameCompletion::detached(),
        }
    }

    #[test]
    fn a_format_is_one_number_and_back() {
        let key = format_key(&header(VideoCodecId::H264, 1920, 1080));
        assert_eq!(format_of(key), (3, 1920, 1080));
        // No format is the number of "none", not even an empty one.
        assert_ne!(format_key(&header(VideoCodecId(0), 0, 0)), 0);
        assert_ne!(
            format_key(&header(VideoCodecId::AV1, 1920, 1080)),
            format_key(&header(VideoCodecId::H264, 1920, 1080))
        );
        assert_eq!(
            format_of(format_key(&header(VideoCodecId(255), u16::MAX, u16::MAX))),
            (255, 65_535, 65_535)
        );
    }

    #[tokio::test]
    async fn frames_wait_for_their_announcement_and_never_for_the_connection() {
        let counters = Arc::new(Counters::default());
        let announcement = Arc::new(Announcement {
            confirmed: AtomicU64::new(0),
            seen: AtomicU64::new(0),
            wake: Arc::new(Notify::new()),
        });
        let (frames, mut queued) = mpsc::channel(2);
        let mut egress = Egress {
            frames,
            announcement: Arc::clone(&announcement),
            counters: Arc::clone(&counters),
        };
        let small = header(VideoCodecId::H264, 320, 180);

        // Not announced: the frame is not queued, and the session is
        // woken once for the format, however many frames follow.
        egress.send_frame(frame(small));
        egress.send_frame(frame(small));
        assert!(queued.try_recv().is_err());
        assert_eq!(
            announcement.seen.load(Ordering::Acquire),
            format_key(&small)
        );
        announcement.wake.notified().await;
        assert_eq!(counters.snapshot().frames_unannounced, 2);

        // Confirmed: frames flow, as many as the queue holds.
        announcement
            .confirmed
            .store(format_key(&small), Ordering::Release);
        for _ in 0..3 {
            egress.send_frame(frame(small));
        }
        assert!(queued.try_recv().is_ok());
        assert!(queued.try_recv().is_ok());
        assert!(queued.try_recv().is_err(), "the third was shed");
        assert_eq!(counters.snapshot().frames_shed, 1);

        // The encoder changes its size: frames wait again.
        let large = header(VideoCodecId::H264, 640, 360);
        egress.send_frame(frame(large));
        assert!(queued.try_recv().is_err());
        assert_eq!(
            announcement.seen.load(Ordering::Acquire),
            format_key(&large)
        );
        assert_eq!(counters.snapshot().frames_unannounced, 3);

        // The share is over: a frame that still comes is shed.
        announcement
            .confirmed
            .store(format_key(&large), Ordering::Release);
        drop(queued);
        egress.send_frame(frame(large));
        assert_eq!(counters.snapshot().frames_shed, 2);
    }
}
