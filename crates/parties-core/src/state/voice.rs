//! What the voice of a session does on the network, for a diagnostics
//! view.

use core::time::Duration;

/// The diagnostics of one session's voice
/// ([`SessionReader::voice_diagnostics`](crate::SessionReader::voice_diagnostics)).
///
/// The counters run from the start of the session and over every
/// connection it had; they never go back. They are sampled at most every
/// [`DIAGNOSTICS_INTERVAL`](crate::limits::DIAGNOSTICS_INTERVAL), and only
/// while the session is in a voice room.
///
/// What is not here: how many packets wait in the jitter buffers, and how
/// many of the packets that arrived were too late to be played or had to
/// be concealed. The audio worker of `parties-audio` counts those per
/// source and copies them out while a diagnostics view is on show
/// ([`AudioControl::playout`](crate::AudioControl::playout)); what became
/// of the datagrams of each track on the way is in
/// [`SessionDiagnostics`](crate::SessionDiagnostics), sampled then too.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VoiceDiagnostics {
    /// The round-trip time of the connection, as the transport estimates
    /// it. `None` while the session is not connected.
    pub rtt: Option<Duration>,
    /// The track the server gave the microphone in the current room.
    /// `None` outside a room, and while the server has not answered or
    /// has refused: the session then only listens.
    pub track: Option<u32>,

    /// Voice datagrams handed to the transport.
    pub sent: u64,
    /// Voice datagrams the datagram backlog gate refused: the path did not
    /// drain, and late voice is worth less than lost voice
    /// (`docs/rust-rewrite/03-protocol-v2.md` section 6.2).
    pub gate_dropped: u64,
    /// Datagrams the transport dropped from the old end of its send queue
    /// to make room.
    pub evicted: u64,
    /// Voice datagrams the transport did not take.
    pub send_failed: u64,
    /// Encoded packets dropped, oldest first, because the session had
    /// fallen behind the audio worker
    /// ([`VOICE_SEND_BACKLOG`](crate::limits::VOICE_SEND_BACKLOG)).
    pub stale: u64,
    /// Encoded packets that did not leave because a gate closed between
    /// the encoder and the network: the user muted, the key went up, a
    /// moderator muted the member.
    pub withheld: u64,
    /// Encoded packets dropped while nothing could send them: the input
    /// meter was on outside a room. Counted for the engine, and shown on
    /// the session that has the microphone.
    pub unsent: u64,
    /// Datagrams believed to wait in the transport's send queue now.
    pub queued: u32,

    /// Voice datagrams that arrived from members of the user's room,
    /// within the rate cap.
    pub received: u64,
    /// Of those, the ones handed to the mixer.
    pub played: u64,
    /// Voice packets that did not arrive, by the gaps in the sequence
    /// numbers of each track, less what came late.
    pub lost: u64,
    /// Voice packets that came after a newer one of their track, or
    /// twice. Whether the jitter buffer could still play one of them is
    /// not known here.
    pub late: u64,
    /// Datagrams that do not decode: cut short, or longer than the
    /// protocol allows.
    pub malformed: u64,
    /// Datagrams of a type this version does not know. A keyframe request
    /// is not among them: it is counted with the session's video
    /// ([`VideoCounters`](crate::VideoCounters)).
    pub ignored: u64,
    /// Audio datagrams of a track the mirror does not list in the user's
    /// room, or whose publisher is not in it.
    pub unknown_sender: u64,
    /// Audio datagrams of a track that sent more than the protocol
    /// allows.
    pub rate_limited: u64,
    /// Audio datagrams of members the user muted for themselves.
    pub muted: u64,
    /// Audio datagrams that arrived while nothing is played: the user is
    /// deafened, or another session has the microphone.
    pub unplayed: u64,
    /// Audio datagrams the audio worker's queue had no room for.
    pub overflowed: u64,
}
