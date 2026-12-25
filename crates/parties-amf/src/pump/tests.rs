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
fn outputs_that_are_late_are_collected_without_a_frame() {
    let mut ledger = OutputLedger { outstanding: 3 };
    // Two are done, and the third is not: one empty answer ends it.
    let mut port = Script::new(&[], &[FRAME, FRAME, NOTHING, FRAME]);
    assert_eq!(collect_owed(&mut port, &mut ledger, MAX_EMPTY_POLLS), None);
    assert_eq!(ledger.outstanding(), 1);
    assert_eq!(port.calls, [Call::Query; 3]);

    assert_eq!(collect_owed(&mut port, &mut ledger, MAX_EMPTY_POLLS), None);
    assert_eq!(ledger.outstanding(), 0);
    // Nothing is owed: the encoder is not asked.
    port.calls.clear();
    assert_eq!(collect_owed(&mut port, &mut ledger, MAX_EMPTY_POLLS), None);
    assert_eq!(port.calls, []);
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
