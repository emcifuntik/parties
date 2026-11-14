//! The submit and query loops of an encoder and a decoder, as pure code.
//!
//! A component is asynchronous: an input goes in with `SubmitInput`, its
//! output comes out of `QueryOutput` some time later, and the result codes of
//! both say when to retry. The loops here decide what to call next from those
//! codes alone. They reach the component through [`Port`], so tests drive
//! them with a scripted port and no GPU; `encoder.rs` and `decoder.rs` plug
//! in the real component.
//!
//! The loops are ports of `AmfEncoder::do_encode` and `drain_output`
//! (`encdec/src/amd/amf_encoder.cpp`) and of `AmfDecoder::decode` and
//! `poll_output` (`amf_decoder.cpp`). Every loop has a named bound.

use crate::decode_state::{
    QueryDisposition, SubmitDisposition, classify_query_result, classify_submit_result,
};
use crate::result::AmfResult;

/// How often an encoder input is submitted again while the encoder reports
/// `AMF_INPUT_FULL`, before the frame is given up.
pub const MAX_SUBMIT_RETRIES: u32 = 8;

/// How many empty answers of `QueryOutput` an encoder tolerates per submitted
/// frame before it leaves the output for the next call.
pub const MAX_EMPTY_QUERIES: u32 = 3;

/// The most encoded frames an encoder is taken to hold between `SubmitInput`
/// and `QueryOutput`: a clamp for the count of owed outputs.
pub const MAX_OUTSTANDING_OUTPUTS: u32 = 16;

/// How often a decoder input is submitted again while the decoder pushes
/// back, before the packet is given up.
pub const MAX_BACKPRESSURE_RETRIES: u32 = 64;

/// The most pictures taken out of a decoder in one round of polling.
pub const MAX_OUTPUTS_PER_POLL: usize = 64;

/// A wait between two calls into a component.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Pause {
    /// Give up the rest of the time slice.
    Yield,
    /// About a millisecond: give the hardware a moment.
    Brief,
}

/// The component as the loops see it.
pub(crate) trait Port {
    /// `SubmitInput` with the pending input, or without input to let the
    /// component continue with what it already holds.
    fn submit(&mut self, with_input: bool) -> AmfResult;

    /// `QueryOutput`. An output, if one came, is handed to its consumer
    /// inside the call; the return value says what the component answered
    /// and whether there was an object.
    fn query(&mut self) -> (AmfResult, bool);

    /// Waits.
    fn pause(&mut self, pause: Pause);
}

/// The count of frames an encoder has taken and not yet given back.
///
/// Without B-frames an encoder produces one output per input, so the count
/// says how many outputs are owed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct OutputLedger {
    outstanding: u32,
}

impl OutputLedger {
    pub(crate) const fn outstanding(self) -> u32 {
        self.outstanding
    }

    fn submitted(&mut self) {
        if self.outstanding < MAX_OUTSTANDING_OUTPUTS {
            self.outstanding += 1;
        }
    }

    fn collected(&mut self) {
        self.outstanding = self.outstanding.saturating_sub(1);
    }

    /// The encoder will not return what it owed.
    pub(crate) fn reset(&mut self) {
        self.outstanding = 0;
    }
}

/// How one call of [`encode_frame`] ended without a failure of the submit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Encoded {
    /// The encoder took the frame. `output_failure` is a failure of
    /// `QueryOutput` while its output was collected.
    Submitted { output_failure: Option<AmfResult> },
    /// The encoder stayed full for every retry and did not take the frame.
    Dropped,
}

/// A failure that ends [`encode_frame`] before the frame went in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EncodeFailure {
    /// `SubmitInput` failed.
    Submit(AmfResult),
    /// `QueryOutput` failed while the encoder was full.
    Query(AmfResult),
}

