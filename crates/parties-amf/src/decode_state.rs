//! How a decoder reads the result codes of AMF: pure code, a port of
//! `encdec/src/amd/amf_decode_state.h`.
//!
//! AMF does not take ownership of an input when its queue or its surface pool
//! is full: the caller keeps the exact buffer and submits it again after
//! collecting output. Dropping the buffer instead loses a compressed frame,
//! often a reference frame, and what follows cannot be decoded.

use crate::result::AmfResult;

/// What the result of `SubmitInput` on a decoder asks the caller to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SubmitDisposition {
    /// The decoder took the input.
    Accepted,
    /// The decoder did not take the input: collect output, then submit the
    /// same input again.
    RetrySameInput,
    /// The decoder took the input, which holds more than one frame: collect
    /// output, then continue without input.
    RetryWithoutInput,
    /// The stream changed resolution: the decoder must be created again at
    /// this packet.
    ResolutionChanged,
    /// The decoder failed and must be created again.
    Fatal,
}

/// Classifies the result of `SubmitInput` on a decoder.
#[must_use]
pub const fn classify_submit_result(result: AmfResult) -> SubmitDisposition {
    match result {
        AmfResult::Ok | AmfResult::NeedMoreInput => SubmitDisposition::Accepted,
        AmfResult::InputFull | AmfResult::DecoderNoFreeSurfaces => {
            SubmitDisposition::RetrySameInput
        }
        AmfResult::Repeat => SubmitDisposition::RetryWithoutInput,
        AmfResult::ResolutionChanged => SubmitDisposition::ResolutionChanged,
        _ => SubmitDisposition::Fatal,
    }
}

/// What the result of `QueryOutput` on a decoder means.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum QueryDisposition {
    /// A decoded picture came out.
    Output,
    /// Nothing is ready: stop asking until more input has gone in.
    Empty,
    /// The stream changed resolution: the decoder must be created again.
    ResolutionChanged,
    /// The decoder failed and must be created again.
    Fatal,
}

/// Classifies the result of `QueryOutput` on a decoder. `has_data` says
/// whether the call returned an object.
///
/// An object that comes with a result other than `AMF_OK` is not a picture:
/// the result decides.
#[must_use]
pub const fn classify_query_result(result: AmfResult, has_data: bool) -> QueryDisposition {
    match result {
        AmfResult::Ok if has_data => QueryDisposition::Output,
        AmfResult::Ok | AmfResult::Repeat | AmfResult::NeedMoreInput | AmfResult::Eof => {
            QueryDisposition::Empty
        }
        AmfResult::ResolutionChanged => QueryDisposition::ResolutionChanged,
        _ => QueryDisposition::Fatal,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_results_are_classified() {
        assert_eq!(
            classify_query_result(AmfResult::Ok, true),
            QueryDisposition::Output
        );
        assert_eq!(
            classify_query_result(AmfResult::Ok, false),
            QueryDisposition::Empty
        );
        assert_eq!(
            classify_query_result(AmfResult::Repeat, false),
            QueryDisposition::Empty
        );
        assert_eq!(
            classify_query_result(AmfResult::NeedMoreInput, false),
            QueryDisposition::Empty
        );
        assert_eq!(
            classify_query_result(AmfResult::Eof, false),
            QueryDisposition::Empty
        );
        // An object with a result that is not success is not a picture.
        assert_eq!(
            classify_query_result(AmfResult::Repeat, true),
            QueryDisposition::Empty
        );
        assert_eq!(
            classify_query_result(AmfResult::ResolutionChanged, false),
            QueryDisposition::ResolutionChanged
        );
        assert_eq!(
            classify_query_result(AmfResult::Fail, false),
            QueryDisposition::Fatal
        );
        assert_eq!(
            classify_query_result(AmfResult::DirectxFailed, true),
            QueryDisposition::Fatal
        );
        assert_eq!(
            classify_query_result(AmfResult::Unknown(77), false),
            QueryDisposition::Fatal
        );
    }
}
