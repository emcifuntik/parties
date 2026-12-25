//! The preview picture of a stream, behind the window and end to end: two
//! windows (their view models, and for one of them the element tree,
//! without a window) in one voice room of the real server in process.
//!
//! - Whoever does not watch a stream sees a still of it on its tile soon
//!   after it starts, and a new one after every interval; the tile draws
//!   it by the rule of `parties_ui::model::cover`.
//! - A camera has one as a screen has.
//! - A still is fetched only while its tile is drawn, and not for a
//!   stream that is watched: counted in what the engine fetched.
//! - Nothing is fetched once the stream has ended.
//!
//! Nothing here opens a window, a screen, a camera or a graphics card: the
//! clients share small test patterns and run on the software codecs.
//!
//! These run in real time and in debug builds. A client sends a preview
//! every [`INTERVAL`] here, not once a minute, and the server takes one
//! that often. The bounds are generous ([`live_support::STEP`] for
//! anything that has to happen), and the tests of this file run one at a
//! time ([`ALONE`]).

#![cfg(feature = "live")]

mod live_support;

use core::time::Duration;

use live_support::real::RealServer;
use live_support::video::*;
use live_support::{Live, POLL, soon};
use lurq::app::{App, Tree};
use lurq::images::wait_for_decoded_images;
use lurq::layout::quad::QuadContent;
use parties_core::VideoCounters;
use parties_server::net::limits::NetLimits;
use parties_ui::model::{Picture, ShellState, StreamSource, UserId, cover};
use parties_ui::{Command, Shell, ShellModel, theme};

/// The tests of this file run one at a time: see the top of the file.
static ALONE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// How often a client of these tests sends a preview of what it shares.
const INTERVAL: Duration = Duration::from_millis(400);

/// How long nothing must happen for it to count as not happening: a
/// client that shares sends three previews or more in this time.
const QUIET: Duration = Duration::from_millis(1600);

/// A server that takes a preview as often as the clients here send one,
/// with Mila and Jonas in its voice room.
async fn stage(seed: u8) -> Stage {
    let limits = NetLimits {
        min_track_preview_interval: Duration::from_millis(50),
        ..NetLimits::default()
    };
    let server = RealServer::start_with_limits(seed, limits);
    let video = || host().with_preview_interval(INTERVAL);
    let mila = client_on(seed.wrapping_add(1), "Mila", video()).await;
    let jonas = client_on(seed.wrapping_add(2), "Jonas", video()).await;
    Stage::on(server, mila, jonas).await
}

/// What became of the previews of the one session of `live`.
fn counters(live: &Live) -> VideoCounters {
    live.reader
        .engine()
        .sessions
        .iter()
        .filter_map(|session| live.reader.session(session.id))
        .map(|session| session.video_diagnostics().counters)
        .next()
        .unwrap_or_default()
}

/// The still on the tile of the stream `owner` shares, as the window has
/// it.
fn still_of(state: &ShellState, owner: UserId, source: StreamSource) -> Option<Picture> {
    stream_of(state, owner, source)?.preview.clone()
}

/// Waits for a still on that tile, other than `before`.
async fn next_still(
    live: &Live,
    owner: UserId,
    source: StreamSource,
    before: Option<&Picture>,
) -> Picture {
    let state = live
        .until("a new still of the stream", |state| {
            still_of(state, owner, source).is_some_and(|still| Some(&still) != before)
        })
        .await;
    still_of(&state, owner, source).expect("it was there")
}

/// The size a preview says it has: it is a PNG.
fn size_of(still: &Picture) -> (u32, u32) {
    parties_proto::picture::png_size(&still.bytes).expect("a PNG")
}

/// Waits until `live` has sent `count` previews more than `since`.
async fn sent_more(live: &Live, since: u64, count: u64) {
    soon(async {
        while counters(live).previews_sent < since + count {
            tokio::time::sleep(POLL).await;
        }
    })
    .await;
}

/// A picture as it is painted: its width and its height on the screen,
/// and the corners of the part of the picture that is painted, in
/// fractions of the picture.
type Painted = (f32, f32, [f32; 2], [f32; 2]);

/// The element tree of a window, without a window.
struct Window {
    app: App,
    tree: Tree,
}

