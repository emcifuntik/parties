//! The small pictures of a share picker: `VideoControl::thumbnails`.
//!
//! No screen is read and no window is asked here: the pictures come from
//! the test patterns of the default host, and from a host of the test
//! with a scripted list of screens and windows, each with a picture of
//! its own colour. What reads the real screen is in `parties-video`,
//! `#[ignore]`d.

mod support;

use core::time::Duration;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use parties_core::video::{ScreenTarget, WindowTarget};
use parties_core::{ShareSource, ShareTargets, Thumbnail, ThumbnailError, VideoHost, VideoSources};
use parties_encdec::CodecSet;
use parties_video::{Codecs, SourceError};
use support::{Client, soon};

/// The id of the window that is minimised, of the one that keeps its
/// content out of captures, and of one that was closed.
const MINIMISED: u64 = 21;
const PROTECTED: u64 = 22;
const CLOSED: u64 = 23;

/// Two screens and four windows, each with a picture of one colour, and
/// an icon for every window. It counts what it is asked, and how many
/// pictures it was asked for at the same time.
#[derive(Clone, Default)]
struct Desk {
    pictures: Arc<AtomicU32>,
    in_flight: Arc<AtomicU32>,
    most_in_flight: Arc<AtomicU32>,
}

impl Desk {
    fn colour(id: u64, round: u32) -> [u8; 4] {
        [id as u8, (id * 7) as u8, round as u8, 255]
    }
}

impl VideoSources for Desk {
    fn targets(&self) -> ShareTargets {
        let window = |id: u64, title: &str| WindowTarget {
            id,
            title: title.to_owned(),
            process_name: Some("app.exe".to_owned()),
            process_id: 400 + id as u32,
        };
        ShareTargets {
            screens: vec![
                ScreenTarget {
                    id: 1,
                    name: "Screen 1".to_owned(),
                    width: 3840,
                    height: 2160,
                    primary: true,
                },
                ScreenTarget {
                    id: 2,
                    name: "Screen 2".to_owned(),
                    width: 1080,
                    height: 1920,
                    primary: false,
                },
            ],
            windows: vec![
                window(20, "Notes"),
                window(MINIMISED, "Mail"),
                window(PROTECTED, "A film"),
                window(CLOSED, "Gone"),
            ],
            ..ShareTargets::default()
        }
    }

    fn open(
        &self,
        _source: &ShareSource,
    ) -> Result<parties_core::video::OpenedSource, SourceError> {
        Err(SourceError::Unavailable("nothing is shared in this test"))
    }

    fn thumbnail(&self, source: &ShareSource) -> Result<Thumbnail, ThumbnailError> {
        let now = self.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
        self.most_in_flight.fetch_max(now, Ordering::SeqCst);
        // Long enough for a second picture to start beside this one, if
        // nothing kept it from that.
        std::thread::sleep(Duration::from_millis(5));
        let round = self.pictures.fetch_add(1, Ordering::SeqCst);
        self.in_flight.fetch_sub(1, Ordering::SeqCst);
        let (id, width, height) = match source {
            ShareSource::Screen { id: 1 } => (1, 432, 243),
            ShareSource::Screen { id: 2 } => (2, 137, 244),
            ShareSource::Window { id: 20, .. } => (20, 300, 200),
            ShareSource::Window { id: MINIMISED, .. } => return Err(ThumbnailError::Minimised),
            ShareSource::Window { id: PROTECTED, .. } => return Err(ThumbnailError::Blank),
            _ => return Err(ThumbnailError::Gone),
        };
        let pixels = Self::colour(id, round).repeat(width as usize * height as usize);
        Thumbnail::new(width, height, pixels).ok_or(ThumbnailError::Gone)
    }

    fn icon(&self, source: &ShareSource) -> Option<Thumbnail> {
        match source {
            ShareSource::Window { id, .. } if *id != CLOSED => {
                Thumbnail::new(48, 48, Self::colour(*id, 0).repeat(48 * 48))
            }
            _ => None,
        }
    }

    fn thumbnail_backend(&self) -> &'static str {
        "a desk of the test"
    }
}

fn desk_client(seed: u8) -> (Client, Desk) {
    let desk = Desk::default();
    let host = VideoHost::new(
        Codecs::software(),
        CodecSet::of(parties_encdec::Codec::H264),
        desk.clone(),
    );
    (Client::with_video(seed, host), desk)
}

