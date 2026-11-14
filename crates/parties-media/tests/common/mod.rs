//! Helpers shared by the integration tests: the time unit of the C++ tests,
//! frame headers, and the configuration of the property tests.

// Every test binary uses a different part of this module.
#![allow(dead_code)]

use parties_proto::media::{VideoCodecId, VideoFlags, VideoFrameHeader, VideoLayer};
use proptest::prelude::*;
use proptest::test_runner::FileFailurePersistence;

/// One millisecond in the unit of every `now_us` argument: microseconds.
/// The C++ tests write their times as `T0 + n * MS` too.
pub const MS: i64 = 1000;

/// The length of the 1.4 frame header. The C++ tests size every frame
/// buffer as this header plus a payload. The logic under test only counts
/// the bytes of a buffer, so the test frames keep the C++ lengths and every
/// byte total in the tests is the one the C++ tests expect.
pub const CPP_FRAME_HEADER_SIZE: usize = 14;

/// The header of a frame as the C++ tests fill it: 1920x1080, codec 1, and
/// the sequence number as the timestamp.
pub fn header(seq: u32, keyframe: bool) -> VideoFrameHeader {
    VideoFrameHeader {
        frame_seq: seq,
        capture_ts_ms: seq,
        flags: if keyframe {
            VideoFlags::KEYFRAME
        } else {
            VideoFlags::EMPTY
        },
        layer: VideoLayer::BASE,
        codec: VideoCodecId::AV1,
        width: 1920,
        height: 1080,
    }
}

/// A frame buffer of [`CPP_FRAME_HEADER_SIZE`] plus `payload` bytes. It
/// starts with the sequence number, little-endian, as the frame header does
/// in 1.4 and in 2.0, so that a test can check a delivered buffer against
/// the header delivered with it.
pub fn frame_bytes(seq: u32, payload: usize, fill: u8) -> Vec<u8> {
    let mut bytes = vec![fill; CPP_FRAME_HEADER_SIZE + payload];
    bytes[..4].copy_from_slice(&seq.to_le_bytes());
    bytes
}

/// The sequence number a buffer made by [`frame_bytes`] starts with.
pub fn seq_of(frame: &[u8]) -> Option<u32> {
    let (seq, _) = frame.split_first_chunk::<4>()?;
    Some(u32::from_le_bytes(*seq))
}

/// The configuration of every property test: at least `cases` cases (the
/// `PROPTEST_CASES` variable can ask for more), and failing inputs saved to
/// `regressions`, a path relative to the crate, so that they can be checked
/// in and are tried first on every later run.
pub fn config(cases: u32, regressions: &'static str) -> ProptestConfig {
    let defaults = ProptestConfig::default();
    ProptestConfig {
        cases: defaults.cases.max(cases),
        failure_persistence: Some(Box::new(FileFailurePersistence::Direct(regressions))),
        ..defaults
    }
}
