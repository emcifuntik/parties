//! The harnesses, by the side of the program they belong to.

use crate::Target;

#[cfg(feature = "client")]
pub mod client;
pub mod depot;
pub mod identity;
pub mod media;
pub mod operator;
pub mod wire;

/// Every harness of this build.
pub const ALL: &[&[Target]] = &[
    wire::TARGETS,
    identity::TARGETS,
    media::TARGETS,
    operator::TARGETS,
    depot::TARGETS,
    #[cfg(feature = "client")]
    client::TARGETS,
];
