//! The role limits on forwarded video, against a real server on the
//! loopback interface (`docs/architecture/06-server-design.md` section 6.2):
//! a frame over a limit is stopped with `LIMIT_EXCEEDED`, counted by
//! reason, and never reaches a viewer.

mod wire;

use parties_proto::bytes::Bytes;
use parties_proto::codes::StreamResetCode;
use parties_proto::ids::TrackId;
use parties_proto::media::video::{
    VideoCodecId, VideoFlags, VideoFrameHeader, VideoLayer, VideoStreamHeader,
};
use parties_proto::v2::{self, client_frame::Body};
use parties_server::net::limits::{
    FRAMES_REFUSED_INTERVAL, VIDEO_BITRATE_TOLERANCE, VIDEO_BITRATE_WINDOW,
};
use parties_server::net::video::LimitReason;
use parties_transport::StreamError;
use wire::{Raw, TempDir, claim, code, file_bytes, sign_in, soon, start, test_limits};

const OWNER: u8 = 1;
const PUBLISHER: u8 = 2;

/// The `max_video_bitrate` the bitrate test gives `@everyone`, in kbit/s: so
/// low that a slow machine sends more, too.
const HELD_BITRATE_KBPS: u32 = 12_000;

fn header(
    track: u32,
    seq: u32,
    keyframe: bool,
    codec: VideoCodecId,
    height: u16,
) -> VideoStreamHeader {
    VideoStreamHeader {
        track: TrackId(track),
        frame: VideoFrameHeader {
            frame_seq: seq,
            capture_ts_ms: seq.wrapping_mul(16),
            flags: if keyframe {
                VideoFlags::KEYFRAME
            } else {
                VideoFlags::EMPTY
            },
            layer: VideoLayer::BASE,
            codec,
            width: 1280,
            height,
        },
    }
}

/// Sends one frame and waits for the server's answer: acknowledged, or
/// stopped with a code.
async fn send(
    raw: &Raw,
    header: &VideoStreamHeader,
    payload: Bytes,
) -> Result<(), StreamResetCode> {
    let mut writer = soon(raw.session.connection.open_video_frame(header))
        .await
        .expect("a frame stream");
    // A stopped stream may fail the write already.
    let written = soon(writer.write(payload)).await;
    let result = match written {
        Ok(()) => {
            let _ = writer.finish();
            soon(writer.acknowledged()).await
        }
        Err(error) => Err(error),
    };
    match result {
        Ok(()) => Ok(()),
        Err(StreamError::Stopped(code)) => Err(code),
        Err(other) => panic!("the frame is acknowledged or stopped: {other}"),
    }
}

/// An owner who views, and a member who publishes a 1280x720 AV1 screen.
async fn publishing(server: &wire::TestServer) -> (Raw, Raw, u32) {
    let mut owner = claim(server, OWNER).await;
    let text = owner.create_code().await;
    let mut publisher = sign_in(server, PUBLISHER, Some(code(&text)))
        .await
        .expect("admitted");
    let room = owner.channel("General");
    owner.join_voice(room).await;
    publisher.join_voice(room).await;
    let track = publisher.publish(v2::TrackKind::Screen).await;
    owner
        .ok(Body::Subscribe(v2::Subscribe {
            track_id: track,
            audio_only: false,
        }))
        .await;
    (owner, publisher, track)
}

/// Gives `@everyone` another `max_video_bitrate`.
async fn hold_everyone_to(owner: &mut Raw, kbps: u32) {
    let ready = &owner.session.ready;
    let everyone = ready
        .roles
        .iter()
        .find(|role| role.id == ready.everyone_role_id)
        .expect("the role of everyone");
    let update = v2::UpdateRole {
        role_id: everyone.id,
        base_revision: everyone.revision,
        limits: Some(v2::RoleLimits {
            max_video_bitrate: kbps,
            ..everyone.limits.expect("its limits")
        }),
        ..Default::default()
    };
    owner.ok(Body::UpdateRole(update)).await;
}

/// Waits until the server has decided on `count` more frames: forwarded to
/// the viewer, or refused for a limit.
async fn decided(server: &wire::TestServer, before: u64, count: u64) -> u64 {
    soon(async {
        loop {
            let probe = server.server.probe();
            let now = probe.video_forwarded + probe.video_limited.iter().sum::<u64>();
            if now >= before + count {
                return now;
            }
            tokio::time::sleep(core::time::Duration::from_millis(5)).await;
        }
    })
    .await
}

