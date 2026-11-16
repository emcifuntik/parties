//! Scriptable peers: a publisher and a viewer.
//!
//! Both are what `tests/video_network_test.cpp` and
//! `tests/voice_congestion_test.cpp` put on the two ends of the C++ server,
//! on the logic of `parties-media`:
//!
//! - A [`Publisher`] sends voice (50 datagrams a second, sized like Opus)
//!   and synthetic video: one stream per frame, admitted and sized by a
//!   `VideoSendController` that is fed with the connection's statistics.
//!   Its "encoder" is the constant-bitrate model of the C++ test: every
//!   frame is `bitrate / fps` bytes, a keyframe three frames' worth, and
//!   keyframes come on request with a cooldown of one second.
//! - A [`Viewer`] runs the receive router (reorder buffers, paced keyframe
//!   requests, playout clock) into a decoder model that needs a keyframe to
//!   start and every delta frame in order, and records what it could
//!   decode and what it heard.
//!
//! Every media payload starts with the time it was sent, read from
//! [`crate::clock::now_us`], so that a receiver in the same process knows
//! how long it took.

use core::net::SocketAddr;
use core::time::Duration;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use parties_media::{
    ConnectionStatsSample, DatagramBacklogLimits, VIDEO_KEYFRAME_INTERVAL_MS,
    VIDEO_KEYFRAME_REQUEST_COOLDOWN_MS, VIDEO_MAX_BITRATE, VIDEO_MIN_BITRATE, VideoReceiveRouter,
    VideoReceiveRouterConfig, VideoReceiveSink, VideoSendController, VideoSendControllerConfig,
    VideoSendStats,
};
use parties_proto::bytes::{BufMut, Bytes, BytesMut};
use parties_proto::ids::TrackId;
use parties_proto::media::{
    AudioDatagram, AudioFlags, AudioHeader, Datagram, KeyframeReason, KeyframeRequest,
    VideoCodecId, VideoFlags, VideoFrameHeader, VideoLayer, VideoStreamHeader,
};
use parties_proto::v2::{
    ClientFrame, LinkReport, LinkReportResult, PublishTrack, Response, ServerFrame, Subscribe,
    TrackKind, UpdateProfile, VideoCodec, client_frame, response, server_frame,
};
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;

use crate::clock::{self, now_us};
use crate::dgram::{DatagramOut, DatagramOutStats, DatagramPolicy};
use crate::frames::{FrameSendStats, SendOutcome, send_frame};
use crate::metrics::{
    DecodedFrame, Samples, VideoReport, VoicePacket, VoiceReport, video_report, voice_report,
};
use crate::server::micros;
use crate::stack::{
    ClientEndpointGuard, Conn, ControlRx, ControlTx, PathStats, ServerPin, StackConfig, StackError,
    connect,
};

/// How often a voice datagram is sent: every 20 ms, 50 a second.
pub const VOICE_INTERVAL_US: i64 = 20_000;

/// The bytes of a voice payload unless a scenario sets another: 80, an Opus
/// frame of 20 ms at 32 kbit/s.
pub const DEFAULT_VOICE_PAYLOAD: usize = 80;

/// The frame rate of the synthetic video: 60, as in
/// `tests/video_network_test.cpp`.
pub const VIDEO_FPS: u32 = 60;

/// The smallest synthetic frame, in bytes (`std::max(size_t{200}, ...)` in
/// `Sharer::run`).
pub const MIN_FRAME_BYTES: usize = 200;

/// How many frames' worth of bytes a keyframe of the encoder model has.
pub const KEYFRAME_FRAMES: usize = 3;

/// How often the publisher reads the connection's statistics, in
/// microseconds: 50 ms, as `Sharer::run`.
pub const STATS_INTERVAL_US: i64 = 50_000;

/// How often a viewer ticks its receive router, in microseconds: 5 ms, as
/// the ticker of the C++ `Viewer`.
pub const VIEWER_TICK_US: i64 = 5_000;

/// How often a viewer tells its router the round-trip time, in
/// microseconds: once a second.
pub const VIEWER_RTT_INTERVAL_US: i64 = 1_000_000;

/// How many receive events may wait for a viewer's router. A frame stream
/// that finds the queue full waits, which holds its stream open: the bound
/// pushes back on the transport instead of growing.
pub const VIEWER_EVENT_QUEUE: usize = 1024;

/// How many bytes a publisher hands to a bulk stream at a time.
pub const BULK_CHUNK: usize = 16 * 1024;

/// The bytes of the send time a media payload starts with.
const SEND_TIME_LEN: usize = 8;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The send time a media payload starts with.
fn send_time(payload: &[u8]) -> Option<i64> {
    let bytes: [u8; SEND_TIME_LEN] = payload.get(..SEND_TIME_LEN)?.try_into().ok()?;
    Some(i64::from_le_bytes(bytes))
}

