//! The preview picture of a stream, against the real server, in process: a
//! share sends a small PNG of what it captured when it starts and one an
//! interval after that, the server keeps the latest, and a member who does
//! not watch the stream fetches it while the caller says it is shown
//! (`docs/architecture/03-protocol-v2.md` section 6.6,
//! `docs/architecture/08-client-design.md` section 5.5).
//!
//! Nothing here touches a screen, a camera or a GPU: every engine runs on
//! test patterns and the software codecs. The interval of a minute is
//! shortened, on the sharing client and in the server's own minimum.
//!
//! These run in real time. They wait for what they check and bound every
//! wait generously; the one that compares two runs of a share takes the
//! machine alone ([`ALONE`]).

mod support;

use core::time::Duration;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use parties_core::video::{Codec, Scale, SyntheticSources};
use parties_core::{
    Connect, RequestError, ServerRef, SessionHandle, SessionId, SessionReader, SessionState,
    ShareKind, SharePhase, ShareSettings, ShareSource, StreamPreview, SyntheticPattern,
    VideoControl, VideoCounters, VideoHost,
};
use parties_encdec::backends::openh264::{OpenH264DecoderFactory, OpenH264EncoderFactory};
use parties_encdec::{
    Backend, CodecSet, CreateError, EncodeError, EncodedFrame, EncoderConfig, EncoderFactory,
    EncoderInfo, GpuFrame, Platform, Registry, VideoEncoder,
};
use parties_proto::limits::{
    MAX_TRACK_PREVIEW_HEIGHT, MAX_TRACK_PREVIEW_LEN, MAX_TRACK_PREVIEW_WIDTH,
};
use parties_proto::v2::{self, ChannelKind};
use parties_server::net::limits::NetLimits;
use parties_video::Codecs;
use parties_video::source::synthetic::{read_index, render};
use support::real::RealServer;
use support::{Client, soon, wait_for};

/// The interval of the previews of the shares in these tests, in place of
/// the minute.
const INTERVAL: Duration = Duration::from_millis(400);

/// The least time the test server wants between two previews of a track.
const SERVER_MIN_INTERVAL: Duration = Duration::from_millis(50);

/// Takes the machine alone: the test that times two runs of a share
/// against each other measures the machine, not the previews, when others
/// run beside it.
static ALONE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

struct Seat {
    client: Client,
    session: SessionId,
    handle: SessionHandle,
    reader: SessionReader,
}

impl Seat {
    async fn connect(client: Client, reference: ServerRef) -> Self {
        let session = match soon(client.engine.connect(reference))
            .await
            .expect("the server admits the session")
        {
            Connect::Connected(session) => session,
            Connect::TrustNeeded(_) => panic!("a link vouches for the key"),
        };
        let handle = client.engine.session(session).expect("the session");
        let reader = client.reader(session);
        Self {
            client,
            session,
            handle,
            reader,
        }
    }

    fn video(&self) -> VideoControl {
        self.client.engine.video()
    }

    async fn join(&mut self, room: u64) {
        let codecs = self.video().decode_codecs();
        soon(self.handle.join_voice(room, &codecs))
            .await
            .expect("joined");
        let own = self.handle.state().server_session_id;
        self.wait(|state| {
            state
                .voice_states
                .get(own)
                .is_some_and(|voice| voice.channel_id == room)
        })
        .await;
    }

    async fn wait(&mut self, wanted: impl FnMut(&SessionState) -> bool) -> Arc<SessionState> {
        wait_for(&mut self.reader, wanted).await
    }

    /// Shares a pattern and returns its track.
    async fn share(&mut self, kind: ShareKind, size: (u32, u32)) -> u32 {
        soon(
            self.video()
                .share(self.session, pattern(kind, size), settings()),
        )
        .await
        .expect("the share goes live");
        let state = self.handle.state();
        let share = state.shares.get(kind).expect("a row for the share");
        assert_eq!(share.phase, SharePhase::Live);
        share.track_id.expect("a live share has its track")
    }

