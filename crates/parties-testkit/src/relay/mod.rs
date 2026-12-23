//! A network that misbehaves on purpose: the impairment relay.
//!
//! [`link`] is the model of one direction, without sockets; [`udp`] puts
//! two of them between a client and a server on the loopback interface.

pub mod link;
pub mod udp;

pub use link::{DirectionStats, LinkImpairment, LinkModel, LinkRng, Outage};
pub use udp::ImpairedRelay;
