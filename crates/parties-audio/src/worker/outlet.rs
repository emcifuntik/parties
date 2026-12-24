//! Where what the microphone captures goes.

use core::sync::atomic::{AtomicU32, Ordering};

/// The microphone's way out, as a number that is another one whenever the
/// sound goes to somebody else or to nobody from then on: another room,
/// another track, muted or not. The worker holds up to a fifth of a second of
/// sound at any time; when it sees a new number it forgets that, and a packet
/// says for which number it was made ([`AudioPacket::outlet`]). Whoever sends
/// drops those of another number. So nobody hears what was said before they
/// were there, however fast one follows the other.
///
/// [`AudioPacket::outlet`]: crate::ring::AudioPacket::outlet
#[derive(Debug, Default)]
pub struct Outlet(AtomicU32);

impl Outlet {
    /// The sound goes elsewhere from now on.
    pub fn change(&self) {
        self.0.fetch_add(1, Ordering::AcqRel);
    }

    /// The number of the way out.
    #[must_use]
    pub fn number(&self) -> u32 {
        self.0.load(Ordering::Acquire)
    }
}
