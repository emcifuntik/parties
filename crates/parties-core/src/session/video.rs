//! The video of one session: its shares, the streams it watches, and what
//! moves their frames (`docs/architecture/03-protocol-v2.md` sections 5.4
//! and 6.3, `docs/architecture/08-client-design.md` section 2).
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
//! once: delivered when the peer acknowledged the whole stream, refused
//! when the server stopped it for a limit of the member's roles, failed
//! otherwise (the stream was reset, the connection ended, the
//! acknowledgement did not come within
//! [`VIDEO_SEND_TIMEOUT`], the frame was shed before a stream was opened).
//! The type makes "once" hold: resolving consumes it, and dropping it
//! unresolved is a failure.
//!
//! # Refused frames
//!
//! The server holds the frames of a share to the bitrate, the frame rate
//! and the height of the member's roles, although the share clamps itself
//! to them first, and stops a frame that is over with `LIMIT_EXCEEDED`
//! (`parties-server`, `net/police.rs`). The share hears of it in two ways:
//! the stop of the frame's stream, which arrives only while the frame is
//! not acknowledged whole (on a fast path hardly ever), and the
//! `FramesRefused` event, which always arrives, at most once a second for
//! a track, with the server's reason. Both name the frame by its sequence
//! number, and the pipeline answers a refusal once, whichever it hears
//! first. Three parts answer:
//!
//! - The pipeline holds: it sends nothing for a second or more, then one
//!   keyframe, however many frames were refused
//!   (`parties_video::refusal`). A refused frame is not reported to it as
//!   failed, so it does not make the next frame a keyframe.
//! - The egress task counts what the share sent ([`Outflow`]), so that the
//!   session can tell what a refusal was for where the server did not say,
//!   and what else was over where it did.
//! - The session lowers the share's ceiling once per hold, lets it rise
//!   again when the refusals stop, and ends the share with
//!   [`ShareEnd::Limit`] when they go on with nothing left to lower
//!   ([`crate::video::backoff`]). The step waits [`LIMIT_REASON_WAIT`] for
//!   the server's word when a stop was heard first; the pipeline holds far
//!   longer. The ceiling is in the diagnostics ([`ShareCeiling`]) next to
//!   the configured one.
//!
//! An event for a track the session does not publish is counted
//! ([`VideoCounters::refusal_events_unknown`]) and changes nothing. A
//! server that sends no such event (an older one) leaves the stops.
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
//!
//! # The sound of a share
//!
//! A screen or a window is shared with its sound when its settings say so
//! ([`ShareSettings::audio`]). Once the share is live, the capture of the
//! platform is started on the blocking pool
//! (`parties_video::stream_audio`); once that runs, the server is asked
//! for a `ScreenAudio` track linked to the share's; once that is there, a
//! thread encodes what the capture delivers ([`crate::video::sound`]) and
//! this task sends each packet as an audio datagram, through the gate the
//! voice goes through. The sound ends with the share, with the setting
//! (which may change while the share runs), and when the server refuses
//! or ends its track. A share goes on without sound it cannot have, and
//! its row says why ([`ShareSound::Unavailable`]). Each attempt has a
//! number, so that the answer to one that was given up changes nothing.
//!
//! # What a subscription carries
//!
//! Watching a stream is the user's choice; whether its pictures are wanted
//! is the caller's ([`VideoCommand::Pictures`]). A watched stream whose
//! pictures are off has no receive pipeline, and the server is asked for
//! its sound alone (`Subscribe::audio_only`), or for nothing when it has
//! no sound to play ([`crate::video::watch::carried`]): the sound of a
//! stream goes on while nobody sees it, and a stream nobody sees or hears
//! costs nothing. The requests that change this are not waited for; one
//! the server says to send later is sent later only while it is still
//! what the stream is to carry.
//!
//! # Preview pictures
//!
//! What a share sends for the members who do not watch it, and what the
//! session fetches of the streams of others, is in [`previews`].

mod music;
mod previews;

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use parties_audio::ring::AudioPacket;
use parties_encdec::CodecSet;
use parties_media::{ConnectionStatsSample, TokenBucket, VIDEO_ADAPT_MIN_BITRATE};
use parties_perm::LimitKind;
use parties_proto::bytes::{Bytes, BytesMut};
use parties_proto::codes::StreamResetCode;
use parties_proto::ids::TrackId;
use parties_proto::limits::{FRAMES_REFUSED_INTERVAL, RATE_KEYFRAME_REQUEST};
use parties_proto::media::{KeyframeRequest, VideoFrameHeader};
use parties_proto::v2::{self, Response, TrackKind, client_frame::Body, event, response::Payload};
use parties_transport::{Connection, IncomingStreamError, IncomingVideoFrame, StreamError};
use parties_video::clock::now_us;
use parties_video::send::CAMERA_MIN_BITRATE_BPS;
use parties_video::still::{Still, StillError};
use parties_video::stream_audio::{
    StreamAudioCapture, StreamAudioError, StreamAudioScope, StreamAudioSource, stream_audio_queue,
};
use parties_video::{
    FrameTransport, KeyframeRequestSink, OutgoingFrame, ReceiveConfig, ReceiveInput,
    ReceivePipeline, SendConfig, SendPipeline, SoundClock, StartError,
};
use tokio::sync::{Notify, OwnedSemaphorePermit, Semaphore, mpsc, oneshot};
use tokio::task::{AbortHandle, JoinError, JoinSet};
use tokio::time::{Instant, timeout};

use self::previews::Previews;
use super::task::{Answer, Live, SessionTask};
use crate::error::RequestError;
use crate::limits::{
    ANNOUNCE_RETRY, GIVE_BACK_RETRY_MAX, GIVE_BACK_RETRY_MIN, LIMIT_EVIDENCE_KEPT,
    LIMIT_EVIDENCE_WINDOW, LIMIT_REASON_WAIT, MAX_COUNTED_FRAMES, MAX_COUNTED_VIEWERS,
    MAX_FRAMES_IN_FLIGHT, MAX_GIVE_BACK_ATTEMPTS, MAX_INCOMING_FRAMES, MAX_QUEUED_VIDEO_REQUESTS,
    MAX_STREAM_ROWS, MAX_WATCHED_STREAMS, STREAM_AUDIO_SEND_BATCH, STREAM_AUDIO_SEND_QUEUE,
    VIDEO_DIAGNOSTICS_INTERVAL, VIDEO_EGRESS_QUEUE, VIDEO_FRAME_TIMEOUT, VIDEO_HEADER_TIMEOUT,
    VIDEO_INGRESS_BYTES, VIDEO_SEND_TIMEOUT,
};
use crate::state::{Change, Row, Table};
use crate::transfer::worker::StreamFailure;
use crate::video::backoff::{Evidence, LimitBackoff, ServerReason, Step, StoppedFrame, classify};
use crate::video::music::MusicSource;
use crate::video::preview::PreviewTee;
use crate::video::share::{
    Phase, Published, ShareMachine, Started, Stopped, apply_limits, codec_of_wire, codecs_to_wire,
    encode_box, preferred_codec, room_codecs,
};
use crate::video::sound::{SoundCounters, SoundFormat, SoundSender};
use crate::video::sound_clock::WatchSound;
use crate::video::still::StillSchedule;
use crate::video::watch::{
    Added, Carried, RouteTable, Routed, WatchRefusal, WatchSet, Watching, carried,
};
use crate::video::{
    AppliedSettings, PreviewSlot, SentStream, Share, ShareCeiling, ShareEnd, ShareKind, SharePhase,
    SharePreview, ShareSettings, ShareSound, ShareSource, SoundProblem, VideoCounters,
    VideoDiagnostics, VideoError, VideoFrames, VideoHost, VideoStream, WatchState, WatchedStream,
};
use crate::voice::departure::Settled;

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
    /// Stop a share.
    Stop { kind: ShareKind, reply: VideoReply },
    /// Watch a stream of the room.
    Watch { track_id: u32, reply: VideoReply },
    /// Stop watching a stream.
    Unwatch { track_id: u32, reply: VideoReply },
    /// Turn the pictures of a watched stream off or on.
    Pictures {
        track_id: u32,
        pictures: bool,
        reply: VideoReply,
    },
    /// The streams whose preview pictures the caller shows now.
    Previews { tracks: Vec<u32> },
    /// Share music into the room.
    Music {
        source: MusicSource,
        reply: VideoReply,
    },
    /// Stop the music.
    StopMusic { reply: VideoReply },
}

/// Takes a lock that only guards plain data. A panic while it was held
/// left that data whole, so the lock is taken regardless.
fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The codecs of a list of the wire; numbers that name none are left out.
pub(super) fn codec_set(codecs: &[i32]) -> CodecSet {
    codecs
        .iter()
        .filter_map(|codec| codec_of_wire(*codec))
        .collect()
}