// ---------------------------------------------------------------------------
// The control stream of a peer
// ---------------------------------------------------------------------------

struct ControlInner {
    tx: ControlTx<ClientFrame>,
    rx: ControlRx<ServerFrame>,
    next_id: u32,
}

/// The control stream of a peer: one request at a time, each answered by
/// its response.
pub struct ControlClient {
    inner: tokio::sync::Mutex<ControlInner>,
}

impl core::fmt::Debug for ControlClient {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("ControlClient").finish_non_exhaustive()
    }
}

impl ControlClient {
    fn new(tx: ControlTx<ClientFrame>, rx: ControlRx<ServerFrame>) -> Self {
        Self {
            inner: tokio::sync::Mutex::new(ControlInner { tx, rx, next_id: 1 }),
        }
    }

    /// Sends a request and waits for its response. Events that arrive
    /// meanwhile are dropped: the test server sends none.
    ///
    /// # Errors
    ///
    /// A [`StackError`] when the stream or the connection failed.
    pub async fn request(&self, body: client_frame::Body) -> Result<Response, StackError> {
        let mut inner = self.inner.lock().await;
        let request_id = inner.next_id;
        inner.next_id = inner.next_id.wrapping_add(1);
        inner
            .tx
            .send(&ClientFrame {
                request_id,
                reason: String::new(),
                body: Some(body),
            })
            .await?;
        loop {
            match inner.rx.next().await? {
                Some(ServerFrame {
                    kind: Some(server_frame::Kind::Response(response)),
                }) if response.request_id == request_id => return Ok(response),
                Some(_) => {}
                None => return Err(StackError::Closed("the control stream ended".to_owned())),
            }
        }
    }

    /// Asks the server for its view of the link toward this peer.
    ///
    /// # Errors
    ///
    /// A [`StackError`] when the stream or the connection failed.
    pub async fn link_report(&self) -> Result<LinkReportResult, StackError> {
        match self
            .request(client_frame::Body::LinkReport(LinkReport {}))
            .await?
            .payload
        {
            Some(response::Payload::LinkReport(report)) => Ok(report),
            _ => Err(StackError::Protocol("a link report")),
        }
    }
}

/// One answered round trip on the control stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Ping {
    /// When the answer arrived, in microseconds.
    pub answered_us: i64,
    /// How long the round trip took, in microseconds.
    pub rtt_us: i64,
}

/// The round trips of a peer's control stream.
#[derive(Clone, Debug, Default)]
pub struct PingLog {
    /// The answered ones, in order.
    pub answered: Samples<Ping>,
    /// When the request that is still unanswered was sent, if one is.
    pub outstanding_since_us: Option<i64>,
}

/// Probes a control stream with one request at a time, the next one
/// `interval` after the last was sent or as soon as that one is answered,
/// whichever is later: the keep-alive ping of the C++ client. Dropping it
/// stops the probing.
#[derive(Debug)]
pub struct Pinger {
    log: Arc<Mutex<PingLog>>,
    task: JoinHandle<()>,
}

impl Pinger {
    /// Starts probing. Must be called inside the peer's runtime.
    #[must_use]
    pub fn start(control: Arc<ControlClient>, interval: Duration) -> Self {
        let log = Arc::new(Mutex::new(PingLog::default()));
        let task_log = Arc::clone(&log);
        let interval_us = i64::try_from(interval.as_micros()).unwrap_or(i64::MAX);
        let task = tokio::spawn(async move {
            loop {
                let sent_us = now_us();
                lock(&task_log).outstanding_since_us = Some(sent_us);
                if control.link_report().await.is_err() {
                    return;
                }
                let answered_us = now_us();
                {
                    let mut log = lock(&task_log);
                    log.outstanding_since_us = None;
                    log.answered.push(Ping {
                        answered_us,
                        rtt_us: answered_us - sent_us,
                    });
                }
                clock::sleep_until_us(sent_us.saturating_add(interval_us)).await;
            }
        });
        Self { log, task }
    }

    /// The round trips so far.
    #[must_use]
    pub fn log(&self) -> PingLog {
        lock(&self.log).clone()
    }
}

impl Drop for Pinger {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// Connects, announces `label` and returns the pieces of a peer.
async fn join(
    stack: &StackConfig,
    server: SocketAddr,
    pin: &ServerPin,
    label: &str,
    user_seed: u8,
) -> Result<(Conn, Arc<ControlClient>, ClientEndpointGuard), StackError> {
    let session = connect(stack, server, pin, user_seed).await?;
    let control = Arc::new(ControlClient::new(session.control_tx, session.control_rx));
    control
        .request(client_frame::Body::UpdateProfile(UpdateProfile {
            display_name: Some(label.to_owned()),
            picture_sha512: None,
        }))
        .await?;
    Ok((session.conn, control, session.endpoint))
}

// ---------------------------------------------------------------------------
// The publisher
// ---------------------------------------------------------------------------

/// How a [`Publisher`] is set up.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PublisherOptions {
    /// The name the session announces to the server.
    pub label: String,
    /// The seed of the identity key.
    pub user_seed: u8,
    /// The stack.
    pub stack: StackConfig,
    /// How the publisher's own media datagrams are admitted to its send
    /// queue.
    pub datagrams: DatagramPolicy,
    /// Whether the send controller is given the connection's packet loss.
    /// Only the raw stack knows it; without it the controller takes every
    /// byte that waits for a retransmission for a queue.
    pub feed_loss: bool,
}

