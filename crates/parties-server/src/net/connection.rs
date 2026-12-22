//! One connection, from the handshake to its close
//! (`docs/rust-rewrite/06-server-design.md` sections 3 and 4).

use core::net::{IpAddr, SocketAddr};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, PoisonError};

use parties_proto::bytes::{Bytes, BytesMut};
use parties_proto::codes::{CloseCode, StreamResetCode};
use parties_proto::frame::FrameCodec;
use parties_proto::ids::SessionId;
use parties_proto::limits::{MAX_BUFFERED_VIDEO_INGRESS, MAX_BULK_STREAMS, MAX_FILE_STREAMS};
use parties_proto::media::datagram::{Datagram, KeyframeReason};
use parties_proto::prost::Message as _;
use parties_proto::request::RequestKind;
use parties_proto::stream::StreamType;
use parties_proto::v2::{self, response::Payload, server_frame::Kind};
use parties_transport::handshake::server::Unauthenticated;
use parties_transport::handshake::server::{Admission, AdmissionPolicy, AdmissionRequest};
use parties_transport::{
    Connection, FrameReader, FrameWriter, IncomingStream, IncomingVideoFrame, RecvStream, Refusal,
    SendStream, ServerSession, StreamError, VideoFrameReader,
};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, oneshot};
use tokio::task::JoinSet;

use crate::gate::served_by_connection;
use crate::routing::VideoLimits;

use super::admission::HandshakeEnd;
use super::files;
use super::limits::{
    CLOSE_LINGER, LEAVE_LINGER, MAX_REQUESTS_IN_FLIGHT, MAX_VIDEO_FRAMES_IN_FLIGHT,
    STREAM_HEADER_TIMEOUT, VIDEO_FRAME_TIMEOUT,
};
use super::media::{AudioRates, Peer, audio_route};
use super::outbox::{Next, Outbox};
use super::rate::{Charge, RequestRates, rate_class};
use super::video::{Action, ForwardedFrame, LimitReason, PathSampler, VideoPolicer};
use super::world_task::{AdmitReply, Command, SessionGuard};
use super::{Counters, Shared};

/// The world as the transport's admission policy.
struct WorldPolicy {
    shared: Arc<Shared>,
    admitted: Option<(Arc<Outbox>, SessionGuard)>,
    /// The last login was refused for how many members its address has made
    /// ([`super::limits::MAX_NEW_IDENTITIES_PER_ADDRESS`]).
    too_many_newcomers: bool,
}

impl AdmissionPolicy for WorldPolicy {
    async fn admit(&mut self, request: AdmissionRequest) -> Admission {
        let (reply, answer) = oneshot::channel();
        let command = Command::Admit {
            request: Box::new(request),
            reply,
        };
        if self.shared.world.send(command).await.is_err() {
            return Admission::Refuse(Refusal::ServerFull);
        }
        let answer = answer.await;
        self.too_many_newcomers = matches!(answer, Ok(AdmitReply::TooManyNewcomers));
        match answer {
            Ok(AdmitReply::Admitted {
                ok,
                ready,
                outbox,
                guard,
            }) => {
                self.admitted = Some((outbox, guard));
                Admission::admit(ok, ready)
            }
            Ok(AdmitReply::Refused(refusal)) => Admission::Refuse(refusal),
            // A join code is what still admits this newcomer.
            Ok(AdmitReply::TooManyNewcomers) => Admission::Refuse(Refusal::JoinRequired),
            Err(_) => Admission::Refuse(Refusal::ServerFull),
        }
    }
}

