//! A camera as a stream of its own, behind the window and end to end: two
//! windows (their view models, without a window) in one voice room of the
//! real server in process.
//!
//! - The camera is turned on from its own menu, which lists what the
//!   engine lists, and runs next to a screen.
//! - Whoever watches the screen of a member with a camera sees the camera
//!   in a corner; the engine watches that camera only while its picture is
//!   on show, which is read from what the engine decodes.
//! - A stream that is popped out is watched once, whatever the main window
//!   shows, and leaves its window when it ends.
//!
//! Nothing here opens a window, a screen, a camera or a graphics card: the
//! clients share small test patterns and run on the software codecs.
//!
//! These run in real time and in debug builds. The bounds are generous
//! ([`live_support::STEP`] for anything that has to happen), and the tests
//! of this file run one at a time ([`ALONE`]): each has four pipelines of
//! software video running, and side by side they take the processor from
//! each other.

#![cfg(feature = "live")]

mod live_support;

use core::time::Duration;

use live_support::real::RealServer;
use live_support::video::*;
use live_support::{Live, POLL, Setup, soon};
use parties_core::video::{OpenedSource, SourceError, SyntheticSources, VideoSources};
use parties_core::{
    ShareKind as VideoKind, ShareSource as EngineSource, ShareTargets, SyntheticTarget, VideoHost,
};
use parties_encdec::{Codec, CodecSet};
use parties_ui::Command;
use parties_ui::model::{CameraInset, Corner, ShellState, StreamSource, UserId};
use parties_video::Codecs;

/// The tests of this file run one at a time: see the top of the file.
static ALONE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// How long nothing must happen for it to count as not happening: a
/// stream that is still watched delivers a dozen pictures in this time.
const QUIET: Duration = Duration::from_millis(500);

/// How many pictures the engine of `live` has decoded of each stream it
/// watches right now, by what the stream is: empty while it watches
/// nothing, whatever the window believes.
fn decoded(live: &Live) -> Vec<(VideoKind, u64)> {
    let mut watched: Vec<(VideoKind, u64)> = live
        .reader
        .engine()
        .sessions
        .iter()
        .filter_map(|session| live.reader.session(session.id))
        .flat_map(|session| {
            session
                .video_diagnostics()
                .watched
                .iter()
                .map(|stream| (stream.kind, stream.stats.pictures_decoded))
                .collect::<Vec<_>>()
        })
        .collect();
    watched.sort();
    watched
}

/// The kinds of stream the engine of `live` watches right now.
fn watched(live: &Live) -> Vec<VideoKind> {
    decoded(live).into_iter().map(|(kind, _)| kind).collect()
}

/// Waits until the engine of `live` watches exactly `kinds`, and has
/// decoded a picture of each since this was called: it goes on decoding
/// them.
async fn decoding(live: &Live, kinds: &[VideoKind]) {
    soon(async {
        // What was decoded of each when the wait began; a stream that was
        // not watched then starts from nothing.
        let before = decoded(live);
        let count_before = |kind: VideoKind| {
            before
                .iter()
                .find(|(was, _)| *was == kind)
                .map_or(0, |(_, count)| *count)
        };
        loop {
            let now = decoded(live);
            let kinds_now: Vec<VideoKind> = now.iter().map(|(kind, _)| *kind).collect();
            // A stream that was given back and asked for again counts from
            // nothing: less than before is also a picture since.
            if kinds_now == kinds
                && now
                    .iter()
                    .all(|(kind, count)| *count > 0 && *count != count_before(*kind))
            {
                return;
            }
            tokio::time::sleep(POLL).await;
        }
    })
    .await;
}

/// Waits until the engine of `live` watches exactly `kinds`.
async fn watching(live: &Live, kinds: &[VideoKind]) {
    soon(async {
        while watched(live) != kinds {
            tokio::time::sleep(POLL).await;
        }
    })
    .await;
}

