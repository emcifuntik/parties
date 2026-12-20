//! The small pictures of the share dialog, behind the window: they
//! arrive while the dialog is open, are taken anew about once a second,
//! follow the tab on show and the windows that open and close, and are
//! let go when the dialog closes.
//!
//! Nothing here reads a screen or asks a window: the client runs on a
//! desk of the test, two screens and a few windows with a picture of one
//! colour each, which counts what it is asked. The window is the view
//! model without a window, and the server is the real one in process.

#![cfg(feature = "live")]

mod live_support;

use core::time::Duration;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use live_support::real::RealServer;
use live_support::video::{claim, client_on};
use live_support::{Live, POLL, soon};
use parties_core::video::{OpenedSource, ScreenTarget, SourceError, VideoSources, WindowTarget};
use parties_core::{
    ShareSource as EngineSource, ShareTargets, Thumbnail, ThumbnailError, VideoHost,
};
use parties_encdec::{Codec, CodecSet};
use parties_ui::Command;
use parties_ui::model::{ShareKind, ShellState, StreamSource};
use parties_ui::view_model::ShareThumbnail;
use parties_video::Codecs;

/// The windows of the desk: one that draws, one that is minimised, one
/// that keeps its content out of captures, and one that opens later.
const NOTES: u64 = 20;
const MAIL: u64 = 21;
const FILM: u64 = 22;
const LATE: u64 = 23;

/// Two screens and some windows. The first screen shows another picture
/// every time it is asked; the second always the same one. It counts
/// what it is asked.
#[derive(Clone)]
struct Desk {
    asked: Arc<AtomicU32>,
    /// The windows that are open, front to back.
    open: Arc<Mutex<Vec<u64>>>,
    /// Mail was restored: it draws again.
    mail_restored: Arc<AtomicBool>,
}

impl Desk {
    fn new() -> Self {
        Self {
            asked: Arc::new(AtomicU32::new(0)),
            open: Arc::new(Mutex::new(vec![NOTES, MAIL, FILM])),
            mail_restored: Arc::new(AtomicBool::new(false)),
        }
    }

    fn open(&self) -> Vec<u64> {
        self.open.lock().expect("the desk").clone()
    }

    fn picture(width: u32, height: u32, colour: [u8; 4]) -> Result<Thumbnail, ThumbnailError> {
        Thumbnail::new(width, height, colour.repeat((width * height) as usize))
            .ok_or(ThumbnailError::Unavailable("a picture of the test"))
    }
}

impl VideoSources for Desk {
    fn targets(&self) -> ShareTargets {
        let screen = |id: u64, width, height| ScreenTarget {
            id,
            name: format!("Screen {id}"),
            width,
            height,
            primary: id == 1,
        };
        ShareTargets {
            screens: vec![screen(1, 3840, 2160), screen(2, 1080, 1920)],
            windows: self
                .open()
                .into_iter()
                .map(|id| WindowTarget {
                    id,
                    title: format!("Window {id}"),
                    process_name: Some(format!("app{id}.exe")),
                    process_id: 400 + id as u32,
                })
                .collect(),
            ..ShareTargets::default()
        }
    }

    fn open(&self, _source: &EngineSource) -> Result<OpenedSource, SourceError> {
        Err(SourceError::Unavailable("nothing is shared in this test"))
    }

    fn thumbnail(&self, source: &EngineSource) -> Result<Thumbnail, ThumbnailError> {
        let round = self.asked.fetch_add(1, Ordering::SeqCst);
        match source {
            EngineSource::Screen { id: 1 } => Self::picture(432, 243, [1, 0, round as u8, 255]),
            EngineSource::Screen { id: 2 } => Self::picture(137, 244, [2, 0, 0, 255]),
            EngineSource::Window { id, .. } if !self.open().contains(id) => {
                Err(ThumbnailError::Gone)
            }
            EngineSource::Window { id: MAIL, .. } => {
                if self.mail_restored.load(Ordering::SeqCst) {
                    Self::picture(300, 200, [MAIL as u8, 9, 9, 255])
                } else {
                    Err(ThumbnailError::Minimised)
                }
            }
            EngineSource::Window { id: FILM, .. } => Err(ThumbnailError::Blank),
            EngineSource::Window { id, .. } => Self::picture(300, 200, [*id as u8, 0, 0, 255]),
            _ => Err(ThumbnailError::Unavailable("not on this desk")),
        }
    }

