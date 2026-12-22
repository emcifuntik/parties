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
use parties_encdec::backends::video_toolbox::RateGuard;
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

/// A stream at its rate, and a quarter above it, loses no frame; neither
/// does one that begins with a keyframe of most of a second.
#[test]
fn video_toolbox_guard_leaves_a_stream_near_its_rate_alone() {
    for share in [1.0, 1.2] {
        let mut guard = RateGuard::new(6_000_000);
        guard.sent(600_000);
        for frame in 0..3_000_i64 {
            assert!(guard.admits(frame * 33_333), "{share}: frame {frame}");
            guard.sent((25_000.0 * share) as usize);
        }
    }
}

/// What takes ten times the rate comes out at the rate, with a second of it
/// in advance at the most and one frame.
#[test]
fn video_toolbox_guard_bounds_what_cannot_be_made_small() {
    let mut guard = RateGuard::new(6_000_000);
    let mut bytes = 0_usize;
    let mut longest = 0;
    let mut out = 0;
    for frame in 0..300_i64 {
        if guard.admits(frame * 33_333) {
            guard.sent(250_000);
            bytes += 250_000;
            out = 0;
        } else {
            out += 1;
            longest = longest.max(out);
        }
    }
    // Ten seconds at a quarter above the rate, and the second in advance.
    assert!(bytes <= 750_000 * 14, "{bytes}");
    assert!(bytes >= 750_000 * 10, "{bytes}");
    assert!(longest <= 9, "{longest} frames in a row");
}

/// A lower rate counts from the moment it is set, and time that goes
/// backwards counts for nothing.
#[test]
fn video_toolbox_guard_follows_the_rate_and_the_clock() {
    let mut guard = RateGuard::new(8_000_000);
    guard.sent(900_000);
    assert!(guard.admits(0));
    guard.set_bitrate(1_000_000);
    assert!(!guard.admits(0));
    assert!(!guard.admits(-5_000_000));
    assert!(!guard.admits(4_900_000));
    assert!(guard.admits(5_000_000));
}