impl PublisherOptions {
    /// A publisher on `stack` with the gate of the 1.3 client and, where
    /// the stack has them, loss statistics.
    #[must_use]
    pub fn new(label: &str, user_seed: u8, stack: StackConfig) -> Self {
        Self {
            label: label.to_owned(),
            user_seed,
            stack,
            datagrams: DatagramPolicy::AgeGate(DatagramBacklogLimits::CLIENT),
            feed_loss: true,
        }
    }
}

/// What a publisher did.
#[derive(Clone, Debug, Default)]
pub struct PublisherReport {
    /// Video frames handed to the transport since the counters were reset.
    pub frames_sent: u32,
    /// Captured frames the send controller did not admit, since the
    /// counters were reset.
    pub admission_skips: u32,
    /// Keyframes that were forced by a request, since the counters were
    /// reset.
    pub forced_keyframes: u32,
    /// The bitrate of the encoder model now, in bits per second.
    pub bitrate_bps: u32,
    /// The send controller's own view.
    pub controller: VideoSendStats,
    /// The frame streams.
    pub frames: FrameSendStats,
    /// Voice datagrams the publisher wanted to send.
    pub voice_offered: u64,
    /// The datagrams it sent.
    pub datagrams: DatagramOutStats,
    /// Bytes the transport took on bulk streams.
    pub bulk_bytes: u64,
    /// What the connection knows about its path.
    pub path: PathStats,
}

#[derive(Default)]
struct PublisherState {
    frames: FrameSendStats,
    in_flight: usize,
    controller: VideoSendStats,
}

struct PublisherShared {
    conn: Conn,
    datagrams: DatagramOut,
    feed_loss: bool,
    keyframe_wanted: AtomicBool,
    completed_bytes: AtomicU64,
    failed_sends: AtomicU32,
    frames_sent: AtomicU32,
    admission_skips: AtomicU32,
    forced_keyframes: AtomicU32,
    bitrate_bps: AtomicU32,
    voice_offered: AtomicU64,
    voice_on: AtomicBool,
    video_on: AtomicBool,
    bulk_on: AtomicBool,
    bulk_bytes: AtomicU64,
    state: Mutex<PublisherState>,
}

/// A peer that sends voice and synthetic video. See the
/// [module documentation](self). Dropping it stops its tasks; the
/// connection closes with them.
pub struct Publisher {
    shared: Arc<PublisherShared>,
    control: Arc<ControlClient>,
    voice_track: TrackId,
    tasks: Mutex<Vec<JoinHandle<()>>>,
    _endpoint: ClientEndpointGuard,
}

impl core::fmt::Debug for Publisher {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Publisher").finish_non_exhaustive()
    }
}

impl Publisher {
    /// Connects to `server` (or to a relay in front of it) and announces
    /// the label. Must be called inside the peer's runtime.
    ///
    /// # Errors
    ///
    /// A [`StackError`] when connecting or signing in failed.
    pub async fn connect(
        server: SocketAddr,
        pin: &ServerPin,
        options: &PublisherOptions,
    ) -> Result<Self, StackError> {
        let (conn, control, endpoint) = join(
            &options.stack,
            server,
            pin,
            &options.label,
            options.user_seed,
        )
        .await?;
        let shared = Arc::new(PublisherShared {
            datagrams: DatagramOut::new(
                conn.clone(),
                options.stack.datagram_send_buffer,
                options.datagrams,
            ),
            conn,
            feed_loss: options.feed_loss,
            keyframe_wanted: AtomicBool::new(false),
            completed_bytes: AtomicU64::new(0),
            failed_sends: AtomicU32::new(0),
            frames_sent: AtomicU32::new(0),
            admission_skips: AtomicU32::new(0),
            forced_keyframes: AtomicU32::new(0),
            bitrate_bps: AtomicU32::new(0),
            voice_offered: AtomicU64::new(0),
            voice_on: AtomicBool::new(false),
            video_on: AtomicBool::new(false),
            bulk_on: AtomicBool::new(false),
            bulk_bytes: AtomicU64::new(0),
            state: Mutex::new(PublisherState::default()),
        });
        // Keyframe requests arrive as datagrams.
        let listening = {
            let shared = Arc::clone(&shared);
            tokio::spawn(async move {
                while let Ok(bytes) = shared.conn.read_datagram().await {
                    if let Ok(Datagram::KeyframeRequest(_)) = Datagram::decode(&bytes) {
                        shared.keyframe_wanted.store(true, Ordering::Relaxed);
                    }
                }
            })
        };
        Ok(Self {
            shared,
            control,
            voice_track: TrackId(1000 + u32::from(options.user_seed)),
            tasks: Mutex::new(vec![listening]),
            _endpoint: endpoint,
        })
    }