/// Runs a connection that was accepted: the handshake, then the session.
/// `validated` is whether the client had proved its address by then.
pub(super) async fn serve(
    shared: Arc<Shared>,
    unauthenticated: Unauthenticated,
    address: SocketAddr,
    validated: bool,
) {
    let ip = address.ip();
    let info = shared.info();
    let mut policy = WorldPolicy {
        shared: Arc::clone(&shared),
        admitted: None,
        too_many_newcomers: false,
    };
    let result = unauthenticated.handshake(&info, &mut policy).await;
    let session = match result {
        Ok(session) => session,
        Err(error) => {
            // A login that was turned down is counted as one whatever the
            // reason; only some reasons are held against the address.
            if error.is_refused_login() {
                Counters::add(&shared.counters.auth_failed);
            } else {
                Counters::add(&shared.counters.handshakes_abandoned);
            }
            // That others behind the address joined today is not held
            // against it: a member there signs in without a delay.
            let end = if error.is_failed_authentication() && !policy.too_many_newcomers {
                HandshakeEnd::Failed
            } else {
                HandshakeEnd::Abandoned
            };
            shared
                .table()
                .handshake_ended(ip, validated, end, shared.now_us());
            tracing::debug!(%error, "handshake failed");
            // An admitted session whose handshake failed ends with the
            // guard here.
            return;
        }
    };
    shared
        .table()
        .handshake_ended(ip, validated, HandshakeEnd::Session, shared.now_us());
    if let Some((outbox, guard)) = policy.admitted.take() {
        Counters::add(&shared.counters.sessions_admitted);
        run_session(&shared, session, outbox, guard, ip).await;
    } else {
        session.connection.close(CloseCode::Normal);
    }
    shared.table().connection_closed(ip, shared.now_us());
}

async fn run_session(
    shared: &Arc<Shared>,
    session: ServerSession,
    outbox: Arc<Outbox>,
    guard: SessionGuard,
    address: IpAddr,
) {
    let id = guard.session();
    let ServerSession {
        connection,
        control_tx,
        control_rx,
        ..
    } = session;
    let peer = Arc::new(Peer::new(id, connection.clone(), shared.send_buffer));
    if shared
        .world
        .send(Command::Attach {
            session: id,
            peer: Arc::clone(&peer),
        })
        .await
        .is_err()
    {
        connection.close(CloseCode::ServerShutdown);
        return;
    }
    let rates = Arc::new(Mutex::new(RequestRates::new()));
    let (left, leaving) = oneshot::channel();
    // The control stream, which outlives a leave: its writer answers it.
    let mut control = JoinSet::new();
    control.spawn(writer(Arc::clone(&outbox), control_tx, connection.clone()));
    control.spawn(reader(
        Arc::clone(shared),
        id,
        control_rx,
        Arc::clone(&outbox),
        Arc::clone(&peer),
        Arc::clone(&rates),
        left,
    ));
    // What the session does besides, which a leave ends.
    let mut media = JoinSet::new();
    media.spawn(datagrams(Arc::clone(shared), Arc::clone(&peer)));
    media.spawn(streams(
        Arc::clone(shared),
        id,
        connection.clone(),
        Arc::clone(&outbox),
        rates,
        address,
    ));
    media.spawn(video_ingress(Arc::clone(shared), id, connection.clone()));
    let lost = tokio::select! {
        lost = connection.closed() => lost,
        Ok(()) = leaving => {
            leave(shared, id, &connection, &outbox, &mut media).await
        }
    };
    tracing::debug!(session = id.0, reason = %lost, "connection closed");
    media.abort_all();
    control.abort_all();
    while media.join_next().await.is_some() {}
    while control.join_next().await.is_some() {}
    drop(guard);
}