impl Window {
    fn on(model: &ShellModel) -> Self {
        let mut app = App::new();
        theme::install(&mut app);
        let mut tree = Tree::new();
        // As the window gives it to the views; and as still as a window
        // can be, so that what a pass lays out is where it stays.
        theme::motion::install(&mut tree);
        app.theme().set_reduced_motion(Some(true));
        tree.resize(1440, 900);
        tree.mount_root::<Shell>(&mut app, model.clone());
        Self { app, tree }
    }

    /// Lays the window out once the pictures it shows were decoded.
    fn settle(&mut self) {
        self.tree.pass_headless(&mut self.app);
        assert!(
            wait_for_decoded_images(live_support::STEP),
            "pictures are decoded"
        );
        self.tree.pass_headless(&mut self.app);
    }

    /// The width and the height of the element `id`, and the pictures
    /// painted inside it.
    fn painted_in(&mut self, id: &str) -> (f32, f32, Vec<Painted>) {
        let frame = self
            .tree
            .get_element_by_id_mut(id)
            .unwrap_or_else(|| panic!("no element with id {id}"))
            .bounds()
            .unwrap_or_else(|| panic!("element {id} is not laid out"));
        let painted = self
            .tree
            .painted_quads()
            .into_iter()
            .filter(|quad| {
                quad.x >= frame.x - 0.5
                    && quad.x < frame.x + frame.width
                    && quad.y >= frame.y - 0.5
                    && quad.y < frame.y + frame.height
            })
            .filter_map(|quad| match quad.content {
                QuadContent::Image { uv_min, uv_max, .. } => {
                    Some((quad.width, quad.height, uv_min, uv_max))
                }
                _ => None,
            })
            .collect();
        (frame.width, frame.height, painted)
    }

