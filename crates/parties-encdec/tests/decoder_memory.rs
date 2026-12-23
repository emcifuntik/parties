//! What a hardware decoder holds in graphics memory, measured: NVDEC
//! (through CUDA) part by part, Media Foundation with and without a
//! Direct3D 11 device, and AMF.
//!
//! The streams are made in the test with NVENC (AV1, H.265, H.264), and
//! the encoder and its device are gone before anything is measured. Every
//! figure is a difference of two samples of `gpu_memory` (see there for
//! what each measure is), taken a moment apart so that the counters
//! settle. They are printed, not asserted, except in the last test, which
//! keeps the decoder of a watched 1080p stream under a bound.
//!
//! Every test here needs an NVIDIA graphics card (the streams are made with
//! NVENC), some an AMD one as well, and all are ignored. Run them one at a
//! time, with `--nocapture` to see the tables.

#[cfg(windows)]
mod gpu_common;
#[cfg(windows)]
mod gpu_memory;

#[cfg(windows)]
mod gpu {
    use std::time::{Duration, Instant};

    use super::gpu_common::{config, device, encode_textures, in_memory};
    use super::gpu_memory::{AMD, Adapter, NVIDIA, Probe, Sample, adapter_of, settle};
    use parties_encdec::backends::amf::AmfDecoder;
    use parties_encdec::backends::media_foundation::MftDecoder;
    use parties_encdec::backends::nvidia::{NvdecDecoder, NvencEncoder};
    use parties_encdec::{Codec, DecoderConfig, EncodedFrame, VideoDecoder};
    use parties_nvcodec::cuda::{ContextOptions, Cuda, Limit, Scheduling};
    use parties_nvcodec::nvdec::{Cuvid, Deinterlace, HostDecoder, HostOptions, OutputEngine};
    use windows::Win32::Foundation::HMODULE;
    use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL_11_0};
    use windows::Win32::Graphics::Direct3D11::{
        D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CREATE_DEVICE_VIDEO_SUPPORT, D3D11_SDK_VERSION,
        D3D11CreateDevice, ID3D11Device,
    };

    /// One second of a 60-a-second stream; the 2160-line streams are half
    /// as long, to keep the test short.
    const FRAMES_1080: u32 = 60;
    const FRAMES_2160: u32 = 30;

    const HD: (u32, u32) = (1920, 1080);
    const UHD: (u32, u32) = (3840, 2160);

    fn nv_codec(codec: Codec) -> parties_nvcodec::Codec {
        match codec {
            Codec::Av1 => parties_nvcodec::Codec::Av1,
            Codec::H265 => parties_nvcodec::Codec::Hevc,
            Codec::H264 => parties_nvcodec::Codec::H264,
        }
    }

    /// A stream of the test pattern made with NVENC; the encoder and its
    /// device are dropped before this returns.
    fn stream(codec: Codec, (width, height): (u32, u32)) -> Vec<EncodedFrame> {
        let device = device();
        let (bitrate, frames) = if height > 1200 {
            (20_000_000, FRAMES_2160)
        } else {
            (8_000_000, FRAMES_1080)
        };
        let mut encoder = NvencEncoder::new(&config(&device, width, height, bitrate, codec), codec)
            .unwrap_or_else(|error| panic!("NVENC {codec} {height}: {error}"));
        encode_textures(&mut encoder, &device, (width, height), frames, |i| i == 0)
    }

    /// A Direct3D 11 device with video support on `adapter`.
    fn device_on(adapter: &Adapter) -> ID3D11Device {
        let mut device = None;
        // SAFETY: a live adapter and a valid out pointer; with an adapter
        // the driver type is UNKNOWN.
        #[allow(unsafe_code)]
        unsafe {
            D3D11CreateDevice(
                &adapter.dxgi(),
                D3D_DRIVER_TYPE_UNKNOWN,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_VIDEO_SUPPORT | D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                Some(&[D3D_FEATURE_LEVEL_11_0]),
                D3D11_SDK_VERSION,
                Some(&raw mut device),
                None,
                None,
            )
        }
        .expect("a Direct3D 11 device");
        device.expect("a Direct3D 11 device")
    }

    /// Feeds `units` to a decoder of this crate; returns the pictures that
    /// came out and the mean time per access unit in ms.
    fn run(decoder: &mut dyn VideoDecoder, units: &[EncodedFrame]) -> (usize, f64) {
        let mut pictures = 0;
        let mut spent = Duration::ZERO;
        for unit in units {
            let started = Instant::now();
            let picture = decoder.decode(unit).expect("decodes");
            spent += started.elapsed();
            pictures += usize::from(picture.is_some());
        }
        (pictures, mean_ms(spent, units.len()))
    }

    /// Feeds `units` to an NVDEC host decoder.
    fn run_host(decoder: &mut HostDecoder, units: &[EncodedFrame]) -> (usize, f64) {
        let mut pictures = 0;
        let mut spent = Duration::ZERO;
        for unit in units {
            let started = Instant::now();
            decoder
                .decode(&unit.data, unit.timestamp, |_| pictures += 1)
                .expect("decodes");
            spent += started.elapsed();
        }
        (pictures, mean_ms(spent, units.len()))
    }

    fn mean_ms(spent: Duration, units: usize) -> f64 {
        spent.as_secs_f64() * 1000.0 / units.max(1) as f64
    }

    fn line(label: &str, now: &Sample, before: &Sample, index: usize) {
        println!("{label:<52} {}", now.since(before, index));
    }

    /// Which measure sees the decoder: the libraries, a context and a
    /// decoder made and dropped three times, each step against the start of
    /// its round.
    #[test]
    #[ignore = "needs an NVIDIA GPU"]
    fn which_measure_sees_the_decoder() {
        let units = stream(Codec::Av1, HD);
        let probe = Probe::new(true);
        let nv = probe.index_of(NVIDIA).expect("an NVIDIA adapter");
        settle();
        for round in 1..=3 {
            println!("round {round}");
            let start = probe.sample();
            let cuda = Cuda::load().expect("CUDA");
            let cuvid = Cuvid::load(&cuda).expect("cuvid");
            settle();
            line("  libraries loaded", &probe.sample(), &start, nv);
            let context = cuda
                .create_context(&cuda.device(0).expect("a device"))
                .expect("a context");
            settle();
            line("  + a context", &probe.sample(), &start, nv);
            let mut decoder =
                HostDecoder::new(&cuvid, &context, nv_codec(Codec::Av1)).expect("a decoder");
            let (pictures, ms) = run_host(&mut decoder, &units);
            settle();
            line(
                &format!("  + an AV1 1080 decoder ({pictures} pictures, {ms:.2} ms)"),
                &probe.sample(),
                &start,
                nv,
            );
            drop(decoder);
            settle();
            line("  decoder dropped", &probe.sample(), &start, nv);
            drop(context);
            settle();
            line("  context dropped", &probe.sample(), &start, nv);
            drop(cuvid);
            drop(cuda);
            settle();
            line("  libraries dropped", &probe.sample(), &start, nv);
        }
    }

    /// The CUDA context alone, by its options and limits.
    #[test]
    #[ignore = "needs an NVIDIA GPU"]
    fn what_a_cuda_context_costs() {
        let probe = Probe::new(true);
        let nv = probe.index_of(NVIDIA).expect("an NVIDIA adapter");
        let cuda = Cuda::load().expect("CUDA");
        let _cuvid = Cuvid::load(&cuda).expect("cuvid");
        let device = cuda.device(0).expect("a device");
        settle();
        let base = probe.sample();
        type Limits = &'static [(Limit, usize)];
        let variants: [(&str, ContextOptions, Limits); 6] = [
            ("default (scheduling auto)", ContextOptions::default(), &[]),
            (
                "blocking sync",
                ContextOptions {
                    scheduling: Scheduling::BlockingSync,
                    ..ContextOptions::default()
                },
                &[],
            ),
            (
                "default, stack 0 B",
                ContextOptions::default(),
                &[(Limit::StackSize, 0)],
            ),
            (
                "default, stack 64 B",
                ContextOptions::default(),
                &[(Limit::StackSize, 64)],
            ),
            (
                "default, printf FIFO and heap 0",
                ContextOptions::default(),
                &[(Limit::PrintfFifoSize, 0), (Limit::MallocHeapSize, 0)],
            ),
            (
                "default, all three small",
                ContextOptions::default(),
                &[
                    (Limit::StackSize, 64),
                    (Limit::PrintfFifoSize, 0),
                    (Limit::MallocHeapSize, 0),
                ],
            ),
        ];
        for (label, options, limits) in variants {
            let started = Instant::now();
            let context = cuda
                .create_context_with(&device, options)
                .expect("a context");
            let made = started.elapsed();
            let before: Vec<_> = [
                Limit::StackSize,
                Limit::PrintfFifoSize,
                Limit::MallocHeapSize,
            ]
            .iter()
            .map(|limit| context.limit(*limit).ok())
            .collect();
            for (limit, value) in limits {
                if let Err(error) = context.set_limit(*limit, *value) {
                    println!("  {label}: {limit:?} = {value} refused: {error}");
                }
            }
            settle();
            line(
                &format!("{label} ({:.0} ms)", made.as_secs_f64() * 1000.0),
                &probe.sample(),
                &base,
                nv,
            );
            println!("  limits (stack, printf, heap) as made: {before:?}");
            drop(context);
            settle();
        }
        line("all dropped (libraries kept)", &probe.sample(), &base, nv);
    }

    /// A decoder session, by codec and size, with the most surfaces and as it
    /// is made now; then each knob on a 1080p AV1 stream. Against a context
    /// that is already there.
    #[test]
    #[ignore = "needs an NVIDIA GPU"]
    fn what_an_nvdec_session_costs() {
        let streams: Vec<_> = [Codec::Av1, Codec::H265, Codec::H264]
            .into_iter()
            .flat_map(|codec| [HD, UHD].map(|size| (codec, size, stream(codec, size))))
            .collect();
        let probe = Probe::new(true);
        let nv = probe.index_of(NVIDIA).expect("an NVIDIA adapter");
        let cuda = Cuda::load().expect("CUDA");
        let cuvid = Cuvid::load(&cuda).expect("cuvid");
        let context = cuda
            .create_context(&cuda.device(0).expect("a device"))
            .expect("a context");
        settle();
        let base = probe.sample();

        let measure = |label: &str, codec: Codec, units: &[EncodedFrame], options: HostOptions| {
            let mut decoder = HostDecoder::with_options(&cuvid, &context, nv_codec(codec), options)
                .expect("a decoder");
            let (pictures, ms) = run_host(&mut decoder, units);
            settle();
            let (minimum, made) = decoder.decode_surfaces().unwrap_or_default();
            line(
                &format!("{label} [{minimum}->{made} surf, {pictures} pic, {ms:.2} ms]"),
                &probe.sample(),
                &base,
                nv,
            );
            drop(decoder);
            settle();
        };

        for (codec, (_, height), units) in &streams {
            measure(
                &format!("{codec} {height}, roomy"),
                *codec,
                units,
                HostOptions::ROOMY,
            );
            measure(
                &format!("{codec} {height}, now"),
                *codec,
                units,
                HostOptions::default(),
            );
        }

        let av1 = &streams[0].2;
        let knobs: [(&str, HostOptions); 9] = [
            (
                "AV1 1080, headroom 8",
                HostOptions {
                    surface_headroom: 8,
                    ..HostOptions::default()
                },
            ),
            (
                "AV1 1080, 4 output surfaces",
                HostOptions {
                    output_surfaces: 4,
                    ..HostOptions::default()
                },
            ),
            (
                "AV1 1080, 2 output surfaces",
                HostOptions {
                    output_surfaces: 2,
                    ..HostOptions::default()
                },
            ),
            (
                "AV1 1080, sized for 2160",
                HostOptions {
                    max_width: 3840,
                    max_height: 2176,
                    ..HostOptions::default()
                },
            ),
            (
                "AV1 1080, sized for 4096x4096",
                HostOptions {
                    max_width: 4096,
                    max_height: 4096,
                    ..HostOptions::default()
                },
            ),
            (
                "AV1 1080, deinterlace adaptive",
                HostOptions {
                    deinterlace: Deinterlace::Adaptive,
                    ..HostOptions::default()
                },
            ),
            (
                "AV1 1080, deinterlace bob",
                HostOptions {
                    deinterlace: Deinterlace::Bob,
                    ..HostOptions::default()
                },
            ),
            (
                "AV1 1080, output stage on CUDA",
                HostOptions {
                    engine: OutputEngine::Cuda,
                    ..HostOptions::default()
                },
            ),
            (
                "AV1 1080, output stage chosen by the driver",
                HostOptions {
                    engine: OutputEngine::DriverChooses,
                    ..HostOptions::default()
                },
            ),
        ];
        for (label, options) in knobs {
            measure(label, Codec::Av1, av1, options);
        }

        // Two watched streams: two decoders in one context, against two
        // contexts with one decoder each.
        let pair = |shared: bool| {
            let other = if shared {
                context.clone()
            } else {
                cuda.create_context(&cuda.device(0).expect("a device"))
                    .expect("a context")
            };
            let mut first =
                HostDecoder::new(&cuvid, &context, nv_codec(Codec::Av1)).expect("a decoder");
            let mut second =
                HostDecoder::new(&cuvid, &other, nv_codec(Codec::Av1)).expect("a decoder");
            run_host(&mut first, av1);
            run_host(&mut second, av1);
            settle();
            line(
                if shared {
                    "two AV1 1080 decoders, one context"
                } else {
                    "two AV1 1080 decoders, a second context"
                },
                &probe.sample(),
                &base,
                nv,
            );
        };
        pair(true);
        settle();
        pair(false);
        settle();
        line(
            "everything dropped but the context",
            &probe.sample(),
            &base,
            nv,
        );
    }

    /// The decoder the client uses (`NvdecDecoder`, the system-memory
    /// path), whole: from nothing loaded to one and two watched 1080p AV1
    /// streams, and what is left after they go.
    #[test]
    #[ignore = "needs an NVIDIA GPU"]
    fn what_watching_with_nvdec_costs() {
        let units = stream(Codec::Av1, HD);
        let probe = Probe::new(true);
        let nv = probe.index_of(NVIDIA).expect("an NVIDIA adapter");
        settle();
        let base = probe.sample();
        let config = DecoderConfig {
            width: HD.0,
            height: HD.1,
            ..DecoderConfig::new(Codec::Av1)
        };
        let started = Instant::now();
        let mut first = NvdecDecoder::new(&config).expect("NVDEC");
        let made = started.elapsed();
        let (pictures, ms) = run(&mut first, &units);
        settle();
        line(
            &format!(
                "one stream (made in {:.0} ms, {pictures} pic, {ms:.2} ms)",
                made.as_secs_f64() * 1000.0
            ),
            &probe.sample(),
            &base,
            nv,
        );
        let mut second = NvdecDecoder::new(&config).expect("NVDEC");
        run(&mut second, &units);
        settle();
        line("two streams", &probe.sample(), &base, nv);
        drop(second);
        drop(first);
        settle();
        line("both dropped", &probe.sample(), &base, nv);
        std::thread::sleep(Duration::from_secs(3));
        line("three seconds later", &probe.sample(), &base, nv);
        let started = Instant::now();
        let mut again = NvdecDecoder::new(&config).expect("NVDEC");
        let made = started.elapsed();
        run(&mut again, &units);
        drop(again);
        settle();
        line(
            &format!(
                "made again ({:.0} ms) and dropped",
                made.as_secs_f64() * 1000.0
            ),
            &probe.sample(),
            &base,
            nv,
        );
    }

    /// Media Foundation, as the crate drives it today (system memory, no
    /// device) and with a Direct3D 11 device manager on each adapter.
    /// Whether the GPU decoded is read from its decode engine's running
    /// time.
    #[test]
    #[ignore = "needs an NVIDIA GPU, and an AMD GPU for its half"]
    fn what_media_foundation_costs() {
        let streams: Vec<_> = [Codec::Av1, Codec::H265, Codec::H264]
            .into_iter()
            .map(|codec| (codec, stream(codec, HD)))
            .collect();
        let uhd: Vec<_> = [Codec::Av1, Codec::H265]
            .into_iter()
            .map(|codec| (codec, stream(codec, UHD)))
            .collect();
        let probe = Probe::new(false);
        settle();
        let report = |label: &str,
                      vendor: u32,
                      make: &dyn Fn(&DecoderConfig) -> Result<MftDecoder, String>,
                      codec: Codec,
                      size: (u32, u32),
                      units: &[EncodedFrame]| {
            let Some(index) = probe.index_of(vendor) else {
                println!("{label}: no such adapter");
                return;
            };
            let base = probe.sample();
            let engine = (probe.decode_time(NVIDIA), probe.decode_time(AMD));
            let config = DecoderConfig {
                width: size.0,
                height: size.1,
                ..DecoderConfig::new(codec)
            };
            let mut decoder = match make(&config) {
                Ok(decoder) => decoder,
                Err(error) => {
                    println!("{label}: not made: {error}");
                    return;
                }
            };
            let (pictures, ms) = run(&mut decoder, units);
            let busy = (
                probe.decode_time(NVIDIA).saturating_sub(engine.0) as f64 / 10_000.0,
                probe.decode_time(AMD).saturating_sub(engine.1) as f64 / 10_000.0,
            );
            settle();
            line(
                &format!(
                    "{label} [{pictures} pic, {ms:.2} ms, decode engine NV {:.0} ms AMD {:.0} ms]",
                    busy.0, busy.1
                ),
                &probe.sample(),
                &base,
                index,
            );
            drop(decoder);
            // Media Foundation releases its surfaces a moment after the
            // transform goes.
            std::thread::sleep(Duration::from_secs(2));
            line(
                "  dropped, two seconds later",
                &probe.sample(),
                &base,
                index,
            );
        };
        for (codec, units) in &streams {
            report(
                &format!("MF {codec} 1080, system memory"),
                NVIDIA,
                &|config| MftDecoder::new(config).map_err(|e| e.to_string()),
                *codec,
                HD,
                units,
            );
        }
        for vendor in [NVIDIA, AMD] {
            let Some(adapter) = adapter_of(vendor) else {
                continue;
            };
            let Some(index) = probe.index_of(vendor) else {
                continue;
            };
            let base = probe.sample();
            let device = device_on(&adapter);
            settle();
            line(
                &format!("a Direct3D 11 device on {}", adapter.name),
                &probe.sample(),
                &base,
                index,
            );
            drop(device);
            settle();
            let all = streams
                .iter()
                .map(|(codec, units)| (*codec, HD, units))
                .chain(uhd.iter().map(|(codec, units)| (*codec, UHD, units)));
            for (codec, size, units) in all {
                report(
                    &format!("MF {codec} {}, DXVA on {vendor:#06x}, device incl.", size.1),
                    vendor,
                    &|config| {
                        MftDecoder::with_d3d11(config, &device_on(&adapter))
                            .map_err(|e| e.to_string())
                    },
                    codec,
                    size,
                    units,
                );
            }
        }
    }

    /// The graphics memory one watched 1080p AV1 stream may hold through
    /// NVDEC: 227 MB measured on 2026-11-16 (RTX 5090, driver 617.42: the
    /// CUDA context without a reserved stack, 180 MB, and the session, 47
    /// MB), with a third of headroom for other drivers and cards. Before the
    /// cuts it was 517 MB.
    const ONE_STREAM_BOUND: i64 = 300_000_000;
    /// What a second watched stream may add: its session, in the same
    /// context. 45 MB measured; a second context would add 180 MB more.
    const SECOND_STREAM_BOUND: i64 = 80_000_000;
    /// What may be left once every decoder is gone: nothing was measured;
    /// the bound allows for the counter's rounding, not for a context.
    const LEFT_BOUND: i64 = 8_000_000;

    /// A decoder of a watched 1080p stream holds less than
    /// [`ONE_STREAM_BOUND`] of graphics memory after a second of decoding,
    /// a second stream shares its context, and everything, the context too,
    /// is given back when they are dropped. Read through DXGI, which sees
    /// CUDA's allocations and only this process's.
    #[test]
    #[ignore = "needs an NVIDIA GPU"]
    fn a_watched_1080p_stream_holds_less_than_its_bound_and_gives_it_back() {
        let units = stream(Codec::Av1, HD);
        let probe = Probe::new(false);
        let nv = probe.index_of(NVIDIA).expect("an NVIDIA adapter");
        settle();
        let base = probe.sample();
        let config = DecoderConfig {
            width: HD.0,
            height: HD.1,
            ..DecoderConfig::new(Codec::Av1)
        };
        let mut first = NvdecDecoder::new(&config).expect("NVDEC");
        let (pictures, _) = run(&mut first, &units);
        assert_eq!(pictures, units.len(), "every access unit gives its picture");
        settle();
        let one = probe.sample().since(&base, nv);
        println!("one stream: {one}");
        assert!(
            one.dxgi < ONE_STREAM_BOUND,
            "one 1080p stream holds {} MB of graphics memory, more than {} MB",
            one.dxgi / 1_000_000,
            ONE_STREAM_BOUND / 1_000_000
        );

        let mut second = NvdecDecoder::new(&config).expect("NVDEC");
        run(&mut second, &units);
        settle();
        let two = probe.sample().since(&base, nv);
        println!("two streams: {two}");
        assert!(
            two.dxgi - one.dxgi < SECOND_STREAM_BOUND,
            "a second stream adds {} MB: it does not share the first one's context",
            (two.dxgi - one.dxgi) / 1_000_000
        );

        drop(first);
        drop(second);
        settle();
        let left = probe.sample().since(&base, nv);
        println!("both dropped: {left}");
        assert!(
            left.dxgi < LEFT_BOUND,
            "{} MB of graphics memory stay after the last decoder is gone",
            left.dxgi / 1_000_000
        );
    }

    /// The luma of every picture a decoder gives for `units`, in order.
    fn lumas(decoder: &mut dyn VideoDecoder, units: &[EncodedFrame]) -> Vec<Vec<u8>> {
        units
            .iter()
            .filter_map(|unit| decoder.decode(unit).expect("decodes"))
            .map(|picture| in_memory(&picture.surface).y().to_vec())
            .collect()
    }

    /// Decoders that share the context work on several threads at once:
    /// four streams decoded together give the pictures one decoder gives
    /// alone.
    #[test]
    #[ignore = "needs an NVIDIA GPU"]
    fn decoders_sharing_the_context_decode_at_once_on_several_threads() {
        let units = stream(Codec::Av1, HD);
        let config = DecoderConfig {
            width: HD.0,
            height: HD.1,
            ..DecoderConfig::new(Codec::Av1)
        };
        let alone = lumas(&mut NvdecDecoder::new(&config).expect("NVDEC"), &units);
        assert_eq!(alone.len(), units.len());
        let together: Vec<Vec<Vec<u8>>> = std::thread::scope(|scope| {
            let threads: Vec<_> = (0..4)
                .map(|_| {
                    scope.spawn(|| lumas(&mut NvdecDecoder::new(&config).expect("NVDEC"), &units))
                })
                .collect();
            threads
                .into_iter()
                .map(|thread| thread.join().expect("the thread ends"))
                .collect()
        });
        for (index, pictures) in together.iter().enumerate() {
            assert!(
                *pictures == alone,
                "the decoder of thread {index} gave other pictures than one decoder alone"
            );
        }
    }

    /// AMF on the Radeon.
    #[test]
    #[ignore = "needs an NVIDIA GPU and an AMD GPU"]
    fn what_amf_costs() {
        let streams: Vec<_> = [Codec::Av1, Codec::H265, Codec::H264]
            .into_iter()
            .map(|codec| (codec, stream(codec, HD)))
            .collect();
        let probe = Probe::new(false);
        let amd = probe.index_of(AMD).expect("an AMD adapter");
        settle();
        for (codec, units) in &streams {
            let base = probe.sample();
            let engine = probe.decode_time(AMD);
            let config = DecoderConfig {
                width: HD.0,
                height: HD.1,
                ..DecoderConfig::new(*codec)
            };
            let mut decoder = match AmfDecoder::new(&config) {
                Ok(decoder) => decoder,
                Err(error) => {
                    println!("AMF {codec}: not made: {error}");
                    continue;
                }
            };
            let (pictures, ms) = run(&mut decoder, units);
            let busy = probe.decode_time(AMD).saturating_sub(engine) as f64 / 10_000.0;
            settle();
            line(
                &format!("AMF {codec} 1080 [{pictures} pic, {ms:.2} ms, engine {busy:.0} ms]"),
                &probe.sample(),
                &base,
                amd,
            );
            drop(decoder);
            settle();
        }
    }
}
