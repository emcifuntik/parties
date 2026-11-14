//! A minimal forwarding server for tests.
//!
//! It admits everyone, keeps nothing and checks no permission. What it does
//! is the media plane of `docs/rust-rewrite/06-server-design.md` section 6:
//!
//! - **Audio**: a datagram from one session goes, as the same bytes, to
//!   every other session, through each recipient's [`DatagramOut`].
//! - **Video**: frame streams are accepted for tracks the session
//!   publishes, put back in order by a reorder buffer, and forwarded to the
//!   subscribed viewers as [`ForwardingCore`] decides: one stream per frame
//!   and viewer, its bytes outstanding toward that viewer until it
//!   acknowledged all of them.
//! - **Keyframe requests**: datagrams from viewers, passed on to the
//!   publisher as [`ForwardingCore`] allows.
//!
//! On the control stream it answers four requests and acknowledges every
//! other one, which makes any request a round-trip probe of that stream:
//!
//! | Request | What the test server does |
//! |---|---|
//! | `UpdateProfile` | Takes the display name as the session's label, for [`ForwardingServer::session`] |
//! | `PublishTrack` | Registers a video track of the session and returns its id |
//! | `Subscribe` | Subscribes the session to a track |
//! | `LinkReport` | Returns the server's view of the link toward the session |
//!
//! Bulk streams are read and thrown away.
//!
//! Bounds: what a session may have in flight toward the server is bounded
//! by the transport profile (64 frame streams, 16 MiB of stream data, a
//! 64 KiB datagram buffer); toward a viewer, by the backlog threshold in
//! bytes and by [`MAX_FRAMES_IN_FLIGHT`] in streams.

use core::net::SocketAddr;
use core::time::Duration;
use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use parties_media::{ReorderSink, VideoFrameReorderBuffer, video_seq_newer};
use parties_proto::bytes::{Bytes, BytesMut};
use parties_proto::ids::TrackId;
use parties_proto::media::{Datagram, KeyframeReason, KeyframeRequest, VideoFrameHeader};
use parties_proto::v2::{
    ClientFrame, LinkReportResult, PublishTrackResult, Response, ServerFrame, Track, TrackKind,
    client_frame, response, server_frame,
};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

use crate::clock::{self, now_us};
use crate::dgram::{DatagramOut, DatagramOutStats, DatagramPolicy};
use crate::frames::{FrameSendStats, SendOutcome, send_frame};
use crate::sfu::{
    Action, ForwardedFrame, ForwardingCore, PathReading, PathSampler, SessionId, ViewerPath,
};
use crate::stack::{
    Conn, ControlRx, ControlTx, Listener, PathStats, PendingSession, ServerPin, StackConfig,
    StackError,
};

/// How many frames may be outstanding toward one viewer at once. The
/// backlog threshold bounds them in bytes long before; this bounds the
/// tasks and the bookkeeping. A frame beyond it is dropped for that viewer.
pub const MAX_FRAMES_IN_FLIGHT: usize = 1024;

/// How often the server looks at its reorder buffers and at the keyframe
/// requests it put off.
pub const SERVER_TICK: Duration = Duration::from_millis(5);

/// How often the server samples the path toward each session: once a
/// second, as `sample_min_rtt` in `server/src/quic_server.cpp`.
pub const PATH_SAMPLE_INTERVAL_US: i64 = 1_000_000;

/// How a [`ForwardingServer`] is set up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ServerOptions {
    /// The stack the server listens with.
    pub stack: StackConfig,
    /// How media datagrams are admitted toward each session.
    pub datagrams: DatagramPolicy,
}

/// What the server did for one session, and what it knows about the link
/// toward it.
#[derive(Clone, Debug, Default)]
pub struct SessionReport {
    /// The session.
    pub id: SessionId,
    /// The frame streams the server sent toward the session.
    pub frames: FrameSendStats,
    /// Frames the backlog gate dropped for the session.
    pub gate_dropped: u64,
    /// Bytes queued and in flight toward the session now.
    pub outstanding_bytes: i64,
    /// The datagrams the server sent toward the session.
    pub datagrams: DatagramOutStats,
    /// The path toward the session as last sampled.
    pub path: Option<ViewerPath>,
    /// The connection's statistics when the path was last sampled.
    pub path_stats: Option<PathStats>,
}