/// Waits until `sharer` is told how many watch its screen and its camera.
async fn viewers(sharer: &Live, owner: UserId, screen: u32, camera: u32) {
    sharer
        .until("the viewers of the two streams", |state| {
            let count = |source| stream_of(state, owner, source).and_then(|stream| stream.watching);
            count(StreamSource::Screen) == Some(screen)
                && count(StreamSource::Camera) == Some(camera)
        })
        .await;
}

/// Which streams the window of `live` has a live picture for.
fn surfaces(live: &Live) -> Vec<(UserId, StreamSource)> {
    let mut drawn: Vec<(UserId, StreamSource)> = live
        .model
        .stream_surfaces()
        .into_iter()
        .map(|surface| (surface.owner, surface.source))
        .collect();
    drawn.sort_by_key(|(owner, source)| (owner.0, *source != StreamSource::Screen));
    drawn
}

/// Waits until the window of `live` has live pictures for exactly `wanted`.
async fn drawing(live: &Live, wanted: &[(UserId, StreamSource)]) {
    soon(async {
        while surfaces(live) != wanted {
            tokio::time::sleep(POLL).await;
        }
    })
    .await;
}

/// Mila shares a screen and has her camera on; Jonas sees both listed.
async fn screen_and_camera(stage: &Stage) -> UserId {
    let (mila, jonas) = (&stage.mila, &stage.jonas);
    let mila_id = mila.state().me.user;
    share(mila, StreamSource::Screen).await;
    start_camera(mila).await;
    for live in [mila, jonas] {
        live.until("the screen and the camera of Mila, live", |state| {
            [StreamSource::Screen, StreamSource::Camera]
                .into_iter()
                .all(|source| {
                    stream_of(state, mila_id, source)
                        .is_some_and(|stream| stream.quality.ends_with("H.264"))
                })
        })
        .await;
    }
    mila_id
}

fn inset(state: &ShellState) -> Option<CameraInset> {
    state.stream_view.as_ref()?.camera
}

/// A machine with a screen to share and no camera.
struct NoCamera;

impl VideoSources for NoCamera {
    fn targets(&self) -> ShareTargets {
        ShareTargets {
            synthetic: vec![SyntheticTarget {
                name: "Small pattern".to_owned(),
                pattern: SmallPatterns::pattern(VideoKind::Screen, SCREEN),
            }],
            ..ShareTargets::default()
        }
    }