    /// Asserts that the picture box `id` of a tile paints one picture, of
    /// `size`, over all of itself, and of it the part [`cover`] names.
    ///
    /// The stills of these tests follow each other within less than half
    /// a second, which no stream does. A tile shows the still from before
    /// while a new one is decoded, but two that arrive between the two
    /// passes of [`Self::settle`] leave it with one that was never
    /// decoded; the window is then laid out again.
    fn assert_covered(&mut self, id: &str, size: (u32, u32)) {
        let mut attempts = 0;
        let (frame_width, frame_height, painted) = loop {
            let found = self.painted_in(id);
            attempts += 1;
            if !found.2.is_empty() || attempts == 20 {
                break found;
            }
            self.settle();
        };
        assert_eq!(painted.len(), 1, "{id}: one still: {painted:?}");
        let (width, height, uv_min, uv_max) = painted[0];
        assert!(
            (width - frame_width).abs() < 0.6 && (height - frame_height).abs() < 0.6,
            "{id}: {width} by {height} in a box of {frame_width} by {frame_height}"
        );
        let size = (size.0 as f32, size.1 as f32);
        let (min, max) = cover(size, (width, height)).corners(size);
        let near = |a: f32, b: f32| (a - b).abs() < 0.001;
        assert!(
            near(uv_min[0], min[0])
                && near(uv_min[1], min[1])
                && near(uv_max[0], max[0])
                && near(uv_max[1], max[1]),
            "{id}: painted from {uv_min:?} to {uv_max:?}, the rule gives {min:?} to {max:?}"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stream_nobody_opened_shows_its_preview_and_each_new_one() {
    let _alone = ALONE.lock().await;
    let stage = stage(61).await;
    let (mila, jonas) = (&stage.mila, &stage.jonas);
    let mila_id = mila.state().me.user;
    for live in [mila, jonas] {
        live.dispatch(Command::ShowRoom);
    }
    let mut window = Window::on(&jonas.model);
    assert_eq!(counters(jonas).previews_fetched, 0);

    // Mila shares a screen. Jonas does not open it: its tile shows a still
    // soon, the picture Mila's client made of what it captures.
    let started = tokio::time::Instant::now();
    share(mila, StreamSource::Screen).await;
    let before = |state: &ShellState| {
        stream_of(state, mila_id, StreamSource::Screen)
            .and_then(|stream| Some((stream.preview.clone()?, stream.preview_before.clone())))
    };
    let state = jonas
        .until("the first still", |state| before(state).is_some())
        .await;
    let (first, earlier) = before(&state).expect("a still");
    assert_eq!(earlier, None, "the first still has none before it");
    let took = started.elapsed();
    println!("the first still after {took:?}");
    assert!(took < Duration::from_secs(5), "soon: {took:?}");
    // As large as the pattern: a small picture is not scaled up.
    assert_eq!(size_of(&first), SCREEN);
    assert_eq!(jonas.state().stream_view, None, "nothing is watched");
    assert!(jonas.model.stream_surfaces().is_empty(), "nothing is live");
    assert_eq!(decoded(jonas), Vec::<u64>::new(), "nothing is decoded");
    // The tile draws it: all over its box, cut to the shape of the box.
    window.settle();
    window.assert_covered(&format!("stage-stream-{}-picture", mila_id.0), SCREEN);

    // After every interval a new one, and the tile shows the new one. The
    // window is given the one from before with it, which the tile shows
    // until the new one is decoded.
    let second = next_still(jonas, mila_id, StreamSource::Screen, Some(&first)).await;
    assert_eq!(size_of(&second), SCREEN);
    let state = jonas
        .until("the second still or a later one", |state| {
            before(state).is_some_and(|(_, before)| before.is_some())
        })
        .await;
    let (now, earlier) = before(&state).expect("a still");
    assert_ne!(Some(&now), earlier.as_ref());
    // On a slow machine more than one still can come between two looks at
    // the state; the one before the second is then none the test has seen.
    if now == second && counters(jonas).previews_fetched == 2 {
        assert_eq!(earlier, Some(first.clone()));
    }
    window.settle();
    window.assert_covered(&format!("stage-stream-{}-picture", mila_id.0), SCREEN);
    let third = next_still(jonas, mila_id, StreamSource::Screen, Some(&second)).await;
    assert_ne!(third, first);
    assert!(counters(jonas).previews_fetched >= 3);
    assert_eq!(counters(jonas).previews_unfetched, 0);
    assert!(counters(mila).previews_sent >= 3);

    // Of her own share Mila has the still her client made for the others,
    // and fetched nothing; Jonas, who shares nothing, sent nothing.
    let own = next_still(mila, mila_id, StreamSource::Screen, None).await;
    assert_eq!(size_of(&own), SCREEN);
    assert_eq!(counters(mila).previews_fetched, 0);
    assert_eq!(counters(jonas).previews_sent, 0);
    assert_eq!(failures(&jonas.state()), Vec::<&str>::new());
    assert_eq!(failures(&mila.state()), Vec::<&str>::new());

    // The stream ends: its tile is gone, and nothing is sent or fetched
    // any more.
    mila.dispatch(Command::ChooseShare(StreamSource::Screen));
    jonas
        .until("the stream gone", |state| {
            stream_of(state, mila_id, StreamSource::Screen).is_none()
        })
        .await;
    mila.until("the share ended", |state| !state.me.streams.screen)
        .await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    let (sent, fetched) = (
        counters(mila).previews_sent,
        counters(jonas).previews_fetched,
    );
    tokio::time::sleep(QUIET).await;
    assert_eq!(counters(mila).previews_sent, sent);
    assert_eq!(counters(jonas).previews_fetched, fetched);
    assert_eq!(counters(jonas).previews_unfetched, 0);
    window.settle();
    assert!(
        window
            .tree
            .get_element_by_id(&format!("stage-stream-{}-picture", mila_id.0))
            .is_none()
    );
    stage.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_camera_has_a_preview_as_a_screen_has() {
    let _alone = ALONE.lock().await;
    let stage = stage(64).await;
    let (mila, jonas) = (&stage.mila, &stage.jonas);
    let mila_id = mila.state().me.user;
    jonas.dispatch(Command::ShowRoom);
    let mut window = Window::on(&jonas.model);

    // A camera and a screen at once: two tiles, a still on each.
    start_camera(mila).await;
    let camera = next_still(jonas, mila_id, StreamSource::Camera, None).await;
    assert_eq!(size_of(&camera), CAMERA);
    share(mila, StreamSource::Screen).await;
    let screen = next_still(jonas, mila_id, StreamSource::Screen, None).await;
    assert_eq!(size_of(&screen), SCREEN);
    assert_ne!(camera, screen);
    // Each goes on getting new ones.
    let state = jonas.state();
    let camera = still_of(&state, mila_id, StreamSource::Camera).expect("still there");
    next_still(jonas, mila_id, StreamSource::Camera, Some(&camera)).await;
    next_still(jonas, mila_id, StreamSource::Screen, Some(&screen)).await;

    // Both tiles draw theirs by the rule. Which of the two streams the
    // room lists first has the short name.
    window.settle();
    let state = jonas.state();
    let first = own_room(&state).expect("in the room").streams[0].source;
    for (source, size) in [
        (StreamSource::Camera, CAMERA),
        (StreamSource::Screen, SCREEN),
    ] {
        let id = if source == first {
            format!("stage-stream-{}-picture", mila_id.0)
        } else {
            format!(
                "stage-stream-{}-{}-picture",
                mila_id.0,
                source.label().to_lowercase()
            )
        };
        window.assert_covered(&id, size);
    }

    // One of them is opened: the strip under it has a tile for each, and
    // the stills of both go on, that of the watched one too.
    jonas.dispatch(Command::WatchStream(mila_id, StreamSource::Screen));
    let state = jonas
        .until("the stream on show", |state| state.stream_view.is_some())
        .await;
    for (source, size) in [
        (StreamSource::Camera, CAMERA),
        (StreamSource::Screen, SCREEN),
    ] {
        let held = still_of(&state, mila_id, source);
        next_still(jonas, mila_id, source, held.as_ref()).await;
        window.settle();
        let id = format!("strip-still-{}-{}", mila_id.0, source.slug());
        window.assert_covered(&id, size);
    }
    assert_eq!(failures(&jonas.state()), Vec::<&str>::new());
    stage.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_preview_is_fetched_only_for_a_tile_on_show_and_not_for_a_watched_stream() {
    let _alone = ALONE.lock().await;
    let stage = stage(67).await;
    let (mila, jonas) = (&stage.mila, &stage.jonas);
    let mila_id = mila.state().me.user;

    // Jonas reads the chat: no tile is drawn.
    jonas.dispatch(Command::ShowChat);
    share(mila, StreamSource::Screen).await;
    jonas
        .until("the stream of Mila", |state| {
            stream_of(state, mila_id, StreamSource::Screen).is_some()
        })
        .await;
    // Mila's client sends previews, and the party tells Jonas of each;
    // his client fetches none.
    sent_more(mila, 0, 3).await;
    assert_eq!(counters(jonas).previews_fetched, 0);
    assert_eq!(
        still_of(&jonas.state(), mila_id, StreamSource::Screen),
        None
    );

    // The room in the middle: the tile is drawn, and has its still.
    jonas.dispatch(Command::ShowRoom);
    let still = next_still(jonas, mila_id, StreamSource::Screen, None).await;
    assert!(counters(jonas).previews_fetched >= 1);

    // Back to the chat: what is on its way arrives, and then no more.
    jonas.dispatch(Command::ShowChat);
    jonas.settled().await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let fetched = counters(jonas).previews_fetched;
    let sent = counters(mila).previews_sent;
    sent_more(mila, sent, 3).await;
    assert_eq!(counters(jonas).previews_fetched, fetched);

    // The room again, and then the stream is opened: it is watched, its
    // picture is live, and no still of it is fetched.
    jonas.dispatch(Command::ShowRoom);
    next_still(jonas, mila_id, StreamSource::Screen, Some(&still)).await;
    jonas.dispatch(Command::WatchStream(mila_id, StreamSource::Screen));
    let live = surface(&jonas.model, mila_id, StreamSource::Screen).await;
    assert_moving(&numbers(&live, 4).await, "the stream on show");
    jonas.settled().await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let fetched = counters(jonas).previews_fetched;
    let sent = counters(mila).previews_sent;
    sent_more(mila, sent, 3).await;
    tokio::time::sleep(QUIET).await;
    assert_eq!(
        counters(jonas).previews_fetched,
        fetched,
        "no still of a stream that is watched"
    );
    assert!(
        counters(mila).previews_sent >= sent + 3,
        "the share goes on"
    );

    // Closed, the stream has a tile again, and the tile a new still.
    let held = still_of(&jonas.state(), mila_id, StreamSource::Screen);
    jonas.dispatch(Command::CloseStream);
    next_still(jonas, mila_id, StreamSource::Screen, held.as_ref()).await;
    assert!(counters(jonas).previews_fetched > fetched);
    assert_eq!(counters(jonas).previews_unfetched, 0);
    assert_eq!(failures(&jonas.state()), Vec::<&str>::new());
    stage.stop().await;
}
