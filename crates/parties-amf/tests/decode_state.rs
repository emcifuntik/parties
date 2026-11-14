//! The port of `tests/amf_decode_state_test.cpp`: how the result of
//! `SubmitInput` on a decoder is classified.

use parties_amf::{AmfResult, SubmitDisposition, classify_submit_result};

#[test]
fn ok_is_accepted() {
    assert_eq!(
        classify_submit_result(AmfResult::Ok),
        SubmitDisposition::Accepted
    );
}

#[test]
fn need_more_input_is_accepted() {
    assert_eq!(
        classify_submit_result(AmfResult::NeedMoreInput),
        SubmitDisposition::Accepted
    );
}

#[test]
fn input_full_retries_the_same_input() {
    assert_eq!(
        classify_submit_result(AmfResult::InputFull),
        SubmitDisposition::RetrySameInput
    );
}

#[test]
fn no_free_surfaces_retries_the_same_input() {
    assert_eq!(
        classify_submit_result(AmfResult::DecoderNoFreeSurfaces),
        SubmitDisposition::RetrySameInput
    );
}

#[test]
fn repeat_retries_without_input() {
    assert_eq!(
        classify_submit_result(AmfResult::Repeat),
        SubmitDisposition::RetryWithoutInput
    );
}

#[test]
fn resolution_changed_is_reported_as_such() {
    assert_eq!(
        classify_submit_result(AmfResult::ResolutionChanged),
        SubmitDisposition::ResolutionChanged
    );
}

#[test]
fn fail_is_fatal() {
    assert_eq!(
        classify_submit_result(AmfResult::Fail),
        SubmitDisposition::Fatal
    );
}

#[test]
fn invalid_data_type_is_fatal() {
    assert_eq!(
        classify_submit_result(AmfResult::InvalidDataType),
        SubmitDisposition::Fatal
    );
}

/// Beyond the C++ test: the classification is total. Every code the headers
/// define, and codes they do not, land in exactly the classes above.
#[test]
fn every_other_code_is_fatal() {
    let handled = [
        AmfResult::Ok,
        AmfResult::NeedMoreInput,
        AmfResult::InputFull,
        AmfResult::DecoderNoFreeSurfaces,
        AmfResult::Repeat,
        AmfResult::ResolutionChanged,
    ];
    for &code in AmfResult::KNOWN {
        if !handled.contains(&code) {
            assert_eq!(
                classify_submit_result(code),
                SubmitDisposition::Fatal,
                "{code}"
            );
        }
    }
    for raw in [-1, 46, 1000, i32::MAX, i32::MIN] {
        assert_eq!(
            classify_submit_result(AmfResult::from_raw(raw)),
            SubmitDisposition::Fatal
        );
    }
}

/// The C++ test passes the enumerators of `AMF/core/Result.h`; this pins the
/// numbers behind the names the classification depends on.
#[test]
fn the_codes_have_the_numbers_of_the_header() {
    assert_eq!(AmfResult::Ok.raw(), 0);
    assert_eq!(AmfResult::Fail.raw(), 1);
    assert_eq!(AmfResult::Repeat.raw(), 24);
    assert_eq!(AmfResult::InputFull.raw(), 25);
    assert_eq!(AmfResult::ResolutionChanged.raw(), 26);
    assert_eq!(AmfResult::InvalidDataType.raw(), 28);
    assert_eq!(AmfResult::DecoderNoFreeSurfaces.raw(), 35);
    assert_eq!(AmfResult::NeedMoreInput.raw(), 44);
}
