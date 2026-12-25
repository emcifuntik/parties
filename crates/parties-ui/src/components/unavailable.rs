//! A part of the window that has nothing to act on now: the level without a
//! microphone, the volume of a stream without sound, the switches of the
//! sounds while the sound is off.

use lurq::components::{Button, Column, Row};

/// How much of a control shows that has nothing to act on: what the window
/// dims such controls to everywhere.
pub(crate) const UNAVAILABLE: f32 = 0.45;

/// What may have nothing to act on.
pub(crate) trait Unavailable: Sized {
    /// Dimmed, and deaf to the pointer and the keyboard. It goes on showing
    /// what it is set to.
    fn unavailable(self) -> Self;

    /// The same for one that is so only some of the time.
    fn unavailable_if(self, nothing_to_act_on: bool) -> Self {
        if nothing_to_act_on {
            self.unavailable()
        } else {
            self
        }
    }
}

macro_rules! unavailable {
    ($($builder:ty),* $(,)?) => {$(
        impl Unavailable for $builder {
            fn unavailable(self) -> Self {
                self.opacity(UNAVAILABLE)
                    .class("inert")
                    .inert(true)
                    .pointer_events_none()
            }
        }
    )*};
}

unavailable!(Button, Column, Row);