    /// The control stream, to probe it.
    #[must_use]
    pub fn control(&self) -> Arc<ControlClient> {
        Arc::clone(&self.control)
    }

    /// Starts sending voice: a datagram of `payload_bytes` every 20 ms.
    /// Must be called inside the peer's runtime.
    pub fn start_voice(&self, payload_bytes: usize) {
        self.shared.voice_on.store(true, Ordering::Relaxed);
        let shared = Arc::clone(&self.shared);
        let track = self.voice_track;
        lock(&self.tasks).push(tokio::spawn(voice_loop(shared, track, payload_bytes)));
    }

    /// Stops sending voice.
    pub fn stop_voice(&self) {
        self.shared.voice_on.store(false, Ordering::Relaxed);
    }

    /// Publishes a video track and starts sending it at `target_bps`.
    /// Returns the track, for viewers to subscribe to. Must be called
    /// inside the peer's runtime.
    ///
    /// # Errors
    ///
    /// A [`StackError`] when the server did not register the track.
    pub async fn start_video(&self, target_bps: u32) -> Result<TrackId, StackError> {
        let response = self
            .control
            .request(client_frame::Body::PublishTrack(PublishTrack {
                kind: TrackKind::Screen.into(),
                linked_track_id: 0,
                codec: VideoCodec::Av1.into(),
                width: 1920,
                height: 1080,
            }))
            .await?;
        let Some(response::Payload::PublishTrack(published)) = response.payload else {
            return Err(StackError::Protocol("a published track"));
        };
        let track = TrackId(
            published
                .track
                .ok_or(StackError::Protocol("a published track"))?
                .id,
        );
        self.shared.video_on.store(true, Ordering::Relaxed);
        self.shared.bitrate_bps.store(target_bps, Ordering::Relaxed);
        let shared = Arc::clone(&self.shared);
        lock(&self.tasks).push(tokio::spawn(video_loop(shared, track, target_bps)));
        Ok(track)
    }

    /// Stops sending video.
    pub fn stop_video(&self) {
        self.shared.video_on.store(false, Ordering::Relaxed);
    }

    /// Opens a bulk stream with the given send priority and writes to it as
    /// fast as the transport takes: a file transfer that saturates the
    /// path. Must be called inside the peer's runtime.
    ///
    /// # Errors
    ///
    /// A [`StackError`] when the stream could not be opened.
    pub async fn start_bulk(&self, send_priority: i32) -> Result<(), StackError> {
        let mut stream = self.shared.conn.open_bulk(send_priority).await?;
        self.shared.bulk_on.store(true, Ordering::Relaxed);
        let shared = Arc::clone(&self.shared);
        lock(&self.tasks).push(tokio::spawn(async move {
            let chunk = Bytes::from(vec![0x55u8; BULK_CHUNK]);
            while shared.bulk_on.load(Ordering::Relaxed) {
                if stream.write(chunk.clone()).await.is_err() {
                    return;
                }
                shared
                    .bulk_bytes
                    .fetch_add(BULK_CHUNK as u64, Ordering::Relaxed);
            }
            stream.abort();
        }));
        Ok(())
    }

    /// Stops writing to the bulk stream and abandons it.
    pub fn stop_bulk(&self) {
        self.shared.bulk_on.store(false, Ordering::Relaxed);
    }

    /// Zeroes the counters a measurement starts from: frames sent,
    /// admission skips, forced keyframes (`Sharer::reset_counters`).
    pub fn reset_counters(&self) {
        self.shared.frames_sent.store(0, Ordering::Relaxed);
        self.shared.admission_skips.store(0, Ordering::Relaxed);
        self.shared.forced_keyframes.store(0, Ordering::Relaxed);
    }

    /// What the publisher did so far.
    #[must_use]
    pub fn report(&self) -> PublisherReport {
        let state = lock(&self.shared.state);
        PublisherReport {
            frames_sent: self.shared.frames_sent.load(Ordering::Relaxed),
            admission_skips: self.shared.admission_skips.load(Ordering::Relaxed),
            forced_keyframes: self.shared.forced_keyframes.load(Ordering::Relaxed),
            bitrate_bps: self.shared.bitrate_bps.load(Ordering::Relaxed),
            controller: state.controller,
            frames: state.frames.clone(),
            voice_offered: self.shared.voice_offered.load(Ordering::Relaxed),
            datagrams: self.shared.datagrams.stats(),
            bulk_bytes: self.shared.bulk_bytes.load(Ordering::Relaxed),
            path: self.shared.conn.path_stats(),
        }
    }
}

