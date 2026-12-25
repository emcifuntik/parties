//! What goes out when the user presses a voice room, and what comes back.

use parties_core::RequestError;

use super::super::source::SessionKey;

/// A voice room the user wants to be in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RoomJoin {
    /// Which press it is: its end carries the number
    /// ([`RoomPresses`](super::super::view::RoomPresses)).
    pub number: u32,
    pub session: SessionKey,
    pub party: u64,
    pub channel: u64,
}

/// How the join with [`RoomJoin::number`] ended. One the user took back by
/// another press is no failure.
#[derive(Clone, Debug, PartialEq)]
pub struct JoinEnd {
    pub number: u32,
    pub result: Result<(), RequestError>,
}
