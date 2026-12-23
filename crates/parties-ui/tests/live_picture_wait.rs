//! How the driver learns of a picture, behind the window and end to end: it
//! is woken by the picture itself, of whichever stream on show, and the slow
//! timer that runs next to that keeps the user's own previews alive through
//! a pause of their source and finds a stream whose slot is another one.
//!
//! Nothing here opens a window, a screen, a camera or a graphics card: the
//! clients share small test patterns and run on the software codecs. The
//! tests run in real time and in a debug build, next to each other: nothing
//! asserts how long a step took ([`live_support::STEP`]).

#![cfg(feature = "live")]

mod live_support;

use core::time::Duration;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use live_support::video::*;
use live_support::{Live, POLL, soon};
use parties_core::video::{OpenedSource, SourceError, VideoSources};
use parties_core::{ShareKind, ShareSource, ShareTargets, VideoFrames, VideoHost};
use parties_encdec::{Codec, CodecSet};
use parties_ui::Command;
use parties_ui::live::limits::SURFACE_CHECK;
use parties_ui::model::{SettingsPage, StreamSource, UserId, View};
use parties_video::{CapturedFrame, Codecs, FrameDetail, SourceKind, SourceRequest, VideoSource};

/// How long a source delivers nothing: longer than the engine keeps
/// pictures for a preview nobody reads
/// (`parties_core::video::PreviewSlot`), which is a second.
const PAUSE: Duration = Duration::from_secs(2);

/// Waits until `wanted` holds.
async fn eventually(wanted: impl Fn() -> bool) {
    soon(async {
        while !wanted() {
            tokio::time::sleep(POLL).await;
        }
    })
    .await;
}

