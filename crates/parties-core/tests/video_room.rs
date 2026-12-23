//! Video against a server that follows a script: what a real server does
//! not do, or does not do on demand.
//!
//! [`RoomServer`] publishes, announces and subscribes like a server, and
//! forwards no frame. The tests here close every connection in the middle
//! of a share, send frames nobody asked for on a member's connection, and
//! start a share on a source that takes its time to open.
//!
//! Every engine runs on test patterns and the software codecs.

mod support;

use core::time::Duration;
use std::sync::Arc;
use std::sync::atomic::{AtomicI32, AtomicU32, Ordering};

use parties_core::video::{Codec, OpenedSource, Scale, SourceError, SyntheticSources};
use parties_core::{
    Change, ChangeStream, ConnectionState, SessionHandle, SessionId, SessionReader, SessionState,
    ShareEnd, ShareKind, SharePhase, ShareSettings, ShareSound, ShareSource, ShareTargets,
    SyntheticPattern, Update, VideoControl, VideoCounters, VideoError, VideoHost, VideoSources,
    WatchState,
};
use parties_encdec::CodecSet;
use parties_identity::JoinLink;
use parties_proto::bytes::Bytes;
use parties_proto::codes::CloseCode;
use parties_proto::ids::TrackId;
use parties_proto::media::video::{
    VideoCodecId, VideoFlags, VideoFrameHeader, VideoLayer, VideoStreamHeader,
};
use parties_proto::media::{KeyframeReason, KeyframeRequest};
use parties_proto::v2::{StatusCode, VideoCodec};
use parties_testkit::relay::{ImpairedRelay, LinkImpairment};
use parties_transport::Connection;
use parties_video::Codecs;
use parties_video::stream_audio::{
    StreamAudioCapture, StreamAudioError, StreamAudioProvider, StreamAudioScope, StreamAudioSink,
};
use support::greedy::{Appetite, greedy_host};
use support::room::RoomServer;
use support::{Client, LOBBY, soon, wait_for};

const SIZE: (u32, u32) = (320, 180);

struct Seat {
    client: Client,
    session: SessionId,
    handle: SessionHandle,
    reader: SessionReader,
    user_id: u64,
}

impl Seat {
    /// A member in the lobby.
    async fn in_lobby(client: Client, server: &RoomServer) -> Self {
        Self::in_lobby_through(client, &server.link()).await
    }

    /// A member in the lobby who reaches the server through `link`.
    async fn in_lobby_through(client: Client, link: &JoinLink) -> Self {
        let session = client.join_link(link).await;
        let handle = client.engine.session(session).expect("the session");
        let reader = client.reader(session);
        let user_id = handle.state().user_id;
        let mut seat = Self {
            client,
            session,
            handle,
            reader,
            user_id,
        };
        soon(seat.handle.join_voice(LOBBY, &[VideoCodec::H264]))
            .await
            .expect("joined");
        seat.wait(in_lobby).await;
        seat
    }

    fn video(&self) -> VideoControl {
        self.client.engine.video()
    }

    async fn wait(&mut self, wanted: impl FnMut(&SessionState) -> bool) -> Arc<SessionState> {
        wait_for(&mut self.reader, wanted).await
    }

    async fn share(&self, kind: ShareKind) -> Result<(), VideoError> {
        soon(self.video().share(self.session, pattern(kind), settings())).await
    }

    fn track(&self, kind: ShareKind) -> u32 {
        let state = self.handle.state();
        let share = state.shares.get(kind).expect("the share");
        assert_eq!(share.phase, SharePhase::Live);
        share.track_id.expect("a live share has its track")
    }