    fn icon(&self, source: &EngineSource) -> Option<Thumbnail> {
        match source {
            EngineSource::Window { id, .. } => {
                Self::picture(48, 48, [*id as u8, 200, 200, 128]).ok()
            }
            _ => None,
        }
    }

    fn thumbnail_backend(&self) -> &'static str {
        "a desk of the test"
    }
}

/// A client on the desk, in the voice room of a server it owns.
async fn in_a_room(seed: u8) -> (RealServer, Live, Desk) {
    let desk = Desk::new();
    let host = VideoHost::new(
        Codecs::software(),
        CodecSet::of(Codec::Av1).with(Codec::H264),
        desk.clone(),
    );
    let live = client_on(seed.wrapping_add(1), "Mila", host).await;
    let server = RealServer::start(seed);
    claim(&live, &server).await;
    let room = live
        .until("a voice room", |state| !state.voice_rooms.is_empty())
        .await
        .voice_rooms[0]
        .id;
    live.dispatch(Command::JoinRoom(room));
    live.until("the room", |state| state.me.room.is_some())
        .await;
    (server, live, desk)
}

/// The number the dialog knows a source by, by its title.
fn id_of(state: &ShellState, title: &str) -> u32 {
    state
        .share
        .as_ref()
        .expect("the dialog is open")
        .sources
        .iter()
        .find(|source| source.title == title)
        .unwrap_or_else(|| panic!("the dialog lists {title}"))
        .id
}

/// Waits until the small pictures the window has are as `wanted` says.
async fn thumbnails(
    live: &Live,
    what: &str,
    wanted: impl Fn(&[ShareThumbnail]) -> bool,
) -> Vec<ShareThumbnail> {
    let deadline = tokio::time::Instant::now() + live_support::STEP;
    loop {
        let now = live.model.share_thumbnails();
        if wanted(&now) {
            return now;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the window never had: {what}; it has {now:?}"
        );
        tokio::time::sleep(POLL).await;
    }
}

fn of(thumbnails: &[ShareThumbnail], id: u32) -> Option<&ShareThumbnail> {
    thumbnails.iter().find(|thumbnail| thumbnail.id == id)
}