/// The client finished its side of the control stream: the session leaves
/// (`docs/rust-rewrite/03-protocol-v2.md` section 10). Returns how the
/// connection ended.
///
/// The order is the one of a close: first the datagrams, the bulk and
/// transfer streams and the video of the session stop being served, so
/// that nothing of the session reaches the world after it ended. Then the
/// world is told, behind the requests the client sent before the end, and
/// it ends the session exactly as for a closed connection (voice, presence,
/// the local grant, the uploads the session carried). Then the writer
/// finishes the server's side of the stream, which tells the client so,
/// and closes the connection once that end is acknowledged. The connection
/// gets [`LEAVE_LINGER`] in all; a client that keeps it longer is cut off.
async fn leave(
    shared: &Shared,
    session: SessionId,
    connection: &Connection,
    outbox: &Outbox,
    media: &mut JoinSet<()>,
) -> parties_transport::ConnectionLost {
    let deadline = tokio::time::Instant::now() + LEAVE_LINGER;
    media.abort_all();
    while media.join_next().await.is_some() {}
    if shared.world.send(Command::Leave { session }).await.is_err() {
        // The world has stopped: the stream ends without it.
        outbox.close(CloseCode::Normal);
    }
    if let Ok(lost) = tokio::time::timeout_at(deadline, connection.closed()).await {
        return lost;
    }
    tracing::debug!(
        session = session.0,
        "a session that left kept its connection"
    );
    connection.close(CloseCode::Normal);
    connection.closed().await
}

/// Encodes a response for the control stream.
fn response_frame(response: v2::Response) -> Option<Bytes> {
    let mut bytes = BytesMut::new();
    FrameCodec::CONTROL
        .encode(
            &v2::ServerFrame {
                kind: Some(Kind::Response(response)),
            },
            &mut bytes,
        )
        .ok()
        .map(|()| bytes.freeze())
}

/// Pushes a response the connection makes itself.
fn respond(outbox: &Outbox, response: v2::Response) {
    if let Some(bytes) = response_frame(response) {
        // An overflow closes the session; the world learns it when the
        // connection ends.
        let _ = outbox.push(bytes);
    }
}

fn status(code: v2::StatusCode, message: &str) -> v2::Status {
    v2::Status {
        code: code.into(),
        message: message.to_owned(),
        ..v2::Status::default()
    }
}

/// Drains the outbox to the control stream, in order.
async fn writer(
    outbox: Arc<Outbox>,
    mut control: FrameWriter<v2::ServerFrame>,
    connection: Connection,
) {
    loop {
        match outbox.next().await {
            Next::Frame(frame) => {
                tokio::select! {
                    result = control.send_encoded(&frame) => {
                        if result.is_err() {
                            connection.close(CloseCode::ProtocolViolation);
                            return;
                        }
                        outbox.written();
                    }
                    code = outbox.interrupted(CLOSE_LINGER) => {
                        connection.close(code);
                        return;
                    }
                }
            }
            Next::Finish(code) => {
                let stream = control.stream_mut();
                if stream.finish().is_ok() {
                    let _ = tokio::time::timeout(CLOSE_LINGER, stream.acknowledged()).await;
                }
                connection.close(code);
                return;
            }
            Next::Abort(code) => {
                connection.close(code);
                return;
            }
            Next::Wait => {}
        }
    }
}

/// Reads requests from the control stream.
async fn reader(
    shared: Arc<Shared>,
    session: SessionId,
    mut control: FrameReader<v2::ClientFrame>,
    outbox: Arc<Outbox>,
    peer: Arc<Peer>,
    rates: Arc<Mutex<RequestRates>>,
    left: oneshot::Sender<()>,
) {
    let in_flight = Arc::new(Semaphore::new(MAX_REQUESTS_IN_FLIGHT));
    loop {
        let frame = match control.next().await {
            Ok(Some(frame)) => frame,
            Ok(None) => {
                // The client finished its side: it is leaving. Every
                // request before the end is in the world's queue already;
                // the session's task does the rest ([`leave`]).
                let _ = left.send(());
                return;
            }
            Err(error) => {
                // A malformed frame has closed the connection already.
                tracing::debug!(session = session.0, %error, "control stream failed");
                peer.connection.close(CloseCode::ProtocolViolation);
                return;
            }
        };
        shared.traffic.add_in(frame.encoded_len());
        let kind = frame.body.as_ref().map(RequestKind::of);
        let charge = rates
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .charge(rate_class(kind), shared.now_us());
        match charge {
            Charge::Pass => {}
            Charge::Limited { retry_after_ms } => {
                shared.counters.rate_limited.fetch_add(1, Ordering::Relaxed);
                respond(
                    &outbox,
                    v2::Response {
                        request_id: frame.request_id,
                        status: Some(v2::Status {
                            retry_after_ms,
                            ..status(v2::StatusCode::RateLimited, "rate limited")
                        }),
                        payload: None,
                    },
                );
                continue;
            }
            Charge::Close => {
                outbox.abort(CloseCode::RateLimited);
                return;
            }
        }
        if kind.is_some_and(served_by_connection) {
            respond(&outbox, link_report(&shared, &peer, frame.request_id));
            continue;
        }
        let Ok(permit) = Arc::clone(&in_flight).acquire_owned().await else {
            return;
        };
        let command = Command::Request {
            session,
            frame: Box::new(frame),
            kind,
            permit,
        };
        if shared.world.send(command).await.is_err() {
            return;
        }
    }
}

