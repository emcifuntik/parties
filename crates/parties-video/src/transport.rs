//! What the pipelines hand to the transport and take from it.
//!
//! The crate does not depend on the transport (`parties-transport`): the
//! engine bridges. The send pipeline hands every encoded frame to a
//! [`FrameTransport`] as an [`OutgoingFrame`], one unidirectional stream
//! each (`docs/rust-rewrite/03-protocol-v2.md` section 6.3). The receive
//! pipeline takes the events of incoming frame streams through
//! [`ReceiveInput`](crate::receive::ReceiveInput) and puts keyframe requests
//! on the wire through a [`KeyframeRequestSink`].
//!
//! # Accounting
//!
//! The send controller counts a frame's bytes as outstanding from the moment
//! it is handed over until the transport reports that the peer acknowledged
//! all of the stream's data (section 6.4 of the same document). That report
//! is the [`FrameCompletion`] that travels inside the frame: the transport
//! resolves it exactly once, with [`FrameCompletion::delivered`] when the
//! stream was acknowledged, with [`FrameCompletion::refused`] when the
//! server stopped it for a limit of the publisher's roles, and with
//! [`FrameCompletion::failed`] when it was lost otherwise (reset, shed, the
//! connection gone). Dropping it unresolved counts as a failure, so a
//! transport cannot leave the count too high by losing a frame. A failure
//! makes the next frame a keyframe, as the C++ `send_video_frame` does on a
//! send that did not go out; a refusal is answered with a hold and one
//! keyframe ([`crate::refusal`]).
//!
//! # Copies
//!
//! The payload is the encoder's own buffer, moved into a [`Bytes`] without
//! a copy, and the stream header is a separate small buffer: the transport
//! writes the two as chunks. That leaves the one copy
//! `02-target-architecture.md` section 10 allows, into the buffer the QUIC
//! stream takes ownership of, to the transport.

use core::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use bytes::{BufMut, Bytes, BytesMut};
use parties_media::video_seq_newer;
use parties_proto::ids::TrackId;
use parties_proto::limits::MAX_VIDEO_FRAME_STREAM_LEN;
use parties_proto::media::{KeyframeReason, KeyframeRequest, VideoFrameHeader, VideoStreamHeader};

/// One encoded frame on its way to the transport: the content of one frame
/// stream, split in two chunks.
#[derive(Debug)]
pub struct OutgoingFrame {
    /// The track.
    pub track: TrackId,
    /// The frame header, decoded, for the transport's priority (keyframes
    /// go before delta frames) and logs.
    pub header: VideoFrameHeader,
    /// The stream type, the track id and the frame header, as they go on the
    /// wire.
    pub prefix: Bytes,
    /// The encoded frame.
    pub payload: Bytes,
    /// Resolve it once the stream's fate is known.
    pub completion: FrameCompletion,
}

impl OutgoingFrame {
    /// The length of the stream: prefix and payload.
    #[must_use]
    pub fn len(&self) -> usize {
        self.prefix.len() + self.payload.len()
    }

    /// Whether the stream is empty (it never is: the prefix is not).
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Whether the frame is a keyframe.
    #[must_use]
    pub const fn is_keyframe(&self) -> bool {
        self.header.is_keyframe()
    }
}

/// Counters a send pipeline reads back: what its frames' completions
/// reported since the last look. Shared between the transport's threads and
/// the encode thread.
#[derive(Debug, Default)]
pub(crate) struct CompletionCounters {
    /// Bytes whose fate is known, delivered or not.
    pub completed_bytes: AtomicU64,
    /// Frames that were not delivered, other than the refused ones.
    pub failed_frames: AtomicU64,
    /// Frames the server refused for a limit.
    pub refused_frames: AtomicU64,
    /// The sequence number of the newest refused frame since the last
    /// look.
    pub newest_refused: NewestSeq,
}

/// Marks a [`NewestSeq`] as holding a sequence number.
const REFUSED_SEQ_SET: u64 = 1 << 32;

/// The newest of the sequence numbers it was given since it was last
/// taken, across the wrap of the counter. Written from any thread.
#[derive(Debug, Default)]
pub(crate) struct NewestSeq(AtomicU64);

