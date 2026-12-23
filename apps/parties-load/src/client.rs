//! One client: a socket of its own, the handshake, requests, and tasks that
//! read everything the server sends and note how long it took.
//!
//! Sender and receiver are in this process, so they read one clock, and the
//! delay of a packet is the difference of two readings of it.

use core::net::{Ipv4Addr, SocketAddr};
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use core::time::Duration;
use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use parties_identity::SigningKey;
use parties_proto::bytes::Bytes;
use parties_proto::codes::CloseCode;
use parties_proto::ids::TrackId;
use parties_proto::media::{
    AudioFlags, AudioHeader, Datagram, VideoCodecId, VideoFlags, VideoFrameHeader, VideoLayer,
    VideoStreamHeader,
};
use parties_proto::v2::{self, client_frame::Body, event, response::Payload, server_frame::Kind};
use parties_transport::handshake::client::{
    Authentication, ClientInfo, JoinCredential, Login, ServerCheck,
};
use parties_transport::{
    ClientConfig, ClientEndpoint, ClientHandshakeError, ConnectError, Connection, FrameReader,
    FrameWriter, Refusal, ServerTrust,
};
use tokio::sync::oneshot;
use tokio::task::AbortHandle;
use tokio::time::{MissedTickBehavior, interval, timeout};

use crate::histogram::Histogram;

/// How many clients share a loopback address: below the 32 connections the
/// server allows one.
pub const CLIENTS_PER_ADDRESS: u32 = 24;

/// The payload of a voice packet: 80 bytes in 20 ms are 32 kbit/s.
const VOICE_PAYLOAD: usize = 80;

/// How much larger a keyframe is than the frames between.
const KEYFRAME_FACTOR: usize = 8;

/// What a chat message of this program starts with; the time it was sent
/// follows.
const CHAT_MARK: &str = "load ";

/// The place of the task that reads video among those of a client.
const VIDEO_TASK: usize = 2;

/// Microseconds since this program started.
pub fn now_us() -> u64 {
    static START: LazyLock<Instant> = LazyLock::new(Instant::now);
    u64::try_from(START.elapsed().as_micros()).unwrap_or(u64::MAX)
}

/// The loopback address of client `number`: 127.0.1.1 and up.
pub fn address_of(number: u32) -> Ipv4Addr {
    let host = number / CLIENTS_PER_ADDRESS;
    Ipv4Addr::from(0x7F00_0101 + host / 250 * 256 + host % 250)
}

/// The key of client `number`.
fn key_of(number: u32) -> SigningKey {
    let mut seed = [7; 32];
    seed[..4].copy_from_slice(&number.to_be_bytes());
    SigningKey::from_seed(&seed)
}

/// The time that is measured: what was sent before or after it is not
/// counted.
#[derive(Debug, Default)]
pub struct Window {
    from: AtomicU64,
    to: AtomicU64,
}

impl Window {
    pub fn open(&self) {
        self.to.store(u64::MAX, Ordering::Relaxed);
        self.from.store(now_us(), Ordering::Relaxed);
    }

    pub fn close(&self) {
        self.to.store(now_us(), Ordering::Relaxed);
    }

    fn holds(&self, at: u64) -> bool {
        at >= self.from.load(Ordering::Relaxed) && at < self.to.load(Ordering::Relaxed)
    }
}

/// Where to go, and what to measure.
#[derive(Clone)]
pub struct Site {
    pub address: SocketAddr,
    pub trust: ServerTrust,
    pub window: Arc<Window>,
}

/// What arrived of one track.
#[derive(Clone, Copy, Debug, Default)]
pub struct Arrived {
    first: u32,
    last: u32,
    pub count: u64,
    pub bytes: u64,
}

impl Arrived {
    fn add(&mut self, number: u32, bytes: usize) {
        if self.count == 0 {
            (self.first, self.last) = (number, number);
        }
        self.first = self.first.min(number);
        self.last = self.last.max(number);
        self.count += 1;
        self.bytes += bytes as u64;
    }

    /// How many there were from the first to the last that arrived.
    pub fn span(&self) -> u64 {
        if self.count == 0 {
            0
        } else {
            u64::from(self.last - self.first) + 1
        }
    }
}