fn window(id: u64) -> ShareSource {
    ShareSource::Window {
        id,
        process_id: 400 + id as u32,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn every_listed_target_has_a_picture_or_says_why_not() {
    let (client, desk) = desk_client(61);
    let video = client.engine.video();
    let targets = soon(video.targets()).await;
    let thumbnails = video.thumbnails();

    for screen in &targets.screens {
        let picture = soon(thumbnails.picture(&ShareSource::Screen { id: screen.id }))
            .await
            .expect("a screen has a picture");
        assert!(picture.width() <= 432 && picture.height() <= 244);
        assert_eq!(
            picture.pixel(0, 0).map(|pixel| pixel[0]),
            Some(screen.id as u8)
        );
    }
    let notes = soon(thumbnails.picture(&window(20)))
        .await
        .expect("a window");
    assert_eq!((notes.width(), notes.height()), (300, 200));
    assert_eq!(
        soon(thumbnails.picture(&window(MINIMISED))).await,
        Err(ThumbnailError::Minimised)
    );
    assert_eq!(
        soon(thumbnails.picture(&window(PROTECTED))).await,
        Err(ThumbnailError::Blank)
    );
    assert_eq!(
        soon(thumbnails.picture(&window(CLOSED))).await,
        Err(ThumbnailError::Gone)
    );
    assert_eq!((thumbnails.taken(), thumbnails.missed()), (3, 3));
    // The host was asked once for each, and no more.
    assert_eq!(desk.pictures.load(Ordering::SeqCst), 6);

    // The windows have icons, with the minimised one: that is what its
    // tile shows. A screen has none.
    assert!(soon(thumbnails.icon(&window(MINIMISED))).await.is_some());
    assert!(soon(thumbnails.icon(&window(CLOSED))).await.is_none());
    assert!(
        soon(thumbnails.icon(&ShareSource::Screen { id: 1 }))
            .await
            .is_none()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_picture_asked_for_again_is_taken_again() {
    let (client, desk) = desk_client(62);
    let thumbnails = client.engine.video().thumbnails();
    let screen = ShareSource::Screen { id: 1 };
    let first = soon(thumbnails.picture(&screen)).await.expect("a picture");
    let second = soon(thumbnails.picture(&screen)).await.expect("a picture");
    assert_ne!(first, second, "the second is of the screen as it is now");
    assert_eq!(desk.pictures.load(Ordering::SeqCst), 2);
    // Nothing is taken by itself: a picker that asks no more gets no
    // more, and one that let go of its pictures takes none.
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(desk.pictures.load(Ordering::SeqCst), 2);
    drop(thumbnails);
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(desk.pictures.load(Ordering::SeqCst), 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pictures_are_taken_one_at_a_time_also_for_two_pickers() {
    let (client, desk) = desk_client(63);
    let video = client.engine.video();
    let (one, two) = (Arc::new(video.thumbnails()), Arc::new(video.thumbnails()));
    let mut asked = Vec::new();
    for round in 0..12_u64 {
        let thumbnails = Arc::clone(if round % 2 == 0 { &one } else { &two });
        asked.push(tokio::spawn(async move {
            thumbnails
                .picture(&ShareSource::Screen { id: 1 + round % 2 })
                .await
        }));
    }
    for picture in asked {
        soon(picture)
            .await
            .expect("the task ends")
            .expect("a picture");
    }
    assert_eq!(desk.pictures.load(Ordering::SeqCst), 12);
    assert_eq!(
        desk.most_in_flight.load(Ordering::SeqCst),
        1,
        "never two pictures at the same time"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_caller_that_stops_waiting_does_not_let_two_pictures_run() {
    let (client, desk) = desk_client(64);
    let thumbnails = Arc::new(client.engine.video().thumbnails());
    let screen = ShareSource::Screen { id: 1 };
    for _ in 0..6 {
        // Given up at once: the picture that was started still ends
        // before the next starts.
        let _ = tokio::time::timeout(Duration::from_millis(1), thumbnails.picture(&screen)).await;
    }
    soon(thumbnails.picture(&screen)).await.expect("a picture");
    assert_eq!(desk.most_in_flight.load(Ordering::SeqCst), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_test_patterns_of_a_client_without_devices_have_moving_pictures() {
    let client = Client::with_video(65, VideoHost::synthetic());
    let video = client.engine.video();
    let targets = soon(video.targets()).await;
    assert_eq!(targets.synthetic.len(), 2);
    let thumbnails = video.thumbnails();
    for target in &targets.synthetic {
        let source = ShareSource::Synthetic(target.pattern);
        let first = soon(thumbnails.picture(&source)).await.expect("a picture");
        // 16:9, both of them: the width of the box, and its height less
        // a pixel.
        assert_eq!((first.width(), first.height()), (432, 243));
        assert!(first.rgba().chunks_exact(4).all(|pixel| pixel[3] == 255));
        // The pattern moves: a picture a little later is another one.
        let mut moved = false;
        for _ in 0..40 {
            tokio::time::sleep(Duration::from_millis(50)).await;
            let next = soon(thumbnails.picture(&source)).await.expect("a picture");
            if next != first {
                moved = true;
                break;
            }
        }
        assert!(moved, "{}", target.name);
        assert!(soon(thumbnails.icon(&source)).await.is_none());
    }
    // It has no screens: one is not pictured.
    assert!(matches!(
        soon(thumbnails.picture(&ShareSource::Screen { id: 1 })).await,
        Err(ThumbnailError::Unavailable(_))
    ));
}