/// `LinkReport`: what the transport and the video path know about this
/// connection. The loss is the one of the last path sample (over about
/// [`super::limits::PATH_SAMPLE_INTERVAL`]) of what the server sends.
fn link_report(shared: &Shared, peer: &Peer, request_id: u32) -> v2::Response {
    let (threshold, dropped, loss_permille) = {
        let hub = shared.video();
        (
            hub.core.budget(peer.session),
            hub.core.gate_dropped(peer.session),
            hub.samplers
                .get(&peer.session)
                .map_or(0, PathSampler::loss_permille),
        )
    };
    let stats = peer.connection.stats();
    let result = v2::LinkReportResult {
        srtt_us: u32::try_from(stats.rtt.as_micros()).unwrap_or(u32::MAX),
        loss_permille,
        video_outstanding_bytes: u64::try_from(peer.video.outstanding()).unwrap_or(0),
        video_threshold_bytes: u64::try_from(threshold).unwrap_or(0),
        video_frames_dropped: dropped
            .saturating_add(peer.video.send_failed.load(Ordering::Relaxed)),
        video_streams_reset: peer.video.streams_reset.load(Ordering::Relaxed),
    };
    v2::Response {
        request_id,
        status: None,
        payload: Some(Payload::LinkReport(result)),
    }
}

/// Audio and keyframe requests.
async fn datagrams(shared: Arc<Shared>, peer: Arc<Peer>) {
    let session = peer.session;
    let mut rates = AudioRates::default();
    let mut actions = Vec::new();
    loop {
        let Ok(datagram) = peer.connection.read_datagram().await else {
            return;
        };
        let len = datagram.bytes().len();
        shared.traffic.add_in(len);
        let now = shared.now_us();
        let decoded = match datagram.decode() {
            Ok(Datagram::Audio(audio)) => Ok(audio.header.track),
            Ok(Datagram::KeyframeRequest(request)) => Err(Some(request.track)),
            Ok(Datagram::Unknown(_)) | Err(_) => Err(None),
        };
        let table = shared.media();
        match decoded {
            Ok(track) => {
                let recipients = match audio_route(&table.routing, session, track) {
                    Ok(recipients) => recipients,
                    Err(_) => {
                        Counters::add(&shared.counters.audio_dropped_unrouted);
                        continue;
                    }
                };
                let owned = |track| {
                    table
                        .routing
                        .track(track)
                        .is_some_and(|route| route.owner == session)
                };
                if !rates.charge(track, now, owned) {
                    Counters::add(&shared.counters.audio_dropped_rate);
                    continue;
                }
                let bytes = datagram.into_bytes();
                for recipient in recipients.iter().filter(|&&r| r != session) {
                    let Some(target) = table.peers.get(recipient) else {
                        continue;
                    };
                    if target
                        .datagrams
                        .send(&target.connection, bytes.clone(), true, now)
                    {
                        shared
                            .counters
                            .audio_forwarded
                            .fetch_add(1, Ordering::Relaxed);
                    }
                }
            }
            Err(Some(track)) => {
                {
                    let mut hub = shared.video();
                    hub.core.on_viewer_request(
                        session,
                        track,
                        now,
                        peer.video.outstanding(),
                        &mut actions,
                    );
                }
                for action in actions.drain(..) {
                    if let Action::RequestKeyframe { publisher, track } = action {
                        shared.request_keyframe(&table, publisher, track, KeyframeReason::LOSS);
                    }
                }
            }
            Err(None) => {
                Counters::add(&shared.counters.audio_dropped_malformed);
            }
        }
    }
}