impl NewestSeq {
    /// Notes `seq`; the newest number stays.
    pub(crate) fn note(&self, seq: u32) {
        let _ = self
            .0
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |current| {
                let newer = current & REFUSED_SEQ_SET == 0 || video_seq_newer(seq, current as u32);
                newer.then_some(REFUSED_SEQ_SET | u64::from(seq))
            });
    }

    /// Takes the newest number noted since the last call.
    pub(crate) fn take(&self) -> Option<u32> {
        let newest = self.0.swap(0, Ordering::AcqRel);
        // The low half is the number.
        (newest & REFUSED_SEQ_SET != 0).then_some(newest as u32)
    }
}

/// What the completions of a pipeline's frames reported since the last
/// look.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Completions {
    /// Bytes whose fate is known.
    pub bytes: u64,
    /// Frames that were lost on the way.
    pub failed: u64,
    /// Frames the server refused for a limit.
    pub refused: u64,
    /// The sequence number of the newest of them.
    pub newest_refused: Option<u32>,
}

impl CompletionCounters {
    /// Takes what accumulated since the last call.
    pub(crate) fn take(&self) -> Completions {
        Completions {
            bytes: self.completed_bytes.swap(0, Ordering::AcqRel),
            failed: self.failed_frames.swap(0, Ordering::AcqRel),
            refused: self.refused_frames.swap(0, Ordering::AcqRel),
            newest_refused: self.newest_refused.take(),
        }
    }

    fn refused(&self, seq: u32) {
        self.refused_frames.fetch_add(1, Ordering::AcqRel);
        // Completions resolve on any thread and in any order: the newest
        // number stays.
        self.newest_refused.note(seq);
    }
}

/// How a frame ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Fate {
    Delivered,
    Failed,
    Refused,
}

/// The report of one frame's fate, resolved exactly once. See the
/// [module documentation](self).
pub struct FrameCompletion {
    counters: Option<Arc<CompletionCounters>>,
    bytes: u64,
    seq: u32,
}

impl FrameCompletion {
    pub(crate) const fn new(counters: Arc<CompletionCounters>, bytes: u64, seq: u32) -> Self {
        Self {
            counters: Some(counters),
            bytes,
            seq,
        }
    }

    /// A completion that reports to nobody, for transports under test.
    #[must_use]
    pub const fn detached() -> Self {
        Self {
            counters: None,
            bytes: 0,
            seq: 0,
        }
    }

    /// The peer acknowledged the whole stream.
    pub fn delivered(mut self) {
        self.resolve(Fate::Delivered);
    }

    /// The stream was not delivered: reset, shed before it was opened, or
    /// lost with its connection. The next frame is a keyframe.
    pub fn failed(mut self) {
        self.resolve(Fate::Failed);
    }

    /// The server stopped the stream with `LIMIT_EXCEEDED`: the frame was
    /// over a limit of the publisher's roles, or the track waits for a
    /// keyframe after such a frame. The pipeline holds and then sends one
    /// keyframe ([`crate::refusal`]); it is not a sign of a congested
    /// path.
    pub fn refused(mut self) {
        self.resolve(Fate::Refused);
    }

    fn resolve(&mut self, fate: Fate) {
        if let Some(counters) = self.counters.take() {
            counters
                .completed_bytes
                .fetch_add(self.bytes, Ordering::AcqRel);
            match fate {
                Fate::Delivered => {}
                Fate::Failed => {
                    counters.failed_frames.fetch_add(1, Ordering::AcqRel);
                }
                Fate::Refused => counters.refused(self.seq),
            }
        }
    }
}

impl Drop for FrameCompletion {
    fn drop(&mut self) {
        // Unresolved: the frame was lost on the way.
        self.resolve(Fate::Failed);
    }
}

impl fmt::Debug for FrameCompletion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FrameCompletion")
            .field("bytes", &self.bytes)
            .field("pending", &self.counters.is_some())
            .finish()
    }
}

/// Where a send pipeline puts its frames: the publisher's connection.
///
/// Called on the encode thread, so it must not block: queue the frame and
/// return. Whatever happens to the frame, its [`FrameCompletion`] is
/// resolved (or dropped) exactly once.
pub trait FrameTransport: Send {
    /// Sends one frame on a new unidirectional stream.
    fn send_frame(&mut self, frame: OutgoingFrame);
}

/// Where a receive pipeline puts its keyframe requests: a datagram of type
/// `0x02` toward the server (`03-protocol-v2.md` section 6.1). Already
/// paced; called on the pipeline's router thread, so it must not block.
pub trait KeyframeRequestSink: Send {
    /// Puts one request on the wire.
    fn send_keyframe_request(&mut self, request: KeyframeRequest);
}