impl Drop for Publisher {
    fn drop(&mut self) {
        for task in lock(&self.tasks).iter() {
            task.abort();
        }
        self.shared.conn.close();
    }
}

/// Sends a voice datagram every 20 ms while voice is on.
async fn voice_loop(shared: Arc<PublisherShared>, track: TrackId, payload_bytes: usize) {
    let payload_bytes = payload_bytes.max(SEND_TIME_LEN);
    let mut seq: u16 = 0;
    let mut next_us = now_us();
    while shared.voice_on.load(Ordering::Relaxed) {
        let header = AudioHeader {
            track,
            seq,
            timestamp: u32::from(seq).wrapping_mul(960),
            flags: AudioFlags::EMPTY,
            level: 30,
        };
        let mut payload = vec![0u8; payload_bytes];
        if let Some(stamp) = payload.get_mut(..SEND_TIME_LEN) {
            stamp.copy_from_slice(&now_us().to_le_bytes());
        }
        let mut datagram = BytesMut::with_capacity(header.encoded_len() + payload.len());
        let encoded = AudioDatagram {
            header,
            payload: &payload,
        }
        .encode(&mut datagram);
        shared.voice_offered.fetch_add(1, Ordering::Relaxed);
        if encoded.is_ok() {
            shared.datagrams.send_media(datagram.freeze());
        }
        seq = seq.wrapping_add(1);
        next_us += VOICE_INTERVAL_US;
        clock::sleep_until_us(next_us).await;
    }
}

/// What the send controller is told about the connection.
fn stats_sample(shared: &PublisherShared) -> ConnectionStatsSample {
    let stats = shared.conn.path_stats();
    let (sent, lost) = if shared.feed_loss {
        (
            stats.sent_packets.unwrap_or(0),
            stats.lost_packets.unwrap_or(0),
        )
    } else {
        (0, 0)
    };
    ConnectionStatsSample {
        rtt_us: micros(stats.rtt),
        suspected_lost_packets: lost,
        // The library does not count losses that turned out spurious.
        spurious_lost_packets: 0,
        sent_packets: sent,
    }
}

/// The capture, encode and send loop of the synthetic video
/// (`Sharer::run`, `tests/video_network_test.cpp`).
async fn video_loop(shared: Arc<PublisherShared>, track: TrackId, target_bps: u32) {
    let interval_us = i64::from(1_000_000 / VIDEO_FPS);
    let keyframe_interval_us = i64::from(VIDEO_KEYFRAME_INTERVAL_MS) * 1000;
    let cooldown_us = i64::from(VIDEO_KEYFRAME_REQUEST_COOLDOWN_MS) * 1000;
    let mut controller = VideoSendController::new(VideoSendControllerConfig {
        target_bitrate_bps: target_bps,
        ..VideoSendControllerConfig::default()
    });
    let mut bitrate = target_bps;
    let mut next_us = now_us();
    let mut last_stats_us: Option<i64> = None;
    let mut last_key_us: Option<i64> = None;
    let mut last_forced_us: Option<i64> = None;
    let mut seq: u32 = 0;

    while shared.video_on.load(Ordering::Relaxed) {
        let now = now_us();
        // What the frame streams reported since the last frame.
        let completed = shared.completed_bytes.swap(0, Ordering::Relaxed);
        if completed > 0 {
            controller.on_completed(usize::try_from(completed).unwrap_or(usize::MAX));
        }
        for _ in 0..shared.failed_sends.swap(0, Ordering::Relaxed) {
            controller.on_send_failed();
        }
        if last_stats_us.is_none_or(|last| now - last >= STATS_INTERVAL_US) {
            last_stats_us = Some(now);
            controller.on_connection_stats(now, &stats_sample(&shared));
        }
        controller.tick(now);
        if let Some(update) = controller.take_bitrate_update() {
            bitrate = update.clamp(VIDEO_MIN_BITRATE, VIDEO_MAX_BITRATE);
            shared.bitrate_bps.store(bitrate, Ordering::Relaxed);
        }
        lock(&shared.state).controller = controller.stats();

        if controller.admit_frame() {
            let mut keyframe = seq == 0
                || last_key_us.is_none_or(|last| now - last >= keyframe_interval_us)
                || controller.take_keyframe_request();
            if shared.keyframe_wanted.load(Ordering::Relaxed)
                && last_forced_us.is_none_or(|last| now - last >= cooldown_us)
            {
                shared.keyframe_wanted.store(false, Ordering::Relaxed);
                last_forced_us = Some(now);
                if !keyframe {
                    shared.forced_keyframes.fetch_add(1, Ordering::Relaxed);
                }
                keyframe = true;
            }
            if keyframe {
                last_key_us = Some(now);
            }
            let frame_bytes = MIN_FRAME_BYTES
                .max(usize::try_from(bitrate / 8 / VIDEO_FPS).unwrap_or(MIN_FRAME_BYTES));
            let payload_len = if keyframe {
                frame_bytes * KEYFRAME_FRAMES
            } else {
                frame_bytes
            };
            let mut payload = BytesMut::with_capacity(payload_len);
            payload.put_i64_le(now);
            payload.resize(payload_len, 0x42);

            let header = VideoStreamHeader {
                track,
                frame: VideoFrameHeader {
                    frame_seq: seq,
                    // The capture time in milliseconds; it wraps.
                    capture_ts_ms: (now / 1000) as u32,
                    flags: if keyframe {
                        VideoFlags::KEYFRAME
                    } else {
                        VideoFlags::EMPTY
                    },
                    layer: VideoLayer::BASE,
                    codec: VideoCodecId::AV1,
                    width: 1920,
                    height: 1080,
                },
            };
            let mut raw_header = BytesMut::with_capacity(header.encoded_len());
            header.encode(&mut raw_header);
            let accounted = raw_header.len() + payload.len();
            controller.on_enqueued(accounted);
            spawn_frame(
                &shared,
                raw_header.freeze(),
                keyframe,
                payload.freeze(),
                accounted,
            );
            seq = seq.wrapping_add(1);
            shared.frames_sent.fetch_add(1, Ordering::Relaxed);
        } else {
            shared.admission_skips.fetch_add(1, Ordering::Relaxed);
        }

        next_us += interval_us;
        let ahead = next_us - now_us();
        if ahead > 0 {
            clock::sleep_until_us(next_us).await;
        } else if ahead < -interval_us {
            next_us = now_us();
        }
    }
}

