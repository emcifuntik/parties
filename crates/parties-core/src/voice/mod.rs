//! The decisions of the voice path, without devices, sockets or clocks
//! (`docs/architecture/03-protocol-v2.md` section 6;
//! `docs/architecture/08-client-design.md` sections 2 and 4).
//!
//! Everything here is a plain value: time and events are arguments. The
//! session task ([`crate::session`]) and the audio service
//! ([`crate::audio`]) feed these with what they see.
//!
//! | Module | What it decides |
//! |---|---|
//! | [`microphone`] | Which session has the microphone, and which one has to leave its room for it |
//! | [`gating`] | Whether a session sends its microphone and plays what it receives |
//! | [`speaking`] | Who is speaking, with hysteresis and a bounded rate of change |
//! | [`receive`] | What became of a received voice datagram: the rate cap per track, loss and order from sequence numbers |
//! | [`queue`] | When a datagram left the transport's send queue, from the free space the transport reports |
//! | [`publish`] | When the microphone's track is asked for, and when its absence is said |
//! | [`departure`] | Why the session left its voice room, and why a share ended with it, from its own requests and the order of the server's events |

pub(crate) mod departure;
pub(crate) mod gating;
pub(crate) mod microphone;
pub(crate) mod publish;
pub(crate) mod queue;
pub(crate) mod receive;
pub(crate) mod sink;
pub(crate) mod speaking;