/// What one client saw.
#[derive(Debug, Default)]
pub struct Seen {
    pub voice_delay: Histogram,
    pub voice: HashMap<u32, Arrived>,
    /// From the capture of a frame to its last byte at the viewer.
    pub video_delay: Histogram,
    pub video: HashMap<u32, Arrived>,
    /// Frame streams that ended before the frame did.
    pub video_cut: u64,
    /// From sending a chat message to the event at a member.
    pub chat_delay: Histogram,
    /// Every datagram, inside the window or not.
    pub datagrams: u64,
    pub frames_refused: u64,
    pub removed: u64,
    /// Why the connection ended, when the server or the network ended it.
    pub lost: Option<String>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Why a client is not signed in.
#[derive(Debug)]
pub enum LoginError {
    /// The socket: this machine ran out of something.
    Socket(String),
    /// Refused before the TLS handshake.
    Turned,
    /// Refused by the server's answer.
    Refused(Refusal),
    /// No answer in time, and to what.
    Timeout(&'static str),
    /// The handshake broke.
    Broken(String),
}

impl core::fmt::Display for LoginError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Socket(error) => write!(f, "socket: {error}"),
            Self::Turned => f.write_str("refused before the handshake"),
            Self::Refused(refusal) => write!(f, "refused: {refusal:?}"),
            Self::Timeout(step) => write!(f, "no answer in time to the {step}"),
            Self::Broken(error) => write!(f, "broken: {error}"),
        }
    }
}

type Replies = Arc<Mutex<HashMap<u32, oneshot::Sender<v2::Response>>>>;

/// A signed-in client. Dropping it drops its tasks and its connection.
pub struct Client {
    pub connection: Connection,
    writer: tokio::sync::Mutex<FrameWriter<v2::ClientFrame>>,
    replies: Replies,
    next_request: AtomicU32,
    pub ready: v2::Ready,
    seen: Arc<Mutex<Seen>>,
    /// A keyframe was asked for.
    keyframe: Arc<AtomicBool>,
    tasks: Vec<AbortHandle>,
    _endpoint: ClientEndpoint,
}

impl Drop for Client {
    fn drop(&mut self) {
        for task in &self.tasks {
            task.abort();
        }
    }
}

pub fn bind(address: Ipv4Addr) -> Result<ClientEndpoint, LoginError> {
    bind_with(address, ClientConfig::default())
}

fn bind_with(address: Ipv4Addr, config: ClientConfig) -> Result<ClientEndpoint, LoginError> {
    ClientEndpoint::bind(SocketAddr::from((address, 0)), config)
        .map_err(|error| LoginError::Socket(error.to_string()))
}

/// Connects `endpoint` as far as a trusted server.
pub async fn connect(
    site: &Site,
    endpoint: &ClientEndpoint,
) -> Result<parties_transport::handshake::client::TrustedServer, LoginError> {
    match endpoint.connect(site.address, &site.trust).await {
        Ok(ServerCheck::Trusted(server)) => Ok(server),
        Ok(ServerCheck::Unknown(_)) => Err(LoginError::Broken("no key to check".to_owned())),
        Err(ConnectError::Refused) => Err(LoginError::Turned),
        Err(ConnectError::Timeout) => Err(LoginError::Timeout("connection attempt")),
        Err(error) => Err(LoginError::Broken(error.to_string())),
    }
}

impl Client {
    /// Signs in as client `number`, from the address of its number.
    pub async fn sign_in(site: &Site, number: u32) -> Result<Self, LoginError> {
        Self::sign_in_from(site, number, address_of(number), None).await
    }

    pub async fn sign_in_from(
        site: &Site,
        number: u32,
        address: Ipv4Addr,
        join: Option<JoinCredential>,
    ) -> Result<Self, LoginError> {
        Self::sign_in_through(site, number, bind(address)?, join).await
    }

    /// Signs in as a client that takes at most `window` bytes it has not
    /// read: what is sent beyond them waits at the server.
    pub async fn sign_in_narrow(site: &Site, number: u32, window: u64) -> Result<Self, LoginError> {
        let mut config = ClientConfig::default();
        config.profile.receive_window = window;
        let endpoint = bind_with(address_of(number), config)?;
        Self::sign_in_through(site, number, endpoint, None).await
    }