/// Submits one frame to an encoder and collects the output that is owed.
///
/// `AMF_INPUT_FULL` means that the encoder did not take the frame: output is
/// collected to make room and the same frame is submitted again, up to
/// [`MAX_SUBMIT_RETRIES`] times. Once the frame is in, every owed output is
/// collected, not just one: collecting a single output per frame would keep a
/// stream one frame late for ever after one slow encode.
pub(crate) fn encode_frame<P: Port>(
    port: &mut P,
    ledger: &mut OutputLedger,
) -> Result<Encoded, EncodeFailure> {
    let mut accepted = false;
    for _ in 0..MAX_SUBMIT_RETRIES {
        match port.submit(true) {
            AmfResult::Ok | AmfResult::NeedMoreInput => {
                accepted = true;
                break;
            }
            AmfResult::InputFull => {}
            other => return Err(EncodeFailure::Submit(other)),
        }
        let (result, had_data) = port.query();
        if had_data {
            ledger.collected();
        }
        if !matches!(result, AmfResult::Ok | AmfResult::Repeat) {
            return Err(EncodeFailure::Query(result));
        }
        port.pause(Pause::Yield);
    }
    if !accepted {
        return Ok(Encoded::Dropped);
    }
    ledger.submitted();
    Ok(Encoded::Submitted {
        output_failure: collect_owed(port, ledger),
    })
}

/// Collects the outputs an encoder owes, waiting for at most
/// [`MAX_EMPTY_QUERIES`] empty answers. Returns the failure of `QueryOutput`,
/// if it failed.
///
/// With a query timeout set on the encoder, `QueryOutput` itself waits for the
/// frame being encoded, so the loop normally ends on the first call. An
/// output that is still not ready stays owed and is collected by the next
/// call, which keeps the caller from stalling on one slow frame.
pub(crate) fn collect_owed<P: Port>(port: &mut P, ledger: &mut OutputLedger) -> Option<AmfResult> {
    let mut empty_queries = 0;
    while ledger.outstanding() > 0 {
        let (result, had_data) = port.query();
        if had_data {
            ledger.collected();
            continue;
        }
        if !matches!(result, AmfResult::Ok | AmfResult::Repeat) {
            // The encoder will not return the outputs it owed: do not wait
            // for them on every later frame.
            ledger.reset();
            return Some(result);
        }
        empty_queries += 1;
        if empty_queries >= MAX_EMPTY_QUERIES {
            break;
        }
        port.pause(Pause::Brief);
    }
    None
}

/// How one call of [`decode_packet`] ended while the decoder is still usable.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Decoded {
    /// The decoder took the packet.
    Accepted,
    /// The decoder pushed back for every retry.
    Backpressured,
}

/// Why a decoder must be created again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DecoderLost {
    /// The stream changed resolution.
    ResolutionChanged,
    /// `SubmitInput` failed.
    Submit(AmfResult),
    /// `QueryOutput` failed.
    Query(AmfResult),
}

/// Takes every picture that is ready out of a decoder. Returns how many came.
pub(crate) fn poll_outputs<P: Port>(port: &mut P) -> Result<usize, DecoderLost> {
    let mut produced = 0;
    while produced < MAX_OUTPUTS_PER_POLL {
        let (result, had_data) = port.query();
        match classify_query_result(result, had_data) {
            QueryDisposition::Output => produced += 1,
            QueryDisposition::Empty => break,
            QueryDisposition::ResolutionChanged => return Err(DecoderLost::ResolutionChanged),
            QueryDisposition::Fatal => return Err(DecoderLost::Query(result)),
        }
    }
    Ok(produced)
}

