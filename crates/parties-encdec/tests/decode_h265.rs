//! H.265 on the hardware: NVENC makes the stream, NVDEC, Media Foundation
//! and AMF decode it, at 2160 and at 1080 lines (Media Foundation at 1792
//! and 1080: it refuses 2160).
//!
//! There is no software H.265 decoder to compare with
//! (`parties_encdec::backends`), so every picture is compared with the
//! pattern it was encoded from (a floor in dB, as the other GPU tests do
//! against their source), and the pictures of Media Foundation and AMF
//! with NVDEC's picture of the same frame (the bitstream defines the
//! picture exactly: the decoders should agree). The mean decode time per
//! access unit is printed, and so is how long the probe of a client takes
//! ([`Registry::probe_hardware_decoder`]).
//!
//! Every test here needs an NVIDIA graphics card (the stream is made with
//! NVENC) and is ignored. A failure names the step: making the encoder or
//! decoder ("creation"), the first picture ("first frame"), a later decode
//! ("decode"), or a picture that is too far from its source or from
//! NVDEC's ("mismatch").

#[cfg(windows)]
mod gpu_common;

#[cfg(windows)]
mod gpu {
    use std::collections::HashMap;
    use std::time::{Duration, Instant};

    use super::gpu_common::{
        STEP, bgra, config, device, encode_textures, i420_of, in_memory, psnr,
    };
    use parties_encdec::backends::amf::AmfDecoder;
    use parties_encdec::backends::media_foundation::MftDecoder;
    use parties_encdec::backends::nvidia::{NvdecDecoder, NvencEncoder};
    use parties_encdec::{
        Codec, CreateError, DecoderConfig, EncodedFrame, I420Frame, Registry, VideoDecoder,
    };

    const FRAMES: u32 = 30;
    /// What a picture must keep of its source: NVENC at the bitrates below
    /// on the moving gradient of the pattern.
    const SOURCE_FLOOR_DB: f64 = 30.0;
    /// How close two decoders' pictures of one frame must be: equal, but
    /// for a decoder that rounds its output differently.
    const MATCH_DB: f64 = 45.0;

    /// The two sizes, with their bitrates.
    const SIZES: [(u32, u32, u32); 2] = [(3840, 2160, 20_000_000), (1920, 1080, 8_000_000)];

    /// How many pictures must come out of a stream of `units` access units:
    /// two thirds, as in `tests/decode_4k.rs` (a decoder may hold a few
    /// back at the end of a stream that is not flushed).
    const fn enough(units: usize) -> usize {
        let two_thirds = units * 2 / 3;
        if two_thirds == 0 { 1 } else { two_thirds }
    }

    /// An H.265 stream of the pattern, made with NVENC.
    fn nvenc_stream(width: u32, height: u32, bitrate: u32) -> Vec<EncodedFrame> {
        let device = device();
        let mut encoder = NvencEncoder::new(
            &config(&device, width, height, bitrate, Codec::H265),
            Codec::H265,
        )
        .unwrap_or_else(|error| panic!("NVENC H.265 {height}: creation failed: {error}"));
        let units = encode_textures(&mut encoder, &device, (width, height), FRAMES, |i| i == 0);
        assert!(
            units.iter().all(|unit| unit.codec == Codec::H265),
            "NVENC H.265 {height}: every unit is H.265"
        );
        assert!(
            units.first().is_some_and(|unit| unit.keyframe),
            "NVENC H.265 {height}: the stream starts with a keyframe"
        );
        let bytes: usize = units.iter().map(|unit| unit.data.len()).sum();
        println!(
            "NVENC H.265 {width}x{height}: {} access units, {bytes} bytes",
            units.len()
        );
        units
    }

    /// The luma of the pattern's frame `index` in BT.709, limited range.
    fn luma_709(width: u32, height: u32, index: u32) -> Vec<u8> {
        bgra(width, height, index)
            .chunks_exact(4)
            .map(|pixel| {
                let (b, g, r) = (
                    f64::from(pixel[0]),
                    f64::from(pixel[1]),
                    f64::from(pixel[2]),
                );
                let y = 16.0 + (0.2126 * r + 0.7152 * g + 0.0722 * b) * 219.0 / 255.0;
                y.round().clamp(0.0, 255.0) as u8
            })
            .collect()
    }