    async fn sign_in_through(
        site: &Site,
        number: u32,
        endpoint: ClientEndpoint,
        join: Option<JoinCredential>,
    ) -> Result<Self, LoginError> {
        let server = connect(site, &endpoint).await?;
        let info = ClientInfo {
            name: "parties-load".to_owned(),
            version: "2.0.0".to_owned(),
            platform: "loopback".to_owned(),
        };
        let broken = |step| {
            move |error: ClientHandshakeError| match error {
                ClientHandshakeError::Timeout => LoginError::Timeout(step),
                ClientHandshakeError::Refused(refusal) => LoginError::Refused(refusal),
                error => LoginError::Broken(error.to_string()),
            }
        };
        let greeted = server.hello(&info).await.map_err(broken("hello"))?;
        let login = Login {
            display_name: format!("Member {number}"),
            join,
            ..Login::default()
        };
        let session = match greeted
            .authenticate(&key_of(number), &login)
            .await
            .map_err(broken("login"))?
        {
            Authentication::Accepted(session) => *session,
            Authentication::Refused(refused) => return Err(LoginError::Refused(refused.refusal)),
        };

        let seen = Arc::new(Mutex::new(Seen::default()));
        let replies = Replies::default();
        let keyframe = Arc::new(AtomicBool::new(false));
        let connection = session.connection;
        let tasks = vec![
            tokio::spawn(read_control(
                session.control_rx,
                Arc::clone(&replies),
                Arc::clone(&seen),
                Arc::clone(&site.window),
            ))
            .abort_handle(),
            tokio::spawn(read_datagrams(
                connection.clone(),
                Arc::clone(&seen),
                Arc::clone(&site.window),
                Arc::clone(&keyframe),
            ))
            .abort_handle(),
            tokio::spawn(read_video(
                connection.clone(),
                Arc::clone(&seen),
                Arc::clone(&site.window),
            ))
            .abort_handle(),
        ];
        Ok(Self {
            connection,
            writer: tokio::sync::Mutex::new(session.control_tx),
            replies,
            next_request: AtomicU32::new(1),
            ready: session.ready,
            seen,
            keyframe,
            tasks,
            _endpoint: endpoint,
        })
    }

