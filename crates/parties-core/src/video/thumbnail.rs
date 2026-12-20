//! Small pictures of what can be shared, for a share picker:
//! [`VideoControl::thumbnails`](super::VideoControl::thumbnails).
//!
//! A picker lists the targets ([`VideoControl::targets`](super::VideoControl::targets))
//! and, while it is open, holds a [`Thumbnails`] and asks it for the
//! picture of each target about once a second. The pictures are taken by
//! the host ([`VideoSources::thumbnail`](super::VideoSources::thumbnail):
//! GDI on Windows, the test pattern itself on a client without devices),
//! on the blocking pool of the engine's runtime, **one at a time for the
//! whole engine**: a second picker, or a second call, waits. Nothing is
//! kept here: a picture belongs to whoever asked for it, and when the
//! picker lets go of its [`Thumbnails`] nothing of it is left.
//!
//! What is logged, so that a report of "the picker shows no picture" can
//! be read: one line at INFO when a picker starts to take pictures (the
//! host's way of taking them and the largest size), one for every target
//! the first time its picture is taken and whenever the outcome changes
//! (its kind, the size of the picture or why there is none, how long it
//! took), and one when the picker lets go (how many were taken, how many
//! were not, the time they took together). A picture that comes out as
//! the one before is not logged again.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

use tokio::runtime::Handle;

use parties_video::source::thumbnail::{THUMBNAIL_MAX_HEIGHT, THUMBNAIL_MAX_WIDTH};
pub use parties_video::source::thumbnail::{Thumbnail, ThumbnailError};

use super::{ShareSource, VideoHost};

/// The most targets whose last outcome is remembered for the log. A
/// picker lists at most 256 of each kind; when more than this were seen
/// the memory is emptied, and each is logged once more.
const MAX_REMEMBERED_OUTCOMES: usize = 1024;

/// What became of the picture of a target, as the log tells them apart.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Outcome {
    Picture { width: u32, height: u32 },
    Unavailable,
    Gone,
    Minimised,
    Blank,
    Unresponsive,
    Failed,
}

impl Outcome {
    fn of(result: &Result<Thumbnail, ThumbnailError>) -> Self {
        match result {
            Ok(picture) => Self::Picture {
                width: picture.width(),
                height: picture.height(),
            },
            Err(ThumbnailError::Gone) => Self::Gone,
            Err(ThumbnailError::Minimised) => Self::Minimised,
            Err(ThumbnailError::Blank) => Self::Blank,
            Err(ThumbnailError::Unresponsive) => Self::Unresponsive,
            Err(ThumbnailError::Platform { .. }) => Self::Failed,
            // `Unavailable`, and whatever is added to the errors later.
            Err(_) => Self::Unavailable,
        }
    }
}

/// What a target is, for the log.
const fn kind_of(source: &ShareSource) -> &'static str {
    match source {
        ShareSource::Screen { .. } => "screen",
        ShareSource::Window { .. } => "window",
        ShareSource::Camera { .. } => "camera",
        ShareSource::Synthetic(_) => "test pattern",
    }
}

/// The id of a target, for the log. A camera's id names a device of the
/// user and is left out.
const fn id_of(source: &ShareSource) -> u64 {
    match source {
        ShareSource::Screen { id } | ShareSource::Window { id, .. } => *id,
        ShareSource::Camera { .. } | ShareSource::Synthetic(_) => 0,
    }
}

/// The small pictures of a share picker, while it is open. See the
/// [module documentation](self).
pub struct Thumbnails {
    host: Arc<VideoHost>,
    runtime: Handle,
    /// One picture at a time, for the whole engine.
    turn: Arc<tokio::sync::Mutex<()>>,
    /// The last outcome of each target, so that the log says it once.
    seen: Mutex<HashMap<ShareSource, Outcome>>,
    taken: AtomicU64,
    missed: AtomicU64,
    spent_us: AtomicU64,
    opened: Instant,
}

impl core::fmt::Debug for Thumbnails {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Thumbnails")
            .field("taken", &self.taken())
            .field("missed", &self.missed())
            .finish_non_exhaustive()
    }
}