/// Sends one frame in a task of its own and reports its end to the send
/// controller's accounting.
fn spawn_frame(
    shared: &Arc<PublisherShared>,
    raw_header: Bytes,
    keyframe: bool,
    payload: Bytes,
    accounted: usize,
) {
    {
        let mut state = lock(&shared.state);
        state.in_flight += 1;
        state.frames.started += 1;
        state.frames.peak_in_flight = state.frames.peak_in_flight.max(state.in_flight);
    }
    let shared = Arc::clone(shared);
    tokio::spawn(async move {
        // A publisher never abandons a frame; the sender half only has to
        // live as long as the frame.
        let (_keep, never) = oneshot::channel();
        let sent = send_frame(&shared.conn, raw_header, keyframe, payload, never).await;
        shared
            .completed_bytes
            .fetch_add(accounted as u64, Ordering::Relaxed);
        if sent.outcome == SendOutcome::Failed {
            shared.failed_sends.fetch_add(1, Ordering::Relaxed);
        }
        let mut state = lock(&shared.state);
        state.in_flight = state.in_flight.saturating_sub(1);
        state.frames.record(&sent);
    });
}

// ---------------------------------------------------------------------------
// The viewer
// ---------------------------------------------------------------------------

/// How a [`Viewer`] is set up.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ViewerOptions {
    /// The name the session announces to the server.
    pub label: String,
    /// The seed of the identity key.
    pub user_seed: u8,
    /// The stack.
    pub stack: StackConfig,
}

impl ViewerOptions {
    /// A viewer on `stack`.
    #[must_use]
    pub fn new(label: &str, user_seed: u8, stack: StackConfig) -> Self {
        Self {
            label: label.to_owned(),
            user_seed,
            stack,
        }
    }
}

/// What reaches a viewer's router.
enum ViewerEvent {
    Open(TrackId),
    Started(TrackId, VideoFrameHeader),
    Complete(TrackId, VideoFrameHeader, Bytes),
    /// A frame stream died: after its header (track and sequence number
    /// are known) or before it.
    Aborted(Option<(TrackId, u32)>),
}

#[derive(Default)]
struct ViewerRecord {
    decoded: Samples<DecodedFrame>,
    voice: Samples<VoicePacket>,
    aborted_streams: u64,
    keyframe_requests: u64,
}

/// What a viewer saw of a video track in an interval, with its own
/// counters.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ViewerVideoReport {
    /// What it could decode.
    pub video: VideoReport,
    /// Keyframe requests it put on the wire, since it connected.
    pub keyframe_requests: u64,
    /// Frame streams that were aborted toward it, since it connected.
    pub aborted_streams: u64,
}

/// A peer that watches video and listens to voice. See the
/// [module documentation](self). Dropping it stops its tasks; the
/// connection closes with them.
pub struct Viewer {
    conn: Conn,
    control: Arc<ControlClient>,
    events: mpsc::Sender<ViewerEvent>,
    record: Arc<Mutex<ViewerRecord>>,
    tasks: Vec<JoinHandle<()>>,
    _endpoint: ClientEndpointGuard,
}

impl core::fmt::Debug for Viewer {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Viewer").finish_non_exhaustive()
    }
}

