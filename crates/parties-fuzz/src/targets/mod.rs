//! The harnesses, by the side of the program they belong to.

use crate::Target;

#[cfg(feature = "client")]
pub mod client;
pub mod identity;
pub mod media;
pub mod operator;
pub mod texts;
pub mod wire;

/// Every harness of this build.
pub const ALL: &[&[Target]] = &[
    wire::TARGETS,
    texts::TARGETS,
    identity::TARGETS,
    media::TARGETS,
    operator::TARGETS,
    #[cfg(feature = "client")]
    client::TARGETS,
];