impl Thumbnails {
    pub(crate) fn new(
        host: Arc<VideoHost>,
        runtime: Handle,
        turn: Arc<tokio::sync::Mutex<()>>,
    ) -> Self {
        tracing::info!(
            backend = host.sources.thumbnail_backend(),
            max_width = THUMBNAIL_MAX_WIDTH,
            max_height = THUMBNAIL_MAX_HEIGHT,
            "a share picker takes small pictures of what can be shared"
        );
        Self {
            host,
            runtime,
            turn,
            seen: Mutex::new(HashMap::new()),
            taken: AtomicU64::new(0),
            missed: AtomicU64::new(0),
            spent_us: AtomicU64::new(0),
            opened: Instant::now(),
        }
    }

    /// A small picture of `source` as it is now, at most 432 x 244 with
    /// its aspect kept. It waits for its turn (one picture is taken at a
    /// time) and for the picture, which may take tens of milliseconds.
    ///
    /// # Errors
    ///
    /// Why there is no picture: the target is gone, minimised, kept out
    /// of captures, does not answer, or this host takes no pictures of
    /// its kind.
    pub async fn picture(&self, source: &ShareSource) -> Result<Thumbnail, ThumbnailError> {
        // The turn goes with the job: a caller that stops waiting does
        // not let a second picture start beside one that is being taken.
        let turn = Arc::clone(&self.turn).lock_owned().await;
        let host = Arc::clone(&self.host);
        let target = source.clone();
        let started = Instant::now();
        let result = self
            .runtime
            .spawn_blocking(move || {
                let _turn = turn;
                host.sources.thumbnail(&target)
            })
            .await
            .unwrap_or(Err(ThumbnailError::Unavailable(
                "the picture was not taken",
            )));
        let took = started.elapsed();
        self.spent_us.fetch_add(
            u64::try_from(took.as_micros()).unwrap_or(u64::MAX),
            Ordering::Relaxed,
        );
        if result.is_ok() {
            self.taken.fetch_add(1, Ordering::Relaxed);
        } else {
            self.missed.fetch_add(1, Ordering::Relaxed);
        }
        self.log(source, &result, took);
        result
    }

    /// The icon of the application `source` belongs to, with its
    /// transparency, when the host knows one: a window's, on Windows.
    pub async fn icon(&self, source: &ShareSource) -> Option<Thumbnail> {
        let turn = Arc::clone(&self.turn).lock_owned().await;
        let host = Arc::clone(&self.host);
        let target = source.clone();
        self.runtime
            .spawn_blocking(move || {
                let _turn = turn;
                host.sources.icon(&target)
            })
            .await
            .ok()
            .flatten()
    }

    /// How many pictures were taken.
    #[must_use]
    pub fn taken(&self) -> u64 {
        self.taken.load(Ordering::Relaxed)
    }

    /// How many times a target had no picture.
    #[must_use]
    pub fn missed(&self) -> u64 {
        self.missed.load(Ordering::Relaxed)
    }

    /// Says the outcome of a target once: the first time, and when it is
    /// another than before.
    fn log(
        &self,
        source: &ShareSource,
        result: &Result<Thumbnail, ThumbnailError>,
        took: core::time::Duration,
    ) {
        let outcome = Outcome::of(result);
        {
            let mut seen = self.seen.lock().unwrap_or_else(PoisonError::into_inner);
            if seen.get(source) == Some(&outcome) {
                return;
            }
            if seen.len() >= MAX_REMEMBERED_OUTCOMES {
                seen.clear();
            }
            seen.insert(source.clone(), outcome);
        }
        let (kind, id) = (kind_of(source), id_of(source));
        let took_ms = took.as_secs_f64() * 1000.0;
        match result {
            Ok(picture) => tracing::info!(
                kind,
                id,
                width = picture.width(),
                height = picture.height(),
                took_ms,
                "a small picture of a share target was taken"
            ),
            Err(error) => tracing::info!(
                kind,
                id,
                %error,
                took_ms,
                "a share target has no small picture"
            ),
        }
    }
}

impl Drop for Thumbnails {
    fn drop(&mut self) {
        tracing::info!(
            taken = self.taken(),
            missed = self.missed(),
            spent_ms = self.spent_us.load(Ordering::Relaxed) / 1000,
            open_ms = u64::try_from(self.opened.elapsed().as_millis()).unwrap_or(u64::MAX),
            "the share picker takes no more small pictures"
        );
    }
}