/// The bidirectional streams a client opens: bulk requests and transfers.
async fn streams(
    shared: Arc<Shared>,
    session: SessionId,
    connection: Connection,
    outbox: Arc<Outbox>,
    rates: Arc<Mutex<RequestRates>>,
    address: IpAddr,
) {
    let bulk = Arc::new(Semaphore::new(
        usize::try_from(MAX_BULK_STREAMS).unwrap_or(4),
    ));
    let transfers = Arc::new(Semaphore::new(
        usize::try_from(MAX_FILE_STREAMS).unwrap_or(4),
    ));
    let mut handlers = JoinSet::new();
    loop {
        let incoming = tokio::select! {
            incoming = connection.accept_stream() => incoming,
            Some(_) = handlers.join_next(), if !handlers.is_empty() => continue,
        };
        let Ok(incoming) = incoming else {
            return;
        };
        let context = StreamContext {
            shared: Arc::clone(&shared),
            session,
            outbox: Arc::clone(&outbox),
            rates: Arc::clone(&rates),
            bulk: Arc::clone(&bulk),
            transfers: Arc::clone(&transfers),
            address,
        };
        handlers.spawn(stream(context, incoming));
    }
}

struct StreamContext {
    shared: Arc<Shared>,
    session: SessionId,
    outbox: Arc<Outbox>,
    rates: Arc<Mutex<RequestRates>>,
    bulk: Arc<Semaphore>,
    transfers: Arc<Semaphore>,
    /// The client's address: its share of the server's transfer slots.
    address: IpAddr,
}

fn reset(send: &mut SendStream, recv: &mut RecvStream, code: StreamResetCode) {
    send.reset(code);
    recv.stop(code);
}

async fn stream(context: StreamContext, incoming: IncomingStream) {
    let Ok(Ok((stream_type, mut send, mut recv))) =
        tokio::time::timeout(STREAM_HEADER_TIMEOUT, incoming.accept()).await
    else {
        return;
    };
    match stream_type {
        StreamType::Bulk => {
            let Ok(permit) = Arc::clone(&context.bulk).try_acquire_owned() else {
                reset(&mut send, &mut recv, StreamResetCode::LimitExceeded);
                return;
            };
            bulk(&context, send, recv).await;
            drop(permit);
        }
        StreamType::Upload | StreamType::Download | StreamType::PictureUpload => {
            let permits = Arc::clone(&context.transfers)
                .try_acquire_owned()
                .ok()
                .and_then(|own| Some((own, context.shared.transfer_slot(context.address)?)));
            let Some(permits) = permits else {
                Counters::add(&context.shared.counters.transfers_refused);
                reset(&mut send, &mut recv, StreamResetCode::LimitExceeded);
                return;
            };
            Counters::add(&context.shared.counters.transfers_started);
            let transfer = files::Transfer {
                shared: Arc::clone(&context.shared),
                session: context.session,
                send,
                recv,
            };
            match stream_type {
                StreamType::Upload => transfer.upload().await,
                StreamType::Download => transfer.download().await,
                _ => transfer.picture().await,
            }
            drop(permits);
        }
        StreamType::Control | StreamType::VideoFrame => {
            reset(&mut send, &mut recv, StreamResetCode::NotAllowed);
        }
    }
}

