//! What the sessions and the callers of the video service share: the host
//! of the engine, where the pictures of each stream are read, the camera
//! preview, and which encoders the machine has.
//!
//! The picture slots are plain data behind one lock that is held for a
//! lookup or an insertion and never across anything that waits. A session
//! task puts a slot in when a stream is watched or a share goes live, and
//! takes it out when that ends; a renderer looks a slot up and then reads
//! it without this lock.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use tokio::runtime::Handle;
use tokio::sync::watch;

use super::camera::CameraPreviews;
use super::host::EncoderSurvey;
use super::{VideoFrames, VideoHost};
use crate::engine::SessionId;

/// The video of an engine.
pub(crate) struct VideoService {
    host: Arc<VideoHost>,
    /// By session and track: at most the shares and the watched streams
    /// of every session.
    frames: Mutex<BTreeMap<(SessionId, u32), VideoFrames>>,
    /// The turn of the one small picture of a share target that is taken
    /// at a time (`video::thumbnail`).
    thumbnail_turn: Arc<tokio::sync::Mutex<()>>,
    /// The camera preview of a settings page: one at a time.
    pub(crate) cameras: Arc<CameraPreviews>,
    /// The encoders of this machine; `None` until they were looked for.
    encoders: watch::Sender<Option<Arc<EncoderSurvey>>>,
    /// The encoders are being looked for, or were: it happens once.
    surveyed: AtomicBool,
}

impl VideoService {
    pub(crate) fn new(host: VideoHost) -> Self {
        Self {
            host: Arc::new(host),
            frames: Mutex::new(BTreeMap::new()),
            thumbnail_turn: Arc::new(tokio::sync::Mutex::new(())),
            cameras: CameraPreviews::new(),
            encoders: watch::Sender::new(None),
            surveyed: AtomicBool::new(false),
        }
    }

    /// The turn of the one small picture that is taken at a time.
    pub(crate) fn thumbnail_turn(&self) -> Arc<tokio::sync::Mutex<()>> {
        Arc::clone(&self.thumbnail_turn)
    }

    /// The encoders of this machine, as they are known. The first call
    /// starts to look for them, on the blocking pool of `runtime`: making
    /// an encoder may load a driver.
    pub(crate) fn encoders(&self, runtime: &Handle) -> watch::Receiver<Option<Arc<EncoderSurvey>>> {
        if !self.surveyed.swap(true, Ordering::AcqRel) {
            let host = self.host();
            let found = self.encoders.clone();
            drop(runtime.spawn_blocking(move || {
                let survey = host.survey_encoders();
                tracing::info!(encoders = ?survey.encoders, "the video encoders of this machine");
                found.send_replace(Some(Arc::new(survey)));
            }));
        }
        self.encoders.subscribe()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, BTreeMap<(SessionId, u32), VideoFrames>> {
        // The lock guards plain data: a panic while it was held left it
        // whole.
        self.frames.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn host(&self) -> Arc<VideoHost> {
        Arc::clone(&self.host)
    }

    /// Where the pictures of a stream are read.
    pub(crate) fn frames(&self, session: SessionId, track: u32) -> Option<VideoFrames> {
        self.lock().get(&(session, track)).cloned()
    }

    /// The pictures of a stream are read here from now on.
    pub(crate) fn set_frames(&self, session: SessionId, track: u32, frames: VideoFrames) {
        self.lock().insert((session, track), frames);
    }

    /// The stream is over.
    pub(crate) fn clear_frames(&self, session: SessionId, track: u32) {
        self.lock().remove(&(session, track));
    }

    /// The session is over, and every stream of it.
    pub(crate) fn forget_session(&self, session: SessionId) {
        self.lock().retain(|(owner, _), _| *owner != session);
    }
}