/// Why a frame cannot be packed into a stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum PackError {
    /// The stream would be longer than
    /// [`MAX_VIDEO_FRAME_STREAM_LEN`].
    #[error("a frame stream of {len} bytes is longer than the limit of {max}")]
    TooLarge {
        /// The length the stream would have.
        len: u64,
        /// The limit.
        max: u64,
    },
}

/// The prefix of a frame stream: stream type, track id, frame header.
///
/// # Errors
///
/// [`PackError::TooLarge`] when the prefix and `payload_len` bytes together
/// exceed [`MAX_VIDEO_FRAME_STREAM_LEN`].
pub fn pack_prefix(
    track: TrackId,
    header: &VideoFrameHeader,
    payload_len: usize,
) -> Result<Bytes, PackError> {
    let stream = VideoStreamHeader {
        track,
        frame: *header,
    };
    let len = (stream.encoded_len() as u64)
        .saturating_add(u64::try_from(payload_len).unwrap_or(u64::MAX));
    if len > MAX_VIDEO_FRAME_STREAM_LEN {
        return Err(PackError::TooLarge {
            len,
            max: MAX_VIDEO_FRAME_STREAM_LEN,
        });
    }
    let mut prefix = BytesMut::with_capacity(stream.encoded_len());
    stream.encode(&mut prefix);
    Ok(prefix.freeze())
}

/// The longest payload a frame stream of `track` may carry.
#[must_use]
pub fn max_payload_len(track: TrackId) -> u64 {
    let stream = VideoStreamHeader {
        track,
        frame: VideoFrameHeader {
            frame_seq: 0,
            capture_ts_ms: 0,
            flags: parties_proto::media::VideoFlags::EMPTY,
            layer: parties_proto::media::VideoLayer::BASE,
            codec: parties_proto::media::VideoCodecId::H264,
            width: 0,
            height: 0,
        },
    };
    MAX_VIDEO_FRAME_STREAM_LEN.saturating_sub(stream.encoded_len() as u64)
}

/// Splits a whole frame stream, as a transport that reads streams to their
/// end has it, into its header and its payload. The payload shares the
/// buffer.
///
/// # Errors
///
/// [`UnpackError`] when the stream is not a whole video frame stream.
pub fn unpack_stream(stream: Bytes) -> Result<(VideoStreamHeader, Bytes), UnpackError> {
    if stream.len() as u64 > MAX_VIDEO_FRAME_STREAM_LEN {
        return Err(UnpackError::TooLarge);
    }
    match VideoStreamHeader::decode(&stream) {
        Ok(Some((header, at))) => Ok((header, stream.slice(at..))),
        Ok(None) => Err(UnpackError::Truncated),
        Err(error) => Err(UnpackError::Header(error)),
    }
}

/// Why a stream is not a whole video frame stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum UnpackError {
    /// The stream ended inside its header.
    #[error("the stream ended inside its header")]
    Truncated,
    /// The header is not that of a video frame stream.
    #[error(transparent)]
    Header(#[from] parties_proto::media::VideoStreamError),
    /// The stream is longer than [`MAX_VIDEO_FRAME_STREAM_LEN`].
    #[error("the stream is longer than a frame stream may be")]
    TooLarge,
}

/// A keyframe request for `track` with `reason`.
#[must_use]
pub const fn keyframe_request(track: TrackId, reason: KeyframeReason) -> KeyframeRequest {
    KeyframeRequest { track, reason }
}

/// Writes `request` as the datagram it is, for a sink that sends raw
/// datagrams.
pub fn encode_keyframe_request(request: &KeyframeRequest, dst: &mut impl BufMut) {
    request.encode(dst);
}

#[cfg(test)]
mod tests {
    use super::*;
    use parties_proto::media::{Datagram, VideoCodecId, VideoFlags, VideoLayer};

    fn header(seq: u32) -> VideoFrameHeader {
        VideoFrameHeader {
            frame_seq: seq,
            capture_ts_ms: 12_345,
            flags: VideoFlags::KEYFRAME,
            layer: VideoLayer::BASE,
            codec: VideoCodecId::H264,
            width: 1920,
            height: 1080,
        }
    }