    async fn counters(&self, wanted: impl Fn(&VideoCounters) -> bool) -> VideoCounters {
        soon(async {
            loop {
                let counters = self.handle.video_diagnostics().counters;
                if wanted(&counters) {
                    return counters;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
    }
}

fn in_lobby(state: &SessionState) -> bool {
    state.connection.is_connected()
        && state
            .own_voice_state()
            .is_some_and(|own| own.channel_id == LOBBY)
}

fn pattern(kind: ShareKind) -> ShareSource {
    ShareSource::Synthetic(SyntheticPattern {
        kind,
        width: SIZE.0,
        height: SIZE.1,
        fps: 30,
        detail: 0,
    })
}

fn settings() -> ShareSettings {
    ShareSettings {
        scale: Scale::Full,
        max_height: None,
        fps: 30,
        bitrate_bps: 1_000_000,
        codec: Codec::H264,
        audio: false,
    }
}

async fn ended(changes: &mut ChangeStream, kind: ShareKind) -> ShareEnd {
    soon(async {
        loop {
            match changes.next().await {
                Some(Update::Batch(batch)) => {
                    for change in batch.changes.iter() {
                        if let Change::ShareEnded { kind: what, reason } = change
                            && *what == kind
                        {
                            return reason.clone();
                        }
                    }
                }
                Some(Update::Resync) => {}
                None => panic!("the session ended"),
            }
        }
    })
    .await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_reconnect_brings_back_the_room_and_neither_share_nor_subscription() {
    let server = RoomServer::start(60, "Night Shift");
    let mut mila = Seat::in_lobby(Client::new(61), &server).await;
    let mut jonas = Seat::in_lobby(Client::new(62), &server).await;

    // Mila shares her camera and watches Jonas's screen.
    jonas.share(ShareKind::Screen).await.expect("shared");
    let screen = jonas.track(ShareKind::Screen);
    mila.share(ShareKind::Camera).await.expect("shared");
    let camera = mila.track(ShareKind::Camera);
    mila.wait(|state| state.streams.contains(screen)).await;
    soon(mila.video().watch(mila.session, screen))
        .await
        .expect("watched");
    assert_eq!(server.subscribers(screen), 1);
    assert!(mila.video().frames(mila.session, screen).is_some());
    assert!(mila.video().frames(mila.session, camera).is_some());
    // The first frame of the encoder says its codec and size: the server
    // is told before a frame leaves.
    soon(async {
        while server.video_requests(mila.user_id).announced == 0 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
    let before = server.video_requests(mila.user_id);
    assert_eq!((before.published, before.subscribed), (1, 1));
    let announced = &server.video_tracks(mila.user_id)[0];
    assert_eq!(
        (announced.codec, announced.width, announced.height),
        (VideoCodec::H264 as i32, SIZE.0, SIZE.1)
    );

    // Every connection is closed with a code that asks to come back.
    let mut changes = mila.reader.changes();
    let first_session = mila.handle.state().server_session_id;
    server.close_all(CloseCode::ServerShutdown);
    assert_eq!(
        ended(&mut changes, ShareKind::Camera).await,
        ShareEnd::Disconnected
    );

    // Both are back in the room, as the voice pass has it. Neither shares
    // nor watches: the rows are gone, the slots are gone, and the server
    // was asked for nothing.
    let state = mila
        .wait(|state| in_lobby(state) && state.server_session_id != first_session)
        .await;
    assert_eq!(state.connection, ConnectionState::Connected);
    jonas.wait(in_lobby).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    for seat in [&mila, &jonas] {
        let state = seat.handle.state();
        assert!(state.shares.is_empty(), "no share came back");
        assert!(
            state.streams.is_empty(),
            "nobody shares after the reconnect"
        );
    }
    assert!(mila.video().frames(mila.session, screen).is_none());
    assert!(mila.video().frames(mila.session, camera).is_none());
    let after = server.video_requests(mila.user_id);
    assert_eq!((after.published, after.subscribed), (1, 1));
    assert_eq!(server.video_requests(jonas.user_id).published, 1);

    // Asked again, both work as before.
    jonas.share(ShareKind::Screen).await.expect("shared again");
    let screen = jonas.track(ShareKind::Screen);
    mila.wait(|state| state.streams.contains(screen)).await;
    soon(mila.video().watch(mila.session, screen))
        .await
        .expect("watched again");
    let state = mila
        .wait(|state| {
            state
                .streams
                .get(screen)
                .is_some_and(|stream| stream.watch == WatchState::Watching)
        })
        .await;
    assert_eq!(state.streams.len(), 1);
    server.shutdown().await;
}

fn frame_header(track: u32, seq: u32, codec: VideoCodecId) -> VideoStreamHeader {
    VideoStreamHeader {
        track: TrackId(track),
        frame: VideoFrameHeader {
            frame_seq: seq,
            capture_ts_ms: seq * 33,
            flags: VideoFlags::KEYFRAME,
            layer: VideoLayer::BASE,
            codec,
            width: 320,
            height: 180,
        },
    }
}

/// Sends one whole frame as a server would. A client that turns the frame
/// away stops the stream; that is the client's answer and no error here.
async fn send_frame(connection: &Connection, header: VideoStreamHeader, payload: Bytes) {
    if let Ok(mut writer) = soon(connection.open_video_frame(&header)).await
        && soon(writer.write(payload)).await.is_ok()
    {
        let _ = writer.finish();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn frames_nobody_asked_for_cost_a_header_and_a_flood_costs_a_bounded_amount() {
    let server = RoomServer::start(63, "Night Shift");
    let mila = Seat::in_lobby(Client::new(64), &server).await;
    let mut jonas = Seat::in_lobby(Client::new(65), &server).await;

    // Mila shares a screen and a camera; Jonas watches the screen only.
    mila.share(ShareKind::Screen).await.expect("shared");
    mila.share(ShareKind::Camera).await.expect("shared");
    let (screen, camera) = (mila.track(ShareKind::Screen), mila.track(ShareKind::Camera));
    jonas.wait(|state| state.streams.len() == 2).await;
    soon(jonas.video().watch(jonas.session, screen))
        .await
        .expect("watched");

    // The server gets its subscriptions wrong: it sends Jonas the camera
    // he does not watch, and a track no stream of the room has.
    let connection = server
        .connection(jonas.user_id)
        .expect("the connection of the session");
    let payload = Bytes::from(vec![0x5A_u8; 50_000]);
    for seq in 0..20 {
        send_frame(
            &connection,
            frame_header(camera, seq, VideoCodecId::H264),
            payload.clone(),
        )
        .await;
        send_frame(
            &connection,
            frame_header(9_999, seq, VideoCodecId::H264),
            payload.clone(),
        )
        .await;
    }
    let counted = jonas
        .counters(|counters| counters.frames_unsubscribed == 20 && counters.frames_unknown == 20)
        .await;
    // Each was turned away after its header: none became a frame.
    assert_eq!(
        (counted.frames_received, counted.frames_over_budget),
        (0, 0)
    );

    // Frames of the stream he watches that are no video at all, and of a
    // codec nobody knows: taken, and thrown away by the pipeline.
    send_frame(
        &connection,
        frame_header(screen, 0, VideoCodecId::H264),
        payload.clone(),
    )
    .await;
    send_frame(
        &connection,
        frame_header(screen, 1, VideoCodecId(77)),
        payload,
    )
    .await;
    jonas
        .counters(|counters| counters.frames_received == 2)
        .await;

    // A flood: six frames of 3.5 MiB at once that never end. Together they
    // are more than a session holds of unfinished frames, so not all of
    // them are taken.
    let chunk = Bytes::from(vec![0xA5_u8; 3_500_000]);
    let mut open = Vec::new();
    for seq in 10..16 {
        let connection = connection.clone();
        let chunk = chunk.clone();
        open.push(tokio::spawn(async move {
            let header = frame_header(screen, seq, VideoCodecId::H264);
            let Ok(mut writer) = connection.open_video_frame(&header).await else {
                return None;
            };
            // Not finished: the frame stays unfinished at the client.
            writer.write(chunk).await.ok().map(|()| writer)
        }));
    }
    let counted = jonas
        .counters(|counters| counters.frames_over_budget >= 1)
        .await;
    assert!(
        counted.frames_over_budget <= 6,
        "only the frames beyond the budget were turned away: {counted:?}"
    );
    // The frames that were held come to an end with their streams.
    for writer in open {
        if let Ok(Some(writer)) = soon(writer).await {
            drop(writer);
        }
    }

    // A keyframe request for a track that is not Jonas's to send.
    let mut datagram = Vec::new();
    KeyframeRequest {
        track: TrackId(screen),
        reason: KeyframeReason::LOSS,
    }
    .encode(&mut datagram);
    assert!(server.inject(jonas.user_id, datagram.into()));
    jonas
        .counters(|counters| counters.keyframe_requests_unknown == 1)
        .await;

    // None of it ended the session, or what it watches.
    let state = jonas.handle.state();
    assert_eq!(state.connection, ConnectionState::Connected);
    assert_eq!(
        state.streams.get(screen).map(|stream| stream.watch),
        Some(WatchState::Watching)
    );
    let sample = jonas.handle.video_diagnostics();
    assert!(sample.watched(screen).is_some());
    assert_eq!(sample.watched.len(), 1);
    soon(jonas.video().unwatch(jonas.session, screen))
        .await
        .expect("unwatched");
    // The diagnostics say so at once, though nothing is shared or watched
    // any more and no tick samples them: the numbers of a stream that was
    // given back are not left standing as if it were still decoded.
    assert!(jonas.handle.video_diagnostics().watched.is_empty());
    server.shutdown().await;
}

/// Sources that take their time to open.
struct SlowSources {
    delay: Duration,
    opened: Arc<AtomicU32>,
}

impl VideoSources for SlowSources {
    fn targets(&self) -> ShareTargets {
        SyntheticSources.targets()
    }

    fn open(&self, source: &ShareSource) -> Result<OpenedSource, SourceError> {
        std::thread::sleep(self.delay);
        self.opened.fetch_add(1, Ordering::SeqCst);
        SyntheticSources::open_pattern(source)
    }
}

/// A capture of a share's sound that only counts.
struct CountingAudio {
    running: Arc<AtomicI32>,
}

struct CountedCapture {
    scope: StreamAudioScope,
    running: Option<Arc<AtomicI32>>,
    /// Held and never written: a capture that hears nothing.
    _sink: StreamAudioSink,
}

impl StreamAudioProvider for CountingAudio {
    fn start(
        &self,
        scope: StreamAudioScope,
        sink: StreamAudioSink,
    ) -> Result<Box<dyn StreamAudioCapture>, StreamAudioError> {
        self.running.fetch_add(1, Ordering::SeqCst);
        Ok(Box::new(CountedCapture {
            scope,
            running: Some(Arc::clone(&self.running)),
            _sink: sink,
        }))
    }
}

impl StreamAudioCapture for CountedCapture {
    fn scope(&self) -> StreamAudioScope {
        self.scope
    }

    fn stop(&mut self) {
        if let Some(running) = self.running.take() {
            running.fetch_sub(1, Ordering::SeqCst);
        }
    }
}

impl Drop for CountedCapture {
    fn drop(&mut self) {
        self.stop();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_share_that_is_stopped_while_its_source_opens_never_goes_live() {
    let server = RoomServer::start(66, "Night Shift");
    let opened = Arc::new(AtomicU32::new(0));
    let sound = Arc::new(AtomicI32::new(0));
    let host = VideoHost::new(
        Codecs::software(),
        CodecSet::of(parties_encdec::Codec::H264),
        SlowSources {
            delay: Duration::from_millis(600),
            opened: Arc::clone(&opened),
        },
    )
    .with_stream_audio(Arc::new(CountingAudio {
        running: Arc::clone(&sound),
    }));
    let mut mila = Seat::in_lobby(Client::with_video(67, host), &server).await;
    let with_sound = ShareSettings {
        audio: true,
        ..settings()
    };

    // The share starts: the server has given the track, the source opens.
    let video = mila.video();
    let session = mila.session;
    let starting = tokio::spawn(async move {
        video
            .share(session, pattern(ShareKind::Screen), with_sound)
            .await
    });
    let state = mila
        .wait(|state| {
            state
                .shares
                .get(ShareKind::Screen)
                .is_some_and(|share| share.track_id.is_some())
        })
        .await;
    let share = state.shares.get(ShareKind::Screen).expect("the share");
    assert_eq!(share.phase, SharePhase::Starting);
    // The sound waits for the share: nothing of it has started.
    assert_eq!(share.sound, ShareSound::Off);
    assert_eq!(sound.load(Ordering::SeqCst), 0);
    // One share of a kind at a time, also while it starts.
    assert_eq!(
        soon(
            mila.video()
                .share(session, pattern(ShareKind::Screen), settings())
        )
        .await,
        Err(VideoError::Busy)
    );

    // The user stops before the source has opened.
    assert_eq!(opened.load(Ordering::SeqCst), 0);
    soon(mila.video().stop_share(session, ShareKind::Screen))
        .await
        .expect("stopped");
    assert_eq!(
        soon(starting).await.expect("the call returns"),
        Err(VideoError::Stopped)
    );
    mila.wait(|state| state.shares.is_empty() && state.streams.is_empty())
        .await;

    // The source opens all the same, and what it started is dropped: no
    // track at the server, no capture of the sound left running.
    soon(async {
        while opened.load(Ordering::SeqCst) == 0 || sound.load(Ordering::SeqCst) != 0 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(server.video_tracks(mila.user_id).is_empty());
    assert!(mila.handle.state().shares.is_empty());
    let requests = server.video_requests(mila.user_id);
    assert_eq!((requests.published, requests.unpublished), (1, 1));

    // The next share goes live, with the sound of what is shared: its
    // capture runs as long as the share, and the sound has a track of
    // its own, linked to the share's.
    soon(
        mila.video()
            .share(session, pattern(ShareKind::Screen), with_sound),
    )
    .await
    .expect("the share goes live");
    let state = mila
        .wait(|state| {
            state
                .shares
                .get(ShareKind::Screen)
                .is_some_and(|share| share.audio())
        })
        .await;
    let share = state.shares.get(ShareKind::Screen).expect("the share");
    assert_eq!(share.phase, SharePhase::Live);
    assert_eq!(share.sound, ShareSound::On);
    assert_eq!(sound.load(Ordering::SeqCst), 1);
    let screen = share.track_id.expect("a live share has its track");
    let sound_tracks = server.sound_tracks(mila.user_id);
    assert_eq!(sound_tracks.len(), 1);
    assert_eq!(sound_tracks[0].linked_track_id, screen);
    assert_eq!(
        state
            .streams
            .get(screen)
            .and_then(|stream| stream.audio_track),
        Some(sound_tracks[0].id)
    );

    // The settings of a share are those it was started with: the next
    // share without sound captures none and has no track of it; the one
    // after it, with sound, has a new capture and a new track.
    soon(mila.video().stop_share(session, ShareKind::Screen))
        .await
        .expect("stopped");
    soon(async {
        while sound.load(Ordering::SeqCst) != 0 || !server.sound_tracks(mila.user_id).is_empty() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
    mila.wait(|state| state.shares.is_empty()).await;
    soon(
        mila.video()
            .share(session, pattern(ShareKind::Screen), settings()),
    )
    .await
    .expect("the share goes live");
    let state = mila.handle.state();
    let share = state.shares.get(ShareKind::Screen).expect("the share");
    assert_eq!(
        (share.phase, &share.sound),
        (SharePhase::Live, &ShareSound::Off)
    );
    let silent = share.track_id.expect("a live share has its track");
    mila.wait(|state| state.streams.contains(silent)).await;
    assert_eq!(
        mila.handle
            .state()
            .streams
            .get(silent)
            .and_then(|stream| stream.audio_track),
        None
    );
    assert_eq!(sound.load(Ordering::SeqCst), 0);
    assert!(server.sound_tracks(mila.user_id).is_empty());
    soon(mila.video().stop_share(session, ShareKind::Screen))
        .await
        .expect("stopped");
    mila.wait(|state| state.shares.is_empty()).await;
    soon(
        mila.video()
            .share(session, pattern(ShareKind::Screen), with_sound),
    )
    .await
    .expect("the share goes live");
    let state = mila
        .wait(|state| {
            state
                .shares
                .get(ShareKind::Screen)
                .is_some_and(|share| share.audio())
        })
        .await;
    let screen = state
        .shares
        .get(ShareKind::Screen)
        .and_then(|share| share.track_id)
        .expect("a live share has its track");
    assert_eq!(sound.load(Ordering::SeqCst), 1);
    let sound_tracks = server.sound_tracks(mila.user_id);
    assert_eq!(sound_tracks.len(), 1);
    assert_eq!(sound_tracks[0].linked_track_id, screen);
    // A camera has no sound to capture.
    soon(mila.video().share(
        session,
        pattern(ShareKind::Camera),
        ShareSettings {
            audio: true,
            ..settings()
        },
    ))
    .await
    .expect("the camera goes live");
    assert_eq!(sound.load(Ordering::SeqCst), 1);
    soon(mila.video().stop_share(session, ShareKind::Screen))
        .await
        .expect("stopped");
    soon(async {
        while sound.load(Ordering::SeqCst) != 0 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
    assert_eq!(
        mila.handle.state().shares.ids().collect::<Vec<_>>(),
        [ShareKind::Camera]
    );
    // The track of the sound ends with the share's, at the server.
    soon(async {
        while !server.sound_tracks(mila.user_id).is_empty() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
    // A camera that was asked for sound has none, and misses none.
    assert_eq!(
        mila.handle
            .state()
            .shares
            .get(ShareKind::Camera)
            .map(|share| share.sound.clone()),
        Some(ShareSound::Off)
    );
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_share_that_is_stopped_while_its_track_is_asked_for_gives_the_track_back() {
    let server = RoomServer::start(70, "Night Shift");
    let opened = Arc::new(AtomicU32::new(0));
    let host = VideoHost::new(
        Codecs::software(),
        CodecSet::of(parties_encdec::Codec::H264),
        SlowSources {
            delay: Duration::ZERO,
            opened: Arc::clone(&opened),
        },
    );
    let mut mila = Seat::in_lobby(Client::with_video(71, host), &server).await;
    let session = mila.session;
    let start = |seat: &Seat| {
        let video = seat.video();
        tokio::spawn(async move {
            video
                .share(session, pattern(ShareKind::Screen), settings())
                .await
        })
    };
    let held = |count: usize| {
        let server = &server;
        soon(async move {
            while server.held_tracks() != count {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
    };

    // The server takes its time over `PublishTrack`. The share is a row
    // that starts, and has no track yet.
    server.hold_tracks(true);
    let starting = start(&mila);
    held(1).await;
    let state = mila
        .wait(|state| state.shares.get(ShareKind::Screen).is_some())
        .await;
    let share = state.shares.get(ShareKind::Screen).expect("the share");
    assert_eq!((share.phase, share.track_id), (SharePhase::Starting, None));

    // The user stops before the answer: the call that started the share
    // returns, and the row goes.
    soon(mila.video().stop_share(session, ShareKind::Screen))
        .await
        .expect("stopped");
    assert_eq!(
        soon(starting).await.expect("the call returns"),
        Err(VideoError::Stopped)
    );
    mila.wait(|state| state.shares.is_empty()).await;
    // There is nothing to stop now, and no second share of the kind while
    // the track of the first is on its way: the server never counts two.
    assert_eq!(
        soon(mila.video().stop_share(session, ShareKind::Screen)).await,
        Err(VideoError::NotSharing)
    );
    assert_eq!(mila.share(ShareKind::Screen).await, Err(VideoError::Busy));
    assert_eq!(server.held_tracks(), 1, "nothing more was asked");

    // The server gives the track. It is nobody's: the client hands it
    // back at once, and starts nothing for it.
    server.hold_tracks(false);
    soon(async {
        while server.video_requests(mila.user_id).unpublished == 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    assert!(server.video_tracks(mila.user_id).is_empty());
    mila.wait(|state| state.shares.is_empty() && state.streams.is_empty())
        .await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let requests = server.video_requests(mila.user_id);
    assert_eq!(
        (requests.published, requests.unpublished, requests.announced),
        (1, 1, 0)
    );
    assert_eq!(opened.load(Ordering::SeqCst), 0, "no source was opened");
    let state = mila.handle.state();
    assert!(state.shares.is_empty() && state.streams.is_empty());
    assert_eq!(
        mila.handle.video_diagnostics().counters,
        VideoCounters::default(),
        "no frame was made"
    );

    // The same with a server that refuses in the end: there is no track
    // to hand back, and the kind is free again all the same.
    server.hold_tracks(true);
    let starting = start(&mila);
    held(1).await;
    soon(mila.video().stop_share(session, ShareKind::Screen))
        .await
        .expect("stopped");
    assert_eq!(
        soon(starting).await.expect("the call returns"),
        Err(VideoError::Stopped)
    );
    server.refuse_tracks(Some(StatusCode::LimitExceeded));
    server.hold_tracks(false);
    server.refuse_tracks(None);

    // The next share goes live, as if nothing had been.
    soon(async {
        loop {
            match mila.share(ShareKind::Screen).await {
                // The refusal is still on its way.
                Err(VideoError::Busy) => tokio::time::sleep(Duration::from_millis(10)).await,
                shared => break shared.expect("the share goes live"),
            }
        }
    })
    .await;
    let track = mila.track(ShareKind::Screen);
    assert_eq!(opened.load(Ordering::SeqCst), 1);
    let requests = server.video_requests(mila.user_id);
    assert_eq!((requests.published, requests.unpublished), (2, 1));
    assert_eq!(server.video_tracks(mila.user_id)[0].id, track);
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_announcement_that_does_not_get_through_is_made_again() {
    let server = RoomServer::start(72, "Night Shift");
    let mila = Seat::in_lobby(Client::new(73), &server).await;
    let user = mila.user_id;
    let announced = || server.video_requests(user).announced;
    let until_announced = |count: u32| {
        let announced = &announced;
        soon(async move {
            while announced() < count {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
    };

    // The server says to wait, twice, when the share announces the codec
    // and the size of its first frame.
    server.refuse_announcements(2, StatusCode::RateLimited);
    mila.share(ShareKind::Screen).await.expect("shared");
    let track = mila.track(ShareKind::Screen);
    until_announced(1).await;
    let first = std::time::Instant::now();

    // The encoder goes on making frames, and none of them leaves: the
    // server was not told what they are. The announcement is not made
    // again for every frame: the second one waits a second. However long
    // a busy machine takes to make ten frames, there is one more
    // announcement a second at most.
    mila.counters(|counters| counters.frames_unannounced >= 10)
        .await;
    let counters = mila.handle.video_diagnostics().counters;
    let codec = server.video_tracks(mila.user_id)[0].codec;
    let made = announced();
    let waited = first.elapsed();
    assert!(
        made <= 1 + u32::try_from(waited.as_secs()).unwrap_or(u32::MAX),
        "{made} announcements for {} frames in {waited:?}",
        counters.frames_unannounced
    );
    if made < 3 {
        // Still none of them told: nothing left.
        assert_eq!(counters.frames_delivered, 0, "{counters:?}");
        assert_eq!(codec, 0);
    }

    // The second is refused as well; the third gets through, two seconds
    // after the first, and the frames flow.
    until_announced(3).await;
    assert!(
        first.elapsed() >= Duration::from_millis(1_900),
        "three announcements within {:?}",
        first.elapsed()
    );
    mila.counters(|counters| counters.frames_delivered >= 10)
        .await;
    let listed = &server.video_tracks(mila.user_id)[0];
    assert_eq!(
        (listed.id, listed.codec, listed.width, listed.height),
        (track, VideoCodec::H264 as i32, SIZE.0, SIZE.1)
    );
    assert_eq!(announced(), 3, "what got through is not announced again");

    // A refusal for good: the next share's format is one the server will
    // not have. Its frames never leave, the share stays, and nothing is
    // asked again.
    soon(mila.video().stop_share(mila.session, ShareKind::Screen))
        .await
        .expect("stopped");
    soon(async {
        while !server.video_tracks(user).is_empty() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    server.refuse_announcements(1, StatusCode::Invalid);
    mila.share(ShareKind::Screen).await.expect("shared");
    let refused = mila.track(ShareKind::Screen);
    until_announced(4).await;
    // What the first share had on its way arrives, and the counters are
    // sampled twice a second.
    tokio::time::sleep(Duration::from_millis(1_200)).await;
    let before = mila.handle.video_diagnostics().counters;
    tokio::time::sleep(Duration::from_millis(1_500)).await;
    let after = mila.handle.video_diagnostics().counters;
    assert_eq!(after.frames_delivered, before.frames_delivered);
    assert!(after.frames_unannounced > before.frames_unannounced + 10);
    assert_eq!(announced(), 4);
    assert_eq!(
        mila.handle
            .state()
            .shares
            .get(ShareKind::Screen)
            .map(|share| share.phase),
        Some(SharePhase::Live)
    );
    let listed = &server.video_tracks(user)[0];
    assert_eq!((listed.id, listed.codec), (refused, 0), "never announced");
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn what_a_session_cannot_do_is_refused_with_its_reason() {
    let server = RoomServer::start(68, "Night Shift");
    let mut mila = Seat::in_lobby(Client::new(69), &server).await;
    let video = mila.video();
    let session = mila.session;

    // What can be shared here: test patterns, and nothing of a device.
    let targets = soon(video.targets()).await;
    assert!(targets.screens.is_empty() && targets.windows.is_empty() && targets.cameras.is_empty());
    assert_eq!(targets.synthetic.len(), 2);
    assert_eq!(video.decode_codecs(), [VideoCodec::Av1, VideoCodec::H264]);

    // A device this client does not have: the source does not open, and
    // the track the server gave is handed back.
    let refused = soon(video.share(session, ShareSource::Screen { id: 1 }, settings())).await;
    assert!(
        matches!(
            refused,
            Err(VideoError::Source(SourceError::Unavailable(_)))
        ),
        "{refused:?}"
    );
    mila.wait(|state| state.shares.is_empty() && state.streams.is_empty())
        .await;
    soon(async {
        while !server.video_tracks(mila.user_id).is_empty() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;

    // Nothing to stop or to watch.
    assert_eq!(
        soon(video.stop_share(session, ShareKind::Camera)).await,
        Err(VideoError::NotSharing)
    );
    assert_eq!(
        soon(video.watch(session, 404)).await,
        Err(VideoError::NoSuchStream)
    );
    assert_eq!(
        soon(video.unwatch(session, 404)).await,
        Err(VideoError::NoSuchStream)
    );
    assert!(video.frames(session, 404).is_none());

    // The user's own stream is previewed, not watched.
    mila.share(ShareKind::Screen).await.expect("shared");
    let own = mila.track(ShareKind::Screen);
    mila.wait(|state| state.streams.contains(own)).await;
    assert_eq!(
        soon(video.watch(session, own)).await,
        Err(VideoError::OwnStream)
    );

    // A session that is gone.
    assert!(soon(mila.client.engine.disconnect(session)).await);
    assert_eq!(
        soon(video.share(session, pattern(ShareKind::Camera), settings())).await,
        Err(VideoError::NoSuchSession)
    );
    assert!(video.frames(session, own).is_none());
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_server_that_only_stops_the_stream_is_answered_from_the_shares_own_numbers() {
    // A server from before the `FramesRefused` event: all it says of a
    // refused frame is the stop of its stream. The share's frames are
    // 19 kB long (1.5 Mbit/s at ten frames a second) and its uplink
    // carries 4 Mbit/s: a frame takes 37 ms to leave, so that the stop
    // arrives while the frame is still on its way, even when a busy machine
    // runs the relay late and lets a few milliseconds of it out at once.
    let server = RoomServer::start(74, "Night Shift");
    let relay = ImpairedRelay::start(server.address, 75).expect("a relay on loopback");
    relay.set_uplink(LinkImpairment::impair(0.0, 10, 0, 4_000_000.0));
    relay.set_downlink(LinkImpairment::impair(0.0, 10, 0, 0.0));
    let (host, _told) = greedy_host(Appetite::Fixed(1_500_000));
    let mila = Seat::in_lobby_through(
        Client::with_video(75, host),
        &server.link_at(relay.front_addr()),
    )
    .await;
    let roomy = ShareSettings {
        bitrate_bps: 2_000_000,
        fps: 10,
        ..settings()
    };
    soon(
        mila.video()
            .share(mila.session, pattern(ShareKind::Screen), roomy),
    )
    .await
    .expect("shared");
    let before = mila
        .counters(|counters| counters.frames_delivered >= 15)
        .await;
    assert_eq!(before.frames_refused, 0);
    let stats = || {
        mila.handle
            .video_diagnostics()
            .sent(ShareKind::Screen)
            .map(|sent| sent.stats)
            .expect("the share runs")
    };
    let keyframes_before = stats().keyframes_sent;

    // The server stops one frame.
    server.stop_frames(1);
    let after = mila.counters(|counters| counters.frames_refused >= 1).await;
    // The share holds, and lowers its bitrate: by its own count it sent
    // less than the roles allow, no more frames than they allow, and the
    // frame was what the track announces, so the bitrate it is.
    let ceiling = soon(async {
        loop {
            let sample = mila.handle.video_diagnostics();
            if let Some(ceiling) = sample.ceiling(ShareKind::Screen)
                && ceiling.held_back()
            {
                return *ceiling;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
    assert_eq!(
        (ceiling.bitrate_bps, ceiling.fps, ceiling.refusals),
        (1_400_000, 10, 1)
    );
    // One keyframe after the hold, and the frames flow again.
    let resumed = mila
        .counters(|counters| counters.frames_delivered >= after.frames_delivered + 15)
        .await;
    let stats = stats();
    println!("stopped: {resumed:?}");
    println!("stopped: {stats:?}");
    assert_eq!(stats.refusal_episodes, 1);
    assert_eq!(stats.keyframes_sent, keyframes_before + 1);
    assert!(!stats.holding);
    // Nothing was told: this server has no such event.
    assert_eq!(
        (
            resumed.frames_refused,
            resumed.frames_refused_told,
            resumed.refusal_events,
            resumed.refusal_events_unknown
        ),
        (1, 0, 0, 0)
    );
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn refused_frames_of_a_track_that_is_not_shared_are_counted_and_ignored() {
    let server = RoomServer::start(76, "Night Shift");
    let mila = Seat::in_lobby(Client::new(77), &server).await;
    let mut jonas = Seat::in_lobby(Client::new(78), &server).await;
    mila.share(ShareKind::Screen).await.expect("shared");
    let track = mila.track(ShareKind::Screen);
    mila.counters(|counters| counters.frames_delivered >= 10)
        .await;
    // Jonas watches: the counters of a session are sampled while it shares
    // or watches something.
    jonas.wait(|state| state.streams.contains(track)).await;
    soon(jonas.video().watch(jonas.session, track))
        .await
        .expect("watched");

    // The server gets its publishers wrong: it tells the watcher, and it
    // tells the publisher of a track it does not have.
    let refused = |track_id: u32| {
        parties_proto::v2::event::Body::FramesRefused(parties_proto::v2::FramesRefused {
            track_id,
            reason: parties_proto::v2::FrameRefusalReason::Bitrate as i32,
            count: 5,
            last_frame_seq: 5,
        })
    };
    server.tell(jonas.user_id, refused(track));
    server.tell(mila.user_id, refused(9_999));
    jonas
        .counters(|counters| counters.refusal_events_unknown == 1)
        .await;
    let counted = mila
        .counters(|counters| counters.refusal_events_unknown == 1)
        .await;
    assert_eq!(
        (counted.refusal_events, counted.frames_refused_told),
        (0, 0)
    );
    // Nothing came of it: the share runs at its clamp and never held.
    tokio::time::sleep(Duration::from_millis(600)).await;
    let sample = mila.handle.video_diagnostics();
    let ceiling = sample.ceiling(ShareKind::Screen).expect("the ceiling");
    assert!(!ceiling.held_back() && ceiling.refusals == 0, "{ceiling:?}");
    let stats = sample.sent(ShareKind::Screen).expect("the share").stats;
    assert_eq!((stats.refusal_episodes, stats.holding), (0, false));

    // The same event for the track she shares is taken: the share holds
    // and lowers its bitrate, although no stream of it was ever stopped.
    server.tell(mila.user_id, refused(track));
    let counted = mila.counters(|counters| counters.refusal_events == 1).await;
    assert_eq!(
        (counted.frames_refused_told, counted.frames_refused),
        (5, 0)
    );
    let ceiling = soon(async {
        loop {
            let sample = mila.handle.video_diagnostics();
            if let Some(ceiling) = sample.ceiling(ShareKind::Screen)
                && ceiling.held_back()
            {
                return *ceiling;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
    assert_eq!(
        (ceiling.bitrate_bps, ceiling.fps, ceiling.refusals),
        (700_000, 30, 1)
    );
    server.shutdown().await;
}