/// The counters of a session's video, written by the tasks and threads
/// that move its frames.
#[derive(Debug, Default)]
struct Counters {
    frames_delivered: AtomicU64,
    frames_failed: AtomicU64,
    frames_refused: AtomicU64,
    frames_refused_told: AtomicU64,
    refusal_events: AtomicU64,
    refusal_events_unknown: AtomicU64,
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
    sound_packets_sent: AtomicU64,
    /// Packets of a share's sound this task took and did not send. What
    /// the encoding thread could not hand over is in [`SoundCounters`].
    sound_packets_withheld: AtomicU64,
    sound: Arc<SoundCounters>,
    previews_sent: AtomicU64,
    previews_unsent: AtomicU64,
    previews_fetched: AtomicU64,
    previews_unfetched: AtomicU64,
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
            frames_refused_told: read(&self.frames_refused_told),
            refusal_events: read(&self.refusal_events),
            refusal_events_unknown: read(&self.refusal_events_unknown),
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
            sound_packets_sent: read(&self.sound_packets_sent),
            sound_packets_unsent: read(&self.sound_packets_withheld)
                .saturating_add(read(&self.sound.shed)),
            sound_frames_dropped: read(&self.sound.dropped_frames),
            previews_sent: read(&self.previews_sent),
            previews_unsent: read(&self.previews_unsent),
            previews_fetched: read(&self.previews_fetched),
            previews_unfetched: read(&self.previews_unfetched),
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

/// A frame whose stream the share saw stopped with `LIMIT_EXCEEDED`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SeenStop {
    /// When the stop came in ([`now_us`]).
    at_us: i64,
    /// The height of the frame.
    height: u32,
    /// Its codec and size, as a [`format_key`].
    format: u64,
}

#[derive(Debug, Default)]
struct OutflowCount {
    /// When each frame left and how long it was, oldest first: the frames
    /// of the last [`LIMIT_EVIDENCE_WINDOW`] and [`LIMIT_EVIDENCE_KEPT`],
    /// at most [`MAX_COUNTED_FRAMES`].
    sent: VecDeque<(i64, u32)>,
    /// The last frame whose stream was seen stopped.
    stopped: Option<SeenStop>,
}

/// What one share sent, counted where its frames leave, so that the
/// session can tell what a refusal was for
/// ([`classify`]). Shared by the frames under way and
/// the session task; the lock guards plain numbers.
#[derive(Debug, Default)]
struct Outflow {
    count: Mutex<OutflowCount>,
}

/// A duration in microseconds, as the clock of the pipelines counts.
fn micros(duration: core::time::Duration) -> i64 {
    i64::try_from(duration.as_micros()).unwrap_or(i64::MAX)
}

impl Outflow {
    /// A frame of `len` bytes leaves at `now_us`.
    fn sent(&self, len: usize, now_us: i64) {
        let mut count = lock(&self.count);
        let kept = micros(LIMIT_EVIDENCE_WINDOW).saturating_add(micros(LIMIT_EVIDENCE_KEPT));
        while count.sent.len() >= MAX_COUNTED_FRAMES
            || count
                .sent
                .front()
                .is_some_and(|(at, _)| now_us.saturating_sub(*at) > kept)
        {
            count.sent.pop_front();
        }
        count
            .sent
            .push_back((now_us, u32::try_from(len).unwrap_or(u32::MAX)));
    }

    /// The server stopped the stream of a frame with this header, and the
    /// stop came in at `now_us`.
    fn stopped(&self, header: &VideoFrameHeader, now_us: i64) {
        lock(&self.count).stopped = Some(SeenStop {
            at_us: now_us,
            height: u32::from(header.height),
            format: format_key(header),
        });
    }

    /// What had left by `at_us`: the bits a second over
    /// [`LIMIT_EVIDENCE_WINDOW`] before it, stream headers included, and
    /// the frames of the last second before it, the windows the server
    /// counts over. A share that has only just begun is measured over the
    /// whole window, as the server's budget is.
    fn measure(&self, at_us: i64) -> (u64, u32) {
        let count = lock(&self.count);
        let window = micros(LIMIT_EVIDENCE_WINDOW);
        let mut bits = 0_u64;
        let mut frames = 0_u32;
        for (at, len) in &count.sent {
            let age = at_us.saturating_sub(*at);
            if !(0..=window).contains(&age) {
                continue;
            }
            bits = bits.saturating_add(u64::from(*len) * 8);
            if age <= 1_000_000 {
                frames = frames.saturating_add(1);
            }
        }
        (
            bits.saturating_mul(1_000_000) / window.max(1).unsigned_abs(),
            frames,
        )
    }

    /// The last frame that was seen stopped, when its stop came in at or
    /// after `since_us`.
    fn stopped_since(&self, since_us: i64) -> Option<SeenStop> {
        lock(&self.count)
            .stopped
            .filter(|stopped| stopped.at_us >= since_us)
    }
}

/// Sends the frames of one share, each on a stream of its own, until the
/// pipeline is gone. Frames under way then are abandoned: their streams
/// are reset, and nobody waits for their fate any more.
async fn egress(
    connection: Connection,
    mut frames: mpsc::Receiver<OutgoingFrame>,
    counters: Arc<Counters>,
    outflow: Arc<Outflow>,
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
                flights.spawn(send_frame(
                    connection.clone(),
                    frame,
                    Arc::clone(&counters),
                    Arc::clone(&outflow),
                ));
            }
            Some(_) = flights.join_next(), if !flights.is_empty() => {}
        }
    }
}

/// Sends one frame and reports its fate, once.
async fn send_frame(
    connection: Connection,
    frame: OutgoingFrame,
    counters: Arc<Counters>,
    outflow: Arc<Outflow>,
) {
    let len = frame.len();
    let OutgoingFrame {
        header,
        prefix,
        payload,
        completion,
        ..
    } = frame;
    outflow.sent(len, now_us());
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
            // and this frame was over it, or the track waits for a
            // keyframe after such a frame. It is not the network's doing:
            // counted apart, and the pipeline holds instead of making its
            // next frame a keyframe.
            bump(&counters.frames_refused);
            outflow.stopped(&header, now_us());
            completion.refused();
        } else {
            completion.failed();
        }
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
    /// (`docs/architecture/03-protocol-v2.md` section 9).
    keyframe_budget: Arc<Mutex<TokenBucket>>,
    _ingress: AbortOnDrop,
}

/// A share that runs: what the start job made.
pub(crate) struct Running {
    pipeline: SendPipeline,
    preview: Arc<PreviewSlot>,
}

/// A capture of a share's sound that runs, and the end of its queue the
/// encoder reads.
pub(crate) struct Captured {
    capture: Box<dyn StreamAudioCapture>,
    source: StreamAudioSource,
}

/// How a job of the blocking pool ended.
pub(crate) enum JobDone {
    /// The start of a share: its source is open and its pipeline runs, or
    /// not.
    Share {
        kind: ShareKind,
        generation: u64,
        result: Result<Running, VideoError>,
    },
    /// The start of the capture of a share's sound.
    Sound {
        kind: ShareKind,
        attempt: u64,
        result: Result<Captured, StreamAudioError>,
    },
    /// The start of the capture of the music.
    Music {
        attempt: u64,
        result: Result<Captured, StreamAudioError>,
    },
}

/// How a step of a preview picture of a share ended: see [`previews`].
pub(crate) enum StillDone {
    /// The picture was scaled and made a PNG, or not.
    Made {
        kind: ShareKind,
        track: u32,
        result: Result<Still, StillError>,
    },
    /// The PNG was sent to the server, or not.
    Sent {
        kind: ShareKind,
        track: u32,
        result: Result<(), StreamFailure>,
    },
}