    #[test]
    fn a_frame_round_trips_through_its_stream() {
        let track = TrackId(77);
        let payload = Bytes::from_static(b"encoded frame");
        let prefix = pack_prefix(track, &header(9), payload.len()).unwrap();
        let mut stream = BytesMut::new();
        stream.extend_from_slice(&prefix);
        stream.extend_from_slice(&payload);
        let (decoded, body) = unpack_stream(stream.freeze()).unwrap();
        assert_eq!(decoded.track, track);
        assert_eq!(decoded.frame, header(9));
        assert_eq!(body, payload);
    }

    #[test]
    fn packing_at_the_limit() {
        for track in [TrackId(1), TrackId(1 << 20), TrackId(u32::MAX >> 2)] {
            let max = usize::try_from(max_payload_len(track)).unwrap();
            let prefix = pack_prefix(track, &header(u32::MAX), max).unwrap();
            assert_eq!(prefix.len() as u64 + max as u64, MAX_VIDEO_FRAME_STREAM_LEN);
            assert_eq!(
                pack_prefix(track, &header(u32::MAX), max + 1),
                Err(PackError::TooLarge {
                    len: MAX_VIDEO_FRAME_STREAM_LEN + 1,
                    max: MAX_VIDEO_FRAME_STREAM_LEN,
                })
            );
        }
        assert!(pack_prefix(TrackId(1), &header(0), usize::MAX).is_err());
    }

    #[test]
    fn unpacking_refuses_what_is_not_a_frame_stream() {
        assert_eq!(unpack_stream(Bytes::new()), Err(UnpackError::Truncated));
        let prefix = pack_prefix(TrackId(3), &header(1), 0).unwrap();
        assert_eq!(
            unpack_stream(prefix.slice(..prefix.len() - 1)),
            Err(UnpackError::Truncated)
        );
        assert!(matches!(
            unpack_stream(Bytes::from_static(&[
                0x3f, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17
            ])),
            Err(UnpackError::Header(_))
        ));
        let huge = Bytes::from(vec![0_u8; MAX_VIDEO_FRAME_STREAM_LEN as usize + 1]);
        assert_eq!(unpack_stream(huge), Err(UnpackError::TooLarge));
    }

    #[test]
    fn a_keyframe_request_is_the_datagram_of_the_protocol() {
        let request = keyframe_request(TrackId(5), KeyframeReason::LOSS);
        let mut datagram = BytesMut::new();
        encode_keyframe_request(&request, &mut datagram);
        assert_eq!(
            Datagram::decode(&datagram),
            Ok(Datagram::KeyframeRequest(request))
        );
    }

    #[test]
    fn a_completion_resolves_once_and_dropping_it_is_a_failure() {
        let counters = Arc::new(CompletionCounters::default());
        FrameCompletion::new(Arc::clone(&counters), 100, 1).delivered();
        FrameCompletion::new(Arc::clone(&counters), 50, 2).failed();
        drop(FrameCompletion::new(Arc::clone(&counters), 25, 3));
        assert_eq!(
            counters.take(),
            Completions {
                bytes: 175,
                failed: 2,
                refused: 0,
                newest_refused: None,
            }
        );
        assert_eq!(counters.take(), Completions::default());
        FrameCompletion::detached().failed();
        FrameCompletion::detached().refused();
        drop(FrameCompletion::detached());
        assert_eq!(counters.take(), Completions::default());
    }

    #[test]
    fn refused_frames_are_counted_apart_with_the_newest_of_them() {
        let counters = Arc::new(CompletionCounters::default());
        // Out of order, as streams resolve; and number 0 is a number.
        for seq in [7, 9, 8] {
            FrameCompletion::new(Arc::clone(&counters), 10, seq).refused();
        }
        FrameCompletion::new(Arc::clone(&counters), 10, 10).failed();
        assert_eq!(
            counters.take(),
            Completions {
                bytes: 40,
                failed: 1,
                refused: 3,
                newest_refused: Some(9),
            }
        );
        FrameCompletion::new(Arc::clone(&counters), 1, 0).refused();
        assert_eq!(counters.take().newest_refused, Some(0));
        // Across the wrap the later frame is the newer one.
        FrameCompletion::new(Arc::clone(&counters), 1, 2).refused();
        FrameCompletion::new(Arc::clone(&counters), 1, u32::MAX).refused();
        assert_eq!(counters.take().newest_refused, Some(2));
        assert_eq!(counters.take(), Completions::default());
    }
}
