//! What the window remembers of the stream it shows.

use parties_core::ShareKind as VideoKind;

/// The stream the window shows full size, in place of the tiles of the
/// room.
///
/// It stays the stream on show while the user looks elsewhere (a text
/// channel, the settings of the party, Home, a window in the tray), and
/// it stays watched: its sound goes on. Its pictures are received only
/// while its room is in view
/// ([`wanted_stream`](super::super::route::wanted_stream)), and are there again
/// when the user comes back. How loud its sound is, and whether the user
/// muted it, is the engine's
/// ([`AudioData::streams`](super::super::source::AudioData::streams)).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StreamOnShow {
    /// Who shares it.
    pub owner: u64,
    /// What it is: their screen or their camera. A member may share both,
    /// and each is a stream of its own
    /// ([`PartyData::stream`](super::super::source::PartyData::stream)).
    pub kind: VideoKind,
    /// The diagnostics card is open.
    pub diagnostics: bool,
    /// The stream fills the whole screen: the window is asked to, and
    /// draws nothing but the stream
    /// ([`full_screen`](super::super::route::full_screen)).
    pub fullscreen: bool,
    /// The user put the small picture of the owner's camera away. While it
    /// is away the camera is not watched
    /// ([`camera_wish`](super::super::route::camera_wish)).
    pub camera_hidden: bool,
    /// The stream is in a window of its own: the main window draws no
    /// picture of it, and the pictures are taken whatever the main window
    /// shows ([`wanted_stream`](super::super::route::wanted_stream)).
    pub popped_out: bool,
}

impl StreamOnShow {
    /// The stream `kind` of `owner` as it comes on show: in the window,
    /// with its diagnostics card closed.
    pub const fn new(owner: u64, kind: VideoKind) -> Self {
        Self {
            owner,
            kind,
            diagnostics: false,
            fullscreen: false,
            camera_hidden: false,
            popped_out: false,
        }
    }
}
