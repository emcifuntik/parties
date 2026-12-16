//! What a diagnostics view shows besides the statistics the sessions
//! publish anyway: the connection of each session, what became of the
//! audio of each track, what the jitter buffers did, and the memory of the
//! process ([`Engine::diagnostics`](crate::Engine::diagnostics)).
//!
//! # Only while somebody looks
//!
//! The diagnostics of the voice ([`VoiceDiagnostics`](crate::VoiceDiagnostics))
//! and of the video ([`VideoDiagnostics`](crate::VideoDiagnostics)) are
//! sampled while a session is in a room or shares or watches something:
//! the window draws a share's note and a stream's fault from them. What is
//! here is for a diagnostics view alone, and nothing of it is done until a
//! host says that such a view is on show
//! ([`DiagnosticsControl::set_on_show`]):
//!
//! - each session reads the statistics of its connection once every
//!   [`DIAGNOSTICS_INTERVAL`](crate::limits::DIAGNOSTICS_INTERVAL) and
//!   publishes them with the counts of its audio tracks
//!   ([`SessionDiagnostics`]);
//! - the audio worker copies the counters of its jitter buffers four times
//!   a second ([`AudioControl::playout`](crate::AudioControl::playout)).
//!
//! Off, a session's task waits on one more channel that does not fire, and
//! the audio worker reads one flag a step. The counts themselves (a
//! packet received, lost or late per track) are kept all the time: three
//! additions a packet.

use std::net::SocketAddr;
use std::sync::Arc;

use parties_transport::ConnectionStats;

use crate::engine::Shared;

/// The connection of a session, as its transport measures it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LinkDiagnostics {
    /// The address of the server on this connection: its family says
    /// whether the session runs over IPv4 or IPv6.
    pub remote: SocketAddr,
    /// The transport's statistics: the round-trip times, the congestion
    /// window and the controller's estimate of the bandwidth, packets and
    /// bytes sent, received, lost and acknowledged, the datagram size of
    /// the path. Counts run from the start of the connection.
    pub stats: ConnectionStats,
    /// Voice datagrams believed to wait in the transport's send queue.
    pub datagrams_queued: u32,
    /// How many bytes the datagram send queue can take before it drops
    /// its oldest datagram.
    pub datagram_space: usize,
}

/// What became of the audio datagrams of one track of the user's room:
/// a member's microphone, or the sound of a stream the user watches.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TrackDiagnostics {
    /// The track.
    pub track_id: u32,
    /// The member it belongs to.
    pub user_id: u64,
    /// Whether it is the sound of a stream; a voice otherwise.
    pub stream: bool,
    /// Datagrams of the track that arrived within the rate cap, since the
    /// track was first routed.
    pub received: u64,
    /// Packets that did not arrive, by the gaps in the sequence numbers,
    /// less what came late.
    pub lost: u64,
    /// Packets that came after a newer one, or twice.
    pub late: u64,
}

/// The diagnostics of a session that are sampled only while a diagnostics
/// view is on show
/// ([`SessionReader::session_diagnostics`](crate::SessionReader::session_diagnostics)).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SessionDiagnostics {
    /// How often the session has sampled these since it began: it stands
    /// still while no diagnostics view is on show.
    pub samples: u64,
    /// The connection. `None` while the session is not connected.
    pub link: Option<LinkDiagnostics>,
    /// The audio tracks the session receives in its room, by track id: at
    /// most [`MAX_ROUTED_TRACKS`](crate::limits::MAX_ROUTED_TRACKS).
    pub tracks: Vec<TrackDiagnostics>,
}

impl SessionDiagnostics {
    /// The counts of one track.
    #[must_use]
    pub fn track(&self, track_id: u32) -> Option<&TrackDiagnostics> {
        self.tracks.iter().find(|track| track.track_id == track_id)
    }
}

/// The handle to the diagnostics of an engine: whether a diagnostics view
/// is on show. Cloning it is cheap. See the [module documentation](self).
#[derive(Clone)]
pub struct DiagnosticsControl {
    engine: Arc<Shared>,
}

impl core::fmt::Debug for DiagnosticsControl {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("DiagnosticsControl")
            .field("on_show", &self.on_show())
            .finish_non_exhaustive()
    }
}

impl DiagnosticsControl {
    pub(crate) const fn new(engine: Arc<Shared>) -> Self {
        Self { engine }
    }

    /// Says whether a diagnostics view is on show. While one is, every
    /// session samples its connection and its tracks
    /// ([`SessionDiagnostics`]) and the audio worker copies what its
    /// jitter buffers did; otherwise neither happens, and what was
    /// sampled last stays as it was.
    pub fn set_on_show(&self, on_show: bool) {
        self.engine.set_diagnostics_on_show(on_show);
    }

    /// Whether a diagnostics view is on show.
    #[must_use]
    pub fn on_show(&self) -> bool {
        self.engine.diagnostics_on_show()
    }

    /// The memory the process holds, in bytes, as the platform measures
    /// it ([`PlatformServices::process_memory`](crate::PlatformServices::process_memory)).
    /// `None` when the platform does not say: the engine has no way of
    /// its own to know.
    #[must_use]
    pub fn process_memory(&self) -> Option<u64> {
        self.engine.platform.process_memory()
    }
}