    /// How far a decoded picture of frame `index` is from its source, in
    /// dB of luma. NVENC converts its BGRA input with BT.601 below HD and
    /// with BT.709 from 720 lines on (seen here: the pattern's green comes
    /// out at 171 in a 1080-line stream, where BT.601 makes 144), so the
    /// source is taken in the matrix that is closer.
    fn source_psnr(decoded: &I420Frame, index: u32) -> f64 {
        let (width, height) = (decoded.width(), decoded.height());
        let bt601 = psnr(
            &i420_of(&bgra(width, height, index), width, height),
            decoded,
        );
        let luma = luma_709(width, height, index);
        let w = width as usize;
        let mut squared = 0_f64;
        for (row, line) in luma.chunks_exact(w).enumerate() {
            for (col, expected) in line.iter().enumerate() {
                let got = f64::from(decoded.y()[row * w + col]);
                squared += (f64::from(*expected) - got).powi(2);
            }
        }
        let mse = squared / luma.len() as f64;
        let bt709 = if mse == 0.0 {
            99.0
        } else {
            10.0 * (255.0 * 255.0 / mse).log10()
        };
        bt601.max(bt709)
    }

    /// The pictures one decoder made of a stream, by timestamp.
    struct Decoded {
        pictures: HashMap<i64, I420Frame>,
    }

    /// Decodes `units` with what `make` makes, checks every picture
    /// against its source, and prints the mean decode time.
    fn decode(
        name: &str,
        units: &[EncodedFrame],
        (width, height): (u32, u32),
        make: impl FnOnce(&DecoderConfig) -> Result<Box<dyn VideoDecoder>, CreateError>,
    ) -> Decoded {
        assert!(!units.is_empty(), "{name}: the stream is empty");
        let config = DecoderConfig {
            width,
            height,
            ..DecoderConfig::new(Codec::H265)
        };
        let started = Instant::now();
        let mut decoder =
            make(&config).unwrap_or_else(|error| panic!("{name}: creation failed: {error}"));
        println!(
            "{name}: {:?}, made in {:.1} ms",
            decoder.info(),
            started.elapsed().as_secs_f64() * 1000.0
        );
        let mut spent = Duration::ZERO;
        let mut pictures = HashMap::new();
        let mut worst = f64::INFINITY;
        for (index, unit) in units.iter().enumerate() {
            let started = Instant::now();
            let result = decoder.decode(unit);
            spent += started.elapsed();
            let step = if pictures.is_empty() {
                "first frame"
            } else {
                "decode"
            };
            let picture = result
                .unwrap_or_else(|error| panic!("{name}: {step}: unit {index} failed: {error}"));
            let Some(picture) = picture else { continue };
            assert_eq!(
                (picture.width, picture.height),
                (width, height),
                "{name}: {step}: the picture of unit {index} has the wrong size"
            );
            let decoded = in_memory(&picture.surface);
            let frame = u32::try_from(picture.timestamp / STEP).expect("a frame index");
            let db = source_psnr(&decoded, frame);
            assert!(
                db >= SOURCE_FLOOR_DB,
                "{name}: mismatch: the picture of frame {frame} is {db:.1} dB from its source"
            );
            worst = worst.min(db);
            pictures.insert(picture.timestamp, decoded);
        }
        assert!(
            !pictures.is_empty(),
            "{name}: first frame: no picture out of {} access units",
            units.len()
        );
        assert!(
            pictures.len() >= enough(units.len()),
            "{name}: decode: only {} pictures out of {} access units",
            pictures.len(),
            units.len()
        );
        let mean = spent / u32::try_from(units.len()).expect("a few units");
        println!(
            "{name}: {} pictures, the worst {worst:.1} dB from its source, mean decode time \
             {:.2} ms per access unit",
            pictures.len(),
            mean.as_secs_f64() * 1000.0
        );
        Decoded { pictures }
    }

    /// Compares the pictures of two decoders frame by frame.
    fn agree(name: &str, reference: &Decoded, other: &Decoded) {
        let mut compared = 0;
        let mut worst = f64::INFINITY;
        for (timestamp, picture) in &other.pictures {
            let Some(expected) = reference.pictures.get(timestamp) else {
                continue;
            };
            let db = psnr(expected, picture);
            assert!(
                db >= MATCH_DB,
                "{name}: mismatch: the picture at {timestamp} is {db:.1} dB from NVDEC's"
            );
            worst = worst.min(db);
            compared += 1;
        }
        assert!(
            compared >= enough(reference.pictures.len().min(other.pictures.len())),
            "{name}: only {compared} pictures in common with NVDEC"
        );
        println!("{name}: {compared} pictures agree with NVDEC's, the worst at {worst:.1} dB");
    }

