//! The hardware decoders at 3840x2160, against the software decoders: the
//! stream is made in the test (AV1 with the vendor's own encoder, H.264
//! with OpenH264), decoded by both, and every picture of the hardware
//! decoder is compared with the software decoder's picture of the same
//! frame. The mean decode time per access unit is printed.
//!
//! Every test here needs a graphics card of its vendor and is ignored. A
//! failure names the step: making the encoder or decoder ("creation"), the
//! first picture ("first frame"), a later decode ("decode") or a picture
//! that does not match ("mismatch").

#[cfg(windows)]
mod gpu_common;

#[cfg(windows)]
mod gpu {
    use std::collections::HashMap;
    use std::time::{Duration, Instant};

    use super::gpu_common::{
        config, device, encode_textures, in_memory, psnr, software_decoder, software_h264_stream,
    };
    use parties_encdec::backends::amf::{AmfDecoder, AmfEncoder};
    use parties_encdec::backends::media_foundation::MftDecoder;
    use parties_encdec::backends::nvidia::{NvdecDecoder, NvencEncoder};
    use parties_encdec::{
        Codec, CreateError, DecoderConfig, EncodedFrame, I420Frame, VideoDecoder, VideoEncoder,
    };

    const WIDTH: u32 = 3840;
    const HEIGHT: u32 = 2160;
    const FRAMES: u32 = 30;
    /// How many pictures must be compared, of a stream of `units` access
    /// units: two thirds. A decoder may hold a few back at the end of a
    /// stream that is not flushed; and the stream may be shorter than
    /// [`FRAMES`], because the software H.264 encoder skips frames to hold
    /// its bitrate at this size (16 units of 30 frames on the first run).
    const fn enough(units: usize) -> usize {
        let two_thirds = units * 2 / 3;
        if two_thirds == 0 { 1 } else { two_thirds }
    }
    const BITRATE: u32 = 20_000_000;
    /// Both decoders decode the same bitstream, which both codecs define
    /// exactly: the pictures should be equal. The tolerance allows for a
    /// decoder that rounds its output differently, not for a wrong picture.
    const MATCH_DB: f64 = 45.0;

    /// The stream as the software decoder sees it, by timestamp.
    fn reference(codec: Codec, units: &[EncodedFrame]) -> HashMap<i64, I420Frame> {
        let mut decoder = software_decoder(codec)
            .unwrap_or_else(|| panic!("creation: no software {codec} decoder to compare with"));
        let mut pictures = HashMap::new();
        for (index, unit) in units.iter().enumerate() {
            let picture = decoder
                .decode(unit)
                .unwrap_or_else(|error| panic!("software reference, unit {index}: {error}"));
            if let Some(picture) = picture {
                pictures.insert(picture.timestamp, in_memory(&picture.surface));
            }
        }
        assert!(
            pictures.len() >= enough(units.len()),
            "software reference: {} pictures of {} units",
            pictures.len(),
            units.len()
        );
        pictures
    }

    /// Decodes `units` with the decoder `make` makes and compares every
    /// picture with the software decoder's.
    fn compare(
        name: &str,
        codec: Codec,
        units: &[EncodedFrame],
        make: impl FnOnce(&DecoderConfig) -> Result<Box<dyn VideoDecoder>, CreateError>,
    ) {
        assert!(!units.is_empty(), "{name}: the stream is empty");
        let reference = reference(codec, units);
        let config = DecoderConfig {
            width: WIDTH,
            height: HEIGHT,
            ..DecoderConfig::new(codec)
        };
        let mut decoder =
            make(&config).unwrap_or_else(|error| panic!("{name}: creation failed: {error}"));
        println!("{name}: {:?}", decoder.info());

        let mut spent = Duration::ZERO;
        let mut compared = 0;
        for (index, unit) in units.iter().enumerate() {
            let started = Instant::now();
            let result = decoder.decode(unit);
            spent += started.elapsed();
            let step = if compared == 0 {
                "first frame"
            } else {
                "decode"
            };
            let picture = result
                .unwrap_or_else(|error| panic!("{name}: {step}: unit {index} failed: {error}"));
            let Some(picture) = picture else { continue };
            assert_eq!(
                (picture.width, picture.height),
                (WIDTH, HEIGHT),
                "{name}: {step}: the picture of unit {index} has the wrong size"
            );
            let decoded = in_memory(&picture.surface);
            let Some(expected) = reference.get(&picture.timestamp) else {
                panic!(
                    "{name}: mismatch: no reference picture at {}",
                    picture.timestamp
                );
            };
            let db = psnr(expected, &decoded);
            assert!(
                db >= MATCH_DB,
                "{name}: mismatch: the picture of unit {index} is {db:.1} dB from the software \
                 decoder's"
            );
            compared += 1;
        }
        assert!(
            compared > 0,
            "{name}: first frame: no picture out of {} access units",
            units.len()
        );
        assert!(
            compared >= enough(units.len()),
            "{name}: decode: only {compared} pictures out of {} access units",
            units.len()
        );
        let mean = spent / u32::try_from(units.len()).expect("a few units");
        println!(
            "{name}: {compared} pictures compared, mean decode time {:.2} ms per access unit",
            mean.as_secs_f64() * 1000.0
        );
    }