/// Checks that a picture that comes into `slot` wakes the driver, which
/// `drawn` counts the pictures of. With `quiet`, while nothing comes into
/// that slot of another stream on show.
///
/// One second after the other is looked at, until the machine has had the
/// time for one: in it, the driver drew nearly every picture that came, and
/// far more than it could have found on its timer. A driver that finds this
/// stream only on the timer has no such second, however fast the machine is.
async fn wakes_the_driver(
    slot: &VideoFrames,
    drawn: impl Fn() -> u64,
    quiet: Option<&VideoFrames>,
) {
    let others = || quiet.map(VideoFrames::generation);
    soon(async {
        loop {
            let start = Instant::now();
            let before = (slot.generation(), drawn(), others());
            tokio::time::sleep(Duration::from_secs(1)).await;
            let drew = drawn() - before.1;
            let came = slot.generation() - before.0;
            let looks = start.elapsed().as_millis() / SURFACE_CHECK.as_millis() + 1;
            let nearly_all = drew * 4 >= came * 3;
            if nearly_all && u128::from(drew) >= looks * 2 && others() == before.2 {
                break;
            }
        }
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_picture_of_a_watched_stream_wakes_the_driver() {
    let stage = Stage::start(110).await;
    let (mila, jonas) = (&stage.mila, &stage.jonas);
    let mila_id = mila.state().me.user;
    share(mila, StreamSource::Screen).await;
    live_in_the_room(jonas, mila_id, StreamSource::Screen).await;
    jonas.dispatch(Command::WatchStream(mila_id, StreamSource::Screen));
    surface(&jonas.model, mila_id, StreamSource::Screen).await;
    let slot = watched_frames(jonas, ShareKind::Screen).await;
    wakes_the_driver(&slot, || jonas.model.pictures_drawn(), None).await;
    stage.stop().await;
}

/// Waits until the stream of `owner` is live in the room, in H.264.
async fn live_in_the_room(live: &Live, owner: UserId, source: StreamSource) {
    live.until("the stream, live", |state| {
        stream_of(state, owner, source).is_some_and(|stream| stream.quality.ends_with("H.264"))
    })
    .await;
}

/// Mila shares her screen and her camera from `patterns`, and Jonas watches
/// the screen, with the camera in its corner: two streams on show.
async fn two_on_show(seed: u8, patterns: &PausingPatterns) -> (Stage, UserId) {
    let mila = client_on(seed + 1, "Mila", patterns.host()).await;
    let jonas = client(seed + 2, "Jonas").await;
    let stage = Stage::with(seed, mila, jonas).await;
    let (mila, jonas) = (&stage.mila, &stage.jonas);
    let mila_id = mila.state().me.user;
    share(mila, StreamSource::Screen).await;
    start_camera(mila).await;
    for source in [StreamSource::Screen, StreamSource::Camera] {
        live_in_the_room(jonas, mila_id, source).await;
    }
    jonas.dispatch(Command::WatchStream(mila_id, StreamSource::Screen));
    for source in [StreamSource::Screen, StreamSource::Camera] {
        surface(&jonas.model, mila_id, source).await;
    }
    (stage, mila_id)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn each_of_two_streams_wakes_the_driver_while_the_other_is_quiet() {
    let patterns = PausingPatterns::default();
    let (stage, mila_id) = two_on_show(120, &patterns).await;
    let jonas = &stage.jonas;
    let screen = watched_frames(jonas, ShareKind::Screen).await;
    let camera = watched_frames(jonas, ShareKind::Camera).await;

    patterns.pause(ShareKind::Camera, true);
    let shown = surface(&jonas.model, mila_id, StreamSource::Screen).await;
    wakes_the_driver(&screen, || shown.image.version(), Some(&camera)).await;

    patterns.pause(ShareKind::Camera, false);
    patterns.pause(ShareKind::Screen, true);
    let shown = surface(&jonas.model, mila_id, StreamSource::Camera).await;
    wakes_the_driver(&camera, || shown.image.version(), Some(&screen)).await;
    stage.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_quiet_stream_whose_slot_goes_or_changes_is_noticed_while_another_delivers() {
    let patterns = PausingPatterns::default();
    let (stage, mila_id) = two_on_show(123, &patterns).await;
    let jonas = &stage.jonas;
    watched_frames(jonas, ShareKind::Camera).await;
    let (session, camera) = watched_track(jonas, ShareKind::Camera).expect("the camera is watched");
    let on_show = || {
        jonas
            .model
            .stream_surfaces()
            .into_iter()
            .find(|surface| surface.owner == mila_id && surface.source == StreamSource::Camera)
    };
    // The engine is told past the window, which goes on wanting the camera:
    // only asking the engine tells the driver.
    let pictures = async |on: bool| {
        soon(jonas.video.set_pictures(session, camera, on))
            .await
            .expect("the camera is watched");
    };

    // Another slot: the pictures go on, on a new surface.
    let before = on_show().expect("the camera is on show");
    pictures(false).await;
    pictures(true).await;
    eventually(|| on_show().is_some_and(|now| now != before)).await;
    let drawn = numbers_on_show(&jonas.model, mila_id, StreamSource::Camera, 4).await;
    assert_moving(&drawn, "the camera in its new slot");

    // None: the last picture leaves the window. And the screen has gone on
    // meanwhile, so it was not a rest of the driver that noticed.
    pictures(false).await;
    eventually(|| on_show().is_none()).await;
    let screen = watched_frames(jonas, ShareKind::Screen).await;
    let shown = surface(&jonas.model, mila_id, StreamSource::Screen).await;
    wakes_the_driver(&screen, || shown.image.version(), None).await;
    stage.stop().await;
}

/// The small test patterns, of which each delivers nothing while it is
/// paused, as a screen on which nothing changes.
#[derive(Clone, Default)]
struct PausingPatterns {
    screen_paused: Arc<AtomicBool>,
    camera_paused: Arc<AtomicBool>,
}

impl VideoSources for PausingPatterns {
    fn targets(&self) -> ShareTargets {
        SmallPatterns.targets()
    }

    fn open(&self, source: &ShareSource) -> Result<OpenedSource, SourceError> {
        let mut opened = SmallPatterns.open(source)?;
        opened.source = Box::new(PausingSource {
            pattern: opened.source,
            paused: Arc::clone(self.paused(source.kind())),
        });
        Ok(opened)
    }
}

struct PausingSource {
    pattern: Box<dyn VideoSource>,
    paused: Arc<AtomicBool>,
}

impl VideoSource for PausingSource {
    fn kind(&self) -> SourceKind {
        self.pattern.kind()
    }

    fn start(&mut self, request: &SourceRequest) -> Result<(), SourceError> {
        self.pattern.start(request)
    }

    fn next_frame(&mut self, timeout: Duration) -> Result<Option<CapturedFrame>, SourceError> {
        // The pattern goes on underneath, so that nothing has piled up when
        // the pause ends.
        let frame = self.pattern.next_frame(timeout)?;
        Ok(frame.filter(|_| !self.paused.load(Ordering::Acquire)))
    }

    fn set_rate(&mut self, fps: u32) {
        self.pattern.set_rate(fps);
    }

    fn last_frame_used(&mut self, used: bool) {
        self.pattern.last_frame_used(used);
    }

    fn last_frame_detail(&self) -> FrameDetail {
        self.pattern.last_frame_detail()
    }

    fn stop(&mut self) {
        self.pattern.stop();
    }
}

impl PausingPatterns {
    const fn paused(&self, kind: ShareKind) -> &Arc<AtomicBool> {
        match kind {
            ShareKind::Screen => &self.screen_paused,
            ShareKind::Camera => &self.camera_paused,
        }
    }

    fn pause(&self, kind: ShareKind, paused: bool) {
        self.paused(kind).store(paused, Ordering::Release);
    }

    fn host(&self) -> VideoHost {
        VideoHost::new(
            Codecs::software(),
            CodecSet::of(Codec::Av1).with(Codec::H264),
            self.clone(),
        )
    }

    /// Pauses the source of `kind`, the one `live` shows the user's own
    /// pictures of, for longer than the engine keeps pictures for nobody,
    /// and checks that they are drawn again once it goes on.
    async fn pictures_survive_a_pause(&self, live: &Live, kind: ShareKind) {
        let drawn = || live.core.picture_counters().copied;
        let before = drawn();
        eventually(|| drawn() >= before + 5).await;

        self.pause(kind, true);
        tokio::time::sleep(PAUSE).await;
        let paused = drawn();
        tokio::time::sleep(PAUSE).await;
        assert_eq!(drawn(), paused, "nothing was captured");

        self.pause(kind, false);
        eventually(|| drawn() >= paused + 5).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_users_own_share_shows_pictures_again_after_a_pause() {
    let patterns = PausingPatterns::default();
    let mila = client_on(115, "Mila", patterns.host()).await;
    let jonas = client(116, "Jonas").await;
    let stage = Stage::with(114, mila, jonas).await;
    let mila = &stage.mila;
    share(mila, StreamSource::Screen).await;
    surface(&mila.model, mila.state().me.user, StreamSource::Screen).await;
    patterns
        .pictures_survive_a_pause(mila, ShareKind::Screen)
        .await;
    stage.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_camera_preview_shows_pictures_again_after_a_pause() {
    let patterns = PausingPatterns::default();
    let live = client_on(118, "Mila", patterns.host()).await;
    live.dispatch(Command::ShowView(View::Settings));
    live.dispatch(Command::ShowSettingsPage(SettingsPage::VideoAndSharing));
    live.until("the camera of the patterns", |state| {
        state.video.camera == "Small pattern (camera)"
    })
    .await;
    live.dispatch(Command::SetCameraPreview(true));
    eventually(|| live.model.camera_preview_picture().is_some()).await;
    patterns
        .pictures_survive_a_pause(&live, ShareKind::Camera)
        .await;
    live.core.stop().await;
}
