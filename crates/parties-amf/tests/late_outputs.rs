//! Whether a real AMD driver can be asked for finished frames without being
//! given another. Ignored by default; run it on a machine with an AMD GPU:
//!
//! ```text
//! cargo test -p parties-amf --test late_outputs -- --ignored --nocapture
//! ```

#![cfg(all(windows, not(parties_amf_stub)))]

use std::time::{Duration, Instant};

use parties_amf::{
    AmfResult, Codec, DxVersion, Encoder, EncoderConfig, Error, MemoryType, PlaneType, Rate,
    RateControl, Runtime, SurfaceFormat,
};

const WIDTH: u32 = 1280;
const HEIGHT: u32 = 720;
const FPS: u32 = 60;
const FRAMES: i64 = 4;
const BITRATE: u32 = 4_000_000;

/// The frames are given to the component itself: `Encoder::encode` waits for
/// each, and a card that is free is done with it by then.
#[test]
#[ignore = "needs an AMD GPU"]
fn frames_inside_come_out_when_asked_without_another_frame() {
    let runtime = match Runtime::load() {
        Ok(runtime) => runtime,
        Err(Error::NotAvailable(reason)) => {
            println!("AMF is not available on this machine: {reason}");
            return;
        }
        Err(other) => panic!("loading AMF failed: {other}"),
    };
    let context = runtime.create_context().expect("CreateContext");
    context
        .init_dx11(None, DxVersion::Dx11_0)
        .expect("InitDX11 on AMF's own device");
    let mut config = EncoderConfig::low_latency(
        Codec::H264,
        WIDTH,
        HEIGHT,
        Rate::new(FPS, 1),
        RateControl::cbr(BITRATE, 2 * BITRATE / FPS),
        FPS * 120,
    );
    config.input_format = SurfaceFormat::Nv12;
    let encoder = Encoder::open(&context, &config).expect("an encoder");

    for frame in 0..FRAMES {
        let mut surface = context
            .alloc_surface(MemoryType::Host, SurfaceFormat::Nv12, WIDTH, HEIGHT)
            .expect("a surface");
        for (plane, rows) in [(PlaneType::Y, HEIGHT), (PlaneType::Uv, HEIGHT / 2)] {
            let mut plane = surface.plane_mut(plane).expect("a plane");
            for y in 0..rows {
                plane.row_mut(y).expect("a row").fill(128);
            }
        }
        surface.set_pts(frame);
        let result = encoder.component().submit_input(&surface);
        assert_eq!(result, AmfResult::Ok);
    }

    let mut units = Vec::new();
    let from = Instant::now();
    while units.len() < FRAMES as usize && from.elapsed() < Duration::from_secs(1) {
        let asked = Instant::now();
        let (result, unit) = encoder.component().query_output();
        println!("{result:?} after {:?}", asked.elapsed());
        units.extend(unit.map(|unit| unit.pts()));
    }
    assert_eq!(units, (0..FRAMES).collect::<Vec<_>>());
    // With nothing inside, a query takes its wait: the backend asks only
    // for frames that are.
    let asked = Instant::now();
    let (result, unit) = encoder.component().query_output();
    println!("nothing inside: {result:?} after {:?}", asked.elapsed());
    assert!(unit.is_none());
}
