//! What the core does when the time zone of the user is another one.

use super::LiveCore;
use super::driver::Input;

impl LiveCore {
    /// The offset given with [`set_local_offset`](super::text::set_local_offset)
    /// answers otherwise than it did: the dates in the window are written
    /// again. From any thread.
    pub fn time_zone_changed(&self) {
        self.shared.background(&self.model, Input::Refresh);
    }
}