    pub fn seen(&self) -> MutexGuard<'_, Seen> {
        lock(&self.seen)
    }

    /// Sends a request and waits for its answer.
    pub async fn request(&self, body: Body) -> Result<v2::Response, String> {
        let request_id = self.next_request.fetch_add(1, Ordering::Relaxed);
        let (answer, answered) = oneshot::channel();
        lock(&self.replies).insert(request_id, answer);
        self.writer
            .lock()
            .await
            .send(&v2::ClientFrame {
                request_id,
                reason: String::new(),
                body: Some(body),
            })
            .await
            .map_err(|error| error.to_string())?;
        match timeout(Duration::from_secs(20), answered).await {
            Ok(Ok(response)) => Ok(response),
            Ok(Err(_)) => Err("the connection ended".to_owned()),
            Err(_) => Err("no answer in 20 s".to_owned()),
        }
    }

    /// A request that must succeed. One over its rate is sent again when
    /// the server says.
    pub async fn ok(&self, body: Body) -> Result<Option<Payload>, String> {
        loop {
            let response = self.request(body.clone()).await?;
            match response.status {
                None => return Ok(response.payload),
                Some(status) if status.code == i32::from(v2::StatusCode::RateLimited) => {
                    let wait = u64::from(status.retry_after_ms.max(50));
                    tokio::time::sleep(Duration::from_millis(wait)).await;
                }
                Some(status) => return Err(format!("{status:?}")),
            }
        }
    }

    pub async fn join_voice(&self, channel: u64) -> Result<(), String> {
        self.ok(Body::JoinVoice(v2::JoinVoice {
            channel_id: channel,
            decode_codecs: vec![v2::VideoCodec::Av1.into(), v2::VideoCodec::H264.into()],
            ..v2::JoinVoice::default()
        }))
        .await
        .map(drop)
    }

    pub async fn publish(&self, kind: v2::TrackKind) -> Result<u32, String> {
        let video = kind == v2::TrackKind::Screen;
        let request = v2::PublishTrack {
            kind: kind.into(),
            codec: if video {
                v2::VideoCodec::H264.into()
            } else {
                v2::VideoCodec::Unspecified.into()
            },
            width: if video { 1920 } else { 0 },
            height: if video { 1080 } else { 0 },
            ..v2::PublishTrack::default()
        };
        match self.ok(Body::PublishTrack(request)).await? {
            Some(Payload::PublishTrack(result)) => {
                result.track.map(|track| track.id).ok_or("no track".into())
            }
            other => Err(format!("not a track: {other:?}")),
        }
    }

    pub async fn subscribe(&self, track_id: u32) -> Result<(), String> {
        self.ok(Body::Subscribe(v2::Subscribe {
            track_id,
            audio_only: false,
        }))
        .await
        .map(drop)
    }

    pub async fn unsubscribe(&self, track_id: u32) -> Result<(), String> {
        self.ok(Body::Unsubscribe(v2::Unsubscribe { track_id }))
            .await
            .map(drop)
    }

    /// Sends a chat message that says when it was sent. The time to its
    /// answer, in microseconds.
    pub async fn chat(&self, channel_id: u64) -> Result<u64, String> {
        let sent = now_us();
        self.ok(Body::SendMessage(v2::SendMessage {
            channel_id,
            text: format!("{CHAT_MARK}{sent}"),
            ..v2::SendMessage::default()
        }))
        .await?;
        Ok(now_us() - sent)
    }

    /// From now on the video streams the server opens are left unread.
    pub fn stop_reading_video(&self) {
        self.tasks[VIDEO_TASK].abort();
    }

    /// Says goodbye as a client does that is closed.
    pub fn leave(self) {
        self.connection.close(CloseCode::Normal);
    }

    /// Speaks into `track` until the task is stopped: a packet every
    /// `period`. Counts the packets in `sent`.
    pub fn speak(
        self: &Arc<Self>,
        track: u32,
        period: Duration,
        sent: Arc<AtomicU64>,
    ) -> AbortHandle {
        let connection = self.connection.clone();
        tokio::spawn(async move {
            // Members do not all start to speak in the same millisecond.
            tokio::time::sleep(period.mul_f64(f64::from(track % 20) / 20.0)).await;
            let mut ticks = interval(period);
            ticks.set_missed_tick_behavior(MissedTickBehavior::Burst);
            let mut payload = [0x5A; VOICE_PAYLOAD];
            for number in 0_u32.. {
                ticks.tick().await;
                payload[..4].copy_from_slice(&number.to_be_bytes());
                payload[4..12].copy_from_slice(&now_us().to_be_bytes());
                let header = AudioHeader {
                    track: TrackId(track),
                    seq: number as u16,
                    timestamp: number.wrapping_mul(960),
                    flags: AudioFlags::EMPTY,
                    level: 30,
                };
                if connection.send_audio(&header, &payload).is_err() {
                    return;
                }
                sent.fetch_add(1, Ordering::Relaxed);
            }
        })
        .abort_handle()
    }

    /// Shares a screen into `track` until the task is stopped.
    pub fn share(self: &Arc<Self>, track: u32, video: Video, sent: Arc<Sent>) -> AbortHandle {
        let connection = self.connection.clone();
        let keyframe = Arc::clone(&self.keyframe);
        let window = Arc::clone(&sent.window);
        tokio::spawn(async move {
            let mut ticks = interval(Duration::from_secs(1) / video.frames);
            ticks.set_missed_tick_behavior(MissedTickBehavior::Burst);
            let delta = (video.kbits as usize * 1000 / 8 / video.frames as usize).max(12);
            let filler = Bytes::from(vec![0x5A; delta * KEYFRAME_FACTOR]);
            for number in 0_u32.. {
                ticks.tick().await;
                let at = now_us();
                let key = keyframe.swap(false, Ordering::Relaxed) || number == 0;
                let len = if key { filler.len() } else { delta };
                let header = VideoStreamHeader {
                    track: TrackId(track),
                    frame: VideoFrameHeader {
                        frame_seq: number,
                        capture_ts_ms: (at / 1000) as u32,
                        flags: if key {
                            VideoFlags::KEYFRAME
                        } else {
                            VideoFlags::EMPTY
                        },
                        layer: VideoLayer::BASE,
                        codec: VideoCodecId::H264,
                        width: 1920,
                        height: 1080,
                    },
                };
                let Ok(mut frame) = connection.open_video_frame(&header).await else {
                    return;
                };
                // A frame the server refused is stopped; the next one goes.
                let stamp = Bytes::copy_from_slice(&at.to_be_bytes());
                if frame.write(stamp).await.is_ok()
                    && frame.write(filler.slice(8..len)).await.is_ok()
                    && frame.finish().is_ok()
                    && window.holds(at)
                {
                    sent.frames.fetch_add(1, Ordering::Relaxed);
                    sent.bytes.fetch_add(len as u64, Ordering::Relaxed);
                    sent.keyframes.fetch_add(u64::from(key), Ordering::Relaxed);
                }
            }
        })
        .abort_handle()
    }
}

/// The shape of a video share.
#[derive(Clone, Copy, Debug)]
pub struct Video {
    pub kbits: u32,
    pub frames: u32,
}

