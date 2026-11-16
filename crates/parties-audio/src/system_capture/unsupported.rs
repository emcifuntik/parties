//! Where there is no process loopback: every start is refused.

use std::sync::Arc;

use super::{CaptureScope, Events, Shared, Sink, SourceFormat, SystemCaptureError, Unsupported};

/// A capture thread that cannot exist.
#[derive(Debug)]
pub(super) struct Running(core::convert::Infallible);

impl Running {
    pub(super) fn stop(&mut self) {
        match self.0 {}
    }
}

pub(super) fn support(_scope: CaptureScope) -> Result<(), Unsupported> {
    Err(Unsupported::Platform)
}

pub(super) fn start(
    _scope: CaptureScope,
    _sink: Sink,
    _on_event: Events,
    _shared: Arc<Shared>,
) -> Result<(Running, SourceFormat), SystemCaptureError> {
    Err(Unsupported::Platform.into())
}