/// The sound of a share. See the module documentation.
enum Sound {
    /// None: not asked for, given up, or it could not be had
    /// ([`ShareSlot::sound_problem`]).
    Off,
    /// The capture is being started on the blocking pool.
    Starting { attempt: u64 },
    /// The capture runs and the server is asked for the track.
    Publishing { attempt: u64, captured: Captured },
    /// Packets flow.
    Live {
        track: u32,
        /// Whether the mirror has listed the track: one that is listed
        /// and then is not was ended by the server.
        listed: bool,
        capture: Box<dyn StreamAudioCapture>,
        sender: SoundSender,
    },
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
    /// What the limits of the member's roles leave of the settings: the
    /// clamp, and the configured ceiling of the share.
    applied: AppliedSettings,
    /// How far refusals of the server hold the share below that.
    backoff: LimitBackoff,
    /// What the share sent, counted where its frames leave.
    outflow: Option<Arc<Outflow>>,
    /// How many holds of the pipeline the back-off has seen.
    holds_seen: u64,
    /// A hold of the pipeline is not answered yet: its step is made once
    /// the server has said what it refused for, and by then at the
    /// latest ([`now_us`]).
    step_due: Option<i64>,
    /// What the server last said it refused frames of the share for, and
    /// when the event came in ([`now_us`]).
    server_reason: Option<(ServerReason, i64)>,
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
    /// The sound of the share.
    sound: Sound,
    /// Why the share goes without the sound its settings ask for.
    sound_problem: Option<SoundProblem>,
    /// How often the server said to ask for the track of the sound
    /// later, in this attempt.
    sound_tries: u8,
    /// When the share sends a preview picture of itself, and how far the
    /// one under way got.
    stills: StillSchedule,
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
            backoff: LimitBackoff::new(),
            outflow: None,
            holds_seen: 0,
            step_due: None,
            server_reason: None,
            reply: None,
            running: None,
            announcement: None,
            asked: 0,
            retry_at: None,
            listed: false,
            told: None,
            sound: Sound::Off,
            sound_problem: None,
            sound_tries: 0,
            stills: StillSchedule::off(),
        }
    }

    /// Where the sound of the share stands, for its row.
    fn sound_state(&self) -> ShareSound {
        match (&self.sound, &self.sound_problem) {
            (Sound::Live { .. }, _) => ShareSound::On,
            (Sound::Starting { .. } | Sound::Publishing { .. }, _) => ShareSound::Starting,
            (Sound::Off, Some(problem)) => ShareSound::Unavailable(problem.clone()),
            (Sound::Off, None) => ShareSound::Off,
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
    /// The receive pipeline, while the pictures are wanted.
    pipeline: Option<ReceivePipeline>,
    /// What the server was last asked to send of the stream.
    asked: Carried,
    /// The caller that waits for the subscription.
    reply: Option<VideoReply>,
    /// Which moment of the stream its sound plays: every pipeline of the
    /// watch times its pictures by it while the sound is heard.
    sound: Arc<WatchSound>,
}

/// The video of one session. See the module documentation.
pub(crate) struct SessionVideo {
    slots: [ShareSlot; 2],
    watches: WatchSet,
    /// What runs for each watched stream, by track: one per entry of
    /// `watches`.
    pipelines: BTreeMap<u32, Watch>,
    /// Counts the changes of the set of watched streams: the voice routes
    /// the sound of the watched streams, and builds its routes again when
    /// this moves.
    watched_generation: u64,
    ingress: Arc<Ingress>,
    counters: Arc<Counters>,
    /// The jobs under way on the blocking pool: at most one per share
    /// that is starting and one per capture of a share's sound that is,
    /// and those of shares that ended meanwhile.
    pub(super) jobs: JoinSet<JobDone>,
    /// The steps of the preview pictures of the shares that are under
    /// way: at most one per share, and those of shares that ended
    /// meanwhile.
    pub(super) still_jobs: JoinSet<StillDone>,
    /// The preview pictures of the streams of others.
    previews: Previews,
    /// The attempts to give a share its sound, counted.
    sound_attempts: u64,
    /// Where the threads that encode the sound of the shares put their
    /// packets, and where this task takes them: at most
    /// [`STREAM_AUDIO_SEND_QUEUE`].
    sound_tx: mpsc::Sender<AudioPacket>,
    pub(super) sound_rx: mpsc::Receiver<AudioPacket>,
    /// The requests for the tracks of the shares' sound that leave at the
    /// end of the round, with the share and the attempt each is of: at
    /// most one per share.
    sound_requests: Vec<(ShareKind, u64, Body)>,
    /// Those of them the server said to send later, with when: at most
    /// one per share.
    sound_retries: Vec<(Instant, ShareKind, u64, Body)>,
    /// The music the user shares into the room ([`music`]).
    music: music::MusicSlot,
    /// The volumes and mutes of the engine's audio the video was last
    /// brought in line with (a number that changes when they do): a
    /// stream whose sound is muted is not asked for its sound.
    pub(super) users_seen: u64,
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
    /// When the log last got its line of what each share and each watched
    /// stream does ([`VIDEO_LOG_INTERVAL`]).
    logged_at: Option<Instant>,
    /// What each share's line of the log before said, for the rates over
    /// the time between two lines.
    logged: [Option<parties_video::SendStats>; 2],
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
        let (sound_tx, sound_rx) = mpsc::channel(STREAM_AUDIO_SEND_QUEUE);
        Self {
            slots: [ShareSlot::new(), ShareSlot::new()],
            watches: WatchSet::new(MAX_WATCHED_STREAMS),
            pipelines: BTreeMap::new(),
            watched_generation: 0,
            ingress: Arc::default(),
            counters: Arc::default(),
            jobs: JoinSet::new(),
            still_jobs: JoinSet::new(),
            previews: Previews::default(),
            sound_attempts: 0,
            sound_tx,
            sound_rx,
            sound_requests: Vec::new(),
            sound_retries: Vec::new(),
            music: music::MusicSlot::new(),
            users_seen: 0,
            wake: Arc::new(Notify::new()),
            link: None,
            channel: None,
            seen: None,
            viewers: BTreeMap::new(),
            requests: Vec::new(),
            retries: Vec::new(),
            logged_at: None,
            logged: [None; 2],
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
            || !self.sound_retries.is_empty()
            || self.slots.iter().any(|slot| slot.machine.is_active())
            || self.music.busy()
            // A preview that could not be fetched is asked for again.
            || self.previews.waiting()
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

    /// The streams the session watches, by the track of their pictures,
    /// and a number that changes whenever that set does: what the voice
    /// routes the sound of.
    pub(super) fn watched(&self) -> (u64, impl Iterator<Item = u32> + '_) {
        (self.watched_generation, self.watches.tracks())
    }

    /// Asks the server for what a watched stream is to carry now, when
    /// that is not what it was last asked for. A request for the stream
    /// that still waits to be sent is overtaken: it leaves the queue.
    fn carry(&mut self, track_id: u32, wanted: Carried) {
        let Some(watch) = self.pipelines.get_mut(&track_id) else {
            return;
        };
        if watch.asked == wanted {
            return;
        }
        watch.asked = wanted;
        self.forget_carry(track_id);
        self.tell(match wanted {
            Carried::Pictures | Carried::Sound => Body::Subscribe(v2::Subscribe {
                track_id,
                audio_only: wanted == Carried::Sound,
            }),
            Carried::Nothing => Body::Unsubscribe(v2::Unsubscribe { track_id }),
        });
    }

    /// Takes the requests about the subscription of a stream out of the
    /// queues: something newer is to be said.
    fn forget_carry(&mut self, track_id: u32) {
        let about = |body: &Body| match body {
            Body::Subscribe(subscribe) => subscribe.track_id == track_id,
            Body::Unsubscribe(unsubscribe) => unsubscribe.track_id == track_id,
            _ => false,
        };
        self.requests.retain(|(body, _)| !about(body));
        self.retries.retain(|(_, body, _)| !about(body));
    }

    /// Whether a request about a subscription is no longer what its
    /// stream is to carry: sent again it would undo what was asked since.
    fn carry_overtaken(&self, body: &Body) -> bool {
        match body {
            Body::Subscribe(subscribe) => {
                let asked = if subscribe.audio_only {
                    Carried::Sound
                } else {
                    Carried::Pictures
                };
                self.pipelines
                    .get(&subscribe.track_id)
                    .is_none_or(|watch| watch.asked != asked)
            }
            Body::Unsubscribe(unsubscribe) => self
                .pipelines
                .get(&unsubscribe.track_id)
                .is_some_and(|watch| watch.asked != Carried::Nothing),
            _ => false,
        }
    }
}

/// The kind of track a share is published as.
/// How often the log gets a line of what each share and each watched
/// stream does.
const VIDEO_LOG_INTERVAL: core::time::Duration = core::time::Duration::from_secs(10);

/// A size as the log prints it: `1986x1080`.
struct Size(u32, u32);

impl core::fmt::Display for Size {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "{}x{}", self.0, self.1)
    }
}

/// A rate or a time as the log prints it: one decimal.
struct Rate(f64);

impl core::fmt::Display for Rate {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "{:.1}", self.0)
    }
}

/// The highest picture of a share as the log writes it: the pixels, or
/// `none` where nothing bounds the height (never the bound of what a
/// frame can announce, which reads as a height nobody set).
struct Height(Option<u32>);

impl core::fmt::Display for Height {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self.0 {
            Some(height) => write!(f, "{height}"),
            None => f.write_str("none"),
        }
    }
}

/// A time in microseconds as the log writes it: milliseconds with one
/// decimal.
struct Millis(i64);

impl core::fmt::Display for Millis {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "{:.1}", self.0 as f64 / 1000.0)
    }
}

/// A value the source of a share may not tell, as the log writes it:
/// the value, or `unknown`. Never a number that stands for "not known".
struct Known<T>(Option<T>);

impl<T: core::fmt::Display> core::fmt::Display for Known<T> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match &self.0 {
            Some(value) => value.fmt(f),
            None => f.write_str("unknown"),
        }
    }
}

/// A share as the log names it.
const fn share_name(kind: ShareKind) -> &'static str {
    match kind {
        ShareKind::Screen => "screen",
        ShareKind::Camera => "camera",
    }
}

/// What kind of source a share has, for the log: never its name, which is
/// the title of a window.
const fn source_name(source: &ShareSource) -> &'static str {
    match source {
        ShareSource::Screen { .. } => "screen",
        ShareSource::Window { .. } => "window",
        ShareSource::Camera { .. } => "camera",
        ShareSource::Synthetic(_) => "synthetic",
    }
}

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
    config: SendConfig,
    egress: Egress,
}

