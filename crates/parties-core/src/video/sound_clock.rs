//! The sound's clock of one watched stream: what joins the audio worker's
//! knowledge of what is heard to the receive pipeline that shows the
//! pictures (`docs/architecture/08-client-design.md` section 5.2, "Sound
//! and pictures on one clock").
//!
//! ```text
//! audio worker ─ writes ─▶ StreamClocks (parties-audio) ─▶ StreamSound (audio service: which session, which clock)
//!                                                              ▲
//! receive pipeline ─ asks for every frame ─▶ WatchSound ───────┘   (this module: which track)
//! ```
//!
//! A [`WatchSound`] belongs to one watched stream of one session. The
//! session's task tells it the track of the stream's sound when the
//! mirror lists one, and takes it away when the sound goes; the pipeline
//! asks it from its router thread. Nothing here waits: both ends touch
//! atomics.
//!
//! It has a reading only while this viewer hears the sound of the stream.
//! Everything that silences it does so somewhere else, and shows here as
//! no reading:
//!
//! | Why nothing is heard | Where it shows |
//! |---|---|
//! | The stream has no sound | No track is set |
//! | Another session has the voice; no device plays; the user left the room | The audio service routes no stream of this session |
//! | The user is deafened | The session drops the datagrams, and the worker renders no stream |
//! | The stream is muted | The session drops its datagrams: the source in the mix runs dry |
//! | The stream is turned down to nothing | The mix says it has no playhead |
//! | The sender does not stamp its sound | The mix has no playhead for it |

use core::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use parties_video::{SoundClock, SoundReading};

use crate::audio::service::StreamSound;
use crate::engine::SessionId;

/// [`WatchSound::track`] while the stream has no sound.
const NO_TRACK: u64 = u64::MAX;

/// Says which moment of one watched stream its sound plays. See the
/// [module documentation](self).
pub(crate) struct WatchSound {
    session: SessionId,
    sound: Arc<StreamSound>,
    /// The track of the stream's sound, or [`NO_TRACK`].
    track: AtomicU64,
}

impl core::fmt::Debug for WatchSound {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("WatchSound")
            .field("session", &self.session)
            .field("track", &self.track())
            .finish_non_exhaustive()
    }
}

impl WatchSound {
    /// The clock of a stream of `session` that has no sound yet.
    pub(crate) fn new(session: SessionId, sound: Arc<StreamSound>) -> Self {
        Self {
            session,
            sound,
            track: AtomicU64::new(NO_TRACK),
        }
    }

    /// The stream's sound is the track `track` from now on, or the stream
    /// has none.
    pub(crate) fn set_track(&self, track: Option<u32>) {
        self.track
            .store(track.map_or(NO_TRACK, u64::from), Ordering::Release);
    }

    /// The track of the stream's sound.
    pub(crate) fn track(&self) -> Option<u32> {
        u32::try_from(self.track.load(Ordering::Acquire)).ok()
    }
}

impl SoundClock for WatchSound {
    fn reading(&self) -> Option<SoundReading> {
        self.sound.reading(self.session, self.track()?)
    }
}