/// Submits one compressed packet to a decoder and takes out the pictures that
/// are ready.
///
/// The decoder keeps pushing back while its input queue or its surface pool
/// is full; the same packet is submitted again after output has been taken
/// out, up to [`MAX_BACKPRESSURE_RETRIES`] times. `AMF_REPEAT` means that the
/// packet was taken and holds more than one frame: the decoder is continued
/// without input.
pub(crate) fn decode_packet<P: Port>(port: &mut P) -> Result<Decoded, DecoderLost> {
    let mut with_input = true;
    let mut accepted = false;
    for _ in 0..MAX_BACKPRESSURE_RETRIES {
        let result = port.submit(with_input);
        match classify_submit_result(result) {
            SubmitDisposition::Accepted => {
                accepted = true;
                break;
            }
            SubmitDisposition::RetryWithoutInput => {
                with_input = false;
                poll_outputs(port)?;
            }
            SubmitDisposition::RetrySameInput => {
                if poll_outputs(port)? == 0 {
                    port.pause(Pause::Brief);
                }
            }
            SubmitDisposition::ResolutionChanged => return Err(DecoderLost::ResolutionChanged),
            SubmitDisposition::Fatal => return Err(DecoderLost::Submit(result)),
        }
    }
    if !accepted {
        return Ok(Decoded::Backpressured);
    }
    poll_outputs(port)?;
    Ok(Decoded::Accepted)
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;

    use super::*;

    /// One call the loop made, for the assertions.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Call {
        Submit { with_input: bool },
        Query,
        Pause(Pause),
    }

    /// A port that answers from a script and records what it was asked.
    #[derive(Default)]
    struct Script {
        submits: VecDeque<AmfResult>,
        queries: VecDeque<(AmfResult, bool)>,
        /// What `submit` answers once the script has run out.
        submit_default: Option<AmfResult>,
        calls: Vec<Call>,
    }

    impl Script {
        fn new(submits: &[AmfResult], queries: &[(AmfResult, bool)]) -> Self {
            Self {
                submits: submits.iter().copied().collect(),
                queries: queries.iter().copied().collect(),
                ..Self::default()
            }
        }

        fn count(&self, wanted: impl Fn(&Call) -> bool) -> usize {
            self.calls.iter().filter(|call| wanted(call)).count()
        }
    }

    impl Port for Script {
        fn submit(&mut self, with_input: bool) -> AmfResult {
            self.calls.push(Call::Submit { with_input });
            self.submits
                .pop_front()
                .or(self.submit_default)
                .expect("unexpected SubmitInput")
        }

        fn query(&mut self) -> (AmfResult, bool) {
            self.calls.push(Call::Query);
            // Nothing ready is what a component answers when it has nothing.
            self.queries
                .pop_front()
                .unwrap_or((AmfResult::Repeat, false))
        }

        fn pause(&mut self, pause: Pause) {
            self.calls.push(Call::Pause(pause));
        }
    }

    const FRAME: (AmfResult, bool) = (AmfResult::Ok, true);
    const NOTHING: (AmfResult, bool) = (AmfResult::Repeat, false);

    // ---- encoder ---------------------------------------------------------

    #[test]
    fn an_encoder_frame_goes_in_and_its_output_comes_out() {
        let mut port = Script::new(&[AmfResult::Ok], &[FRAME]);
        let mut ledger = OutputLedger::default();
        assert_eq!(
            encode_frame(&mut port, &mut ledger),
            Ok(Encoded::Submitted {
                output_failure: None
            })
        );
        assert_eq!(ledger.outstanding(), 0);
        assert_eq!(port.calls, [Call::Submit { with_input: true }, Call::Query]);
    }

    #[test]
    fn an_output_that_is_late_stays_owed_and_is_collected_with_the_next_frame() {
        // First frame: the encoder is not done within the tolerated queries.
        let mut port = Script::new(&[AmfResult::Ok], &[NOTHING, NOTHING, NOTHING]);
        let mut ledger = OutputLedger::default();
        assert_eq!(
            encode_frame(&mut port, &mut ledger),
            Ok(Encoded::Submitted {
                output_failure: None
            })
        );
        assert_eq!(ledger.outstanding(), 1);
        assert_eq!(
            port.count(|call| *call == Call::Query),
            MAX_EMPTY_QUERIES as usize
        );
        // A wait between the empty queries, none after the last.
        assert_eq!(port.count(|call| *call == Call::Pause(Pause::Brief)), 2);

        // Second frame: both outputs are there, and both are taken.
        let mut port = Script::new(&[AmfResult::Ok], &[FRAME, FRAME]);
        assert_eq!(
            encode_frame(&mut port, &mut ledger),
            Ok(Encoded::Submitted {
                output_failure: None
            })
        );
        assert_eq!(ledger.outstanding(), 0);
        assert_eq!(port.count(|call| *call == Call::Query), 2);
    }

    #[test]
    fn a_full_encoder_is_emptied_and_given_the_same_frame_again() {
        let mut port = Script::new(
            &[AmfResult::InputFull, AmfResult::InputFull, AmfResult::Ok],
            &[FRAME, NOTHING, FRAME],
        );
        let mut ledger = OutputLedger { outstanding: 2 };
        assert_eq!(
            encode_frame(&mut port, &mut ledger),
            Ok(Encoded::Submitted {
                output_failure: None
            })
        );
        // Two were owed, one came out while full, the new frame went in, and
        // one more came out afterwards.
        assert_eq!(ledger.outstanding(), 1);
        assert_eq!(
            port.count(|call| matches!(call, Call::Submit { with_input: true })),
            3
        );
        assert_eq!(port.count(|call| *call == Call::Pause(Pause::Yield)), 2);
    }

    #[test]
    fn an_encoder_that_stays_full_drops_the_frame_after_the_bounded_retries() {
        let mut port = Script {
            submit_default: Some(AmfResult::InputFull),
            ..Script::default()
        };
        let mut ledger = OutputLedger { outstanding: 3 };
        assert_eq!(encode_frame(&mut port, &mut ledger), Ok(Encoded::Dropped));
        assert_eq!(
            port.count(|call| matches!(call, Call::Submit { .. })),
            MAX_SUBMIT_RETRIES as usize
        );
        // The frame did not go in: nothing new is owed.
        assert_eq!(ledger.outstanding(), 3);
    }

    #[test]
    fn a_failing_submit_ends_the_call_with_its_code() {
        let mut port = Script::new(&[AmfResult::InvalidFormat], &[]);
        let mut ledger = OutputLedger::default();
        assert_eq!(
            encode_frame(&mut port, &mut ledger),
            Err(EncodeFailure::Submit(AmfResult::InvalidFormat))
        );
        assert_eq!(port.calls, [Call::Submit { with_input: true }]);
    }

    #[test]
    fn a_failing_query_while_full_ends_the_call() {
        let mut port = Script::new(
            &[AmfResult::InputFull],
            &[(AmfResult::DirectxFailed, false)],
        );
        let mut ledger = OutputLedger { outstanding: 1 };
        assert_eq!(
            encode_frame(&mut port, &mut ledger),
            Err(EncodeFailure::Query(AmfResult::DirectxFailed))
        );
    }

    #[test]
    fn a_failing_query_after_the_submit_is_reported_and_clears_what_was_owed() {
        let mut port = Script::new(&[AmfResult::Ok], &[(AmfResult::Fail, false)]);
        let mut ledger = OutputLedger { outstanding: 4 };
        assert_eq!(
            encode_frame(&mut port, &mut ledger),
            Ok(Encoded::Submitted {
                output_failure: Some(AmfResult::Fail)
            })
        );
        assert_eq!(ledger.outstanding(), 0);
    }

    #[test]
    fn the_count_of_owed_outputs_is_clamped() {
        let mut ledger = OutputLedger::default();
        for _ in 0..100 {
            ledger.submitted();
        }
        assert_eq!(ledger.outstanding(), MAX_OUTSTANDING_OUTPUTS);
        ledger.reset();
        ledger.collected();
        assert_eq!(ledger.outstanding(), 0);
    }

    // ---- decoder ---------------------------------------------------------

    #[test]
    fn a_decoder_packet_goes_in_and_pictures_come_out() {
        let mut port = Script::new(&[AmfResult::Ok], &[FRAME, FRAME, NOTHING]);
        assert_eq!(decode_packet(&mut port), Ok(Decoded::Accepted));
        assert_eq!(port.count(|call| *call == Call::Query), 3);
    }

    #[test]
    fn need_more_input_counts_as_accepted() {
        let mut port = Script::new(&[AmfResult::NeedMoreInput], &[]);
        assert_eq!(decode_packet(&mut port), Ok(Decoded::Accepted));
    }

    #[test]
    fn a_full_decoder_gets_the_same_packet_again_after_output_was_taken() {
        let mut port = Script::new(
            &[
                AmfResult::InputFull,
                AmfResult::DecoderNoFreeSurfaces,
                AmfResult::Ok,
            ],
            // First retry: a picture comes out, so there is no wait. Second
            // retry: nothing comes out, so the loop waits.
            &[FRAME, NOTHING, NOTHING, NOTHING],
        );
        assert_eq!(decode_packet(&mut port), Ok(Decoded::Accepted));
        // Every submit carried the input: it was never taken before the last.
        assert_eq!(
            port.count(|call| matches!(call, Call::Submit { with_input: true })),
            3
        );
        assert_eq!(
            port.count(|call| matches!(call, Call::Submit { with_input: false })),
            0
        );
        assert_eq!(port.count(|call| *call == Call::Pause(Pause::Brief)), 1);
    }

    #[test]
    fn repeat_continues_the_decoder_without_input() {
        let mut port = Script::new(
            &[AmfResult::Repeat, AmfResult::Repeat, AmfResult::Ok],
            &[FRAME],
        );
        assert_eq!(decode_packet(&mut port), Ok(Decoded::Accepted));
        let submits: Vec<_> = port
            .calls
            .iter()
            .filter(|call| matches!(call, Call::Submit { .. }))
            .collect();
        assert_eq!(
            submits,
            [
                &Call::Submit { with_input: true },
                &Call::Submit { with_input: false },
                &Call::Submit { with_input: false },
            ]
        );
    }

    #[test]
    fn a_decoder_that_keeps_pushing_back_gives_up_after_the_bounded_retries() {
        let mut port = Script {
            submit_default: Some(AmfResult::InputFull),
            ..Script::default()
        };
        assert_eq!(decode_packet(&mut port), Ok(Decoded::Backpressured));
        assert_eq!(
            port.count(|call| matches!(call, Call::Submit { .. })),
            MAX_BACKPRESSURE_RETRIES as usize
        );
    }

    #[test]
    fn a_resolution_change_and_a_failure_lose_the_decoder() {
        let mut port = Script::new(&[AmfResult::ResolutionChanged], &[]);
        assert_eq!(
            decode_packet(&mut port),
            Err(DecoderLost::ResolutionChanged)
        );

        let mut port = Script::new(&[AmfResult::Fail], &[]);
        assert_eq!(
            decode_packet(&mut port),
            Err(DecoderLost::Submit(AmfResult::Fail))
        );

        let mut port = Script::new(
            &[AmfResult::Ok],
            &[FRAME, (AmfResult::DirectxFailed, false)],
        );
        assert_eq!(
            decode_packet(&mut port),
            Err(DecoderLost::Query(AmfResult::DirectxFailed))
        );

        let mut port = Script::new(&[AmfResult::Ok], &[(AmfResult::ResolutionChanged, false)]);
        assert_eq!(
            decode_packet(&mut port),
            Err(DecoderLost::ResolutionChanged)
        );
    }

    #[test]
    fn a_failure_while_polling_under_backpressure_stops_the_retries() {
        let mut port = Script::new(&[AmfResult::InputFull], &[(AmfResult::Fail, false)]);
        assert_eq!(
            decode_packet(&mut port),
            Err(DecoderLost::Query(AmfResult::Fail))
        );
        assert_eq!(port.count(|call| matches!(call, Call::Submit { .. })), 1);
    }

    #[test]
    fn one_round_of_polling_takes_a_bounded_number_of_pictures() {
        struct Endless(usize);
        impl Port for Endless {
            fn submit(&mut self, _with_input: bool) -> AmfResult {
                AmfResult::Ok
            }
            fn query(&mut self) -> (AmfResult, bool) {
                self.0 += 1;
                FRAME
            }
            fn pause(&mut self, _pause: Pause) {}
        }
        let mut port = Endless(0);
        assert_eq!(poll_outputs(&mut port), Ok(MAX_OUTPUTS_PER_POLL));
        assert_eq!(port.0, MAX_OUTPUTS_PER_POLL);
    }
}
