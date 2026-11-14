//! Sending one video frame as one stream, as the publisher and the server
//! both do, and what both learn from it.
//!
//! A frame's bytes are "outstanding" from the write until the transport
//! reports that the peer acknowledged all of the stream
//! (`docs/rust-rewrite/03-protocol-v2.md` section 6.4). [`send_frame`] is
//! that whole life as one future, so that its owner can charge the bytes
//! before it starts and release them when it ends, however it ends.

use parties_proto::bytes::Bytes;
use tokio::sync::oneshot;

use crate::clock::now_us;
use crate::metrics::{Distribution, Samples};
use crate::stack::Conn;

/// How a frame's stream ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SendOutcome {
    /// The peer acknowledged the whole frame.
    Acknowledged,
    /// The owner abandoned the frame; its stream was reset.
    Aborted,
    /// The stream or the connection failed: the peer did not get the frame.
    Failed,
}

/// How long opening a stream may take before it counts as having waited
/// for the peer to allow one more stream, in microseconds: 1 ms.
pub const OPEN_WAIT_US: i64 = 1000;

/// What became of one frame's stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FrameSent {
    /// How it ended.
    pub outcome: SendOutcome,
    /// How long opening the stream took, in microseconds, when it was
    /// opened: more than a moment only when the peer allowed no more
    /// streams.
    pub open_wait_us: Option<i64>,
    /// From the end of the write to the acknowledgement of all of it, in
    /// microseconds, when it was acknowledged.
    pub ack_wait_us: Option<i64>,
}

impl FrameSent {
    const fn ended(outcome: SendOutcome, open_wait_us: Option<i64>) -> Self {
        Self {
            outcome,
            open_wait_us,
            ack_wait_us: None,
        }
    }
}

/// Sends one frame on a stream of its own and waits until all of it is
/// acknowledged. A message on `abort`, or its sender going away, abandons
/// the frame: the stream is reset and what was not delivered no longer uses
/// the link.
pub async fn send_frame(
    conn: &Conn,
    raw_header: Bytes,
    keyframe: bool,
    payload: Bytes,
    mut abort: oneshot::Receiver<()>,
) -> FrameSent {
    let started_us = now_us();
    let mut stream = tokio::select! {
        opened = conn.open_frame(raw_header, keyframe) => match opened {
            Ok(stream) => stream,
            Err(_) => return FrameSent::ended(SendOutcome::Failed, None),
        },
        // A stream that was opened by then is reset when its future drops.
        _ = &mut abort => return FrameSent::ended(SendOutcome::Aborted, None),
    };
    let open_wait_us = Some(now_us() - started_us);

    let written = tokio::select! {
        written = stream.write(payload) => Some(written),
        _ = &mut abort => None,
    };
    match written {
        Some(Ok(())) => {}
        Some(Err(_)) => return FrameSent::ended(SendOutcome::Failed, open_wait_us),
        None => {
            stream.abort();
            return FrameSent::ended(SendOutcome::Aborted, open_wait_us);
        }
    }
    if stream.finish().is_err() {
        return FrameSent::ended(SendOutcome::Failed, open_wait_us);
    }
    let finished_us = now_us();

    let acknowledged = tokio::select! {
        acknowledged = stream.acknowledged() => Some(acknowledged),
        _ = &mut abort => None,
    };
    match acknowledged {
        Some(Ok(())) => FrameSent {
            outcome: SendOutcome::Acknowledged,
            open_wait_us,
            ack_wait_us: Some(now_us() - finished_us),
        },
        Some(Err(_)) => FrameSent::ended(SendOutcome::Failed, open_wait_us),
        None => {
            stream.abort();
            FrameSent::ended(SendOutcome::Aborted, open_wait_us)
        }
    }
}

/// What a sender of frames learned about its streams.
#[derive(Clone, Debug, Default)]
pub struct FrameSendStats {
    /// Frames whose stream was started.
    pub started: u64,
    /// Frames the peer acknowledged in full.
    pub acknowledged: u64,
    /// Frames the sender abandoned.
    pub aborted: u64,
    /// Frames whose stream failed.
    pub failed: u64,
    /// The most frames that were outstanding at once.
    pub peak_in_flight: usize,
    /// Frames that waited longer than [`OPEN_WAIT_US`] for their stream to
    /// open: the peer allowed no more streams.
    pub open_waits: u64,
    /// The longest wait for a stream to open, in microseconds.
    pub open_wait_max_us: i64,
    /// From the end of each write to the acknowledgement of the whole
    /// frame, in microseconds.
    pub ack_wait_us: Samples<i64>,
}

impl FrameSendStats {
    /// Records how a frame ended.
    pub fn record(&mut self, sent: &FrameSent) {
        match sent.outcome {
            SendOutcome::Acknowledged => self.acknowledged += 1,
            SendOutcome::Aborted => self.aborted += 1,
            SendOutcome::Failed => self.failed += 1,
        }
        if let Some(open_wait_us) = sent.open_wait_us {
            self.open_wait_max_us = self.open_wait_max_us.max(open_wait_us);
            if open_wait_us > OPEN_WAIT_US {
                self.open_waits += 1;
            }
        }
        if let Some(ack_wait_us) = sent.ack_wait_us {
            self.ack_wait_us.push(ack_wait_us);
        }
    }

    /// The summary of the acknowledgement waits, in microseconds.
    #[must_use]
    pub fn ack_wait(&self) -> Distribution {
        Distribution::of(self.ack_wait_us.kept())
    }
}