impl Viewer {
    /// Connects to `server` (or to a relay in front of it) and announces
    /// the label. Must be called inside the peer's runtime.
    ///
    /// # Errors
    ///
    /// A [`StackError`] when connecting or signing in failed.
    pub async fn connect(
        server: SocketAddr,
        pin: &ServerPin,
        options: &ViewerOptions,
    ) -> Result<Self, StackError> {
        let (conn, control, endpoint) = join(
            &options.stack,
            server,
            pin,
            &options.label,
            options.user_seed,
        )
        .await?;
        let record = Arc::new(Mutex::new(ViewerRecord::default()));
        let (events, queue) = mpsc::channel(VIEWER_EVENT_QUEUE);
        // A viewer's only datagrams are keyframe requests: control, which
        // no gate refuses.
        let datagrams = DatagramOut::new(
            conn.clone(),
            options.stack.datagram_send_buffer,
            DatagramPolicy::TransportOnly,
        );
        let tasks = vec![
            tokio::spawn(viewer_frames(conn.clone(), events.clone())),
            tokio::spawn(viewer_voice(conn.clone(), Arc::clone(&record))),
            tokio::spawn(viewer_router(
                conn.clone(),
                datagrams,
                queue,
                Arc::clone(&record),
            )),
        ];
        Ok(Self {
            conn,
            control,
            events,
            record,
            tasks,
            _endpoint: endpoint,
        })
    }

    /// The control stream, to probe it.
    #[must_use]
    pub fn control(&self) -> Arc<ControlClient> {
        Arc::clone(&self.control)
    }

    /// Starts watching `track`: opens it in the receive router and
    /// subscribes at the server.
    ///
    /// # Errors
    ///
    /// A [`StackError`] when the subscription could not be sent.
    pub async fn watch(&self, track: TrackId) -> Result<(), StackError> {
        self.events
            .send(ViewerEvent::Open(track))
            .await
            .map_err(|_| StackError::Closed("the viewer stopped".to_owned()))?;
        self.control
            .request(client_frame::Body::Subscribe(Subscribe {
                track_id: track.0,
                audio_only: false,
            }))
            .await?;
        Ok(())
    }

    /// What the viewer could decode in `from_us..to_us`.
    #[must_use]
    pub fn video_report(&self, from_us: i64, to_us: i64) -> ViewerVideoReport {
        let record = lock(&self.record);
        ViewerVideoReport {
            video: video_report(record.decoded.kept(), from_us, to_us, VIDEO_FPS),
            keyframe_requests: record.keyframe_requests,
            aborted_streams: record.aborted_streams,
        }
    }

    /// The voice datagrams that arrived in `from_us..to_us`.
    #[must_use]
    pub fn voice_report(&self, from_us: i64, to_us: i64) -> VoiceReport {
        voice_report(lock(&self.record).voice.kept(), from_us, to_us)
    }

    /// Every frame the viewer decoded, in order.
    #[must_use]
    pub fn decoded(&self) -> Vec<DecodedFrame> {
        lock(&self.record).decoded.kept().to_vec()
    }

    /// Every voice datagram that arrived, in order.
    #[must_use]
    pub fn voice(&self) -> Vec<VoicePacket> {
        lock(&self.record).voice.kept().to_vec()
    }

    /// Forgets the voice datagrams recorded so far.
    pub fn clear_voice(&self) {
        lock(&self.record).voice.clear();
    }

    /// What the connection knows about its path.
    #[must_use]
    pub fn path(&self) -> PathStats {
        self.conn.path_stats()
    }
}

impl Drop for Viewer {
    fn drop(&mut self) {
        for task in &self.tasks {
            task.abort();
        }
        self.conn.close();
    }
}

/// Accepts frame streams, each in a task of its own, and reports them to
/// the router.
async fn viewer_frames(conn: Conn, events: mpsc::Sender<ViewerEvent>) {
    while let Ok(incoming) = conn.accept_frame().await {
        let events = events.clone();
        tokio::spawn(async move {
            let Ok(reader) = incoming.read_header().await else {
                let _ = events.send(ViewerEvent::Aborted(None)).await;
                return;
            };
            let track = reader.header().track;
            let header = reader.header().frame;
            let _ = events.send(ViewerEvent::Started(track, header)).await;
            let event = match reader.read_payload().await {
                Ok(payload) => ViewerEvent::Complete(track, header, payload),
                Err(_) => ViewerEvent::Aborted(Some((track, header.frame_seq))),
            };
            let _ = events.send(event).await;
        });
    }
}

/// Records the voice datagrams that arrive.
async fn viewer_voice(conn: Conn, record: Arc<Mutex<ViewerRecord>>) {
    while let Ok(bytes) = conn.read_datagram().await {
        let at_us = now_us();
        if let Ok(Datagram::Audio(audio)) = Datagram::decode(&bytes)
            && let Some(sent_us) = send_time(audio.payload)
        {
            lock(&record).voice.push(VoicePacket {
                at_us,
                latency_us: at_us - sent_us,
                seq: audio.header.seq,
            });
        }
    }
}