/// What the publishers sent inside the window.
#[derive(Debug)]
pub struct Sent {
    pub window: Arc<Window>,
    pub frames: AtomicU64,
    pub keyframes: AtomicU64,
    pub bytes: AtomicU64,
}

impl Sent {
    pub fn new(window: &Arc<Window>) -> Arc<Self> {
        Arc::new(Self {
            window: Arc::clone(window),
            frames: AtomicU64::new(0),
            keyframes: AtomicU64::new(0),
            bytes: AtomicU64::new(0),
        })
    }
}

async fn read_control(
    mut control: FrameReader<v2::ServerFrame>,
    replies: Replies,
    seen: Arc<Mutex<Seen>>,
    window: Arc<Window>,
) {
    loop {
        match control.next().await {
            Ok(Some(frame)) => match frame.kind {
                Some(Kind::Response(response)) => {
                    let waiting = lock(&replies).remove(&response.request_id);
                    if let Some(waiting) = waiting {
                        let _ = waiting.send(response);
                    }
                }
                Some(Kind::Event(event)) => note_event(event, &seen, &window),
                None => {}
            },
            Ok(None) => break,
            Err(error) => {
                lock(&seen).lost = Some(error.to_string());
                break;
            }
        }
    }
    // Whoever still waits learns that no answer comes.
    lock(&replies).clear();
}

fn note_event(event: v2::Event, seen: &Mutex<Seen>, window: &Window) {
    match event.body {
        Some(event::Body::MessageCreated(created)) => {
            let sent = created
                .message
                .as_ref()
                .and_then(|message| message.text.strip_prefix(CHAT_MARK))
                .and_then(|time| time.parse::<u64>().ok());
            if let Some(sent) = sent
                && window.holds(sent)
            {
                lock(seen).chat_delay.add(now_us() - sent);
            }
        }
        Some(event::Body::FramesRefused(_)) => lock(seen).frames_refused += 1,
        Some(event::Body::Removed(_)) => lock(seen).removed += 1,
        _ => {}
    }
}

async fn read_datagrams(
    connection: Connection,
    seen: Arc<Mutex<Seen>>,
    window: Arc<Window>,
    keyframe: Arc<AtomicBool>,
) {
    loop {
        let datagram = match connection.read_datagram().await {
            Ok(datagram) => datagram,
            Err(error) => {
                lock(&seen).lost.get_or_insert(error.to_string());
                return;
            }
        };
        let now = now_us();
        let mut seen = lock(&seen);
        seen.datagrams += 1;
        match datagram.decode() {
            Ok(Datagram::Audio(audio)) => {
                let Some((number, sent)) = stamp(audio.payload) else {
                    continue;
                };
                if window.holds(sent) {
                    seen.voice_delay.add(now.saturating_sub(sent));
                    seen.voice
                        .entry(audio.header.track.0)
                        .or_default()
                        .add(number, audio.payload.len());
                }
            }
            Ok(Datagram::KeyframeRequest(_)) => keyframe.store(true, Ordering::Relaxed),
            _ => {}
        }
    }
}

/// The number and the time in a voice payload.
fn stamp(payload: &[u8]) -> Option<(u32, u64)> {
    Some((
        u32::from_be_bytes(payload.get(..4)?.try_into().ok()?),
        u64::from_be_bytes(payload.get(4..12)?.try_into().ok()?),
    ))
}

async fn read_video(connection: Connection, seen: Arc<Mutex<Seen>>, window: Arc<Window>) {
    while let Ok(frame) = connection.accept_video_frame().await {
        let (seen, window) = (Arc::clone(&seen), Arc::clone(&window));
        tokio::spawn(async move {
            let Ok(mut frame) = frame.read_header().await else {
                return;
            };
            let header = *frame.header();
            let mut start = Vec::with_capacity(8);
            let mut len = 0;
            loop {
                match frame.read_chunk().await {
                    Ok(Some(chunk)) => {
                        let missing = 8 - start.len();
                        start.extend_from_slice(&chunk[..missing.min(chunk.len())]);
                        len += chunk.len();
                    }
                    Ok(None) => break,
                    Err(_) => {
                        lock(&seen).video_cut += 1;
                        return;
                    }
                }
            }
            let Ok(sent) = <[u8; 8]>::try_from(start).map(u64::from_be_bytes) else {
                return;
            };
            if window.holds(sent) {
                let mut seen = lock(&seen);
                seen.video_delay.add(now_us().saturating_sub(sent));
                seen.video
                    .entry(header.track.0)
                    .or_default()
                    .add(header.frame.frame_seq, len);
            }
        });
    }
}
