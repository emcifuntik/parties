//! Encode a synthetic moving picture with NVENC, decode the bitstream with
//! this crate's decoder, and measure: quality against the input, bitrate
//! against the target, a keyframe on request, a bitrate change without a
//! new session.
//!
//! Run with `cargo test -p parties-nvcodec --test roundtrip -- --ignored
//! --nocapture --test-threads 1` on a machine with an NVIDIA GPU; each test
//! prints one line of numbers.

mod common;

use std::time::{Duration, Instant};

use common::{MovingPicture, Quality, bitrate, squared_error};
use parties_nvcodec::cuda::Cuda;
use parties_nvcodec::nvdec::{Cuvid, HostDecoder};
use parties_nvcodec::nvenc::{
    BufferFormat, ConstantBitrate, EncoderConfig, FrameRate, Input, Nvenc, Picture, Tuning,
};
use parties_nvcodec::{Codec, Error};

const FPS: u32 = 60;
/// Frames per run: the task asks for at least 120.
const FRAMES: usize = 150;
/// The frame a keyframe is asked for at.
const KEYFRAME_AT: usize = 60;
/// The frame the bitrate is halved at.
const BITRATE_CHANGE_AT: usize = 90;
/// Frames after a bitrate change that are not counted: the rate control
/// needs a few to settle.
const SETTLE_FRAMES: usize = 10;
/// The policy of `encdec/include/encdec/rate_control.h`: a buffer of two
/// frame intervals, and never less than 50 kbit.
const VBV_FRAMES: u32 = 2;
const VBV_FLOOR_BITS: u32 = 50_000;

fn rate(bits_per_second: u32) -> ConstantBitrate {
    ConstantBitrate::with_buffer_of_frames(
        bits_per_second,
        FrameRate::fps(FPS),
        VBV_FRAMES,
        VBV_FLOOR_BITS,
    )
}