/// What a router call produced, collected to act on once the router is no
/// longer borrowed.
struct RouterOutput<'a> {
    datagrams: &'a DatagramOut,
    delivered: Vec<(TrackId, VideoFrameHeader, Bytes)>,
    requests: u64,
}

impl VideoReceiveSink<Bytes> for RouterOutput<'_> {
    fn deliver(&mut self, track: TrackId, header: &VideoFrameHeader, frame: Bytes) {
        self.delivered.push((track, *header, frame));
    }

    fn send_keyframe_request(&mut self, track: TrackId) {
        let request = KeyframeRequest {
            track,
            reason: KeyframeReason::LOSS,
        };
        let mut datagram = BytesMut::with_capacity(request.encoded_len());
        request.encode(&mut datagram);
        self.datagrams.send_control(datagram.freeze());
        self.requests += 1;
    }
}

/// The decoder model of the C++ `Viewer`: a keyframe always decodes, a
/// delta frame only right after the frame before it.
#[derive(Default)]
struct DecoderModel {
    have_reference: bool,
    last_seq: u32,
}

impl DecoderModel {
    /// Whether the frame can be decoded; a frame that cannot loses the
    /// reference.
    fn decode(&mut self, header: &VideoFrameHeader) -> bool {
        let usable = header.is_keyframe()
            || (self.have_reference && header.frame_seq == self.last_seq.wrapping_add(1));
        self.have_reference = usable;
        if usable {
            self.last_seq = header.frame_seq;
        }
        usable
    }
}

/// Owns the receive router: feeds it the events of the frame streams,
/// ticks it, plays out what is due and decodes what comes out.
async fn viewer_router(
    conn: Conn,
    datagrams: DatagramOut,
    mut events: mpsc::Receiver<ViewerEvent>,
    record: Arc<Mutex<ViewerRecord>>,
) {
    let mut router: VideoReceiveRouter<Bytes> =
        VideoReceiveRouter::new(VideoReceiveRouterConfig::default());
    let mut decoder = DecoderModel::default();
    let mut watched: Vec<TrackId> = Vec::new();
    let mut next_tick_us = now_us();
    let mut next_rtt_us = now_us();
    let mut next_playout_us: Option<i64> = None;

    loop {
        let wake_us = next_playout_us.map_or(next_tick_us, |due| due.min(next_tick_us));
        let event = tokio::select! {
            event = events.recv() => match event {
                Some(event) => Some(event),
                None => return,
            },
            () = clock::sleep_until_us(wake_us) => None,
        };
        let now = now_us();
        let mut output = RouterOutput {
            datagrams: &datagrams,
            delivered: Vec::new(),
            requests: 0,
        };
        let mut aborted = 0;
        match event {
            Some(ViewerEvent::Open(track)) => {
                router.open(track, Some(now));
                if !watched.contains(&track) {
                    watched.push(track);
                }
            }
            Some(ViewerEvent::Started(track, header)) => {
                router.on_frame_started(track, &header, now);
            }
            Some(ViewerEvent::Complete(track, header, frame)) => {
                router.on_frame(track, &header, frame, now, &mut output);
            }
            Some(ViewerEvent::Aborted(Some((track, frame_seq)))) => {
                aborted = 1;
                router.on_frame_aborted(track, Some(frame_seq), now, &mut output);
            }
            Some(ViewerEvent::Aborted(None)) => {
                aborted = 1;
                // The stream died before it said which track it was for.
                for &track in &watched {
                    router.on_frame_aborted(track, None, now, &mut output);
                }
            }
            None => {}
        }
        if now >= next_rtt_us {
            next_rtt_us = now + VIEWER_RTT_INTERVAL_US;
            router.set_rtt(micros(conn.rtt()));
        }
        if now >= next_tick_us {
            next_tick_us = now + VIEWER_TICK_US;
            let needs_keyframe = !decoder.have_reference;
            router.tick(now, |_| needs_keyframe, &mut output);
        }
        next_playout_us = router.poll_playout(now, &mut output);

        // Decode what came out. A frame the decoder cannot use loses the
        // reference, and the decoder asks for a keyframe, paced like every
        // other request.
        let delivered = core::mem::take(&mut output.delivered);
        let mut decoded = Vec::with_capacity(delivered.len());
        for (track, header, frame) in delivered {
            if decoder.decode(&header) {
                let sent_us = send_time(&frame).unwrap_or(now);
                decoded.push(DecodedFrame {
                    at_us: now,
                    latency_us: now - sent_us,
                });
            } else {
                router.request_keyframe(track, now, &mut output);
            }
        }
        let mut record = lock(&record);
        for frame in decoded {
            record.decoded.push(frame);
        }
        record.aborted_streams += aborted;
        record.keyframe_requests += output.requests;
    }
}
