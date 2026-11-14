//! The stream rate control. Port of `tests/video_rate_control_test.cpp`:
//! the same inputs and the same expectations.
//!
//! The C++ test is one `main` with its checks in blocks, each under a
//! comment. Here every block is a test, named after what its comment says;
//! the message of each C++ `expect` is the message of its assertion.

use parties_encdec::rate_control::{
    STREAM_VBV_FRAMES, STREAM_VBV_MIN_BITS, StreamRateControl, make_stream_cbr_rate_control,
};

/// C++ `is_cbr`: the CBR invariants that hold for every input. Peak equals
/// average, the VBV starts full, and the per-frame cap equals the VBV.
fn is_cbr(rc: &StreamRateControl, bitrate: u32) -> bool {
    rc.average_bitrate == bitrate
        && rc.peak_bitrate == bitrate
        && rc.vbv_initial_delay == rc.vbv_buffer_size
        && rc.max_frame_bits == rc.vbv_buffer_size
}

// The `static_assert`s of the C++ test: the policy is usable in constant
// expressions.
const _: () = assert!(make_stream_cbr_rate_control(2_000_000, 30).vbv_buffer_size == 133_332);
const _: () = assert!(make_stream_cbr_rate_control(2_000_000, 30).peak_bitrate == 2_000_000);

/// C++ "Two frame intervals at the target rate: bitrate / fps * 2."
#[test]
fn two_frame_intervals_at_the_target_rate() {
    struct Case {
        bitrate: u32,
        fps: u32,
        vbv: u32,
        name: &'static str,
    }
    let cases = [
        // 66'666 bits per frame
        Case {
            bitrate: 2_000_000,
            fps: 30,
            vbv: 133_332,
            name: "2 Mbps @ 30 fps",
        },
        // 33'333 bits per frame
        Case {
            bitrate: 2_000_000,
            fps: 60,
            vbv: 66_666,
            name: "2 Mbps @ 60 fps",
        },
        Case {
            bitrate: 6_000_000,
            fps: 30,
            vbv: 400_000,
            name: "6 Mbps @ 30 fps",
        },
        Case {
            bitrate: 8_000_000,
            fps: 60,
            vbv: 266_666,
            name: "8 Mbps @ 60 fps",
        },
        Case {
            bitrate: 20_000_000,
            fps: 60,
            vbv: 666_666,
            name: "20 Mbps @ 60 fps",
        },
        Case {
            bitrate: 20_000_000,
            fps: 120,
            vbv: 333_332,
            name: "20 Mbps @ 120 fps",
        },
        Case {
            bitrate: 750_000,
            fps: 30,
            vbv: 50_000,
            name: "750 kbps @ 30 fps (exactly at the floor)",
        },
    ];
    for case in &cases {
        let rc = make_stream_cbr_rate_control(case.bitrate, case.fps);
        assert!(is_cbr(&rc, case.bitrate), "{}", case.name);
        assert_eq!(rc.vbv_buffer_size, case.vbv, "{}", case.name);
        assert!(
            rc.vbv_buffer_size == (case.bitrate / case.fps) * STREAM_VBV_FRAMES
                || rc.vbv_buffer_size == STREAM_VBV_MIN_BITS,
            "{}",
            case.name
        );
    }
}

/// C++ "Floor: two frame intervals below 50 kbit are raised to the floor."
#[test]
fn floor() {
    // 13'332 bits
    let low = make_stream_cbr_rate_control(200_000, 30);
    assert!(is_cbr(&low, 200_000), "200 kbps @ 30 fps is CBR");
    assert_eq!(
        low.vbv_buffer_size, STREAM_VBV_MIN_BITS,
        "VBV floor at 200 kbps @ 30 fps"
    );
    // 33'332 bits
    let low_fast = make_stream_cbr_rate_control(1_000_000, 60);
    assert!(is_cbr(&low_fast, 1_000_000), "1 Mbps @ 60 fps is CBR");
    assert_eq!(
        low_fast.vbv_buffer_size, STREAM_VBV_MIN_BITS,
        "VBV floor at 1 Mbps @ 60 fps"
    );
    let zero = make_stream_cbr_rate_control(0, 30);
    assert!(
        zero.average_bitrate == 0
            && zero.peak_bitrate == 0
            && zero.vbv_buffer_size == STREAM_VBV_MIN_BITS,
        "bitrate 0 keeps the VBV floor"
    );
}