fn roundtrip(codec: Codec, width: u32, height: u32, target: u32) -> Result<(), Error> {
    let cuda = Cuda::load()?;
    let context = cuda.create_context(&cuda.device(0)?)?;
    let nvenc = Nvenc::load()?;
    let session = nvenc.open_session_cuda(&context)?;
    assert!(
        session.codecs()?.contains(&codec),
        "this GPU does not encode {codec}"
    );

    let config = EncoderConfig::low_latency(
        codec,
        width,
        height,
        FrameRate::fps(FPS),
        rate(target),
        // The interval of the C++ encoder: two minutes. No periodic
        // keyframe falls into the run, so the one that is asked for stands
        // out.
        FPS * 120,
    );
    let mut encoder = session.into_encoder(&config)?;
    let mut input = encoder.create_input_buffer(BufferFormat::Nv12)?;
    let mut output = encoder.create_bitstream_buffer()?;

    let cuvid = Cuvid::load(&cuda)?;
    let mut decoder = HostDecoder::new(&cuvid, &context, codec)?;

    let mut picture = MovingPicture::new(width as usize, height as usize);
    let mut quality = Quality::default();
    let mut sizes = Vec::with_capacity(FRAMES);
    let mut keyframes = Vec::new();
    let mut encode_time = Duration::ZERO;
    let mut decode_time = Duration::ZERO;
    let mut access_unit = Vec::new();
    let (w, h) = (width as usize, height as usize);

    for frame in 0..FRAMES {
        if frame == BITRATE_CHANGE_AT {
            encoder.set_bitrate(rate(target / 2))?;
            assert_eq!(encoder.config().rate_control.bitrate, target / 2);
        }
        picture.draw(frame);
        input.write_nv12(&picture.luma, w, &picture.chroma, w)?;

        let started = Instant::now();
        let bitstream = encoder.encode(
            Input::Buffer(&input),
            &mut output,
            &Picture {
                timestamp: frame as u64,
                force_keyframe: frame == KEYFRAME_AT,
            },
        )?;
        encode_time += started.elapsed();
        assert_eq!(bitstream.timestamp(), frame as u64);
        assert!(!bitstream.is_empty(), "frame {frame} has no bitstream");
        if bitstream.is_keyframe() {
            keyframes.push(frame);
        }
        sizes.push(bitstream.len() as u64);
        // The one copy of the encode path.
        access_unit.clear();
        access_unit.extend_from_slice(&bitstream);
        drop(bitstream);

        let mut delivered = 0;
        let mut comparing = Duration::ZERO;
        let started = Instant::now();
        decoder.decode(&access_unit, frame as i64, |decoded| {
            let compare_started = Instant::now();
            delivered += 1;
            assert_eq!((decoded.width, decoded.height), (width, height));
            assert_eq!(decoded.timestamp, frame as i64);
            let luma = squared_error(decoded.luma, w, &picture.luma, w, w, h);
            let chroma = squared_error(
                decoded.chroma,
                decoded.chroma_stride,
                &picture.chroma,
                w,
                w,
                h / 2,
            );
            quality.add(luma, (w * h) as u64, chroma, (w * h / 2) as u64);
            comparing += compare_started.elapsed();
        })?;
        // The comparison runs inside the callback; it is not decoding.
        decode_time += started.elapsed() - comparing;
        assert_eq!(
            delivered, 1,
            "frame {frame} did not come out of the decoder at once"
        );
    }

    let stats = decoder.stats();
    let before: u64 = sizes[..BITRATE_CHANGE_AT].iter().sum();
    let after: u64 = sizes[BITRATE_CHANGE_AT + SETTLE_FRAMES..].iter().sum();
    let rate_before = bitrate(before, BITRATE_CHANGE_AT as u64, FPS);
    let rate_after = bitrate(
        after,
        (FRAMES - BITRATE_CHANGE_AT - SETTLE_FRAMES) as u64,
        FPS,
    );
    let largest = *sizes.iter().max().expect("frames") * 8;
    let tuning = match encoder.tuning() {
        Tuning::UltraLowLatency => "ultra-low-latency",
        Tuning::LowLatency => "low-latency",
        _ => "other",
    };
    println!(
        "{codec} {width}x{height}: PSNR Y {:.2} dB (worst frame {:.2}), UV {:.2} dB | \
         bitrate {:.0} kbit/s of {} target ({:.1} %), after change {:.0} kbit/s of {} ({:.1} %) | \
         largest frame {} kbit, buffer {} kbit | keyframes at {:?} | tuning {tuning} | \
         sequences {} (decoder created {}, reused {}) | encode {:.2} ms, decode {:.2} ms per frame",
        quality.luma(),
        quality.worst_luma(),
        quality.chroma(),
        rate_before / 1000.0,
        target / 1000,
        rate_before / f64::from(target) * 100.0,
        rate_after / 1000.0,
        target / 2000,
        rate_after / f64::from(target / 2) * 100.0,
        largest / 1000,
        rate(target).buffer_bits / 1000,
        keyframes,
        stats.sequences,
        stats.decoder_creations,
        stats.decoder_reuses,
        encode_time.as_secs_f64() * 1000.0 / FRAMES as f64,
        decode_time.as_secs_f64() * 1000.0 / FRAMES as f64,
    );

    // Every picture came back, and the decoder was built once: the headers
    // repeated with the forced keyframe were recognised as a repetition.
    assert_eq!(quality.frames(), FRAMES as u64);
    assert_eq!(stats.frames, FRAMES as u64);
    assert_eq!(stats.host_copies, FRAMES as u64);
    assert_eq!(stats.gpu_copies, 0);
    assert_eq!(stats.decoder_creations, 1);
    assert_eq!(
        stats.sequences,
        stats.decoder_creations + stats.decoder_reuses
    );
    // A keyframe starts the stream and one arrives when asked, nowhere else.
    assert_eq!(keyframes, [0, KEYFRAME_AT]);
    // The decoded pictures are the input, to the quality the bitrate buys.
    assert!(quality.luma() > 28.0, "luma PSNR {:.2} dB", quality.luma());
    assert!(
        quality.chroma() > 35.0,
        "chroma PSNR {:.2} dB",
        quality.chroma()
    );
    // Constant bitrate without filler: the target is a ceiling the encoder
    // comes close to on a picture that needs the bits.
    assert!(
        rate_before <= f64::from(target) * 1.05 && rate_before >= f64::from(target) * 0.70,
        "bitrate {rate_before:.0} against a target of {target}"
    );
    // The change took effect without a new session and without a keyframe.
    let halved = f64::from(target / 2);
    assert!(
        rate_after <= halved * 1.05 && rate_after >= halved * 0.70,
        "bitrate {rate_after:.0} against a target of {halved}"
    );
    Ok(())
}

macro_rules! roundtrips {
    ($( $name:ident: $codec:expr, $width:expr, $height:expr, $bitrate:expr; )*) => {
        $(
            #[test]
            #[ignore = "needs an NVIDIA GPU"]
            fn $name() {
                roundtrip($codec, $width, $height, $bitrate).expect("the round trip");
            }
        )*
    };
}

roundtrips! {
    h264_1280x720: Codec::H264, 1280, 720, 4_000_000;
    h264_2560x1440: Codec::H264, 2560, 1440, 12_000_000;
    hevc_1280x720: Codec::Hevc, 1280, 720, 4_000_000;
    hevc_2560x1440: Codec::Hevc, 2560, 1440, 12_000_000;
    av1_1280x720: Codec::Av1, 1280, 720, 4_000_000;
    av1_2560x1440: Codec::Av1, 2560, 1440, 12_000_000;
}