impl StartJob {
    /// Opens the source and starts the pipeline. Runs on the blocking
    /// pool: a capture may take seconds to open.
    fn run(self) -> Result<Running, VideoError> {
        let opened = self.host.sources.open(&self.source)?;
        let (source, preview) = PreviewTee::new(opened.source, opened.preview);
        let config = SendConfig {
            // A camera, whose pictures are in memory, is encoded on a
            // device like a screen's, or no hardware encoder takes it.
            device: self.host.share_device(&self.source, opened.device),
            scaler: opened.scaler,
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
        Ok(Running { pipeline, preview })
    }
}

/// Starts the capture of a share's sound. Runs on the blocking pool: a
/// platform may take its time to activate a capture.
fn start_capture(host: &VideoHost, scope: StreamAudioScope) -> Result<Captured, StreamAudioError> {
    let provider = host
        .stream_audio
        .as_ref()
        .ok_or(StreamAudioError::Unsupported)?;
    let (sink, source) = stream_audio_queue();
    let capture = provider.start(scope, sink)?;
    Ok(Captured { capture, source })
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
        // What waited for the server to say why it ended is told now.
        let settled = self.departure.disconnected();
        self.video_tell_departure(settled);
        self.video_end_all(Some(&ShareEnd::Disconnected));
        self.video.link = None;
        self.video.channel = None;
        self.video.requests.clear();
        self.video.retries.clear();
        self.video.sound_requests.clear();
        self.video.sound_retries.clear();
        self.video.moving = false;
        // The steps of preview pictures that still run report to nobody,
        // and the fetches went with the connection's streams.
        self.video.still_jobs.detach_all();
        self.video.previews.disconnected();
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
            let reply = match command {
                VideoCommand::Share { reply, .. }
                | VideoCommand::Stop { reply, .. }
                | VideoCommand::Watch { reply, .. }
                | VideoCommand::Unwatch { reply, .. }
                | VideoCommand::Pictures { reply, .. }
                | VideoCommand::Music { reply, .. }
                | VideoCommand::StopMusic { reply } => reply,
                // What the caller shows is remembered with or without a
                // connection; it has no answer.
                VideoCommand::Previews { tracks } => {
                    self.video.previews.show(tracks);
                    return;
                }
            };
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
            VideoCommand::Stop { kind, reply } => {
                let stopped = self.video_stop(kind);
                self.video.answers.push((reply, stopped));
            }
            VideoCommand::Watch { track_id, reply } => self.video_watch(live, track_id, reply),
            VideoCommand::Unwatch { track_id, reply } => {
                let unwatched = self.video_unwatch(track_id);
                self.video.answers.push((reply, unwatched));
            }
            VideoCommand::Pictures {
                track_id,
                pictures,
                reply,
            } => {
                let set = self.video_pictures(track_id, pictures);
                self.video.answers.push((reply, set));
            }
            // What is new of it is fetched at the end of the round.
            VideoCommand::Previews { tracks } => self.video.previews.show(tracks),
            VideoCommand::Music { source, reply } => self.music_share(source, reply),
            VideoCommand::StopMusic { reply } => {
                let stopped = self.music_stop();
                self.video.answers.push((reply, stopped));
            }
        }
        self.video.stale = true;
        // The voice routes the sound of what is watched.
        self.media_stale = true;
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
        // A new share starts at its clamp, whatever became of the last.
        slot.backoff = LimitBackoff::new();
        slot.holds_seen = 0;
        slot.step_due = None;
        slot.server_reason = None;
        slot.reply = Some(reply);
        slot.listed = false;
        slot.sound_problem = None;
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
            // The sound of the stream, when it has one, times its
            // pictures.
            let sound = Arc::new(WatchSound::new(self.id, self.shared.audio.stream_sound()));
            sound.set_track(stream.audio_track);
            // The route is there before the server is asked: its first
            // frame may come before its answer.
            let pipeline = self
                .video_receive(track_id, sink, &sound)
                .inspect_err(|_| {
                    self.video.watches.remove(track_id);
                })?;
            self.video.watched_generation = self.video.watched_generation.wrapping_add(1);
            self.video.pipelines.insert(
                track_id,
                Watch {
                    pipeline: Some(pipeline),
                    asked: Carried::Pictures,
                    reply: None,
                    sound,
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
                let subscribe = Body::Subscribe(v2::Subscribe {
                    track_id,
                    audio_only: false,
                });
                self.send(
                    live,
                    subscribe,
                    String::new(),
                    Answer::VideoSubscribe { track_id },
                );
            }
        }
    }

    /// Starts the receive pipeline of a watched stream, routes the frames
    /// of its track to it and hands its picture slot out.
    fn video_receive(
        &self,
        track_id: u32,
        sink: KeyframeSink,
        sound: &Arc<WatchSound>,
    ) -> Result<ReceivePipeline, VideoError> {
        let host = self.shared.video.host();
        let clock: Arc<dyn SoundClock> = Arc::<WatchSound>::clone(sound);
        // Two threads; neither a device nor a decoder yet.
        let pipeline = ReceivePipeline::start(
            ReceiveConfig {
                // While the sound of the stream is heard, a picture is
                // shown when the sound captured with it plays.
                sound: Some(clock),
                card: host.drawing_card.clone(),
                ..ReceiveConfig::new(TrackId(track_id))
            },
            host.codecs.clone(),
            Box::new(sink),
        )
        .map_err(|error| VideoError::Pipeline(error.to_string()))?;
        lock(&self.video.ingress.routes).watch(track_id, pipeline.input());
        self.shared.video.set_frames(
            self.id,
            track_id,
            VideoFrames::received_from(pipeline.latest()),
        );
        Ok(pipeline)
    }

    fn video_unwatch(&mut self, track_id: u32) -> Result<(), VideoError> {
        if !self.video.watches.remove(track_id) {
            return Err(VideoError::NoSuchStream);
        }
        let subscribed = self
            .video
            .pipelines
            .get(&track_id)
            .is_some_and(|watch| watch.asked != Carried::Nothing);
        self.video_drop_watch(track_id);
        self.video.forget_carry(track_id);
        // A stream that was held without a subscription has none to end.
        if subscribed {
            self.video
                .tell(Body::Unsubscribe(v2::Unsubscribe { track_id }));
        }
        Ok(())
    }

    /// Turns the pictures of a watched stream off or on. The watching, and
    /// with it the sound, stays as it is.
    fn video_pictures(&mut self, track_id: u32, pictures: bool) -> Result<(), VideoError> {
        let has = self
            .video
            .pipelines
            .get(&track_id)
            .ok_or(VideoError::NoSuchStream)?
            .pipeline
            .is_some();
        if has == pictures {
            return Ok(());
        }
        if pictures {
            let link = self.video.link.as_ref().ok_or(VideoError::NotConnected)?;
            let sink = KeyframeSink {
                connection: link.connection.clone(),
                budget: Arc::clone(&link.keyframe_budget),
                counters: Arc::clone(&self.video.counters),
            };
            // A new pipeline and a new slot: what was shown before the
            // pictures went is never shown as if it were live, and the
            // pipeline asks for the keyframe it starts from.
            let sound = self
                .video
                .pipelines
                .get(&track_id)
                .map(|watch| Arc::clone(&watch.sound))
                .ok_or(VideoError::NoSuchStream)?;
            let pipeline = self.video_receive(track_id, sink, &sound)?;
            if let Some(watch) = self.video.pipelines.get_mut(&track_id) {
                watch.pipeline = Some(pipeline);
            }
        } else {
            lock(&self.video.ingress.routes).unwatch(track_id);
            self.shared.video.clear_frames(self.id, track_id);
            let pipeline = self
                .video
                .pipelines
                .get_mut(&track_id)
                .and_then(|watch| watch.pipeline.take());
            if let Some(pipeline) = pipeline {
                self.video_retire(pipeline);
                // The diagnostics say nothing of a stream that is not
                // decoded any more.
                self.video_report(true);
            }
        }
        self.video_carry();
        Ok(())
    }

    /// Asks the server for what each watched stream is to carry now: its
    /// frames, its sound alone, or nothing
    /// ([`crate::video::watch::carried`]).
    fn video_carry(&mut self) {
        let muted = self.shared.audio.muted_streams(self.id);
        let wanted: Vec<(u32, Carried)> = self
            .video
            .pipelines
            .iter()
            .map(|(track_id, watch)| {
                let stream = self.state.streams.get(*track_id);
                let has_sound = stream.is_some_and(|stream| stream.audio_track.is_some());
                let sound_muted = stream.is_some_and(|stream| muted.contains(&stream.user_id));
                (
                    *track_id,
                    carried(watch.pipeline.is_some(), has_sound, sound_muted),
                )
            })
            .collect();
        for (track_id, wanted) in wanted {
            self.video.carry(track_id, wanted);
        }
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
        let outflow = Arc::new(Outflow::default());
        self.shared.runtime.spawn(egress(
            link.connection.clone(),
            queued,
            Arc::clone(&self.video.counters),
            Arc::clone(&outflow),
        ));
        let preferred = preferred_codec(settings.codec, allowed);
        // The clamp, with the ceilings of the back-off: a share that
        // starts is at its clamp.
        let applied = slot.backoff.applied(&slot.applied);
        // What was asked for, what the roles allow of it and what the
        // share starts with: the three differ, and a share that looks
        // worse than its settings is read from this line first.
        tracing::info!(
            session = self.id.get(),
            share = share_name(kind),
            track,
            source = source_name(&source),
            asked_fps = settings.fps,
            asked_kbps = settings.bitrate_bps / 1000,
            asked_max_height = %Height(settings.max_height),
            scale = ?settings.scale,
            allowed_fps = slot.applied.fps,
            allowed_kbps = slot.applied.bitrate_bps / 1000,
            allowed_max_height = %Height(slot.applied.height_limit()),
            start_fps = applied.fps,
            start_kbps = applied.bitrate_bps / 1000,
            start_max_height = %Height(applied.height_limit()),
            codec = %preferred,
            "a share starts"
        );
        slot.outflow = Some(outflow);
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
            egress: Egress {
                frames,
                announcement,
                counters: Arc::clone(&self.video.counters),
            },
        };
        self.video.jobs.spawn_blocking_on(
            move || JobDone::Share {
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
                // A share that waits for the capture of its sound goes on
                // without it.
                let slot = &mut self.video.slots[kind.index()];
                if matches!(slot.sound, Sound::Starting { .. }) && self.video.jobs.is_empty() {
                    slot.sound = Sound::Off;
                    slot.sound_problem = Some(SoundProblem::Capture(StreamAudioError::Failed(
                        "the capture did not start".into(),
                    )));
                }
            }
            // Music that waits for its capture does not start.
            if self.video.jobs.is_empty() {
                self.music_job_lost();
            }
            return;
        };
        let (kind, generation, result) = match done {
            JobDone::Share {
                kind,
                generation,
                result,
            } => (kind, generation, result),
            JobDone::Sound {
                kind,
                attempt,
                result,
            } => {
                self.video_sound_captured(kind, attempt, result);
                return;
            }
            JobDone::Music { attempt, result } => {
                self.music_captured(attempt, result);
                return;
            }
        };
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
                // The share is live: its sound may start.
                self.video_sound_begin(kind);
                // And the first preview picture of it is due.
                self.video_stills_begin(kind);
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

    // -----------------------------------------------------------------
    // The sound of a share
    // -----------------------------------------------------------------

    /// Starts to give a live share its sound, when its settings ask for
    /// it and it has none: the capture is started on the blocking pool.
    fn video_sound_begin(&mut self, kind: ShareKind) {
        let host = self.shared.video.host();
        let slot = &mut self.video.slots[kind.index()];
        let Some((source, settings)) = &slot.wanted else {
            return;
        };
        if !settings.audio
            || !matches!(slot.sound, Sound::Off)
            || !matches!(slot.machine.phase(), Phase::Live { .. })
        {
            return;
        }
        // A camera has no sound to capture: nothing is missing.
        let Some(scope) = audio_scope(source) else {
            return;
        };
        if host.stream_audio.is_none() {
            slot.sound_problem = Some(SoundProblem::NoCapture);
            return;
        }
        slot.sound_problem = None;
        self.video.sound_attempts = self.video.sound_attempts.wrapping_add(1);
        let attempt = self.video.sound_attempts;
        slot.sound = Sound::Starting { attempt };
        self.video.jobs.spawn_blocking_on(
            move || JobDone::Sound {
                kind,
                attempt,
                result: start_capture(&host, scope),
            },
            &self.shared.runtime,
        );
    }

    /// The capture of a share's sound started, or did not. With a capture
    /// the server is asked for the track of the sound.
    fn video_sound_captured(
        &mut self,
        kind: ShareKind,
        attempt: u64,
        result: Result<Captured, StreamAudioError>,
    ) {
        let connected = self.video.link.is_some();
        let slot = &mut self.video.slots[kind.index()];
        let current = matches!(slot.sound, Sound::Starting { attempt: at } if at == attempt);
        let (true, true, Some(track)) = (current, connected, slot.machine.track()) else {
            // The share ended, or its sound was turned off, while the
            // capture started: what started is nobody's.
            if let Ok(captured) = result {
                self.video_retire(captured);
            }
            return;
        };
        match result {
            Ok(captured) => {
                slot.sound = Sound::Publishing { attempt, captured };
                slot.sound_tries = 0;
                let publish = Body::PublishTrack(v2::PublishTrack {
                    kind: TrackKind::ScreenAudio as i32,
                    linked_track_id: track,
                    ..v2::PublishTrack::default()
                });
                // A job ends where the wire is not at hand: the request
                // leaves at the end of the round. At most one per share
                // waits here.
                self.video.sound_requests.push((kind, attempt, publish));
            }
            Err(error) => {
                tracing::warn!(session = self.id.get(), %error, "the sound of a share cannot be captured");
                slot.sound = Sound::Off;
                slot.sound_problem = Some(SoundProblem::Capture(error));
            }
        }
    }

    /// The server answered the `PublishTrack` of a share's sound.
    pub(super) fn video_sound_published(
        &mut self,
        kind: ShareKind,
        attempt: u64,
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
        let captured = match core::mem::replace(&mut slot.sound, Sound::Off) {
            Sound::Publishing {
                attempt: at,
                captured,
            } if at == attempt => captured,
            other => {
                // The answer to an attempt that was given up: its track,
                // if it got one, goes back.
                slot.sound = other;
                if let Some(track_id) = track {
                    self.video
                        .tell(Body::UnpublishTrack(v2::UnpublishTrack { track_id }));
                }
                return;
            }
        };
        let Some(track) = track else {
            // Asked too soon, as when a share is stopped and started
            // again at once: asked again later, not given up.
            let wait = match &result {
                Err(RequestError::RateLimited { retry_after, .. }) => {
                    Some((*retry_after).clamp(GIVE_BACK_RETRY_MIN, GIVE_BACK_RETRY_MAX))
                }
                Err(RequestError::Busy) => Some(GIVE_BACK_RETRY_MIN),
                Ok(_) | Err(_) => None,
            };
            if let (Some(wait), Some(screen)) = (wait, slot.machine.track())
                && slot.sound_tries < MAX_GIVE_BACK_ATTEMPTS
            {
                slot.sound_tries += 1;
                slot.sound = Sound::Publishing { attempt, captured };
                let publish = Body::PublishTrack(v2::PublishTrack {
                    kind: TrackKind::ScreenAudio as i32,
                    linked_track_id: screen,
                    ..v2::PublishTrack::default()
                });
                self.video
                    .sound_retries
                    .push((Instant::now() + wait, kind, attempt, publish));
                return;
            }
            tracing::warn!(
                session = self.id.get(),
                error = ?result.err(),
                "the server refused the sound of a share"
            );
            slot.sound_problem = Some(SoundProblem::Refused);
            self.video_retire(captured);
            return;
        };
        let Captured { capture, source } = captured;
        match SoundSender::start(
            track,
            source,
            SoundFormat::STREAM,
            self.video.sound_tx.clone(),
            Arc::clone(&self.video.counters.sound),
        ) {
            Ok(sender) => {
                slot.sound = Sound::Live {
                    track,
                    listed: false,
                    capture,
                    sender,
                };
            }
            Err(error) => {
                tracing::warn!(session = self.id.get(), %error, "the sound of a share cannot be encoded");
                slot.sound_problem = Some(SoundProblem::Encoder(error));
                self.video_retire(capture);
                self.video
                    .tell(Body::UnpublishTrack(v2::UnpublishTrack { track_id: track }));
            }
        }
    }

    /// Ends the sound of a share: its capture and its encoder stop. With
    /// `give_back` its track is given back too; a share that ends takes
    /// the track of its sound with it at the server.
    fn video_sound_end(&mut self, kind: ShareKind, give_back: bool) {
        let slot = &mut self.video.slots[kind.index()];
        match core::mem::replace(&mut slot.sound, Sound::Off) {
            Sound::Off | Sound::Starting { .. } => {}
            // The answer finds the attempt gone and gives the track back.
            Sound::Publishing { captured, .. } => self.video_retire(captured),
            Sound::Live {
                track,
                mut capture,
                sender,
                ..
            } => {
                capture.stop();
                // Both join a thread when dropped.
                self.video_retire((capture, sender));
                if give_back {
                    self.video
                        .tell(Body::UnpublishTrack(v2::UnpublishTrack { track_id: track }));
                }
            }
        }
        self.video.stale = true;
    }

    /// Sends the packets of a share's sound that the encoder handed over:
    /// `first`, and what else waits, up to [`STREAM_AUDIO_SEND_BATCH`].
    pub(super) fn video_sound_send(&mut self, live: &Live, first: AudioPacket) {
        let mut packet = first;
        for taken in 1..=STREAM_AUDIO_SEND_BATCH {
            // Only what belongs to the track the sound has now: a packet
            // of a share that ended waited in the queue. The music of the
            // session leaves here too.
            let current = self.video.slots.iter().any(|slot| {
                matches!(slot.sound, Sound::Live { track, .. } if track == packet.header.track.0)
            }) || self.video.music.sends(packet.header.track.0);
            // A member the server muted is not forwarded: nothing leaves.
            let sent = current
                && !self.state.me.server_muted
                && self.media.send_stream_audio(&live.connection, &packet);
            bump(if sent {
                &self.video.counters.sound_packets_sent
            } else {
                &self.video.counters.sound_packets_withheld
            });
            if taken == STREAM_AUDIO_SEND_BATCH {
                break;
            }
            match self.video.sound_rx.try_recv() {
                Ok(next) => packet = next,
                Err(_) => break,
            }
        }
    }

    /// Sends the requests for the tracks of the shares' sound.
    fn video_sound_pump(&mut self, live: &mut Live) {
        for (kind, attempt, body) in core::mem::take(&mut self.video.sound_requests) {
            self.send(
                live,
                body,
                String::new(),
                Answer::VideoSound { kind, attempt },
            );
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
            // pipeline could not bring it under: a picture on the GPU of a
            // source that gave no scaler, or whose scaler was given up
            // (`parties_video::scale`). Every other picture is scaled under
            // the height before it is announced.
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
    /// shares, and frames of them the server refused.
    pub(super) fn video_event(&mut self, body: &event::Body) {
        match body {
            event::Body::SubscriberChanged(changed) => self.video_subscriber_changed(changed),
            event::Body::FramesRefused(refused) => self.video_frames_refused(refused),
            _ => {}
        }
    }

    fn video_subscriber_changed(&mut self, changed: &v2::SubscriberChanged) {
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

    /// The server refused frames of a share for a limit of the member's
    /// roles (`FramesRefused`). The pipeline takes it like a stream it saw
    /// stopped, once for the same frames; the reason waits for the step of
    /// the back-off ([`SessionTask::video_hold_back`]).
    fn video_frames_refused(&mut self, refused: &v2::FramesRefused) {
        let counters = &self.video.counters;
        let share = self.video.slots.iter_mut().find_map(|slot| {
            if slot.machine.track() != Some(refused.track_id) {
                return None;
            }
            let pipeline = slot.running.as_ref()?.pipeline.handle();
            Some((slot, pipeline))
        });
        let Some((slot, pipeline)) = share else {
            // Not a track this session sends frames of: a server that gets
            // its publishers wrong, or a share that ended a moment ago.
            bump(&counters.refusal_events_unknown);
            return;
        };
        bump(&counters.refusal_events);
        counters
            .frames_refused_told
            .fetch_add(u64::from(refused.count), Ordering::Relaxed);
        slot.server_reason = Some((ServerReason::from_wire(refused.reason), now_us()));
        pipeline.on_refusal_reported(refused.last_frame_seq);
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
        slot.outflow = None;
        slot.backoff = LimitBackoff::new();
        slot.holds_seen = 0;
        slot.step_due = None;
        slot.server_reason = None;
        slot.asked = 0;
        slot.retry_at = None;
        slot.listed = false;
        slot.told = None;
        slot.sound_problem = None;
        slot.stills.stop();
        let ran = slot.running.take();
        let was_running = ran.is_some();
        if let Some(running) = ran {
            self.video_retire(running);
        }
        // The track of the sound ends with the share's at the server.
        self.video_sound_end(kind, false);
        if let Some(track) = track {
            self.shared.video.clear_frames(self.id, track);
            self.video.viewers.remove(&track);
        }
        if let Some(reason) = reason {
            tracing::info!(
                session = self.id.get(),
                share = share_name(kind),
                track,
                ?reason,
                "a share ended"
            );
            self.batch.push(Change::ShareEnded { kind, reason });
        }
        self.video.stale = true;
        if was_running {
            // The diagnostics say nothing of a share that is over, also
            // when it was the last thing the session shared or watched and
            // no tick samples them any more.
            self.video_report(true);
        }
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
            if let Some(pipeline) = watch.pipeline {
                self.video_retire(pipeline);
            }
            // The diagnostics say nothing of a stream that is not watched
            // any more, also when it was the last thing the session shared
            // or watched and no tick samples them any more: a reader must
            // not take its last numbers for a stream that is still decoded.
            self.video_report(true);
        }
        // The voice stops routing its sound.
        self.video.watched_generation = self.video.watched_generation.wrapping_add(1);
        self.media_stale = true;
        self.video.stale = true;
    }

    /// The room or the connection is gone: every share and every
    /// subscription ends. The server ended its side of them already. With
    /// a reason the end of each share is told at once; without one the
    /// shares that ended are returned, for the caller to tell.
    fn video_end_all(&mut self, reason: Option<&ShareEnd>) -> Vec<ShareKind> {
        let mut ended = Vec::new();
        for kind in ShareKind::ALL {
            let slot = &mut self.video.slots[kind.index()];
            let track = slot.machine.track();
            let ran = slot.machine.reset();
            if ran && reason.is_none() {
                ended.push(kind);
            }
            let announced = reason.filter(|_| ran).cloned();
            self.video_end_slot(kind, track, announced);
        }
        // Music belongs to its room and its connection like a share.
        self.music_room_ended(matches!(reason, Some(ShareEnd::Disconnected)));
        for track_id in self.video.watches.clear() {
            self.video_drop_watch(track_id);
        }
        lock(&self.video.ingress.routes).clear();
        self.video.viewers.clear();
        ended
    }

    /// Tells what the reading of a leave settled: the leave of the room
    /// first, then the shares that ended.
    fn video_tell_departure(&mut self, settled: Settled) {
        if let Some(left) = settled.left {
            self.batch.push(Change::LeftRoom {
                channel_id: left.channel_id,
                name: left.name,
                to: left.to,
                cause: left.cause,
                shares: left.shares,
            });
        }
        for (kind, reason) in settled.shares {
            self.batch.push(Change::ShareEnded { kind, reason });
        }
    }

    // -----------------------------------------------------------------
    // What the room is told this client decodes
    // -----------------------------------------------------------------

    /// The codecs a `JoinVoice` of the session itself tells the room:
    /// those the caller gave, adjusted to the host's hardware decoders
    /// (`video::capability`). A caller that gave none gets none: the room
    /// gives such a member H.264.
    pub(super) fn video_decode_codecs(&self) -> Vec<i32> {
        let given = codec_set(&self.decode_codecs);
        if given.is_empty() {
            return self.decode_codecs.clone();
        }
        let told = self.shared.video.host().offer.adjust(given);
        codecs_to_wire(told)
            .into_iter()
            .map(|codec| codec as i32)
            .collect()
    }

    /// Once a round, in a voice room of a host with codecs only hardware
    /// decodes: starts the probes that are due, withdraws a codec a
    /// watched stream of which cannot be decoded, and tells the room again
    /// when what it was told differs from what is decoded now. Nothing of
    /// this runs outside a voice room: an idle client probes nothing.
    pub(super) fn video_codecs(&mut self, live: &mut Live) {
        let host = self.shared.video.host();
        let offer = &host.offer;
        let Some(channel_id) = self.video.channel else {
            return;
        };
        if !offer.governs() {
            return;
        }
        offer.probe_due();
        for watch in self.video.pipelines.values() {
            if let Some(codec) = watch
                .pipeline
                .as_ref()
                .and_then(ReceivePipeline::undecodable)
            {
                offer.withdraw(codec);
            }
        }
        // A join or a leave under way says what it says; an announcement
        // under way is waited for; a refused one waits a little.
        if self.video.moving
            || self.codecs_announcing
            || self.codecs_retry_at.is_some_and(|at| Instant::now() < at)
        {
            return;
        }
        self.codecs_retry_at = None;
        let codecs = self.video_decode_codecs();
        if codec_set(&codecs).is_empty() || self.codecs_told == Some(codec_set(&codecs)) {
            return;
        }
        let join = Body::JoinVoice(v2::JoinVoice {
            channel_id,
            decode_codecs: codecs,
            self_muted: self.state.voice.muted,
            self_deafened: self.state.voice.deafened,
        });
        self.codecs_announcing = true;
        self.send(live, join, String::new(), Answer::Announce);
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
            // Never above the clamp, and below it while the server's
            // refusals hold the share back.
            applied: slot.backoff.applied(&slot.applied),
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
        if now != told {
            tracing::info!(
                session = self.id.get(),
                share = share_name(kind),
                asked_fps = settings.fps,
                asked_kbps = settings.bitrate_bps / 1000,
                allowed_kbps = slot.applied.bitrate_bps / 1000,
                fps = now.applied.fps,
                kbps = now.applied.bitrate_bps / 1000,
                max_height = %Height(now.applied.height_limit()),
                was_fps = told.applied.fps,
                was_kbps = told.applied.bitrate_bps / 1000,
                was_max_height = %Height(told.applied.height_limit()),
                scale = ?now.scale,
                codec = %now.preferred,
                "the settings of a share changed"
            );
        }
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
        let now = self.since_origin();
        if channel != self.video.channel {
            // A share goes into the room the user is in, and stays there.
            let ended = self.video_end_all(None);
            let from = self.video.channel.map(|id| {
                let name = self
                    .state
                    .channels
                    .get(id)
                    .map(|room| room.name.clone())
                    .unwrap_or_default();
                (id, name)
            });
            let gone = self
                .video
                .channel
                .is_some_and(|id| !self.state.channels.contains(id));
            let settled = self
                .departure
                .room_changed(from, channel, gone, &ended, now);
            self.video_tell_departure(settled);
            self.video.channel = channel;
            self.video.moving = false;
        }
        // A leave that waited for the room to go, or a track that ended
        // alone, is explained by now.
        let channels = &self.state.channels;
        let settled = self.departure.poll(|id| channels.contains(id), now);
        self.video_tell_departure(settled);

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
                // that the session left its room: during a join or a leave
                // of the session's own, that is why; otherwise the share
                // stops now, and the events that follow say why.
                match self.departure.own() {
                    Some(cause) => {
                        self.video_end_slot(kind, Some(track), Some(ShareEnd::LeftRoom(cause)));
                    }
                    None => {
                        self.video_end_slot(kind, Some(track), None);
                        self.departure.track_ended(kind, now);
                    }
                }
            }
        }

        // The sound of a share whose track the server ended: the share
        // goes on without it.
        for kind in ShareKind::ALL {
            let slot = &mut self.video.slots[kind.index()];
            let Sound::Live { track, listed, .. } = &mut slot.sound else {
                continue;
            };
            if self.state.tracks.contains(*track) {
                *listed = true;
            } else if *listed {
                slot.sound_problem = Some(SoundProblem::Refused);
                self.video_sound_end(kind, false);
            }
        }

        // The music, whose track the server ended or whose limit fell.
        self.music_sync(channel);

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
        // A watched stream got its sound, lost it, or was muted.
        self.video_carry();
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
                        pictures: self
                            .video
                            .pipelines
                            .get(&track_id)
                            .is_some_and(|watch| watch.pipeline.is_some()),
                        viewers: own.then(|| {
                            let viewers = self.video.viewers.get(&track_id);
                            u32::try_from(viewers.map_or(0, BTreeSet::len)).unwrap_or(u32::MAX)
                        }),
                        watch: match self.video.watches.get(track_id) {
                            None => WatchState::NotWatching,
                            Some(Watching::Subscribing) => WatchState::Subscribing,
                            Some(Watching::Confirmed) => WatchState::Watching,
                        },
                        preview_version: track.preview_version,
                        preview: self.video.previews.held(track_id),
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
        // The preview of a stream leaves with it.
        self.video
            .previews
            .keep(|track_id| wanted.contains_key(&track_id));
        for (track_id, stream) in wanted {
            // At most `MAX_STREAM_ROWS` rows: the table is never full.
            if let Ok(Some(row)) = self.state.streams.upsert(track_id, stream) {
                self.batch
                    .push(Change::Stream(Row::Upserted(track_id, row)));
            }
        }
        // The pictures of a watched stream keep time with its sound: each
        // pipeline is told which track that is, or that there is none.
        for (track_id, watch) in &self.video.pipelines {
            let sound = self.state.streams.get(*track_id);
            watch
                .sound
                .set_track(sound.and_then(|stream| stream.audio_track));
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
                    sound: slot.sound_state(),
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
        self.music_row();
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
        self.video_sound_pump(live);
        self.music_pump(live);
        self.video_previews_pump(live);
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
            // What a watched stream is to carry changed since: sent again,
            // this would undo it.
            || self.video.carry_overtaken(&again)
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
        self.music_tick();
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
        // So is the sound of a share, unless its attempt was given up.
        let mut waiting = Vec::new();
        for (due, kind, attempt, body) in core::mem::take(&mut self.video.sound_retries) {
            let current = matches!(
                self.video.slots[kind.index()].sound,
                Sound::Publishing { attempt: at, .. } if at == attempt
            );
            if !current {
                continue;
            }
            if due <= now {
                self.video.sound_requests.push((kind, attempt, body));
            } else {
                waiting.push((due, kind, attempt, body));
            }
        }
        self.video.sound_retries = waiting;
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
                continue;
            }
            self.video_hold_back(kind);
            self.video_still_tick(kind, now);
        }
        for pipeline in self
            .video
            .pipelines
            .values()
            .filter_map(|watch| watch.pipeline.as_ref())
        {
            pipeline.set_rtt(rtt_us);
        }
        self.video_log(now);
        self.video_report(false);
    }

    /// Writes one line per share and per watched stream to the log every
    /// [`VIDEO_LOG_INTERVAL`]: the frames at each stage since the start,
    /// the rates of the last second, the rhythm of the source's
    /// deliveries and the bitrates asked for, allowed, aimed at and
    /// reached. Where a stream loses its frames or its bits is read from
    /// two such lines.
    fn video_log(&mut self, now: Instant) {
        if self
            .video
            .logged_at
            .is_some_and(|at| now.duration_since(at) < VIDEO_LOG_INTERVAL)
        {
            return;
        }
        self.video.logged_at = Some(now);
        for kind in ShareKind::ALL {
            let slot = &self.video.slots[kind.index()];
            let (Some(running), Some((_, settings))) = (&slot.running, &slot.wanted) else {
                self.video.logged[kind.index()] = None;
                continue;
            };
            let stats = running.pipeline.stats();
            // Over the time since the line before, as the counts are; a
            // share that started anew since counts from nothing again.
            let (moving, fps_moving) = self.video.logged[kind.index()]
                .filter(|before| {
                    before.at_us <= stats.at_us && before.frames_delivered <= stats.frames_delivered
                })
                .map_or((stats.moving_share, stats.fps_moving), |before| {
                    stats.moving_since(&before)
                });
            self.video.logged[kind.index()] = Some(stats);
            tracing::info!(
                session = self.id.get(),
                share = share_name(kind),
                size = %Size(stats.width, stats.height),
                encoder = %stats.encoder.map_or_else(
                    || String::from("none"),
                    |info| format!("{} {}", info.backend, info.codec)
                ),
                fps_asked = settings.fps,
                fps_target = stats.target_fps,
                fps_source = %Rate(stats.fps_delivered),
                fps_paced = %Rate(stats.fps_captured),
                fps_sent = %Rate(stats.fps_sent),
                // The rhythm of the source: for how much of the time
                // since the line before it moved and the rate of the
                // share over that part; the time between two deliveries
                // (median, 95th percentile, longest, without the gaps it
                // stood still in) and on whose clock; how long a picture
                // waited for the capture thread. `unknown`: the source
                // does not tell.
                moving_pct = %Rate(moving * 100.0),
                fps_moving = %Rate(fps_moving),
                interval_ms_p50 = %Millis(stats.delivery.interval_p50_us),
                interval_ms_p95 = %Millis(stats.delivery.interval_p95_us),
                interval_ms_max = %Millis(stats.delivery.interval_max_us),
                interval_clock = if stats.delivery.composed_clock { "system" } else { "pickup" },
                lag_ms_p50 = %Known(stats.delivery.lag_p50_us.map(Millis)),
                lag_ms_p95 = %Known(stats.delivery.lag_p95_us.map(Millis)),
                delivered = stats.frames_delivered,
                // Since the start: deliveries within 4 ms of the one
                // before, gaps of more than 100 ms and the seconds in
                // them, deliveries a newer one replaced before the
                // capture thread took them, deliveries of which under
                // 1 % of the picture changed and of which nothing did.
                close = stats.delivery.close,
                stills = stats.delivery.stills,
                still_s = %Rate(stats.delivery.still_us as f64 / 1e6),
                merged = stats.delivery.merged,
                small = %Known(stats.delivery.small),
                unchanged = %Known(stats.delivery.unchanged),
                paced = stats.frames_paced,
                held = stats.frames_held,
                stalls = stats.pacer_stalls,
                submitted = stats.frames_submitted,
                encoded = stats.frames_encoded,
                sent = stats.frames_sent,
                keyframes = stats.keyframes_sent,
                dropped = stats.drops.total(),
                kbps_asked = settings.bitrate_bps / 1000,
                kbps_allowed = slot.applied.bitrate_bps / 1000,
                kbps_ceiling = stats.target_bitrate_bps / 1000,
                kbps_encoder = stats.controller.bitrate_bps / 1000,
                kbps_sent = stats.bitrate_sent_bps as u64 / 1000,
                queue_ms = stats.controller.queue_delay_ms,
                encode_ms = %Rate(stats.encode_mean_us as f64 / 1000.0),
                "share"
            );
        }
        for (track, watch) in &self.video.pipelines {
            let Some(pipeline) = &watch.pipeline else {
                continue;
            };
            let stats = pipeline.stats();
            tracing::info!(
                session = self.id.get(),
                track,
                size = %Size(stats.width, stats.height),
                decoder = %stats.decoder.map_or_else(
                    || String::from("none"),
                    |info| format!("{} {}", info.backend, info.codec)
                ),
                fps_received = %Rate(stats.fps_received),
                fps_decoded = %Rate(stats.fps_decoded),
                received = stats.frames_received,
                keyframes = stats.keyframes_received,
                decoded = stats.pictures_decoded,
                dropped = stats.drops.total(),
                lost = stats.frames_lost,
                freezes = stats.freezes,
                kbps_received = stats.bitrate_received_bps as u64 / 1000,
                jitter_ms = stats.router.jitter_us / 1000,
                playout_ms = stats.router.playout_delay_us / 1000,
                decode_ms = %Rate(stats.decode_mean_us as f64 / 1000.0),
                "watched stream"
            );
        }
    }

    /// Answers the refusals of the server for a share that runs: one step
    /// of its back-off for each hold its pipeline began, and a step back
    /// up when it has been quiet for long enough.
    ///
    /// The step of a hold is made once the server has said what it
    /// refused for, or [`LIMIT_REASON_WAIT`] after the hold was seen: the
    /// stop of a stream may be heard a moment before the event. The
    /// pipeline holds for a second at least, so the lower target reaches
    /// the encoder before the keyframe that ends the hold.
    fn video_hold_back(&mut self, kind: ShareKind) {
        let Some(channel) = self.video.channel else {
            return;
        };
        let limits = self.video_limits(channel);
        let now = now_us();
        let slot = &mut self.video.slots[kind.index()];
        let Some(running) = &slot.running else {
            return;
        };
        let holds = running.pipeline.refusal_episodes();
        if holds != slot.holds_seen {
            slot.holds_seen = holds;
            slot.step_due
                .get_or_insert(now.saturating_add(micros(LIMIT_REASON_WAIT)));
        }
        // The server's word, while it is about this hold: the server says
        // at most one a second.
        let told = slot
            .server_reason
            .filter(|(_, at)| now.saturating_sub(*at) <= micros(FRAMES_REFUSED_INTERVAL))
            .map(|(told, _)| told);
        let tell = match slot.step_due {
            None => slot.backoff.recover(&slot.applied, now),
            Some(due) if told.is_none() && now < due => false,
            Some(_) => {
                slot.step_due = None;
                slot.server_reason = None;
                // What the share had sent when the hold began, and the
                // frame it saw stopped about then, if it saw one.
                let began = running.pipeline.refusal_episode_us();
                let confirmed = slot.announcement.as_ref().map_or(0, |announcement| {
                    announcement.confirmed.load(Ordering::Acquire)
                });
                let (bitrate_bps, fps, stopped) =
                    slot.outflow.as_ref().map_or((0, 0, None), |outflow| {
                        let (bitrate_bps, fps) = outflow.measure(began);
                        let seen = began.saturating_sub(micros(LIMIT_REASON_WAIT));
                        (bitrate_bps, fps, outflow.stopped_since(seen))
                    });
                let evidence = Evidence {
                    bitrate_bps,
                    fps,
                    stopped: stopped.map(|frame| StoppedFrame {
                        height: frame.height,
                        announced: frame.format == confirmed,
                    }),
                    reason: told,
                };
                let cause = classify(&evidence, &limits);
                match slot.backoff.on_refusal(cause, &slot.applied, now) {
                    Step::Lowered => true,
                    Step::Struck => false,
                    // Refused again and again with nothing left to lower:
                    // the share cannot get under the limit.
                    Step::End(limit) => {
                        self.video_end_share(kind, ShareEnd::Limit(limit));
                        return;
                    }
                }
            }
        };
        if tell {
            self.video_tell_pipeline(kind);
        }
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
                let running = slot.running.as_ref()?;
                Some(SentStream {
                    track_id: slot.machine.track()?,
                    kind,
                    stats: running.pipeline.stats(),
                    // Two numbers the tee keeps of every picture: asking
                    // for them does not turn the preview on.
                    captured: running.preview.captured_size(),
                })
            })
            .collect();
        let watched = self
            .video
            .pipelines
            .iter()
            .filter_map(|(track_id, watch)| {
                let stream = self.state.streams.get(*track_id)?;
                // A stream whose pictures are off has no statistics: it
                // is not decoded.
                Some(WatchedStream {
                    track_id: *track_id,
                    kind: stream.kind,
                    user_id: stream.user_id,
                    stats: watch.pipeline.as_ref()?.stats(),
                })
            })
            .collect();
        let ceilings = ShareKind::ALL
            .into_iter()
            .filter_map(|kind| {
                let slot = &self.video.slots[kind.index()];
                slot.running.as_ref()?;
                let (bitrate_bps, fps) = slot.backoff.ceiling(&slot.applied);
                Some(ShareCeiling {
                    kind,
                    configured: slot.applied,
                    bitrate_bps,
                    fps,
                    refusals: slot.backoff.episodes(),
                })
            })
            .collect();
        let previews = ShareKind::ALL
            .into_iter()
            .filter_map(|kind| {
                let running = self.video.slots[kind.index()].running.as_ref()?;
                Some(SharePreview {
                    kind,
                    stats: running.preview.stats(),
                })
            })
            .collect();
        let sample = VideoDiagnostics {
            sent,
            watched,
            counters: self.video.counters.snapshot(),
            ceilings,
            previews,
        };
        self.video_diagnostics.send_if_modified(|current| {
            if **current == sample {
                return false;
            }
            *current = Arc::new(sample);
            true
        });
    }

    /// Publishes the counters as they are now, between two samples: for
    /// what is counted while nothing else of the video changes, such as a
    /// preview picture that was sent or fetched by a session that neither
    /// shares nor watches. The statistics keep their sample and its time:
    /// the next one is due when it was.
    fn video_report_counters(&mut self) {
        let counters = self.video.counters.snapshot();
        self.video_diagnostics.send_if_modified(|current| {
            if current.counters == counters {
                return false;
            }
            *current = Arc::new(VideoDiagnostics {
                counters,
                ..VideoDiagnostics::clone(current)
            });
            true
        });
    }
}