/// One bulk request: a `ClientFrame` and FIN in, the frames of the page and
/// FIN out.
async fn bulk(context: &StreamContext, mut send: SendStream, recv: RecvStream) {
    let mut reader = FrameReader::<v2::ClientFrame>::new(recv, FrameCodec::BULK);
    let frame = match tokio::time::timeout(STREAM_HEADER_TIMEOUT, reader.next()).await {
        Ok(Ok(Some(frame))) => frame,
        Ok(Ok(None) | Err(_)) | Err(_) => {
            send.reset(StreamResetCode::Malformed);
            return;
        }
    };
    let shared = &context.shared;
    shared.traffic.add_in(frame.encoded_len());
    let mut writer = FrameWriter::<v2::Response>::new(send, FrameCodec::BULK);
    let kind = frame.body.as_ref().map(RequestKind::of);
    let charge = context
        .rates
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .charge(rate_class(kind), shared.now_us());
    match charge {
        Charge::Pass => {}
        Charge::Limited { retry_after_ms } => {
            shared.counters.rate_limited.fetch_add(1, Ordering::Relaxed);
            let refusal = v2::Response {
                request_id: frame.request_id,
                status: Some(v2::Status {
                    retry_after_ms,
                    ..status(v2::StatusCode::RateLimited, "rate limited")
                }),
                payload: None,
            };
            if writer.send(&refusal).await.is_ok() {
                let _ = writer.stream_mut().finish();
            }
            return;
        }
        Charge::Close => {
            context.outbox.abort(CloseCode::RateLimited);
            return;
        }
    }
    let (reply, answer) = oneshot::channel();
    let command = Command::Bulk {
        session: context.session,
        frame: Box::new(frame),
        reply,
    };
    if shared.world.send(command).await.is_err() {
        return;
    }
    let Ok(frames) = answer.await else {
        return;
    };
    for frame in &frames {
        if writer.send(frame).await.is_err() {
            return;
        }
    }
    let _ = writer.stream_mut().finish();
}

/// Video frame streams from a publisher.
async fn video_ingress(shared: Arc<Shared>, session: SessionId, connection: Connection) {
    // What frames being read and forwarded hold, for this session.
    let held = Arc::new(Semaphore::new(
        usize::try_from(MAX_BUFFERED_VIDEO_INGRESS).unwrap_or(usize::MAX),
    ));
    let mut frames = JoinSet::new();
    loop {
        let incoming = tokio::select! {
            incoming = connection.accept_video_frame() => incoming,
            Some(_) = frames.join_next(), if !frames.is_empty() => continue,
        };
        let Ok(incoming) = incoming else {
            return;
        };
        frames.spawn(video_frame(
            Arc::clone(&shared),
            session,
            incoming,
            Arc::clone(&held),
        ));
    }
}

/// A frame whose bytes are held while it is forwarded: the permits of the
/// session's ingress budget go when the last viewer is done with it.
struct HeldFrame {
    raw_header: Bytes,
    payload: Bytes,
    _permit: OwnedSemaphorePermit,
}

