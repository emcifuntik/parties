//! An encoder or a decoder the pipelines let go of because it failed. The
//! stream goes on with another one; that this happened is worth a line in the
//! log and a report ([`parties_crash::given_up`]), which says the backend and
//! the codec and nothing of the stream. What could not be made in the first
//! place, a codec this computer has no encoder or decoder for, is only in the
//! log ([`no_encoder`], [`tried`]): that is no error of ours.

use std::error::Error;
use std::fmt::Write as _;

use parties_crash::Part;
use parties_encdec::{Attempt, Backend, Codec};
use parties_proto::ids::TrackId;

/// The decoder of one stream failed `failures` times in a row.
pub(crate) fn decoder(track: TrackId, backend: Backend, codec: Codec, failures: u32) {
    tracing::warn!(
        track = track.0,
        %backend,
        failures,
        "the video decoder keeps failing: the next one is used for this stream"
    );
    parties_crash::given_up(Part::VideoDecoder, [backend.name(), codec.name()]);
}

/// An encoder lost its device or kept failing.
pub(crate) fn encoder(backend: Backend, codec: Codec) {
    parties_crash::given_up(Part::VideoEncoder, [backend.name(), codec.name()]);
}

/// No encoder could be made for pictures of `size`. Without one on the
/// graphics card those without one are tried; without any of `software` the
/// share stands still.
pub(crate) fn no_encoder(track: TrackId, error: &dyn Error, size: (u32, u32), software: bool) {
    let (width, height) = size;
    tracing::warn!(track = track.0, %error, width, height, software, "no video encoder could be made");
}

/// The candidates a selection tried before the one it made, each with why
/// it was not made, for the log: "NVENC AV1: ..., AMF AV1: ...". Empty
/// when the first one worked.
pub(crate) fn tried(failed: &[Attempt]) -> String {
    let mut text = String::new();
    for attempt in failed {
        if !text.is_empty() {
            text.push_str("; ");
        }
        let _ = write!(
            text,
            "{} {}: {}",
            attempt.candidate.backend, attempt.candidate.codec, attempt.error
        );
    }
    text
}