/// A complete frame as it arrived from its publisher.
#[derive(Clone, Debug)]
struct IngressFrame {
    raw_header: Bytes,
    payload: Bytes,
}

impl AsRef<[u8]> for IngressFrame {
    fn as_ref(&self) -> &[u8] {
        &self.payload
    }
}

/// What happened to a frame stream on its way in.
enum IngressEvent {
    Started(VideoFrameHeader),
    Complete(VideoFrameHeader, IngressFrame),
    /// The stream died after its header (the sequence number is known) or
    /// before it.
    Aborted(Option<u32>),
}

/// What a reorder buffer decided, collected to act on once the buffer is
/// no longer borrowed.
#[derive(Default)]
struct Reordered {
    delivered: Vec<(VideoFrameHeader, IngressFrame)>,
    lost: bool,
}

impl ReorderSink<IngressFrame> for Reordered {
    fn deliver(&mut self, header: &VideoFrameHeader, frame: IngressFrame) {
        self.delivered.push((*header, frame));
    }

    fn lost(&mut self, _first_missing_seq: u32) {
        self.lost = true;
    }
}

/// A frame that is outstanding toward a viewer.
struct OutFrame {
    id: u64,
    track: TrackId,
    frame_seq: u32,
    abort: oneshot::Sender<()>,
}

/// What changes about a session's outgoing side.
#[derive(Default)]
struct PeerOut {
    /// At most [`MAX_FRAMES_IN_FLIGHT`].
    frames: Vec<OutFrame>,
    stats: FrameSendStats,
    sampler: PathSampler,
    path: Option<ViewerPath>,
    path_stats: Option<PathStats>,
    sampled_us: Option<i64>,
}

/// A session of the server.
struct Peer {
    id: SessionId,
    conn: Conn,
    datagrams: DatagramOut,
    /// Bytes of frame streams queued and in flight toward this session.
    outstanding: AtomicI64,
    out: Mutex<PeerOut>,
}

impl Peer {
    fn out(&self) -> MutexGuard<'_, PeerOut> {
        self.out.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The ingress side of one published track.
struct Ingress {
    publisher: SessionId,
    reorder: VideoFrameReorderBuffer<IngressFrame>,
}

/// Everything the server knows, behind one lock that is never held across
/// an await.
#[derive(Default)]
struct World {
    core: ForwardingCore,
    peers: BTreeMap<SessionId, Arc<Peer>>,
    labels: BTreeMap<String, SessionId>,
    ingress: BTreeMap<TrackId, Ingress>,
    next_session: SessionId,
    next_track: u32,
    next_out_frame: u64,
}

struct Shared {
    options: ServerOptions,
    world: Mutex<World>,
}

impl Shared {
    fn world(&self) -> MutexGuard<'_, World> {
        self.world.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// A forwarding server on the loopback interface. See the
/// [module documentation](self). Dropping it stops it.
pub struct ForwardingServer {
    address: SocketAddr,
    pin: ServerPin,
    shared: Arc<Shared>,
    tasks: Vec<JoinHandle<()>>,
}

impl core::fmt::Debug for ForwardingServer {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("ForwardingServer")
            .field("address", &self.address)
            .finish_non_exhaustive()
    }
}

impl ForwardingServer {
    /// Starts a server. Must be called inside the runtime that will run it.
    ///
    /// # Errors
    ///
    /// [`StackError::Endpoint`] when the endpoint cannot be created.
    pub fn start(options: ServerOptions) -> Result<Self, StackError> {
        let listener = Listener::bind(&options.stack)?;
        let address = listener.local_addr();
        let pin = listener.pin();
        let shared = Arc::new(Shared {
            options,
            world: Mutex::new(World {
                next_session: 1,
                next_track: 1,
                ..World::default()
            }),
        });
        let accepting = tokio::spawn(accept_loop(Arc::clone(&shared), listener));
        let ticking = tokio::spawn(tick_loop(Arc::clone(&shared)));
        Ok(Self {
            address,
            pin,
            shared,
            tasks: vec![accepting, ticking],
        })
    }

    /// The address the server listens on.
    #[must_use]
    pub const fn local_addr(&self) -> SocketAddr {
        self.address
    }

