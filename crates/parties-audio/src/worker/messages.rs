//! What goes to the worker and what comes from it: the types of its queues.

use parties_proto::ids::TrackId;

use crate::device::Direction;
use crate::device::manager::{CaptureEnd, PlaybackEnd};
use crate::playback::MixKind;
#[cfg(doc)]
use crate::playback::PlaybackChain;
use crate::ring::AudioPacket;
use crate::sounds::Cue;

/// Something the client tells the worker.
#[derive(Debug)]
pub enum Command {
    /// A capture stream was opened (or closed, with `None`): read this
    /// ring from now on.
    SetCapture(Option<CaptureEnd>),
    /// A playback stream was opened (or closed): write this ring from now
    /// on.
    SetPlayback(Option<PlaybackEnd>),
    /// The track the microphone is sent on.
    SetTrack(TrackId),
    /// Start the packet sequence over at 0: a new connection.
    ResetSequence,
    /// Mute or unmute the microphone. Push-to-talk is this.
    SetMuted(bool),
    /// Turn received sound off or on.
    SetDeafened(bool),
    /// The input gain, the user's microphone volume, as a factor: 1
    /// leaves the microphone as it is.
    SetInputGain(f32),
    /// Turn echo cancellation on or off. Off, the far end is not copied
    /// and no canceller exists.
    SetEchoCancellation(bool),
    /// Turn noise suppression on or off.
    SetDenoise(bool),
    /// Turn automatic gain control on or off.
    SetAutomaticGain(bool),
    /// Voice activation: on or off, and its threshold as a meter position.
    SetVoiceActivation {
        /// Whether the gate is used.
        enabled: bool,
        /// The threshold, 0 to 1.
        threshold: f32,
    },
    /// Normalisation of the voice mix.
    SetNormalize {
        /// On or off.
        enabled: bool,
        /// The target as a slider position, 0 to 1.
        target: f32,
    },
    /// The volume of one track.
    SetTrackVolume {
        /// Its mix.
        kind: MixKind,
        /// The track.
        track: TrackId,
        /// The slider position, 0 to 2.
        position: f32,
    },
    /// Compression of one track.
    SetTrackCompression {
        /// Its mix.
        kind: MixKind,
        /// The track.
        track: TrackId,
        /// On or off.
        enabled: bool,
        /// The target as a slider position, 0 to 1.
        target: f32,
    },
    /// The volume of a whole mix.
    SetMasterVolume {
        /// The mix.
        kind: MixKind,
        /// The slider position, 0 to 2.
        position: f32,
    },
    /// A member left: forget the track.
    RemoveTrack {
        /// Its mix.
        kind: MixKind,
        /// The track.
        track: TrackId,
    },
    /// The channel was left: forget every track.
    ClearTracks,
    /// Play a cue.
    PlayCue(Cue),
    /// The microphone test of the settings page: on, every packet the
    /// capture chain makes is also played back to the user, as a room
    /// would hear it ([`PlaybackChain::push_monitor`]). The packets go to
    /// the network queue as before. Off, what the test had queued is
    /// forgotten.
    SetLoopback(bool),
    /// Play the test sound of the settings page at this slider position,
    /// 0 to 2 ([`PlaybackChain::play_test_sound`]).
    PlayTestSound(f32),
    /// End the test sound where it is: nothing of it is left for a
    /// playback stream that is opened later.
    StopTestSound,
    /// The volume of the cues as a slider position, 0 to 2.
    SetCueVolume(f32),
}

/// A received audio packet on its way to the worker.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct IncomingPacket {
    /// The mix its track belongs to.
    pub kind: MixKind,
    /// The packet.
    pub packet: AudioPacket,
    /// The slider position, 0 to 2, at which the source starts that the
    /// first packet of a track creates: what was set for the member holds
    /// from their first sample on. A source that is there keeps the volume
    /// it has ([`Command::SetTrackVolume`]).
    pub volume: f32,
}

impl IncomingPacket {
    /// A packet of a member whose volume nobody changed.
    #[must_use]
    pub const fn new(kind: MixKind, packet: AudioPacket) -> Self {
        Self {
            kind,
            packet,
            volume: 1.0,
        }
    }
}

/// Something the worker tells the client.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorkerEvent {
    /// The first packet of a track arrived and its source was created, at
    /// the volume that came with the packet: from now on it takes commands
    /// ([`Command::SetTrackVolume`], [`Command::SetTrackCompression`]).
    TrackCreated {
        /// Its mix.
        kind: MixKind,
        /// The track.
        track: TrackId,
    },
    /// A track became audible, or stopped being audible.
    Speaking {
        /// Its mix.
        kind: MixKind,
        /// The track.
        track: TrackId,
        /// Whether it is audible now.
        speaking: bool,
    },
    /// The microphone started or stopped being sent.
    Transmitting(bool),
    /// A device stream given to the worker cannot be used: its rate is
    /// outside what the converter takes.
    StreamRefused {
        /// The direction of the stream.
        direction: Direction,
        /// Its sample rate.
        sample_rate: u32,
    },
}
