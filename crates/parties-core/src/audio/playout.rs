//! What a diagnostics view shows of the sound: the sources that are
//! played, what the devices lost, and whether noise is suppressed.

use parties_audio::denoise::SuppressionState;
use parties_audio::diagnostics::{DeviceDropouts, SourceDiagnostics};
use parties_audio::playback::MixKind;

use super::service::{AudioService, lock};
use crate::engine::SessionId;

/// One source of the playback chain as a diagnostics view shows it: a
/// member's voice, or the sound of a stream the user watches.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlayedSource {
    /// The track of the source.
    pub track_id: u32,
    /// The member it belongs to, in the session that has the microphone;
    /// `None` when the room no longer lists the track.
    pub user_id: Option<u64>,
    /// Whether it is the sound of a stream; a voice otherwise.
    pub stream: bool,
    /// What its jitter buffer did since the source was made: frames
    /// played, rebuilt and concealed, packets that came too late, and how
    /// deep the buffer is right now.
    pub stats: SourceDiagnostics,
}

/// What the jitter buffers of the playback chain did, as the audio worker
/// last copied it ([`AudioControl::playout`](super::AudioControl::playout)).
///
/// The worker copies it four times a second, and only while a diagnostics
/// view is on show
/// ([`DiagnosticsControl::set_on_show`](crate::DiagnosticsControl::set_on_show));
/// otherwise this is what it copied last, or empty.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Playout {
    /// The session whose room is played: the one that has the microphone.
    pub session: Option<SessionId>,
    /// The sources, voices first.
    pub sources: Vec<PlayedSource>,
    /// Sources beyond the 32 that have a row: they play all the same.
    pub unlisted: u32,
    /// How often the worker has copied the counters since the engine was
    /// made: it stands still while no diagnostics view is on show.
    pub copies: u64,
    /// What the devices lost since the engine was made: the speakers ran
    /// dry, or the microphone overran. Counted whether or not a
    /// diagnostics view is on show.
    pub dropouts: DeviceDropouts,
    /// What noise suppression did with the last 10 ms of the microphone:
    /// switched on it may still be starting, or be too much for the
    /// computer.
    pub suppression: SuppressionState,
}

impl Playout {
    /// The source of a track.
    #[must_use]
    pub fn source(&self, track_id: u32) -> Option<&PlayedSource> {
        self.sources
            .iter()
            .find(|source| source.track_id == track_id)
    }
}

impl AudioService {
    /// What the jitter buffers of the playback chain did, as the audio
    /// worker last copied it, with the member each track belongs to.
    pub(crate) fn playout(&self) -> Playout {
        let table = &self.inner.diagnostics;
        let route = lock(&self.inner.wanted).route.clone();
        let sources = table
            .sources()
            .into_iter()
            .map(|stats| {
                let users = route.as_ref().map(|route| match stats.kind {
                    MixKind::Voice => &route.tracks,
                    MixKind::Stream => &route.streams,
                    MixKind::Aux => &route.music,
                });
                PlayedSource {
                    track_id: stats.track.0,
                    user_id: users.and_then(|users| users.get(&stats.track.0).copied()),
                    stream: stats.kind == MixKind::Stream,
                    stats,
                }
            })
            .collect();
        Playout {
            session: route.as_ref().map(|route| route.session),
            sources,
            unlisted: table.unlisted(),
            copies: table.published(),
            dropouts: table.dropouts(),
            suppression: table.suppression(),
        }
    }
}