/// The sequence number of the next frame the viewer gets.
async fn received(viewer: &Raw) -> u32 {
    let incoming = soon(viewer.session.connection.accept_video_frame())
        .await
        .expect("a frame is forwarded");
    let reader = soon(incoming.read_header()).await.expect("a header");
    let seq = reader.header().frame.frame_seq;
    let _ = soon(reader.read_payload()).await;
    seq
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn frames_unlike_the_announcement_are_refused_until_a_keyframe() {
    let dir = TempDir::new("video-announced");
    let server = start(dir.path(), test_limits());
    let (viewer, publisher, track) = publishing(&server).await;
    let payload = Bytes::from(file_bytes(2_000, 3));
    let frames = [
        // Higher than announced, then another codec than announced.
        (1, true, VideoCodecId::AV1, 1080),
        (2, true, VideoCodecId::H264, 720),
        // A delta frame after a refusal depends on what was refused.
        (3, false, VideoCodecId::AV1, 720),
        // A keyframe as announced passes, and the deltas after it.
        (4, true, VideoCodecId::AV1, 720),
        (5, false, VideoCodecId::AV1, 720),
    ];
    let mut seen = 0;
    for (seq, keyframe, codec, height) in frames {
        // A refused frame may still be acknowledged whole before the stop
        // arrives; when the stop does arrive, it says why.
        let result = send(
            &publisher,
            &header(track, seq, keyframe, codec, height),
            payload.clone(),
        )
        .await;
        if let Err(code) = result {
            assert_eq!(code, StreamResetCode::LimitExceeded);
        }
        seen = decided(&server, seen, 1).await;
    }
    assert_eq!(received(&viewer).await, 4);
    assert_eq!(received(&viewer).await, 5);
    let probe = server.server.probe();
    assert_eq!(probe.video_limited[LimitReason::Announced.index()], 3);
    assert_eq!(probe.video_limited[LimitReason::Bitrate.index()], 0);
    let metrics = server.server.metrics_text();
    assert!(metrics.contains("parties_video_limited_total{limit=\"announced\"} 3"));
    soon(server.server.shutdown()).await.expect("stopped");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_publisher_over_its_bitrate_is_held_to_it() {
    // 200 kB keyframes as fast as the server takes them: far over the
    // bitrate of the everyone role.
    const FRAME: usize = 200_000;
    const FRAMES: u32 = 40;
    let dir = TempDir::new("video-bitrate");
    let server = start(dir.path(), test_limits());
    let (mut owner, publisher, track) = publishing(&server).await;
    hold_everyone_to(&mut owner, HELD_BITRATE_KBPS).await;

    let payload = Bytes::from(file_bytes(FRAME, 5));
    let started = std::time::Instant::now();
    let mut seen = 0;
    let mut stops = 0_u32;
    for seq in 0..FRAMES {
        let result = send(
            &publisher,
            &header(track, seq, true, VideoCodecId::AV1, 720),
            payload.clone(),
        )
        .await;
        if let Err(code) = result {
            assert_eq!(code, StreamResetCode::LimitExceeded);
            stops += 1;
        }
        seen = decided(&server, seen, 1).await;
    }
    let elapsed = started.elapsed().as_secs_f64();
    let probe = server.server.probe();
    let refused = probe.video_limited[LimitReason::Bitrate.index()];
    let passed = u64::from(FRAMES) - refused;
    assert!(refused > 0, "a frame was refused");
    assert!(u64::from(stops) <= refused);
    // What passed is at most the window's burst, the tolerated rate over
    // the time, and the one frame that may overdraw the bucket.
    let (numerator, denominator) = VIDEO_BITRATE_TOLERANCE;
    #[expect(clippy::cast_precision_loss, reason = "small numbers")]
    let (tolerance, frame, passed_f) = (
        numerator as f64 / denominator as f64,
        FRAME as f64,
        passed as f64,
    );
    let rate = f64::from(HELD_BITRATE_KBPS) * 125.0 * tolerance;
    let allowed = rate * (VIDEO_BITRATE_WINDOW.as_secs_f64() + elapsed) + frame;
    assert!(
        passed_f * frame <= allowed,
        "{passed} frames of {FRAME} bytes passed in {elapsed:.2} s"
    );
    soon(server.server.shutdown()).await.expect("stopped");
}

/// The next `FramesRefused` event of a session.
async fn told(raw: &mut Raw) -> v2::FramesRefused {
    let event = raw
        .event(|event| matches!(event.body, Some(v2::event::Body::FramesRefused(_))))
        .await;
    match event.body {
        Some(v2::event::Body::FramesRefused(refused)) => refused,
        other => panic!("a FramesRefused event was expected, not {other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_publisher_is_always_told_of_refused_frames_once_a_second() {
    let dir = TempDir::new("video-told");
    let server = start(dir.path(), test_limits());
    let (mut viewer, mut publisher, track) = publishing(&server).await;
    // Frames of one packet: on loopback each is acknowledged whole before
    // the server has looked at it, and the stop of its stream says
    // nothing.
    let payload = Bytes::from(file_bytes(600, 7));
    let frame = |seq: u32, keyframe: bool, height: u16| {
        header(track, seq, keyframe, VideoCodecId::AV1, height)
    };
    let mut seen = 0;
    let mut stops = 0_u32;

    // A frame higher than announced: the first refusal of the track is
    // told at once, with its reason and its number.
    let started = std::time::Instant::now();
    if send(&publisher, &frame(1, true, 1080), payload.clone())
        .await
        .is_err()
    {
        stops += 1;
    }
    seen = decided(&server, seen, 1).await;
    assert_eq!(
        told(&mut publisher).await,
        v2::FramesRefused {
            track_id: track,
            reason: v2::FrameRefusalReason::Announced as i32,
            count: 1,
            last_frame_seq: 1,
        }
    );
    let first_told = started.elapsed();
    assert!(
        first_told < FRAMES_REFUSED_INTERVAL / 2,
        "the first refusal was told after {first_told:?}"
    );

    // Thirty delta frames behind it, all refused: the track waits for a
    // keyframe. They are told together, once the second is over, with the
    // reason of the first of them.
    for seq in 2..32 {
        if send(&publisher, &frame(seq, false, 720), payload.clone())
            .await
            .is_err()
        {
            stops += 1;
        }
        seen = decided(&server, seen, 1).await;
    }
    assert_eq!(
        told(&mut publisher).await,
        v2::FramesRefused {
            track_id: track,
            reason: v2::FrameRefusalReason::Announced as i32,
            count: 30,
            last_frame_seq: 31,
        }
    );
    let second_told = started.elapsed();
    assert!(
        second_told >= FRAMES_REFUSED_INTERVAL,
        "two events within {second_told:?}"
    );
    println!("stops seen: {stops} of 31 refused frames");

    // A keyframe as announced passes; nothing more is told.
    send(&publisher, &frame(32, true, 720), payload.clone())
        .await
        .expect("a keyframe as announced passes");
    assert_eq!(received(&viewer).await, 32);
    tokio::time::sleep(FRAMES_REFUSED_INTERVAL + core::time::Duration::from_millis(300)).await;
    let probe = server.server.probe();
    assert_eq!(probe.video_limited[LimitReason::Announced.index()], 31);
    assert_eq!(probe.video_refusal_events, 2);
    let metrics = server.server.metrics_text();
    assert!(metrics.contains("parties_video_refusal_events_total 2"));

    // Only the publisher was told: the viewer got its picture and no such
    // event. Both sessions answer the next request, so nothing waits in
    // front of it.
    viewer
        .ok(Body::Unsubscribe(v2::Unsubscribe { track_id: track }))
        .await;
    publisher
        .ok(Body::UnpublishTrack(v2::UnpublishTrack { track_id: track }))
        .await;
    let is_refusal =
        |event: &v2::Event| matches!(event.body, Some(v2::event::Body::FramesRefused(_)));
    assert!(
        !viewer.events.iter().any(is_refusal),
        "the viewer was told of refused frames"
    );
    assert!(
        !publisher.events.iter().any(is_refusal),
        "a third event for the publisher"
    );
    soon(server.server.shutdown()).await.expect("stopped");
}

/// The bytes of video the server holds for `viewer`.
async fn held(viewer: &mut Raw) -> u64 {
    match viewer.ok(Body::LinkReport(v2::LinkReport::default())).await {
        Some(v2::response::Payload::LinkReport(report)) => report.video_outstanding_bytes,
        other => panic!("not a link report: {other:?}"),
    }
}

/// What the server holds for a viewer counts against the ingress budget of
/// the publisher. A viewer who takes no stream leaves frames waiting for one
/// to open; when the viewer unsubscribes they must go at once, or viewers
/// who come and go use the budget up for everybody.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn frames_waiting_for_a_viewer_who_leaves_are_let_go() {
    // The viewer grants 64 streams and accepts none of them.
    const FRAMES: u32 = 90;
    let dir = TempDir::new("video-left");
    let server = start(dir.path(), test_limits());
    let (mut viewer, publisher, track) = publishing(&server).await;
    let payload = Bytes::from(file_bytes(200, 7));
    let mut seen = 0;
    for seq in 0..FRAMES {
        send(
            &publisher,
            &header(track, seq, seq == 0, VideoCodecId::AV1, 720),
            payload.clone(),
        )
        .await
        .expect("a frame within the limits");
        seen = decided(&server, seen, 1).await;
        // Below the 60 frames a second of the role.
        tokio::time::sleep(core::time::Duration::from_millis(18)).await;
    }
    assert!(held(&mut viewer).await > 0, "nothing waits for the viewer");

    viewer
        .ok(Body::Unsubscribe(v2::Unsubscribe { track_id: track }))
        .await;
    let left = std::time::Instant::now();
    while held(&mut viewer).await > 0 {
        assert!(
            left.elapsed().as_secs() < 5,
            "frames are held for a viewer who left"
        );
        tokio::time::sleep(core::time::Duration::from_secs(1)).await;
    }
    soon(server.server.shutdown()).await.expect("stopped");
}