async fn video_frame(
    shared: Arc<Shared>,
    session: SessionId,
    incoming: IncomingVideoFrame,
    held: Arc<Semaphore>,
) {
    let Ok(Ok(mut reader)) =
        tokio::time::timeout(STREAM_HEADER_TIMEOUT, incoming.read_header()).await
    else {
        shared
            .counters
            .video_rejected
            .fetch_add(1, Ordering::Relaxed);
        return;
    };
    let header = *reader.header();
    let table = shared.media();
    let route = table
        .routing
        .track(header.track)
        .filter(|route| route.owner == session && route.kind.is_video() && route.may_send);
    let Some(route) = route else {
        shared
            .counters
            .video_rejected
            .fetch_add(1, Ordering::Relaxed);
        reader.reject(StreamResetCode::NotAllowed);
        return;
    };
    // The role limits that need the header only: before a byte of the
    // payload is read.
    let limits = route.video.unwrap_or(VideoLimits::NONE);
    let now_us = shared.video_clock.frame_us(&header, shared.now_us());
    let checked = shared
        .video()
        .policers
        .entry(header.track)
        .or_insert_with(|| VideoPolicer::new(limits, now_us))
        .check_header(&header.frame, limits, now_us);
    if let Err(reason) = checked {
        refuse_frame(&shared, session, reader, reason);
        return;
    }
    // Read the frame, charging every chunk to the session's ingress budget.
    let read = async {
        let mut payload = BytesMut::new();
        let mut permit: Option<OwnedSemaphorePermit> = None;
        loop {
            match reader.read_chunk().await {
                Ok(Some(chunk)) => {
                    let Ok(len) = u32::try_from(chunk.len()) else {
                        return Err(StreamResetCode::TooLarge);
                    };
                    let Ok(more) = Arc::clone(&held).try_acquire_many_owned(len) else {
                        return Err(StreamResetCode::FrameDropped);
                    };
                    match permit.as_mut() {
                        Some(permit) => permit.merge(more),
                        None => permit = Some(more),
                    }
                    payload.extend_from_slice(&chunk);
                }
                Ok(None) => return Ok((payload.freeze(), permit)),
                Err(StreamError::TooLarge { .. }) => return Err(StreamResetCode::TooLarge),
                Err(_) => return Err(StreamResetCode::Cancelled),
            }
        }
    };
    let (payload, permit) = match tokio::time::timeout(VIDEO_FRAME_TIMEOUT, read).await {
        Ok(Ok(read)) => read,
        Ok(Err(code)) => {
            shared
                .counters
                .video_rejected
                .fetch_add(1, Ordering::Relaxed);
            reader.reject(code);
            return;
        }
        Err(_) => {
            shared
                .counters
                .video_rejected
                .fetch_add(1, Ordering::Relaxed);
            reader.reject(StreamResetCode::Cancelled);
            return;
        }
    };
    let Some(permit) = permit.or_else(|| Arc::clone(&held).try_acquire_many_owned(0).ok()) else {
        return;
    };
    if let Some(policer) = shared.video().policers.get_mut(&header.track) {
        policer.charge(payload.len());
    }
    let raw_header = reader.raw_header().clone();
    let len = raw_header.len() + payload.len();
    shared.traffic.add_in(len);
    let frame = Arc::new(HeldFrame {
        raw_header,
        payload,
        _permit: permit,
    });
    let forwarded = ForwardedFrame {
        track: header.track,
        frame_seq: header.frame.frame_seq,
        keyframe: header.frame.is_keyframe(),
        len,
    };
    let now = shared.now_us();
    let mut actions = Vec::new();
    {
        let mut hub = shared.video();
        hub.core.on_frame(
            &forwarded,
            now,
            |viewer| {
                table
                    .peers
                    .get(&viewer)
                    .map_or(0, |peer| peer.video.outstanding())
            },
            &mut actions,
        );
    }
    let mut failed = Vec::new();
    for action in &actions {
        match *action {
            Action::Forward { viewer } => {
                let Some(peer) = table.peers.get(&viewer) else {
                    continue;
                };
                let Some(ticket) = peer.video.start(
                    forwarded.track,
                    forwarded.frame_seq,
                    len,
                    MAX_VIDEO_FRAMES_IN_FLIGHT,
                ) else {
                    peer.video.send_failed.fetch_add(1, Ordering::Relaxed);
                    failed.push(viewer);
                    continue;
                };
                shared
                    .counters
                    .video_forwarded
                    .fetch_add(1, Ordering::Relaxed);
                tokio::spawn(forward_frame(
                    Arc::clone(&shared),
                    Arc::clone(peer),
                    Arc::clone(&frame),
                    forwarded,
                    ticket,
                ));
            }
            Action::AbortAll { viewer, track } => {
                if let Some(peer) = table.peers.get(&viewer) {
                    peer.video.abort(track, None);
                }
            }
            Action::AbortOlder {
                viewer,
                track,
                before_seq,
            } => {
                if let Some(peer) = table.peers.get(&viewer) {
                    peer.video.abort(track, Some(before_seq));
                }
            }
            Action::RequestKeyframe { .. } => {}
        }
    }
    shared.request_keyframes(&table, &actions);
    if !failed.is_empty() {
        let mut more = Vec::new();
        {
            let mut hub = shared.video();
            for viewer in failed {
                hub.core
                    .on_send_failed(viewer, forwarded.track, now, &mut more);
            }
        }
        shared.request_keyframes(&table, &more);
    }
}