/// The first pixel of a small picture.
fn first_pixel(thumbnail: &ShareThumbnail) -> Option<[u8; 4]> {
    let picture = thumbnail.picture.as_ref()?;
    picture.data().get(..4)?.try_into().ok()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_pictures_arrive_are_taken_anew_and_leave_with_the_dialog() {
    let (server, live, desk) = in_a_room(231).await;
    // Nothing is pictured before the dialog is asked for.
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(desk.asked.load(Ordering::SeqCst), 0);
    assert!(live.model.share_thumbnails().is_empty());
    assert_eq!(live.core.thumbnail_counters().rounds, 0);

    // ----- The dialog opens on its screens: both have a picture -----
    live.dispatch(Command::ChooseShare(StreamSource::Screen));
    let state = live
        .until("the screens of the desk", |state| {
            state
                .share
                .as_ref()
                .is_some_and(|dialog| dialog.tab == ShareKind::Screen && dialog.listed().len() == 2)
        })
        .await;
    let (one, two) = (id_of(&state, "Screen 1"), id_of(&state, "Screen 2"));
    let first = thumbnails(&live, "a picture of both screens", |now| {
        [one, two]
            .iter()
            .all(|id| of(now, *id).is_some_and(|thumbnail| thumbnail.picture.is_some()))
    })
    .await;
    assert_eq!(
        first.len(),
        2,
        "the screens, and not the windows: {first:?}"
    );
    let picture = |thumbnails: &[ShareThumbnail], id| {
        of(thumbnails, id)
            .and_then(|thumbnail| thumbnail.picture.clone())
            .expect("a picture")
    };
    assert_eq!(
        (picture(&first, one).width(), picture(&first, one).height()),
        (432, 243)
    );
    assert_eq!(
        (picture(&first, two).width(), picture(&first, two).height()),
        (137, 244),
        "a screen on its side keeps its shape"
    );
    assert_eq!(
        first_pixel(of(&first, two).expect("it")),
        Some([2, 0, 0, 255])
    );
    assert!(of(&first, one).is_some_and(|thumbnail| thumbnail.icon.is_none()));

    // ----- About a second later the first screen shows what it shows now;
    // the second, where nothing moved, keeps the picture it has -----
    let shown = picture(&first, one).id();
    let still = picture(&first, two).id();
    let started = tokio::time::Instant::now();
    let second = thumbnails(&live, "a newer picture of the first screen", |now| {
        of(now, one)
            .and_then(|thumbnail| thumbnail.picture.as_ref())
            .is_some_and(|picture| picture.id() != shown)
    })
    .await;
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "the pictures are taken anew about once a second"
    );
    assert_ne!(
        first_pixel(of(&first, one).expect("it")),
        first_pixel(of(&second, one).expect("it"))
    );
    assert_eq!(
        picture(&second, two).id(),
        still,
        "a picture that did not change is not given to the window again"
    );
    assert!(live.core.thumbnail_counters().rounds >= 2);

    // ----- The dialog closes: every picture is let go, and none is taken -----
    live.dispatch(Command::CancelShare);
    live.until("no dialog", |state| state.share.is_none()).await;
    thumbnails(&live, "no pictures", <[ShareThumbnail]>::is_empty).await;
    // A picture that was being taken when the dialog closed may still end.
    tokio::time::sleep(Duration::from_millis(100)).await;
    let asked = desk.asked.load(Ordering::SeqCst);
    let counters = live.core.thumbnail_counters();
    tokio::time::sleep(Duration::from_millis(2500)).await;
    assert_eq!(
        desk.asked.load(Ordering::SeqCst),
        asked,
        "nothing is pictured while the dialog is closed"
    );
    assert_eq!(live.core.thumbnail_counters(), counters);
    assert!(live.model.share_thumbnails().is_empty());

    // ----- And it opens again with pictures -----
    live.dispatch(Command::ChooseShare(StreamSource::Screen));
    thumbnails(&live, "pictures again", |now| {
        now.len() == 2 && now.iter().all(|thumbnail| thumbnail.picture.is_some())
    })
    .await;
    live.dispatch(Command::CancelShare);
    thumbnails(&live, "no pictures", <[ShareThumbnail]>::is_empty).await;

    live.core.stop().await;
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_windows_have_pictures_and_icons_and_follow_the_desk() {
    let (server, live, desk) = in_a_room(233).await;
    live.dispatch(Command::ChooseShare(StreamSource::Screen));
    live.until("what can be shared", |state| {
        state
            .share
            .as_ref()
            .is_some_and(|dialog| dialog.chosen().is_some())
    })
    .await;

    // ----- The tab of the windows: the pictures are of the windows now -----
    live.dispatch(Command::SetShareKind(ShareKind::Window));
    let state = live
        .until("the windows of the desk", |state| {
            state
                .share
                .as_ref()
                .is_some_and(|dialog| dialog.tab == ShareKind::Window && dialog.listed().len() == 3)
        })
        .await;
    let (notes, mail, film) = (
        id_of(&state, "app20"),
        id_of(&state, "app21"),
        id_of(&state, "app22"),
    );
    let now = thumbnails(&live, "the windows with their icons", |now| {
        now.len() == 3
            && now.iter().all(|thumbnail| thumbnail.icon.is_some())
            && of(now, notes).is_some_and(|thumbnail| thumbnail.picture.is_some())
    })
    .await;
    assert_eq!(
        first_pixel(of(&now, notes).expect("it")),
        Some([NOTES as u8, 0, 0, 255])
    );
    let icon = of(&now, notes)
        .and_then(|thumbnail| thumbnail.icon.clone())
        .expect("an icon");
    assert_eq!((icon.width(), icon.height()), (48, 48));
    assert_eq!(
        icon.data().get(..4),
        Some(&[NOTES as u8, 200, 200, 128][..])
    );
    // A minimised window, and one that keeps its content out of
    // captures, have no picture: their tiles show the icon.
    assert!(of(&now, mail).is_some_and(|thumbnail| thumbnail.picture.is_none()));
    assert!(of(&now, film).is_some_and(|thumbnail| thumbnail.picture.is_none()));

    // ----- The minimised window is restored: it has a picture; minimised
    // again it keeps the one it had -----
    desk.mail_restored.store(true, Ordering::SeqCst);
    let now = thumbnails(&live, "a picture of the restored window", |now| {
        of(now, mail).is_some_and(|thumbnail| thumbnail.picture.is_some())
    })
    .await;
    let had = of(&now, mail)
        .and_then(|thumbnail| thumbnail.picture.clone())
        .expect("a picture")
        .id();
    desk.mail_restored.store(false, Ordering::SeqCst);
    let rounds = live.core.thumbnail_counters().rounds;
    soon(async {
        while live.core.thumbnail_counters().rounds < rounds + 2 {
            tokio::time::sleep(POLL).await;
        }
    })
    .await;
    assert_eq!(
        of(&live.model.share_thumbnails(), mail)
            .and_then(|thumbnail| thumbnail.picture.as_ref())
            .map(lurq::images::ImageData::id),
        Some(had),
        "a minimised window shows what it showed last"
    );

    // ----- A window is closed: its tile leaves, without the user asking -----
    desk.open
        .lock()
        .expect("the desk")
        .retain(|id| *id != NOTES);
    live.until("the dialog without the closed window", |state| {
        state.share.as_ref().is_some_and(|dialog| {
            dialog.listed().len() == 2 && dialog.sources.iter().all(|source| source.id != notes)
        })
    })
    .await;
    thumbnails(&live, "no picture of the closed window", |now| {
        now.len() == 2 && of(now, notes).is_none()
    })
    .await;

    // ----- A window is opened: it is listed within a few seconds, with
    // its picture; the others keep their numbers -----
    desk.open.lock().expect("the desk").insert(0, LATE);
    let state = live
        .until("the dialog with the new window", |state| {
            state
                .share
                .as_ref()
                .is_some_and(|dialog| dialog.listed().len() == 3)
        })
        .await;
    let late = id_of(&state, "app23");
    assert_eq!(id_of(&state, "app21"), mail);
    assert_eq!(id_of(&state, "app22"), film);
    let now = thumbnails(&live, "a picture of the new window", |now| {
        of(now, late).is_some_and(|thumbnail| thumbnail.picture.is_some())
    })
    .await;
    assert_eq!(
        first_pixel(of(&now, late).expect("it")),
        Some([LATE as u8, 0, 0, 255])
    );
    assert!(live.core.thumbnail_counters().listings >= 1);

    // ----- The share starts (here it is refused: the desk opens nothing);
    // either way the dialog is gone, and its pictures with it -----
    live.dispatch(Command::CancelShare);
    thumbnails(&live, "no pictures", <[ShareThumbnail]>::is_empty).await;
    live.core.stop().await;
    server.shutdown().await;
}