#[cfg(test)]
mod tests {
    use parties_proto::media::{VideoCodecId, VideoFlags, VideoLayer};
    use parties_video::FrameCompletion;

    use super::*;

    #[test]
    fn what_is_no_limit_or_not_known_is_written_in_words() {
        // The log of a share said `allowed_max_height=65534` of a member
        // whose roles limit no height: the bound of what a frame can
        // announce is not a height.
        let unlimited = AppliedSettings {
            fps: 60,
            bitrate_bps: 2_000_000,
            max_height: crate::video::share::MAX_ANNOUNCED_SIDE,
        };
        assert_eq!(Height(unlimited.height_limit()).to_string(), "none");
        let limited = AppliedSettings {
            max_height: 1080,
            ..unlimited
        };
        assert_eq!(Height(limited.height_limit()).to_string(), "1080");
        assert_eq!(Height(None).to_string(), "none");
        // And what a source does not tell is not a number either.
        assert_eq!(Known(Some(Millis(1_240))).to_string(), "1.2");
        assert_eq!(Known(Some(57_u64)).to_string(), "57");
        assert_eq!(Known::<u64>(None).to_string(), "unknown");
    }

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

    #[test]
    fn a_share_counts_what_it_sent_before_a_refusal() {
        let outflow = Outflow::default();
        // Three seconds of thirty frames a second, 5 000 bytes each.
        for index in 0..90_i64 {
            outflow.sent(5_000, index * 33_333);
        }
        // The bits of the last two seconds, the frames of the last one.
        let now = 90 * 33_333 - 1;
        assert_eq!(outflow.measure(now), (1_200_000, 30));
        // The numbers of a moment that is past can still be read, for the
        // step that is made a moment after its refusal: what left after
        // that moment does not count.
        assert_eq!(outflow.measure(now - 500_000), (1_200_000, 30));
        for index in 90..120_i64 {
            outflow.sent(50_000, index * 33_333);
        }
        assert_eq!(outflow.measure(now), (1_200_000, 30));
        assert_eq!(outflow.measure(120 * 33_333), (6_600_000, 30));

        // A share that has only just begun is measured over the whole
        // window, as the server's budget is.
        let outflow = Outflow::default();
        for index in 0..10_i64 {
            outflow.sent(25_000, index * 10_000);
        }
        assert_eq!(outflow.measure(100_000), (1_000_000, 10));
        // A hold: nothing left for a second and a half.
        assert_eq!(outflow.measure(1_600_000), (1_000_000, 0));
        assert_eq!(outflow.measure(2_200_000), (0, 0));

        // The count is bounded, whatever is sent.
        for _ in 0..1_000 {
            outflow.sent(1, 200_000);
        }
        assert_eq!(lock(&outflow.count).sent.len(), MAX_COUNTED_FRAMES);
    }

    #[test]
    fn a_share_remembers_the_last_frame_it_saw_stopped() {
        let outflow = Outflow::default();
        assert_eq!(outflow.stopped_since(0), None);
        let small = header(VideoCodecId::H264, 320, 180);
        outflow.stopped(&small, 1_000);
        outflow.stopped(&header(VideoCodecId::H264, 640, 360), 2_000);
        let last = SeenStop {
            at_us: 2_000,
            height: 360,
            format: format_key(&header(VideoCodecId::H264, 640, 360)),
        };
        assert_eq!(outflow.stopped_since(1_500), Some(last));
        assert_eq!(outflow.stopped_since(2_000), Some(last));
        // A stop of an earlier hold says nothing of this one.
        assert_eq!(outflow.stopped_since(2_001), None);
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