/// Refuses a frame over a role limit. The publisher learns it from the
/// stream's `LIMIT_EXCEEDED` when that arrives in time
/// (`docs/rust-rewrite/03-protocol-v2.md` section 2.4), and always from
/// the `FramesRefused` event (section 6.3): at once for the first refusal
/// of a track, and with the media task's tick for what follows within the
/// interval ([`super::police::RefusalReports`]).
fn refuse_frame(
    shared: &Shared,
    publisher: SessionId,
    reader: VideoFrameReader,
    reason: LimitReason,
) {
    if let Some(counter) = shared.counters.video_limited.get(reason.index()) {
        Counters::add(counter);
    }
    let header = *reader.header();
    reader.reject(StreamResetCode::LimitExceeded);
    let report = shared.video().reports.refused(
        publisher,
        header.track,
        reason,
        header.frame.frame_seq,
        shared.now_us(),
    );
    if let Some(report) = report {
        shared.report_refusals(&[report]);
    }
}

/// Writes one frame to one viewer and waits for its acknowledgement, or
/// resets it when the forwarding decision aborts it.
async fn forward_frame(
    shared: Arc<Shared>,
    peer: Arc<Peer>,
    frame: Arc<HeldFrame>,
    forwarded: ForwardedFrame,
    mut ticket: super::video::FlightTicket,
) {
    let write = async {
        // A viewer who takes no more streams leaves this waiting: the frame
        // must be let go there too, or it goes on counting against the
        // publisher's ingress budget.
        let opened = tokio::select! {
            opened = peer
                .connection
                .forward_video_frame(frame.raw_header.clone(), forwarded.keyframe) => opened,
            _ = &mut ticket.abort => return Ok(()),
        };
        let mut writer = opened.map_err(|_| ())?;
        let sent = async {
            writer.write(frame.payload.clone()).await?;
            writer.finish()?;
            writer.acknowledged().await
        };
        tokio::select! {
            result = sent => result.map_err(|_| ()),
            _ = &mut ticket.abort => {
                writer.reset(StreamResetCode::FrameDropped);
                peer.video.streams_reset.fetch_add(1, Ordering::Relaxed);
                Ok(())
            }
        }
    };
    let result = tokio::time::timeout(VIDEO_FRAME_TIMEOUT * 2, write).await;
    peer.video.finish(&ticket);
    match result {
        Ok(Ok(())) => {}
        Ok(Err(())) | Err(_) => {
            peer.video.send_failed.fetch_add(1, Ordering::Relaxed);
            let table = shared.media();
            let mut actions = Vec::new();
            {
                let mut hub = shared.video();
                hub.core.on_send_failed(
                    peer.session,
                    forwarded.track,
                    shared.now_us(),
                    &mut actions,
                );
            }
            shared.request_keyframes(&table, &actions);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_response_made_here_fits_the_control_stream() {
        let frame = response_frame(v2::Response {
            request_id: 7,
            status: Some(status(v2::StatusCode::RateLimited, "rate limited")),
            payload: None,
        });
        assert!(frame.is_some_and(|bytes| !bytes.is_empty()));
    }

    #[test]
    fn pushing_a_response_into_a_full_outbox_closes_it() {
        let outbox = Outbox::new(16, 0);
        respond(
            &outbox,
            v2::Response {
                request_id: 1,
                status: Some(status(v2::StatusCode::RateLimited, "rate limited")),
                payload: None,
            },
        );
        assert_eq!(outbox.closed(), Some(CloseCode::SlowConsumer));
    }
}