    fn nvdec(config: &DecoderConfig) -> Result<Box<dyn VideoDecoder>, CreateError> {
        NvdecDecoder::new(config).map(|d| Box::new(d) as Box<dyn VideoDecoder>)
    }

    fn mf(config: &DecoderConfig) -> Result<Box<dyn VideoDecoder>, CreateError> {
        MftDecoder::new(config).map(|d| Box::new(d) as Box<dyn VideoDecoder>)
    }

    fn amf(config: &DecoderConfig) -> Result<Box<dyn VideoDecoder>, CreateError> {
        AmfDecoder::new(config).map(|d| Box::new(d) as Box<dyn VideoDecoder>)
    }

    fn nvdec_at(index: usize) {
        let (width, height, bitrate) = SIZES[index];
        let units = nvenc_stream(width, height, bitrate);
        decode(
            &format!("NVDEC H.265 {height}"),
            &units,
            (width, height),
            nvdec,
        );
    }

    #[test]
    #[ignore = "needs an NVIDIA GPU"]
    fn nvdec_decodes_nvenc_h265_at_2160_lines() {
        nvdec_at(0);
    }

    #[test]
    #[ignore = "needs an NVIDIA GPU"]
    fn nvdec_decodes_nvenc_h265_at_1080_lines() {
        nvdec_at(1);
    }

    /// The stream of each of `sizes` through `make`, against the source and
    /// against NVDEC.
    fn as_nvdec_does(
        name: &str,
        sizes: &[(u32, u32, u32)],
        make: fn(&DecoderConfig) -> Result<Box<dyn VideoDecoder>, CreateError>,
    ) {
        for &(width, height, bitrate) in sizes {
            let units = nvenc_stream(width, height, bitrate);
            let reference = decode(
                &format!("NVDEC H.265 {height}"),
                &units,
                (width, height),
                nvdec,
            );
            let name = format!("{name} {height}");
            let decoded = decode(&name, &units, (width, height), make);
            agree(&name, &reference, &decoded);
        }
    }

    #[test]
    #[ignore = "needs an NVIDIA GPU and a Media Foundation H.265 decoder"]
    fn mf_decodes_nvenc_h265_as_nvdec_does() {
        // The largest size the system transform decodes here, and 1080.
        as_nvdec_does("MFT H.265", &[(3200, 1792, 16_000_000), SIZES[1]], mf);
        // It gives no picture at 2160 lines (the backend's
        // `MAX_H265_LUMA_SAMPLES`): such a stream is refused when the
        // decoder is made, not left to freeze.
        let (width, height, _) = SIZES[0];
        let refused = mf(&DecoderConfig {
            width,
            height,
            ..DecoderConfig::new(Codec::H265)
        });
        assert!(
            matches!(refused, Err(CreateError::Unavailable { .. })),
            "MFT H.265 {height}: creation: refused, got {:?}",
            refused.map(|decoder| decoder.info())
        );
    }

    fn mf_dxva(config: &DecoderConfig) -> Result<Box<dyn VideoDecoder>, CreateError> {
        MftDecoder::with_d3d11(config, &device()).map(|d| Box::new(d) as Box<dyn VideoDecoder>)
    }

    /// With a Direct3D 11 device the system transform decodes on the GPU,
    /// and 2160 lines too.
    #[test]
    #[ignore = "needs an NVIDIA GPU and a Media Foundation H.265 decoder"]
    fn mf_dxva_decodes_nvenc_h265_as_nvdec_does() {
        as_nvdec_does("MFT DXVA H.265", &SIZES, mf_dxva);
    }

    #[test]
    #[ignore = "needs an NVIDIA GPU and an AMD GPU"]
    fn amf_decodes_nvenc_h265_as_nvdec_does() {
        as_nvdec_does("AMF H.265", &SIZES, amf);
    }

    /// What a client does once before it tells a room it decodes H.265:
    /// how long that takes, and what it finds.
    #[test]
    #[ignore = "needs a GPU with an H.265 decoder"]
    fn the_probe_finds_a_hardware_h265_decoder() {
        let registry = Registry::with_builtin();
        for attempt in 1..=2 {
            let started = Instant::now();
            let found = registry.probe_hardware_decoder(Codec::H265);
            println!(
                "probe {attempt}: {found:?} in {:.1} ms",
                started.elapsed().as_secs_f64() * 1000.0
            );
            found.expect("a hardware H.265 decoder");
        }
    }
}