    /// Says which streams the caller shows the preview of.
    async fn show(&self, tracks: &[u32]) {
        soon(self.video().show_previews(self.session, tracks))
            .await
            .expect("the session takes the set");
    }

    /// Waits until the stream's row holds a preview `wanted` says yes to.
    async fn preview(
        &mut self,
        track: u32,
        mut wanted: impl FnMut(&StreamPreview) -> bool,
    ) -> StreamPreview {
        let state = self
            .wait(|state| {
                state
                    .streams
                    .get(track)
                    .and_then(|stream| stream.preview.as_ref())
                    .is_some_and(&mut wanted)
            })
            .await;
        state
            .streams
            .get(track)
            .and_then(|stream| stream.preview.clone())
            .expect("the preview the wait saw")
    }

    fn counters(&self) -> VideoCounters {
        self.handle.video_diagnostics().counters
    }

    async fn counted(&self, wanted: impl Fn(&VideoCounters) -> bool) -> VideoCounters {
        soon(async {
            loop {
                let counters = self.counters();
                if wanted(&counters) {
                    return counters;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
    }
}

fn pattern(kind: ShareKind, (width, height): (u32, u32)) -> ShareSource {
    ShareSource::Synthetic(SyntheticPattern {
        kind,
        width,
        height,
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

/// The version of the preview the server says a stream has, as the mirror
/// of `state` has it; 0 for none.
fn version(state: &SessionState, track: u32) -> u32 {
    state
        .streams
        .get(track)
        .map_or(0, |stream| stream.preview_version)
}

/// A host of test patterns whose shares send a preview every `interval`.
fn host(interval: Duration) -> VideoHost {
    VideoHost::synthetic().with_preview_interval(interval)
}

/// A server with an owner, two voice rooms and a join code.
struct Party {
    server: RealServer,
    room: u64,
    other_room: u64,
    code: String,
}

impl Party {
    /// Starts a server that takes previews [`SERVER_MIN_INTERVAL`] apart;
    /// the owner comes in with the claim on `client`.
    async fn start(seed: u8, client: Client) -> (Self, Seat) {
        let server = RealServer::start_with_limits(
            seed,
            NetLimits {
                min_track_preview_interval: SERVER_MIN_INTERVAL,
                ..NetLimits::default()
            },
        );
        let link = ServerRef::link(&server.link(None)).expect("a link");
        let owner = Seat::connect(
            client,
            link.with_display_name("Mila")
                .with_join_code(server.owner_code()),
        )
        .await;
        let mut rooms = Vec::new();
        for name in ["stage", "lounge"] {
            let room = soon(owner.handle.request(v2::CreateChannel {
                kind: ChannelKind::Voice as i32,
                name: name.to_owned(),
                ..v2::CreateChannel::default()
            }))
            .await
            .expect("a voice room")
            .id;
            rooms.push(room);
        }
        let code = soon(owner.handle.request(v2::CreateJoinCode {
            max_uses: 8,
            ..v2::CreateJoinCode::default()
        }))
        .await
        .expect("a join code")
        .code;
        (
            Self {
                server,
                room: rooms[0],
                other_room: rooms[1],
                code,
            },
            owner,
        )
    }

    async fn member(&self, seed: u8, name: &str) -> Seat {
        let mut seat = Seat::connect(
            Client::new(seed),
            ServerRef::link(&self.server.link(None))
                .expect("a link")
                .with_display_name(name)
                .with_join_code(support::real::secret(&self.code)),
        )
        .await;
        seat.wait(|state| state.channels.contains(self.room)).await;
        seat
    }
}

/// What the header of a preview says its size is, checked as the protocol
/// checks a preview.
fn size_of(preview: &StreamPreview) -> (u32, u32) {
    let size = parties_proto::preview::check(&preview.png).expect("a preview of the protocol");
    assert_eq!(size, (preview.width, preview.height));
    assert!(preview.width <= MAX_TRACK_PREVIEW_WIDTH && preview.height <= MAX_TRACK_PREVIEW_HEIGHT);
    assert!(preview.png.len() <= MAX_TRACK_PREVIEW_LEN);
    size
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn who_does_not_watch_a_stream_gets_its_preview_and_each_new_one() {
    let (party, mut mila) = Party::start(230, Client::with_video(101, host(INTERVAL))).await;
    let mut jonas = party.member(102, "Jonas").await;
    let mut ada = party.member(103, "Ada").await;
    mila.join(party.room).await;
    jonas.join(party.room).await;
    // Ada sits in another room.
    ada.join(party.other_room).await;

    // Jonas shows the tile of whatever Mila shares, and watches nothing.
    let started = Instant::now();
    let track = mila.share(ShareKind::Screen, (320, 180)).await;
    jonas.wait(|state| state.streams.contains(track)).await;
    jonas.show(&[track]).await;

    // The first preview is of the first picture: it is there soon, small
    // as the pattern is (nothing is scaled up), and says which one it is.
    let first = jonas.preview(track, |_| true).await;
    let took = started.elapsed();
    assert!(took < Duration::from_secs(5), "the first took {took:?}");
    assert_eq!(size_of(&first), (320, 180));
    assert!(first.version >= 1);
    // The sharer has the picture she sent, and fetched nothing for it.
    let own = mila.preview(track, |_| true).await;
    assert_eq!(size_of(&own), (320, 180));
    assert_eq!(mila.counters().previews_fetched, 0);

    // A new one an interval later: another version, another picture (the
    // pattern moves).
    let second = jonas
        .preview(track, |preview| preview.version > first.version)
        .await;
    assert_eq!(size_of(&second), (320, 180));
    assert_ne!(second.png, first.png, "a picture of a later moment");
    let third = jonas
        .preview(track, |preview| preview.version > second.version)
        .await;
    // Each was fetched once: a version is not fetched twice.
    let fetched = jonas.counters().previews_fetched;
    assert!(
        (3..=u64::from(third.version)).contains(&fetched),
        "{fetched} fetches for the versions up to {}",
        third.version
    );
    // And the previews are no faster than their interval: the first at
    // once, then one an interval.
    let sent = mila.counters().previews_sent;
    let most = started.elapsed().as_millis() / INTERVAL.as_millis() + 2;
    assert!(u128::from(sent) <= most, "{sent} previews, at most {most}");

    // Who may not watch the stream cannot fetch its preview either: a
    // member in another room is told there is no such track, as for a
    // subscription.
    let refused = soon(ada.handle.fetch(v2::FetchTrackPreview { track_id: track }))
        .await
        .expect_err("a track of another room");
    assert!(
        matches!(refused, RequestError::NotFound { .. }),
        "{refused:?}"
    );
    let subscribe = soon(ada.handle.request(v2::Subscribe {
        track_id: track,
        audio_only: false,
    }))
    .await
    .expect_err("a track of another room");
    assert!(matches!(subscribe, RequestError::NotFound { .. }));
    // Who may watch gets it from the server as the tile did.
    let page = soon(
        jonas
            .handle
            .fetch(v2::FetchTrackPreview { track_id: track }),
    )
    .await
    .expect("a member of the room");
    assert!(page.version >= third.version);

    // The stream ends: its preview is gone with its row, the server has
    // none to hand out, and nothing more is sent.
    soon(mila.video().stop_share(mila.session, ShareKind::Screen))
        .await
        .expect("stopped");
    jonas.wait(|state| !state.streams.contains(track)).await;
    let gone = soon(
        jonas
            .handle
            .fetch(v2::FetchTrackPreview { track_id: track }),
    )
    .await
    .expect_err("the track ended");
    assert!(matches!(gone, RequestError::NotFound { .. }), "{gone:?}");
    let sent = mila.counters().previews_sent;
    let fetched = jonas.counters().previews_fetched;
    tokio::time::sleep(INTERVAL * 3).await;
    assert_eq!(mila.counters().previews_sent, sent);
    assert_eq!(jonas.counters().previews_fetched, fetched);

    party.server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_camera_has_a_preview_as_a_screen_has_and_a_large_one_is_made_small() {
    let (party, mut mila) = Party::start(231, Client::with_video(104, host(INTERVAL))).await;
    let mut jonas = party.member(105, "Jonas").await;
    mila.join(party.room).await;
    jonas.join(party.room).await;

    // A screen larger than a preview may be, and a camera.
    let screen = mila.share(ShareKind::Screen, (1280, 720)).await;
    let camera = mila.share(ShareKind::Camera, (320, 240)).await;
    jonas
        .wait(|state| state.streams.contains(screen) && state.streams.contains(camera))
        .await;
    jonas.show(&[screen, camera]).await;

    let of_screen = jonas.preview(screen, |_| true).await;
    let of_camera = jonas.preview(camera, |_| true).await;
    // The screen fits the box of a preview with its shape kept; the
    // camera is smaller than the box and stays as it is.
    assert_eq!(size_of(&of_screen), (640, 360));
    assert_eq!(size_of(&of_camera), (320, 240));
    // Both go on.
    jonas
        .preview(screen, |preview| preview.version > of_screen.version)
        .await;
    jonas
        .preview(camera, |preview| preview.version > of_camera.version)
        .await;

    party.server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_preview_is_fetched_only_while_its_stream_is_shown() {
    let (party, mut mila) = Party::start(232, Client::with_video(106, host(INTERVAL))).await;
    let mut jonas = party.member(107, "Jonas").await;
    mila.join(party.room).await;
    jonas.join(party.room).await;
    let track = mila.share(ShareKind::Screen, (320, 180)).await;

    // The server says there is a preview, and which one: a number, not a
    // picture. Nobody shows the stream: nothing is fetched, however many
    // previews pass.
    jonas.wait(|state| version(state, track) >= 3).await;
    assert_eq!(jonas.counters().previews_fetched, 0);
    assert!(
        jonas
            .handle
            .state()
            .streams
            .get(track)
            .is_some_and(|stream| stream.preview.is_none())
    );

    // Shown: the one that is current is fetched, and each new one.
    jonas.show(&[track]).await;
    let first = jonas.preview(track, |_| true).await;
    assert!(first.version >= 3);
    jonas
        .preview(track, |preview| preview.version > first.version)
        .await;

    // No longer shown: the versions go on, the fetching stops. The
    // picture that was fetched stays in the row while there is room.
    jonas.show(&[]).await;
    // A fetch that was under way when the set changed may still end.
    tokio::time::sleep(Duration::from_millis(200)).await;
    let fetched = jonas.counters().previews_fetched;
    let seen = version(&jonas.handle.state(), track);
    let state = jonas.wait(|state| version(state, track) >= seen + 3).await;
    assert_eq!(jonas.counters().previews_fetched, fetched);
    let held = state
        .streams
        .get(track)
        .and_then(|stream| stream.preview.clone())
        .expect("kept while there is room");
    assert!(held.version < version(&state, track));

    // Shown again: the current one comes.
    jonas.show(&[track]).await;
    jonas
        .preview(track, |preview| preview.version >= seen + 3)
        .await;

    // A track that is not one of the room, and the user's own share, are
    // not fetched whatever the caller says.
    let before = mila.counters();
    mila.show(&[track, 4242]).await;
    tokio::time::sleep(INTERVAL * 2).await;
    let after = mila.counters();
    assert_eq!(
        (after.previews_fetched, after.previews_unfetched),
        (before.previews_fetched, before.previews_unfetched)
    );

    party.server.shutdown().await;
}

// ---------------------------------------------------------------------
// What the encoder is given, with and without previews
// ---------------------------------------------------------------------

/// What the encoders of a [`WatchedFactory`] were given.
#[derive(Debug, Default)]
struct Given {
    /// When each picture came in, and the number its pattern drew.
    pictures: Mutex<Vec<(Instant, u32)>>,
    /// Pictures that were not the pattern of their number, bit for bit.
    altered: AtomicU64,
}

/// Makes OpenH264 encoders that note every picture they are given.
struct WatchedFactory {
    given: Arc<Given>,
}

impl EncoderFactory for WatchedFactory {
    fn backend(&self) -> Backend {
        Backend::Nvenc
    }

    fn codecs(&self) -> Option<CodecSet> {
        Some(CodecSet::of(Codec::H264))
    }

    fn create(
        &self,
        config: &EncoderConfig,
        codec: Codec,
    ) -> Result<Box<dyn VideoEncoder>, CreateError> {
        Ok(Box::new(WatchedEncoder {
            inner: OpenH264EncoderFactory.create(config, codec)?,
            given: Arc::clone(&self.given),
        }))
    }
}

struct WatchedEncoder {
    inner: Box<dyn VideoEncoder>,
    given: Arc<Given>,
}

impl VideoEncoder for WatchedEncoder {
    fn encode(
        &mut self,
        frame: &GpuFrame,
        force_keyframe: bool,
    ) -> Result<Option<EncodedFrame>, EncodeError> {
        let now = Instant::now();
        let picture = frame.as_i420();
        let index = picture.and_then(read_index);
        let whole = picture.zip(index).is_some_and(|(picture, index)| {
            render(index, picture.width(), picture.height()).is_ok_and(|drawn| drawn == *picture)
        });
        if !whole {
            self.given.altered.fetch_add(1, Ordering::SeqCst);
        }
        self.given
            .pictures
            .lock()
            .expect("not poisoned")
            .push((now, index.unwrap_or(u32::MAX)));
        self.inner.encode(frame, force_keyframe)
    }

    fn set_bitrate(&mut self, bits_per_second: u32) {
        self.inner.set_bitrate(bits_per_second);
    }

    fn needs_reinit(&self) -> bool {
        self.inner.needs_reinit()
    }

    fn info(&self) -> EncoderInfo {
        EncoderInfo {
            backend: Backend::Nvenc,
            ..self.inner.info()
        }
    }
}

/// A host of test patterns whose encoder notes what it is given, with
/// previews every `interval`.
fn watched_host(interval: Duration) -> (VideoHost, Arc<Given>) {
    let given = Arc::new(Given::default());
    let mut primary = Registry::new(Platform::Windows);
    primary
        .register_encoder(Box::new(WatchedFactory {
            given: Arc::clone(&given),
        }))
        .expect("the vendor backend is in the chain");
    primary
        .register_decoder(Box::new(OpenH264DecoderFactory))
        .expect("OpenH264 is in the chain");
    let host = VideoHost::new(
        Codecs::new(Arc::new(primary), Arc::new(Registry::with_software())),
        CodecSet::of(Codec::H264),
        SyntheticSources,
    )
    .with_preview_interval(interval);
    (host, given)
}

/// How many pictures a run of [`shared_for`] waits for, and from which
/// one on they are timed: the first ones come while the share starts.
const RUN_PICTURES: usize = 100;
const RUN_FROM: usize = 10;

/// What a run of a share gave its encoder.
struct Run {
    /// How long the pictures from [`RUN_FROM`] to [`RUN_PICTURES`] took.
    took: Duration,
    /// Pictures the source made that the encoder was not given, among
    /// those.
    skipped: u32,
    /// Pictures that were not what the source drew.
    altered: u64,
    /// Previews the server took meanwhile.
    previews: u64,
}

/// Shares a pattern with previews every `interval` until its encoder was
/// given [`RUN_PICTURES`] pictures.
async fn shared_for(seed: u8, client: u8, interval: Duration) -> Run {
    let (host, given) = watched_host(interval);
    let (party, mut mila) = Party::start(seed, Client::with_video(client, host)).await;
    mila.join(party.room).await;
    mila.share(ShareKind::Screen, (320, 180)).await;
    soon(async {
        while given.pictures.lock().expect("not poisoned").len() < RUN_PICTURES {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    let pictures: Vec<(Instant, u32)> =
        given.pictures.lock().expect("not poisoned")[RUN_FROM..RUN_PICTURES].to_vec();
    let previews = mila.counters().previews_sent;
    let altered = given.altered.load(Ordering::SeqCst);
    party.server.shutdown().await;
    let (first, last) = (pictures[0], pictures[pictures.len() - 1]);
    let made = last.1.wrapping_sub(first.1) + 1;
    Run {
        took: last.0.duration_since(first.0),
        skipped: made.saturating_sub(u32::try_from(pictures.len()).unwrap_or(u32::MAX)),
        altered,
        previews,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn previews_change_neither_the_frame_rate_nor_what_the_encoder_is_given() {
    let _alone = ALONE.lock().await;
    // One preview, at the start, and none after it.
    let without = shared_for(233, 108, Duration::from_secs(3600)).await;
    // As many as a share can make: one after the other.
    let with = shared_for(234, 109, Duration::from_millis(1)).await;

    assert_eq!(without.previews, 1, "the one of the start");
    assert!(with.previews >= 5, "{} previews", with.previews);
    // Every picture reached the encoder as the source drew it.
    assert_eq!((without.altered, with.altered), (0, 0));
    // Ninety pictures at thirty a second take three seconds, with or
    // without previews: the capture waits for none of them.
    assert!(
        with.took <= without.took.mul_f64(1.15) + Duration::from_millis(150),
        "with previews {:?}, without {:?}",
        with.took,
        without.took
    );
    assert!(
        with.skipped <= without.skipped + 3,
        "pictures the encoder was not given: {} with previews, {} without",
        with.skipped,
        without.skipped
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_server_takes_no_preview_sooner_than_it_says_and_the_share_goes_on() {
    // A server that takes a preview of a track every ten seconds, and a
    // client that is set to send one every 300 ms.
    let server = RealServer::start_with_limits(
        235,
        NetLimits {
            min_track_preview_interval: Duration::from_secs(10),
            ..NetLimits::default()
        },
    );
    let link = ServerRef::link(&server.link(None)).expect("a link");
    let mut mila = Seat::connect(
        Client::with_video(110, host(Duration::from_millis(300))),
        link.with_display_name("Mila")
            .with_join_code(server.owner_code()),
    )
    .await;
    let room = soon(mila.handle.request(v2::CreateChannel {
        kind: ChannelKind::Voice as i32,
        name: "stage".to_owned(),
        ..v2::CreateChannel::default()
    }))
    .await
    .expect("a voice room")
    .id;
    mila.join(room).await;
    let track = mila.share(ShareKind::Screen, (320, 180)).await;

    // The first is taken, the second refused with when to come back: the
    // client then waits that long instead of its own interval.
    let counters = mila
        .counted(|counters| counters.previews_sent == 1 && counters.previews_unsent == 1)
        .await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    let later = mila.counters();
    assert_eq!(
        (later.previews_sent, later.previews_unsent),
        (counters.previews_sent, counters.previews_unsent),
        "nothing is sent before the server takes it"
    );
    // The share itself is not touched by the refusal.
    let state = mila.handle.state();
    assert_eq!(
        state.shares.get(ShareKind::Screen).map(|share| share.phase),
        Some(SharePhase::Live)
    );
    assert_eq!(version(&state, track), 1);

    server.shutdown().await;
}