    /// A 4K AV1 stream made with a vendor's encoder.
    fn av1_stream(
        name: &str,
        make: impl FnOnce(&parties_encdec::EncoderConfig) -> Result<Box<dyn VideoEncoder>, CreateError>,
    ) -> Vec<EncodedFrame> {
        let device = device();
        let mut encoder = make(&config(&device, WIDTH, HEIGHT, BITRATE, Codec::Av1))
            .unwrap_or_else(|error| panic!("{name}: creation of the AV1 encoder failed: {error}"));
        encode_textures(encoder.as_mut(), &device, (WIDTH, HEIGHT), FRAMES, |i| {
            i == 0
        })
    }

    #[test]
    #[ignore = "needs an NVIDIA GPU"]
    fn nvdec_decodes_4k_av1_as_the_software_decoder_does() {
        let units = av1_stream("NVDEC AV1", |config| {
            NvencEncoder::new(config, Codec::Av1).map(|e| Box::new(e) as Box<dyn VideoEncoder>)
        });
        compare("NVDEC AV1", Codec::Av1, &units, |config| {
            NvdecDecoder::new(config).map(|d| Box::new(d) as Box<dyn VideoDecoder>)
        });
    }

    #[test]
    #[ignore = "needs an NVIDIA GPU"]
    fn nvdec_decodes_4k_h264_as_the_software_decoder_does() {
        let units = software_h264_stream(WIDTH, HEIGHT, FRAMES);
        compare("NVDEC H.264", Codec::H264, &units, |config| {
            NvdecDecoder::new(config).map(|d| Box::new(d) as Box<dyn VideoDecoder>)
        });
    }

    #[test]
    #[ignore = "needs an AMD GPU"]
    fn amf_decodes_4k_av1_as_the_software_decoder_does() {
        let units = av1_stream("AMF AV1", |config| {
            AmfEncoder::new(config, Codec::Av1).map(|e| Box::new(e) as Box<dyn VideoEncoder>)
        });
        compare("AMF AV1", Codec::Av1, &units, |config| {
            AmfDecoder::new(config).map(|d| Box::new(d) as Box<dyn VideoDecoder>)
        });
    }

    #[test]
    #[ignore = "needs an AMD GPU"]
    fn amf_decodes_4k_h264_as_the_software_decoder_does() {
        let units = software_h264_stream(WIDTH, HEIGHT, FRAMES);
        compare("AMF H.264", Codec::H264, &units, |config| {
            AmfDecoder::new(config).map(|d| Box::new(d) as Box<dyn VideoDecoder>)
        });
    }

    /// Media Foundation with a Direct3D 11 device (DXVA on the device's
    /// adapter, the pictures read back), H.264.
    #[test]
    #[ignore = "needs a GPU with a Media Foundation H.264 decoder"]
    fn mf_dxva_decodes_4k_h264_as_the_software_decoder_does() {
        let units = software_h264_stream(WIDTH, HEIGHT, FRAMES);
        let device = device();
        compare("MFT DXVA H.264", Codec::H264, &units, |config| {
            MftDecoder::with_d3d11(config, &device).map(|d| Box::new(d) as Box<dyn VideoDecoder>)
        });
    }

    /// The same, AV1, which Media Foundation decodes only with a device.
    #[test]
    #[ignore = "needs an NVIDIA GPU and the system's AV1 decoder"]
    fn mf_dxva_decodes_4k_av1_as_the_software_decoder_does() {
        let units = av1_stream("MFT DXVA AV1", |config| {
            NvencEncoder::new(config, Codec::Av1).map(|e| Box::new(e) as Box<dyn VideoEncoder>)
        });
        let device = device();
        compare("MFT DXVA AV1", Codec::Av1, &units, |config| {
            MftDecoder::with_d3d11(config, &device).map(|d| Box::new(d) as Box<dyn VideoDecoder>)
        });
    }

    /// Media Foundation without a device decodes H.264 and H.265 only: no
    /// AV1 case.
    #[test]
    #[ignore = "needs a GPU with a Media Foundation H.264 decoder"]
    fn mf_decodes_4k_h264_as_the_software_decoder_does() {
        let units = software_h264_stream(WIDTH, HEIGHT, FRAMES);
        compare("MFT H.264", Codec::H264, &units, |config| {
            MftDecoder::new(config).map(|d| Box::new(d) as Box<dyn VideoDecoder>)
        });
    }
}