/// C++ "Just above the floor the VBV tracks the frame interval again."
#[test]
fn just_above_the_floor() {
    // 52'000 bits
    let above_floor = make_stream_cbr_rate_control(780_000, 30);
    assert_eq!(
        above_floor.vbv_buffer_size, 52_000,
        "VBV above the floor follows 2 frames"
    );
}

/// C++ "A keyframe can never take more than two frame intervals of link
/// time (above the floor): max_frame_bits / bitrate <= 2 / fps."
#[test]
fn keyframe_within_two_frame_intervals_sweep() {
    for fps in [15_u32, 24, 30, 60, 120, 144] {
        for bitrate in (1_000_000..=20_000_000_u32).step_by(500_000) {
            let rc = make_stream_cbr_rate_control(bitrate, fps);
            assert!(is_cbr(&rc, bitrate), "sweep: CBR invariants");
            if rc.vbv_buffer_size > STREAM_VBV_MIN_BITS {
                assert!(
                    u64::from(rc.max_frame_bits) * u64::from(fps)
                        <= u64::from(bitrate) * u64::from(STREAM_VBV_FRAMES),
                    "sweep: max frame within two frame intervals"
                );
            }
            assert!(
                rc.vbv_buffer_size >= STREAM_VBV_MIN_BITS,
                "sweep: VBV floor"
            );
        }
    }
}

/// C++ "Saturation: UINT32_MAX at 30 fps fits; at 1 fps two frame
/// intervals overflow uint32 and must saturate instead of wrapping."
#[test]
fn saturation() {
    let max_u32 = u32::MAX;
    let saturated = make_stream_cbr_rate_control(max_u32, 30);
    assert!(is_cbr(&saturated, max_u32), "UINT32_MAX @ 30 fps is CBR");
    assert_eq!(
        saturated.vbv_buffer_size,
        (max_u32 / 30) * STREAM_VBV_FRAMES,
        "UINT32_MAX @ 30 fps VBV"
    );
    let saturated_slow = make_stream_cbr_rate_control(max_u32, 1);
    assert!(
        is_cbr(&saturated_slow, max_u32),
        "UINT32_MAX @ 1 fps is CBR"
    );
    assert_eq!(
        saturated_slow.vbv_buffer_size, max_u32,
        "UINT32_MAX @ 1 fps VBV saturates"
    );
    assert_eq!(
        saturated_slow.max_frame_bits, max_u32,
        "UINT32_MAX @ 1 fps frame cap saturates"
    );
}

/// C++ "fps 0 falls back to 30 fps."
#[test]
fn fps_zero_falls_back_to_30() {
    let fallback = make_stream_cbr_rate_control(2_000_000, 0);
    let normal = make_stream_cbr_rate_control(2_000_000, 30);
    assert_eq!(fallback, normal, "fps 0 falls back to the 30 fps policy");
}

// Not in the C++ test.

/// `saturate_u32` at its edges.
#[test]
fn saturate_u32_edges() {
    use parties_encdec::rate_control::saturate_u32;
    assert_eq!(saturate_u32(0), 0);
    assert_eq!(saturate_u32(u64::from(u32::MAX)), u32::MAX);
    assert_eq!(saturate_u32(u64::from(u32::MAX) + 1), u32::MAX);
    assert_eq!(saturate_u32(u64::MAX), u32::MAX);
}

/// Nothing panics at the ends of the inputs.
#[test]
fn extremes_do_not_panic() {
    for bitrate in [0, 1, STREAM_VBV_MIN_BITS, u32::MAX - 1, u32::MAX] {
        for fps in [0, 1, 2, 30, u32::MAX - 1, u32::MAX] {
            let rc = make_stream_cbr_rate_control(bitrate, fps);
            assert!(is_cbr(&rc, bitrate));
            assert!(rc.vbv_buffer_size >= STREAM_VBV_MIN_BITS);
        }
    }
}