    fn open(&self, source: &EngineSource) -> Result<OpenedSource, SourceError> {
        SyntheticSources::open_pattern(source)
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_camera_is_turned_on_from_its_own_menu_and_runs_next_to_a_screen() {
    let _alone = ALONE.lock().await;
    let stage = Stage::start(60).await;
    let (mila, jonas) = (&stage.mila, &stage.jonas);
    let mila_id = mila.state().me.user;

    // ----- The share dialog has no camera -----
    mila.dispatch(Command::ChooseShare(StreamSource::Screen));
    let state = mila
        .until("what can be shared", |state| {
            state
                .share
                .as_ref()
                .is_some_and(|dialog| dialog.chosen().is_some())
        })
        .await;
    let dialog = state.share.expect("the share dialog");
    assert_eq!(
        dialog
            .sources
            .iter()
            .map(|source| source.title.as_str())
            .collect::<Vec<_>>(),
        ["Small pattern"],
        "the pattern that stands for a camera is not in it"
    );
    assert_eq!(state.camera_menu, None);
    mila.dispatch(Command::CancelShare);

    // ----- The camera menu lists the cameras the engine lists -----
    let state = start_camera(mila).await;
    assert_eq!(state.share, None, "it is not the share dialog");
    let menu = state.camera_menu.clone().expect("the camera menu");
    assert_eq!(menu.room, own_room(&state).expect("the room").name);
    assert_eq!(
        menu.cameras
            .iter()
            .map(|camera| camera.name.as_str())
            .collect::<Vec<_>>(),
        ["Small pattern (camera)"]
    );
    // The formats of the Video and sharing page.
    assert_eq!(
        (menu.resolution.as_str(), menu.frame_rate.as_str()),
        (
            state.video.camera_resolution.as_str(),
            state.video.camera_frame_rate.as_str()
        )
    );

    // ----- It starts: the camera is the user's, live, in the room -----
    let state = mila
        .until("her camera, live", |state| {
            state.camera_menu.is_none()
                && state.me.streams.camera
                && stream_of(state, mila_id, StreamSource::Camera)
                    .is_some_and(|stream| stream.quality == "144p, H.264")
        })
        .await;
    assert!(!state.me.streams.screen);
    // Her own preview, as it was captured.
    let preview = surface(&mila.model, mila_id, StreamSource::Camera).await;
    assert_eq!((preview.image.width(), preview.image.height()), CAMERA);
    assert_moving(&numbers(&preview, 4).await, "the camera's preview");
    drop(preview);

    // ----- A screen next to it: both are live at once -----
    share(mila, StreamSource::Screen).await;
    let state = mila
        .until("the screen next to the camera", |state| {
            state.share.is_none()
                && state.me.streams.screen
                && state.me.streams.camera
                && stream_of(state, mila_id, StreamSource::Screen)
                    .is_some_and(|stream| stream.quality == "180p, H.264")
        })
        .await;
    assert_eq!(state.me.streams.live_count(), 2);
    // The other window sees two streams of one member.
    let seen = jonas
        .until("two streams of Mila", |state| {
            stream_of(state, mila_id, StreamSource::Screen).is_some()
                && stream_of(state, mila_id, StreamSource::Camera).is_some()
        })
        .await;
    assert_eq!(own_room(&seen).expect("the room").streams.len(), 2);
    // Both previews are on her tiles, each with its own pictures.
    drawing(
        mila,
        &[
            (mila_id, StreamSource::Screen),
            (mila_id, StreamSource::Camera),
        ],
    )
    .await;

    // ----- While the camera is live, the same row stops it -----
    mila.dispatch(Command::ChooseShare(StreamSource::Camera));
    let state = mila
        .until("the camera off, the screen on", |state| {
            !state.me.streams.camera && stream_of(state, mila_id, StreamSource::Camera).is_none()
        })
        .await;
    assert_eq!(state.camera_menu, None, "it stops without asking");
    assert!(state.me.streams.screen);
    assert!(stream_of(&state, mila_id, StreamSource::Screen).is_some());
    jonas
        .until("one stream of Mila", |state| {
            stream_of(state, mila_id, StreamSource::Camera).is_none()
                && stream_of(state, mila_id, StreamSource::Screen).is_some()
        })
        .await;

    // None of it was news.
    mila.settled().await;
    assert_eq!(failures(&mila.state()), [""; 0]);
    assert_eq!(failures(&jonas.state()), [""; 0]);
    stage.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_machine_without_a_camera_says_so_in_the_menu() {
    let _alone = ALONE.lock().await;
    let server = RealServer::start(64);
    let mila = Live::with(Setup {
        identity: Some(65),
        name: "Mila",
        video: Some(VideoHost::new(
            Codecs::software(),
            CodecSet::of(Codec::Av1).with(Codec::H264),
            NoCamera,
        )),
        ..Setup::default()
    })
    .await;
    claim(&mila, &server).await;
    let room = mila
        .until("a voice room", |state| !state.voice_rooms.is_empty())
        .await
        .voice_rooms[0]
        .id;
    mila.dispatch(Command::JoinRoom(room));
    mila.until("the room", |state| own_room(state).is_some())
        .await;

    mila.dispatch(Command::ChooseShare(StreamSource::Camera));
    let state = mila
        .until("the answer of the machine", |state| {
            state.camera_menu.as_ref().is_some_and(|menu| !menu.looking)
        })
        .await;
    let menu = state.camera_menu.expect("the camera menu");
    assert!(menu.cameras.is_empty());
    assert_eq!(menu.empty_line(), Some("No camera found on this computer"));
    assert_eq!(menu.chosen(), None);

    // There is nothing to start: the command does nothing, the menu stays.
    mila.dispatch(Command::StartCamera);
    mila.settled().await;
    let state = mila.state();
    assert!(state.camera_menu.is_some());
    assert!(!state.me.streams.camera);
    assert_eq!(failures(&state), [""; 0]);
    // Its screen is there to share all the same.
    mila.dispatch(Command::CloseCameraMenu);
    share(&mila, StreamSource::Screen).await;
    mila.until("the screen, live", |state| state.me.streams.screen)
        .await;

    mila.core.stop().await;
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_camera_in_the_corner_is_watched_only_while_it_is_on_show() {
    let _alone = ALONE.lock().await;
    let stage = Stage::start(70).await;
    let (mila, jonas) = (&stage.mila, &stage.jonas);
    let mila_id = screen_and_camera(&stage).await;
    let pair = [
        (mila_id, StreamSource::Screen),
        (mila_id, StreamSource::Camera),
    ];
    let both = [VideoKind::Screen, VideoKind::Camera];
    assert!(decoded(jonas).is_empty(), "nothing is decoded unasked");

    // ----- Watching the screen brings the camera in its corner -----
    jonas.dispatch(Command::WatchStream(mila_id, StreamSource::Screen));
    let state = jonas
        .until("the screen with the camera on it", |state| {
            inset(state).is_some()
        })
        .await;
    assert_eq!(
        inset(&state),
        Some(CameraInset {
            hidden: false,
            corner: Corner::BottomRight,
        })
    );
    // Two streams of one member are watched and decoded at once, and the
    // window has a picture for each: the screen, and the camera on it.
    decoding(jonas, &both).await;
    drawing(jonas, &pair).await;
    let camera = surface(&jonas.model, mila_id, StreamSource::Camera).await;
    assert_eq!((camera.image.width(), camera.image.height()), CAMERA);
    assert_moving(&numbers(&camera, 4).await, "the camera in the corner");
    drop(camera);
    let screen = surface(&jonas.model, mila_id, StreamSource::Screen).await;
    assert_eq!((screen.image.width(), screen.image.height()), SCREEN);
    assert_moving(&numbers(&screen, 4).await, "the screen under it");
    drop(screen);
    viewers(mila, mila_id, 1, 1).await;

    // ----- Put away: the camera is given back, the screen goes on -----
    jonas.dispatch(Command::SetStreamCameraShown(false));
    watching(jonas, &[VideoKind::Screen]).await;
    drawing(jonas, &[pair[0]]).await;
    viewers(mila, mila_id, 1, 0).await;
    assert_eq!(inset(&jonas.state()).map(|inset| inset.hidden), Some(true));
    // And it stays given back: for a while nothing of it is decoded.
    tokio::time::sleep(QUIET).await;
    assert_eq!(watched(jonas), [VideoKind::Screen]);
    assert_eq!(surfaces(jonas), [pair[0]]);
    decoding(jonas, &[VideoKind::Screen]).await;

    // ----- Brought back: a new subscription, with pictures -----
    jonas.dispatch(Command::SetStreamCameraShown(true));
    decoding(jonas, &both).await;
    drawing(jonas, &pair).await;
    viewers(mila, mila_id, 1, 1).await;

    // ----- Dragged to another corner: it rests there, and nothing about
    // what is watched changes -----
    jonas.dispatch(Command::MoveStreamCamera(Corner::TopLeft));
    assert_eq!(
        inset(&jonas.state()),
        Some(CameraInset {
            hidden: false,
            corner: Corner::TopLeft,
        })
    );
    decoding(jonas, &both).await;

    // ----- The room out of view: neither is decoded -----
    // The screen of the test has no sound, so nothing of it is kept.
    jonas.dispatch(Command::ShowChat);
    watching(jonas, &[]).await;
    drawing(jonas, &[]).await;
    viewers(mila, mila_id, 0, 0).await;
    tokio::time::sleep(QUIET).await;
    assert!(decoded(jonas).is_empty(), "nothing is decoded out of view");
    jonas.dispatch(Command::ShowRoom);
    decoding(jonas, &both).await;
    drawing(jonas, &pair).await;
    // The corner was remembered.
    assert_eq!(
        inset(&jonas.state()).map(|inset| inset.corner),
        Some(Corner::TopLeft)
    );

    // ----- The camera ends: its picture leaves, the screen stays -----
    mila.dispatch(Command::ChooseShare(StreamSource::Camera));
    let state = jonas
        .until("the screen without a camera", |state| {
            state.stream_view.is_some() && inset(state).is_none()
        })
        .await;
    assert_eq!(
        state.stream_view.map(|view| (view.owner, view.source)),
        Some((mila_id, StreamSource::Screen))
    );
    watching(jonas, &[VideoKind::Screen]).await;
    drawing(jonas, &[pair[0]]).await;
    decoding(jonas, &[VideoKind::Screen]).await;

    // ----- It comes on again: so does its picture, in its corner -----
    start_camera(mila).await;
    jonas
        .until("the camera on the screen again", |state| {
            inset(state)
                == Some(CameraInset {
                    hidden: false,
                    corner: Corner::TopLeft,
                })
        })
        .await;
    decoding(jonas, &both).await;
    drawing(jonas, &pair).await;

    jonas.settled().await;
    mila.settled().await;
    assert_eq!(failures(&jonas.state()), [""; 0]);
    assert_eq!(failures(&mila.state()), [""; 0]);
    stage.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_users_own_screen_shows_their_own_camera_without_watching_anything() {
    let _alone = ALONE.lock().await;
    let stage = Stage::start(74).await;
    let (mila, jonas) = (&stage.mila, &stage.jonas);
    let mila_id = screen_and_camera(&stage).await;

    mila.dispatch(Command::WatchStream(mila_id, StreamSource::Screen));
    let state = mila
        .until("her own screen with her own camera on it", |state| {
            inset(state).is_some()
        })
        .await;
    assert_eq!(
        state
            .stream_view
            .as_ref()
            .map(|view| (view.owner, view.source)),
        Some((mila_id, StreamSource::Screen))
    );
    // Both pictures are what was captured: nothing is watched for them,
    // nothing is decoded, and the party forwards nothing.
    drawing(
        mila,
        &[
            (mila_id, StreamSource::Screen),
            (mila_id, StreamSource::Camera),
        ],
    )
    .await;
    let camera = surface(&mila.model, mila_id, StreamSource::Camera).await;
    assert_eq!((camera.image.width(), camera.image.height()), CAMERA);
    assert_moving(&numbers(&camera, 4).await, "her own camera");
    drop(camera);
    assert!(decoded(mila).is_empty());
    assert!(decoded(jonas).is_empty());
    assert_eq!(stage.server.server.probe().video_forwarded, 0);
    viewers(mila, mila_id, 0, 0).await;

    // Put away, its preview is not copied either.
    mila.dispatch(Command::SetStreamCameraShown(false));
    drawing(mila, &[(mila_id, StreamSource::Screen)]).await;

    assert_eq!(failures(&mila.state()), [""; 0]);
    stage.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_popped_out_stream_is_watched_once_whatever_the_main_window_shows() {
    let _alone = ALONE.lock().await;
    let stage = Stage::start(80).await;
    let (mila, jonas) = (&stage.mila, &stage.jonas);
    let mila_id = screen_and_camera(&stage).await;
    let screen = (mila_id, StreamSource::Screen);
    let pair = [screen, (mila_id, StreamSource::Camera)];
    let both = [VideoKind::Screen, VideoKind::Camera];

    jonas.dispatch(Command::WatchStream(mila_id, StreamSource::Screen));
    decoding(jonas, &both).await;
    drawing(jonas, &pair).await;
    assert!(!jonas.model.stream_popped_out());

    // ----- Popped out: the screen alone, watched once -----
    jonas.dispatch(Command::PopOutStream);
    assert!(jonas.model.stream_popped_out());
    let state = jonas.state();
    let view = state
        .stream_view
        .as_ref()
        .expect("still the stream on show");
    assert_eq!((view.owner, view.source), screen);
    assert!(view.popped_out && !view.fullscreen);
    // The window of the stream shows the screen without the camera, so
    // the camera is given back: the rule of the camera holds there too.
    watching(jonas, &[VideoKind::Screen]).await;
    drawing(jonas, &[screen]).await;
    // One viewer of the screen, not two: the stream is watched once.
    viewers(mila, mila_id, 1, 0).await;
    decoding(jonas, &[VideoKind::Screen]).await;
    let picture = surface(&jonas.model, mila_id, StreamSource::Screen).await;
    assert_moving(&numbers(&picture, 4).await, "the stream in its window");
    drop(picture);

    // ----- The main window goes elsewhere: the stream goes on -----
    let channel = jonas.state().text_channels[0].id;
    jonas.dispatch(Command::SelectChannel(channel));
    assert_eq!(
        jonas.state().center,
        parties_ui::model::CenterView::Chat,
        "the main window reads a text channel"
    );
    decoding(jonas, &[VideoKind::Screen]).await;
    assert_moving(
        &numbers_on_show(&jonas.model, mila_id, StreamSource::Screen, 4).await,
        "the stream, with a text channel in the main window",
    );
    // The main window in the tray, or minimised.
    jonas.core.set_shown(false);
    decoding(jonas, &[VideoKind::Screen]).await;
    assert_moving(
        &numbers_on_show(&jonas.model, mila_id, StreamSource::Screen, 4).await,
        "the stream, with the main window in the tray",
    );
    assert!(jonas.model.stream_popped_out());
    viewers(mila, mila_id, 1, 0).await;
    jonas.core.set_shown(true);

    // ----- Put back while the main window reads a text channel: there is
    // nobody to see it, and it is not decoded -----
    jonas.dispatch(Command::ReturnStream);
    assert!(!jonas.model.stream_popped_out());
    watching(jonas, &[]).await;
    drawing(jonas, &[]).await;
    viewers(mila, mila_id, 0, 0).await;
    assert!(jonas.state().stream_view.is_some(), "still on show");
    // The room again: the pair, as before it was popped out.
    jonas.dispatch(Command::ShowRoom);
    decoding(jonas, &both).await;
    drawing(jonas, &pair).await;
    viewers(mila, mila_id, 1, 1).await;

    // ----- The stream ends while it is in its window -----
    jonas.dispatch(Command::PopOutStream);
    watching(jonas, &[VideoKind::Screen]).await;
    mila.dispatch(Command::ChooseShare(StreamSource::Screen));
    let state = jonas
        .until("no stream on show any more", |state| {
            state.stream_view.is_none()
        })
        .await;
    // Its window has nothing to show and closes; nothing is watched in
    // its place, the camera of its owner least of all.
    assert!(!jonas.model.stream_popped_out());
    assert!(stream_of(&state, mila_id, StreamSource::Camera).is_some());
    watching(jonas, &[]).await;
    drawing(jonas, &[]).await;
    tokio::time::sleep(QUIET).await;
    assert!(decoded(jonas).is_empty());

    jonas.settled().await;
    mila.settled().await;
    assert_eq!(failures(&jonas.state()), [""; 0]);
    assert_eq!(failures(&mila.state()), [""; 0]);
    stage.stop().await;
}