    /// What a client needs to trust this server.
    #[must_use]
    pub fn pin(&self) -> ServerPin {
        self.pin.clone()
    }

    /// The report of the session that called itself `label` in
    /// `UpdateProfile`, if it is connected.
    #[must_use]
    pub fn session(&self, label: &str) -> Option<SessionReport> {
        let world = self.shared.world();
        let id = *world.labels.get(label)?;
        let peer = world.peers.get(&id)?;
        let out = peer.out();
        Some(SessionReport {
            id,
            frames: out.stats.clone(),
            gate_dropped: world.core.gate_dropped(id),
            outstanding_bytes: peer.outstanding.load(Ordering::Relaxed),
            datagrams: peer.datagrams.stats(),
            path: out.path,
            path_stats: out.path_stats,
        })
    }
}

impl Drop for ForwardingServer {
    fn drop(&mut self) {
        for task in &self.tasks {
            task.abort();
        }
        let world = self.shared.world();
        for peer in world.peers.values() {
            peer.conn.close();
        }
    }
}

/// Admits every connection attempt.
async fn accept_loop(shared: Arc<Shared>, listener: Listener) {
    while let Some(pending) = listener.accept().await {
        let id = {
            let mut world = shared.world();
            let id = world.next_session;
            world.next_session += 1;
            id
        };
        tokio::spawn(admit(Arc::clone(&shared), pending, id));
    }
}

/// Runs the handshake of one attempt and then serves the session until its
/// connection is gone.
async fn admit(shared: Arc<Shared>, pending: PendingSession, id: SessionId) {
    let Ok(session) = pending.handshake(id).await else {
        return;
    };
    let peer = Arc::new(Peer {
        id,
        conn: session.conn.clone(),
        datagrams: DatagramOut::new(
            session.conn,
            shared.options.stack.datagram_send_buffer,
            shared.options.datagrams,
        ),
        outstanding: AtomicI64::new(0),
        out: Mutex::new(PeerOut::default()),
    });
    shared.world().peers.insert(id, Arc::clone(&peer));

    let control = tokio::spawn(control_loop(
        Arc::clone(&shared),
        Arc::clone(&peer),
        session.control_tx,
        session.control_rx,
    ));
    let frames = tokio::spawn(frames_loop(Arc::clone(&shared), Arc::clone(&peer)));
    let bulk = tokio::spawn(bulk_loop(Arc::clone(&peer)));
    datagram_loop(&shared, &peer).await;

    // The connection is gone.
    control.abort();
    frames.abort();
    bulk.abort();
    let mut world = shared.world();
    world.core.remove_session(id);
    world.peers.remove(&id);
    world.labels.retain(|_, session| *session != id);
    world.ingress.retain(|_, ingress| ingress.publisher != id);
}

/// Serves the control stream of a session.
async fn control_loop(
    shared: Arc<Shared>,
    peer: Arc<Peer>,
    mut tx: ControlTx<ServerFrame>,
    mut rx: ControlRx<ClientFrame>,
) {
    while let Ok(Some(request)) = rx.next().await {
        let payload = handle_request(&shared, &peer, request.body);
        let response = ServerFrame {
            kind: Some(server_frame::Kind::Response(Response {
                request_id: request.request_id,
                status: None,
                payload,
            })),
        };
        if tx.send(&response).await.is_err() {
            break;
        }
    }
}

/// Carries out one request and returns the payload of its response.
fn handle_request(
    shared: &Arc<Shared>,
    peer: &Arc<Peer>,
    body: Option<client_frame::Body>,
) -> Option<response::Payload> {
    let now = now_us();
    let mut world = shared.world();
    match body? {
        client_frame::Body::UpdateProfile(profile) => {
            if let Some(label) = profile.display_name {
                world.labels.insert(label, peer.id);
            }
            None
        }
        client_frame::Body::PublishTrack(publish) => {
            let id = world.next_track;
            world.next_track += 1;
            let track = TrackId(id);
            world.core.publish(track, peer.id);
            world.ingress.insert(
                track,
                Ingress {
                    publisher: peer.id,
                    reorder: VideoFrameReorderBuffer::default(),
                },
            );
            Some(response::Payload::PublishTrack(PublishTrackResult {
                track: Some(Track {
                    id,
                    kind: TrackKind::Screen.into(),
                    session_id: peer.id,
                    user_id: peer.id,
                    codec: publish.codec,
                    width: publish.width,
                    height: publish.height,
                    ..Track::default()
                }),
            }))
        }
        client_frame::Body::Subscribe(subscribe) => {
            let mut actions = Vec::new();
            world
                .core
                .subscribe(peer.id, TrackId(subscribe.track_id), now, &mut actions);
            execute(shared, &mut world, actions, None);
            None
        }
        client_frame::Body::LinkReport(_) => {
            let out = peer.out();
            let path = out.path.unwrap_or_default();
            let unsigned = |value: i64| u64::try_from(value).unwrap_or(0);
            // The budget of the first track the session watches, if any.
            let threshold = world
                .ingress
                .keys()
                .next()
                .map_or(0, |&track| world.core.budget(peer.id, track));
            Some(response::Payload::LinkReport(LinkReportResult {
                srtt_us: path.srtt_us,
                loss_permille: path.loss_permille,
                video_outstanding_bytes: unsigned(peer.outstanding.load(Ordering::Relaxed)),
                video_threshold_bytes: unsigned(threshold),
                video_frames_dropped: world.core.gate_dropped(peer.id),
                video_streams_reset: out.stats.aborted,
            }))
        }
        _ => None,
    }
}

/// Reads the datagrams of a session until its connection is gone.
async fn datagram_loop(shared: &Arc<Shared>, peer: &Arc<Peer>) {
    while let Ok(bytes) = peer.conn.read_datagram().await {
        match Datagram::decode(&bytes) {
            Ok(Datagram::Audio(_)) => {
                let others: Vec<Arc<Peer>> = shared
                    .world()
                    .peers
                    .values()
                    .filter(|other| other.id != peer.id)
                    .cloned()
                    .collect();
                for other in others {
                    // The same bytes for every recipient, without a copy.
                    other.datagrams.send_media(bytes.clone());
                }
            }
            Ok(Datagram::KeyframeRequest(request)) => {
                let mut world = shared.world();
                let mut actions = Vec::new();
                world.core.on_viewer_request(
                    peer.id,
                    request.track,
                    now_us(),
                    peer.outstanding.load(Ordering::Relaxed),
                    &mut actions,
                );
                execute(shared, &mut world, actions, None);
            }
            // Unknown types are ignored; a datagram that does not decode is
            // dropped.
            _ => {}
        }
    }
}

/// Accepts the frame streams of a session, each in a task of its own: one
/// frame never waits for another.
async fn frames_loop(shared: Arc<Shared>, peer: Arc<Peer>) {
    while let Ok(incoming) = peer.conn.accept_frame().await {
        let shared = Arc::clone(&shared);
        let session = peer.id;
        tokio::spawn(async move {
            let Ok(reader) = incoming.read_header().await else {
                // Which frame died is unknown, and so is its track: every
                // track of the session is told.
                let tracks: Vec<TrackId> = shared
                    .world()
                    .ingress
                    .iter()
                    .filter(|(_, ingress)| ingress.publisher == session)
                    .map(|(&track, _)| track)
                    .collect();
                for track in tracks {
                    on_ingress(&shared, track, IngressEvent::Aborted(None));
                }
                return;
            };
            let track = reader.header().track;
            let header = reader.header().frame;
            let raw_header = reader.raw_header().clone();
            // A frame stream is accepted only for a track the session
            // publishes; dropping the reader stops any other.
            if shared.world().core.publisher_of(track) != Some(session) {
                return;
            }
            on_ingress(&shared, track, IngressEvent::Started(header));
            let event = match reader.read_payload().await {
                Ok(payload) => IngressEvent::Complete(
                    header,
                    IngressFrame {
                        raw_header,
                        payload,
                    },
                ),
                Err(_) => IngressEvent::Aborted(Some(header.frame_seq)),
            };
            on_ingress(&shared, track, event);
        });
    }
}

/// Reads bulk streams and throws their bytes away.
async fn bulk_loop(peer: Arc<Peer>) {
    while let Ok(mut stream) = peer.conn.accept_bulk().await {
        tokio::spawn(async move { while let Ok(Some(_)) = stream.read().await {} });
    }
}

/// Feeds one ingress event to the track's reorder buffer and forwards what
/// comes out.
fn on_ingress(shared: &Arc<Shared>, track: TrackId, event: IngressEvent) {
    let now = now_us();
    let mut world = shared.world();
    let Some(ingress) = world.ingress.get_mut(&track) else {
        return;
    };
    let mut reordered = Reordered::default();
    match event {
        IngressEvent::Started(header) => ingress.reorder.on_frame_started(&header, now),
        IngressEvent::Complete(header, frame) => {
            ingress
                .reorder
                .on_frame(&header, frame, now, &mut reordered);
        }
        IngressEvent::Aborted(Some(frame_seq)) => {
            ingress
                .reorder
                .on_frame_aborted(frame_seq, now, &mut reordered);
        }
        IngressEvent::Aborted(None) => {
            reordered.lost = !ingress.reorder.keyframe_in_flight(now);
        }
    }
    forward(shared, &mut world, track, reordered, now);
}

/// Forwards the frames a reorder buffer delivered and asks for a keyframe
/// when it reported a loss.
fn forward(
    shared: &Arc<Shared>,
    world: &mut World,
    track: TrackId,
    reordered: Reordered,
    now: i64,
) {
    for (header, frame) in reordered.delivered {
        let info = ForwardedFrame {
            track,
            frame_seq: header.frame_seq,
            keyframe: header.is_keyframe(),
            len: frame.raw_header.len() + frame.payload.len(),
        };
        let mut actions = Vec::new();
        let World { core, peers, .. } = &mut *world;
        core.on_frame(
            &info,
            now,
            |viewer| {
                peers
                    .get(&viewer)
                    .map_or(0, |peer| peer.outstanding.load(Ordering::Relaxed))
            },
            &mut actions,
        );
        execute(shared, world, actions, Some((&info, &frame)));
    }
    if reordered.lost {
        let mut actions = Vec::new();
        world.core.request_keyframe(track, now, &mut actions);
        execute(shared, world, actions, None);
    }
}

/// Carries out what the forwarding core decided. `frame` is the frame that
/// is being forwarded, when there is one.
fn execute(
    shared: &Arc<Shared>,
    world: &mut World,
    actions: Vec<Action>,
    frame: Option<(&ForwardedFrame, &IngressFrame)>,
) {
    let mut actions = VecDeque::from(actions);
    while let Some(action) = actions.pop_front() {
        match action {
            Action::Forward { viewer } => {
                let Some((info, frame)) = frame else {
                    continue;
                };
                if !start_send(shared, world, viewer, info, frame) {
                    let mut more = Vec::new();
                    world
                        .core
                        .on_send_failed(viewer, info.track, now_us(), &mut more);
                    actions.extend(more);
                }
            }
            Action::AbortAll { viewer, track } => {
                abort_frames(world, viewer, |out| out.track == track);
            }
            Action::AbortOlder {
                viewer,
                track,
                before_seq,
            } => {
                abort_frames(world, viewer, |out| {
                    out.track == track && video_seq_newer(before_seq, out.frame_seq)
                });
            }
            Action::RequestKeyframe { publisher, track } => {
                if let Some(peer) = world.peers.get(&publisher) {
                    let request = KeyframeRequest {
                        track,
                        reason: KeyframeReason::UNSPECIFIED,
                    };
                    let mut datagram = BytesMut::with_capacity(request.encoded_len());
                    request.encode(&mut datagram);
                    // Control, not media: the gate never refuses it.
                    peer.datagrams.send_control(datagram.freeze());
                }
            }
        }
    }
}

/// Abandons the frames toward `viewer` that `which` picks: their streams
/// are reset, so that stale frames stop using the link.
fn abort_frames(world: &World, viewer: SessionId, which: impl Fn(&OutFrame) -> bool) {
    let Some(peer) = world.peers.get(&viewer) else {
        return;
    };
    let mut out = peer.out();
    let (abort, keep): (Vec<OutFrame>, Vec<OutFrame>) = core::mem::take(&mut out.frames)
        .into_iter()
        .partition(which);
    out.frames = keep;
    drop(out);
    for frame in abort {
        // The task that sends the frame resets its stream and settles the
        // accounting.
        let _ = frame.abort.send(());
    }
}

/// Starts the stream of one frame toward one viewer. Returns `false` when
/// nothing was started.
fn start_send(
    shared: &Arc<Shared>,
    world: &mut World,
    viewer: SessionId,
    info: &ForwardedFrame,
    frame: &IngressFrame,
) -> bool {
    let Some(peer) = world.peers.get(&viewer).cloned() else {
        return false;
    };
    let id = world.next_out_frame;
    world.next_out_frame += 1;
    let (abort, aborted) = oneshot::channel();
    {
        let mut out = peer.out();
        if out.frames.len() >= MAX_FRAMES_IN_FLIGHT {
            return false;
        }
        out.frames.push(OutFrame {
            id,
            track: info.track,
            frame_seq: info.frame_seq,
            abort,
        });
        out.stats.started += 1;
        out.stats.peak_in_flight = out.stats.peak_in_flight.max(out.frames.len());
    }
    // Charged before the send, so that a completion never underflows.
    let bytes = i64::try_from(info.len).unwrap_or(i64::MAX);
    peer.outstanding.fetch_add(bytes, Ordering::Relaxed);

    let shared = Arc::clone(shared);
    let info = *info;
    let frame = frame.clone();
    tokio::spawn(async move {
        let sent = send_frame(
            &peer.conn,
            frame.raw_header,
            info.keyframe,
            frame.payload,
            aborted,
        )
        .await;
        peer.outstanding.fetch_sub(bytes, Ordering::Relaxed);
        {
            let mut out = peer.out();
            out.frames.retain(|frame| frame.id != id);
            out.stats.record(&sent);
        }
        if sent.outcome == SendOutcome::Failed {
            // The viewer missed a frame: it can only resume at a keyframe.
            let mut world = shared.world();
            let mut actions = Vec::new();
            world
                .core
                .on_send_failed(viewer, info.track, now_us(), &mut actions);
            execute(&shared, &mut world, actions, None);
        }
    });
    true
}

/// The server's clock: expires the gaps of the reorder buffers, sends the
/// keyframe requests that were put off, and samples the paths.
async fn tick_loop(shared: Arc<Shared>) {
    loop {
        clock::sleep(SERVER_TICK).await;
        let now = now_us();
        let mut world = shared.world();

        let tracks: Vec<TrackId> = world.ingress.keys().copied().collect();
        for track in tracks {
            let mut reordered = Reordered::default();
            let World { ingress, peers, .. } = &mut *world;
            let Some(ingress) = ingress.get_mut(&track) else {
                continue;
            };
            // The publisher's round-trip time sets how long a missing
            // frame is waited for.
            if let Some(publisher) = peers.get(&ingress.publisher) {
                ingress.reorder.set_rtt(micros(publisher.conn.rtt()));
            }
            ingress.reorder.poll(now, &mut reordered);
            // Keep asking while no keyframe is arriving: the request or the
            // keyframe itself may have been lost. The coalescer paces it.
            reordered.lost |= ingress.reorder.should_request_keyframe(now);
            forward(&shared, &mut world, track, reordered, now);
        }

        let mut actions = Vec::new();
        world.core.tick(now, &mut actions);
        execute(&shared, &mut world, actions, None);

        let World { core, peers, .. } = &mut *world;
        for peer in peers.values() {
            let mut out = peer.out();
            if out
                .sampled_us
                .is_some_and(|sampled_us| now - sampled_us < PATH_SAMPLE_INTERVAL_US)
            {
                continue;
            }
            out.sampled_us = Some(now);
            let stats = peer.conn.path_stats();
            let path = out.sampler.sample(&PathReading {
                srtt_us: micros(stats.rtt),
                min_rtt_us: stats.min_rtt.map(micros),
                packets: stats.sent_packets.zip(stats.lost_packets),
            });
            out.path = Some(path);
            out.path_stats = Some(stats);
            core.set_path(peer.id, path);
        }
    }
}

/// A duration in microseconds, saturating.
pub(crate) fn micros(duration: Duration) -> u32 {
    u32::try_from(duration.as_micros()).unwrap_or(u32::MAX)
}
