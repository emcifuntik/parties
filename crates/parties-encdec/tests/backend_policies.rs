//! The pure policy functions of the backend seams: AMF, Media Foundation
//! and VideoToolbox.
//!
//! In C++ these are file-local functions of `amf_encoder.cpp`,
//! `mft_encoder.cpp` and `video_encoder_macos.mm` without tests. These
//! tests are written from their behaviour.

use parties_encdec::backends::amf::{
    MIN_QUERY_TIMEOUT_MS, hevc_vbv_outside_reinit_ratio, query_timeout_ms_for_fps,
};
use parties_encdec::backends::media_foundation::vbv_bytes;
use parties_encdec::backends::video_toolbox::data_rate_limits;
use parties_encdec::rate_control::{STREAM_VBV_MIN_BITS, make_stream_cbr_rate_control};

// ── AMF ──────────────────────────────────────────────────────────────────

/// `outside_reinit_ratio`: beyond 1.5x, up or down, of the bitrate the VBV
/// was sized for. Exactly 1.5x is still inside.
#[test]
fn amf_hevc_reinit_beyond_one_and_a_half_times() {
    let sized_for = 4_000_000;
    assert!(!hevc_vbv_outside_reinit_ratio(sized_for, sized_for));
    // Up.
    assert!(!hevc_vbv_outside_reinit_ratio(5_999_999, sized_for));
    assert!(
        !hevc_vbv_outside_reinit_ratio(6_000_000, sized_for),
        "exactly 1.5x is inside"
    );
    assert!(hevc_vbv_outside_reinit_ratio(6_000_001, sized_for));
    assert!(hevc_vbv_outside_reinit_ratio(20_000_000, sized_for));
    // Down: 4 Mbps is beyond 1.5x of anything below 2.67 Mbps.
    assert!(!hevc_vbv_outside_reinit_ratio(2_666_667, sized_for));
    assert!(hevc_vbv_outside_reinit_ratio(2_666_666, sized_for));
    assert!(hevc_vbv_outside_reinit_ratio(800_000, sized_for));
}

#[test]
fn amf_hevc_reinit_is_symmetric() {
    for (a, b) in [
        (1, 2),
        (2, 3),
        (3, 2),
        (800_000, 2_000_000),
        (u32::MAX, 1),
        (0, 0),
        (0, 1),
    ] {
        assert_eq!(
            hevc_vbv_outside_reinit_ratio(a, b),
            hevc_vbv_outside_reinit_ratio(b, a),
            "{a} and {b}"
        );
    }
}

#[test]
fn amf_hevc_reinit_at_the_ends() {
    assert!(!hevc_vbv_outside_reinit_ratio(0, 0));
    assert!(hevc_vbv_outside_reinit_ratio(1, 0));
    assert!(hevc_vbv_outside_reinit_ratio(0, 1));
    assert!(!hevc_vbv_outside_reinit_ratio(u32::MAX, u32::MAX));
    assert!(hevc_vbv_outside_reinit_ratio(u32::MAX, u32::MAX / 2));
}

/// `query_timeout_ms_for_fps`: one frame interval rounded up, at least
/// 8 ms; 0 frames per second is taken as 30.
#[test]
fn amf_query_timeout_is_one_frame_interval() {
    assert_eq!(query_timeout_ms_for_fps(30), 34);
    assert_eq!(query_timeout_ms_for_fps(60), 17);
    assert_eq!(query_timeout_ms_for_fps(24), 42);
    assert_eq!(query_timeout_ms_for_fps(15), 67);
    assert_eq!(query_timeout_ms_for_fps(1), 1000);
    assert_eq!(query_timeout_ms_for_fps(0), query_timeout_ms_for_fps(30));
}

#[test]
fn amf_query_timeout_has_a_floor() {
    assert_eq!(query_timeout_ms_for_fps(120), 9);
    assert_eq!(query_timeout_ms_for_fps(125), 8);
    assert_eq!(query_timeout_ms_for_fps(144), MIN_QUERY_TIMEOUT_MS);
    assert_eq!(query_timeout_ms_for_fps(240), MIN_QUERY_TIMEOUT_MS);
    assert_eq!(query_timeout_ms_for_fps(1001), MIN_QUERY_TIMEOUT_MS);
    assert_eq!(query_timeout_ms_for_fps(u32::MAX), MIN_QUERY_TIMEOUT_MS);
}

// ── Media Foundation ─────────────────────────────────────────────────────

/// `vbv_bytes`: `CODECAPI_AVEncCommonBufferSize` is in bytes.
#[test]
fn media_foundation_vbv_is_in_bytes() {
    let rate_control = make_stream_cbr_rate_control(6_000_000, 30);
    assert_eq!(rate_control.vbv_buffer_size, 400_000);
    assert_eq!(vbv_bytes(&rate_control), 50_000);
    // The floor of the policy, in bytes.
    assert_eq!(
        vbv_bytes(&make_stream_cbr_rate_control(0, 30)),
        STREAM_VBV_MIN_BITS / 8
    );
    assert_eq!(
        vbv_bytes(&make_stream_cbr_rate_control(u32::MAX, 1)),
        u32::MAX / 8
    );
}

// ── VideoToolbox ─────────────────────────────────────────────────────────

/// `apply_rate_limits`: the VBV over its own duration, and the bitrate
/// over one second.
#[test]
fn video_toolbox_windows_follow_the_stream_policy() {
    let limits = data_rate_limits(6_000_000, 30).expect("a bitrate");
    // 400 000 bits of VBV: 50 000 bytes over two frame intervals.
    assert_eq!(limits.vbv_bytes, 50_000);
    assert!((limits.vbv_seconds - 2.0 / 30.0).abs() < 1e-9);
    assert_eq!(limits.second_bytes, 750_000);
    assert!((limits.second_seconds - 1.0).abs() < f64::EPSILON);
}

/// At the floor of the VBV the short window is longer than two frame
/// intervals: the floor is there so that a keyframe fits at all.
#[test]
fn video_toolbox_short_window_at_the_vbv_floor() {
    let limits = data_rate_limits(200_000, 30).expect("a bitrate");
    assert_eq!(limits.vbv_bytes, (STREAM_VBV_MIN_BITS / 8).cast_signed());
    assert!((limits.vbv_seconds - 0.25).abs() < 1e-9);
    assert_eq!(limits.second_bytes, 25_000);
}

#[test]
fn video_toolbox_frame_rate_zero_is_30() {
    assert_eq!(
        data_rate_limits(2_000_000, 0),
        data_rate_limits(2_000_000, 30)
    );
}

/// Where the C++ divides by zero or wraps a 32-bit signed number.
#[test]
fn video_toolbox_ends_of_the_input() {
    assert_eq!(data_rate_limits(0, 30), None);
    let limits = data_rate_limits(u32::MAX, 1).expect("a bitrate");
    assert_eq!(limits.vbv_bytes, (u32::MAX / 8).cast_signed());
    assert_eq!(limits.second_bytes, (u32::MAX / 8).cast_signed());
    assert!(limits.vbv_seconds.is_finite() && limits.vbv_seconds > 0.0);
    let limits = data_rate_limits(1, u32::MAX).expect("a bitrate");
    assert!(limits.vbv_seconds.is_finite());
    assert_eq!(limits.second_bytes, 0);
}
