//! What keeps a live core from starting.

use parties_store::StoreError;

/// Why a live core could not be started.
#[derive(Debug)]
pub enum LiveError {
    /// The client database could not be read.
    Store(StoreError),
    /// The runtime of the engine is shutting down.
    ShuttingDown,
}

impl core::fmt::Display for LiveError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Store(error) => write!(f, "the client database could not be read: {error}"),
            Self::ShuttingDown => f.write_str("the runtime is shutting down"),
        }
    }
}

impl std::error::Error for LiveError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Store(error) => Some(error),
            Self::ShuttingDown => None,
        }
    }
}
