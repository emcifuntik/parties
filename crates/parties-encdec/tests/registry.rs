//! The registry and the walk over the candidates: the calling half of
//! `encdec/src/factory.cpp`, with fake backends in place of the devices.
//!
//! Written from the behaviour of the C++ factory, which has no tests.

use std::sync::{Arc, Mutex};

use parties_encdec::registry::{DecoderFactory, EncoderFactory};
use parties_encdec::selection::{Candidate, Platform, SkipReason};
use parties_encdec::{
    Backend, Codec, CodecSet, ConfigError, CreateError, DecodeError, DecoderConfig, DecoderInfo,
    EncodeError, EncodedFrame, EncoderConfig, EncoderInfo, GpuFrame, HardwareDecode, Registry,
    RegistryError, SelectionError, VideoDecoder, VideoEncoder,
};

/// What the fake backends were asked to make, in order.
type Log = Arc<Mutex<Vec<(Backend, Codec)>>>;

struct FakeEncoder(EncoderInfo);

impl VideoEncoder for FakeEncoder {
    fn encode(&mut self, _: &GpuFrame, _: bool) -> Result<Option<EncodedFrame>, EncodeError> {
        Ok(None)
    }

    fn set_bitrate(&mut self, _: u32) {}

    fn info(&self) -> EncoderInfo {
        self.0
    }
}

struct FakeDecoder(DecoderInfo);

impl VideoDecoder for FakeDecoder {
    fn decode(&mut self, _: &EncodedFrame) -> Result<Option<GpuFrame>, DecodeError> {
        Ok(None)
    }

    fn info(&self) -> DecoderInfo {
        self.0
    }
}

/// A backend that reports `reports` and can really make `works`.
struct Fake {
    backend: Backend,
    reports: Option<CodecSet>,
    works: CodecSet,
    log: Log,
}

impl Fake {
    fn new(backend: Backend, reports: CodecSet, works: CodecSet, log: &Log) -> Box<Self> {
        Box::new(Self {
            backend,
            reports: Some(reports),
            works,
            log: Arc::clone(log),
        })
    }

    fn absent(backend: Backend, log: &Log) -> Box<Self> {
        Box::new(Self {
            backend,
            reports: None,
            works: CodecSet::ALL,
            log: Arc::clone(log),
        })
    }

    fn try_make(&self, codec: Codec) -> Result<(), CreateError> {
        self.log
            .lock()
            .expect("no test panics while logging")
            .push((self.backend, codec));
        if self.works.contains(codec) {
            Ok(())
        } else {
            Err(CreateError::UnsupportedCodec {
                backend: self.backend,
                codec,
            })
        }
    }
}

impl EncoderFactory for Fake {
    fn backend(&self) -> Backend {
        self.backend
    }

    fn codecs(&self) -> Option<CodecSet> {
        self.reports
    }

    fn create(
        &self,
        config: &EncoderConfig,
        codec: Codec,
    ) -> Result<Box<dyn VideoEncoder>, CreateError> {
        self.try_make(codec)?;
        Ok(Box::new(FakeEncoder(EncoderInfo {
            backend: self.backend,
            codec,
            width: config.width,
            height: config.height,
        })))
    }
}

impl DecoderFactory for Fake {
    fn backend(&self) -> Backend {
        self.backend
    }

    fn codecs(&self) -> Option<CodecSet> {
        self.reports
    }

    fn create(&self, config: &DecoderConfig) -> Result<Box<dyn VideoDecoder>, CreateError> {
        self.try_make(config.codec)?;
        Ok(Box::new(FakeDecoder(DecoderInfo {
            backend: self.backend,
            codec: config.codec,
        })))
    }
}

const H264: CodecSet = CodecSet::of(Codec::H264);
const H26X: CodecSet = CodecSet::of(Codec::H264).with(Codec::H265);

fn logged(log: &Log) -> Vec<(Backend, Codec)> {
    log.lock().expect("no test panics while logging").clone()
}

// ── Encoders ─────────────────────────────────────────────────────────────

/// `create_encoder`: the first backend that initializes wins, with the
/// preferred codec when it can.
#[test]
fn create_encoder_takes_the_first_backend_that_works() {
    let log = Log::default();
    let mut registry = Registry::new(Platform::Windows);
    registry
        .register_encoder(Fake::new(
            Backend::Nvenc,
            CodecSet::ALL,
            CodecSet::ALL,
            &log,
        ))
        .expect("registers");
    registry
        .register_encoder(Fake::new(Backend::Amf, CodecSet::ALL, CodecSet::ALL, &log))
        .expect("registers");

    let created = registry
        .create_encoder(&EncoderConfig::new(1920, 1080))
        .expect("an encoder");
    assert_eq!(
        created.candidate,
        Candidate {
            backend: Backend::Nvenc,
            codec: Codec::Av1
        }
    );
    assert!(created.failed.is_empty());
    assert_eq!(created.instance.info().backend, Backend::Nvenc);
    // Nothing after the winner is asked.
    assert_eq!(logged(&log), [(Backend::Nvenc, Codec::Av1)]);
}

/// A backend whose constructor fails is passed over: its other codecs
/// first, then the next backend.
#[test]
fn create_encoder_moves_on_after_a_failure() {
    let log = Log::default();
    let mut registry = Registry::new(Platform::Windows);
    // NVENC reports everything but can make nothing (a driver too old).
    registry
        .register_encoder(Fake::new(
            Backend::Nvenc,
            CodecSet::ALL,
            CodecSet::EMPTY,
            &log,
        ))
        .expect("registers");
    // Media Foundation can make H.264 only, although it reports H.265 too.
    registry
        .register_encoder(Fake::new(Backend::MediaFoundation, H26X, H264, &log))
        .expect("registers");

    let created = registry
        .create_encoder(&EncoderConfig::new(1280, 720))
        .expect("an encoder");
    assert_eq!(
        created.candidate,
        Candidate {
            backend: Backend::MediaFoundation,
            codec: Codec::H264
        }
    );
    assert_eq!(
        logged(&log),
        [
            (Backend::Nvenc, Codec::Av1),
            (Backend::Nvenc, Codec::H265),
            (Backend::Nvenc, Codec::H264),
            (Backend::MediaFoundation, Codec::H265),
            (Backend::MediaFoundation, Codec::H264),
        ]
    );
    assert_eq!(created.failed.len(), 4);
    assert_eq!(
        created.failed[0].candidate,
        Candidate {
            backend: Backend::Nvenc,
            codec: Codec::Av1
        }
    );
    assert_eq!(
        created.failed[0].error,
        CreateError::UnsupportedCodec {
            backend: Backend::Nvenc,
            codec: Codec::Av1
        }
    );
}

/// The registration order does not matter: the platform's order does.
#[test]
fn registration_order_does_not_change_the_selection_order() {
    let log = Log::default();
    let mut registry = Registry::new(Platform::Windows);
    for backend in [
        Backend::OpenH264,
        Backend::MediaFoundation,
        Backend::Amf,
        Backend::Nvenc,
    ] {
        let reports = if backend == Backend::OpenH264 {
            H264
        } else {
            CodecSet::ALL
        };
        registry
            .register_encoder(Fake::new(backend, reports, CodecSet::EMPTY, &log))
            .expect("registers");
    }
    let error = registry
        .create_encoder(&EncoderConfig::new(640, 360))
        .expect_err("nothing works");
    let SelectionError::NoBackend { failed, .. } = error else {
        panic!("expected NoBackend, got {error:?}");
    };
    let order: Vec<Backend> = failed
        .iter()
        .map(|attempt| attempt.candidate.backend)
        .collect();
    assert_eq!(
        order,
        [
            Backend::Nvenc,
            Backend::Nvenc,
            Backend::Nvenc,
            Backend::Amf,
            Backend::Amf,
            Backend::Amf,
            Backend::MediaFoundation,
            Backend::MediaFoundation,
            Backend::MediaFoundation,
            Backend::OpenH264,
        ]
    );
}

/// The encoder sees the configuration as `create_encoder` prepares it:
/// even sides ("Even dimensions for NV12"), the input size filled in.
#[test]
fn create_encoder_normalizes_the_configuration() {
    let log = Log::default();
    let mut registry = Registry::new(Platform::Windows);
    registry
        .register_encoder(Fake::new(
            Backend::Nvenc,
            CodecSet::ALL,
            CodecSet::ALL,
            &log,
        ))
        .expect("registers");
    let created = registry
        .create_encoder(&EncoderConfig::new(1365, 767))
        .expect("an encoder");
    let info = created.instance.info();
    assert_eq!((info.width, info.height), (1366, 768));
}

#[test]
fn create_encoder_respects_the_allowed_codecs() {
    let log = Log::default();
    let mut registry = Registry::new(Platform::Windows);
    registry
        .register_encoder(Fake::new(
            Backend::Nvenc,
            CodecSet::ALL,
            CodecSet::ALL,
            &log,
        ))
        .expect("registers");
    let config = EncoderConfig {
        preferred_codec: Codec::H264,
        allowed_codecs: H264,
        ..EncoderConfig::new(1920, 1080)
    };
    let created = registry.create_encoder(&config).expect("an encoder");
    assert_eq!(created.candidate.codec, Codec::H264);

    // A preferred codec outside the allowed set is a configuration error.
    let config = EncoderConfig {
        allowed_codecs: H264,
        ..EncoderConfig::new(1920, 1080)
    };
    assert_eq!(
        registry.create_encoder(&config).expect_err("invalid"),
        SelectionError::Config(ConfigError::PreferredNotAllowed(Codec::Av1))
    );
}

#[test]
fn create_encoder_refuses_an_invalid_size_before_asking_any_backend() {
    let log = Log::default();
    let mut registry = Registry::new(Platform::Windows);
    registry
        .register_encoder(Fake::new(
            Backend::Nvenc,
            CodecSet::ALL,
            CodecSet::ALL,
            &log,
        ))
        .expect("registers");
    for (width, height) in [(0, 1080), (1920, 0), (8194, 1080), (8192, 8192)] {
        assert_eq!(
            registry
                .create_encoder(&EncoderConfig::new(width, height))
                .expect_err("invalid"),
            SelectionError::Config(ConfigError::Size { width, height })
        );
    }
    assert!(logged(&log).is_empty());
}

/// "No encoder available": nothing registered.
#[test]
fn create_encoder_with_nothing_registered() {
    let registry = Registry::new(Platform::Windows);
    let error = registry
        .create_encoder(&EncoderConfig::new(1920, 1080))
        .expect_err("nothing");
    let SelectionError::NoBackend { failed, skipped } = error else {
        panic!("expected NoBackend, got {error:?}");
    };
    assert!(failed.is_empty());
    assert!(skipped.iter().any(
        |skipped| skipped.backend == Backend::Nvenc && skipped.reason == SkipReason::NotPresent
    ));
}

/// A registered backend that reports itself absent (its library is not
/// installed) is never asked to make anything.
#[test]
fn absent_backends_are_not_asked() {
    let log = Log::default();
    let mut registry = Registry::new(Platform::Windows);
    registry
        .register_encoder(Fake::absent(Backend::Nvenc, &log))
        .expect("registers");
    registry
        .register_encoder(Fake::new(Backend::Amf, CodecSet::ALL, CodecSet::ALL, &log))
        .expect("registers");
    let created = registry
        .create_encoder(&EncoderConfig::new(1920, 1080))
        .expect("an encoder");
    assert_eq!(created.candidate.backend, Backend::Amf);
    assert_eq!(logged(&log), [(Backend::Amf, Codec::Av1)]);
}

// ── Decoders ─────────────────────────────────────────────────────────────

fn windows_decoders(log: &Log, nvdec_works: bool) -> Registry {
    let mut registry = Registry::new(Platform::Windows);
    let nvdec = if nvdec_works {
        CodecSet::ALL
    } else {
        CodecSet::EMPTY
    };
    registry
        .register_decoder(Fake::new(Backend::Nvdec, CodecSet::ALL, nvdec, log))
        .expect("registers");
    registry
        .register_decoder(Fake::new(Backend::MediaFoundation, H26X, H26X, log))
        .expect("registers");
    registry
        .register_decoder(Fake::new(
            Backend::SoftwareAv1,
            CodecSet::of(Codec::Av1),
            CodecSet::of(Codec::Av1),
            log,
        ))
        .expect("registers");
    registry
}

/// `create_decoder`: NVDEC first.
#[test]
fn create_decoder_takes_the_hardware_decoder_first() {
    let log = Log::default();
    let registry = windows_decoders(&log, true);
    for codec in Codec::ALL {
        let created = registry
            .create_decoder(&DecoderConfig::new(codec))
            .expect("a decoder");
        assert_eq!(
            created.candidate,
            Candidate {
                backend: Backend::Nvdec,
                codec
            }
        );
        assert_eq!(
            created.instance.info(),
            DecoderInfo {
                backend: Backend::Nvdec,
                codec
            }
        );
    }
}

/// `create_decoder`: "Software fallback" when the hardware decoders fail.
#[test]
fn create_decoder_falls_back_when_the_hardware_decoder_fails() {
    let log = Log::default();
    let registry = windows_decoders(&log, false);

    let created = registry
        .create_decoder(&DecoderConfig::new(Codec::Av1))
        .expect("a decoder");
    assert_eq!(created.candidate.backend, Backend::SoftwareAv1);
    assert_eq!(created.failed.len(), 1);
    assert_eq!(created.failed[0].candidate.backend, Backend::Nvdec);

    let created = registry
        .create_decoder(&DecoderConfig::new(Codec::H265))
        .expect("a decoder");
    assert_eq!(created.candidate.backend, Backend::MediaFoundation);
}

/// `probe_hardware_decoder`: the hardware decoders in order, the software
/// ones never asked.
#[test]
fn the_probe_asks_only_the_hardware_decoders() {
    let log = Log::default();
    let registry = windows_decoders(&log, true);
    assert_eq!(
        registry.probe_hardware_decoder(Codec::H265).ok(),
        Some(Candidate {
            backend: Backend::Nvdec,
            codec: Codec::H265
        })
    );
    assert_eq!(logged(&log), [(Backend::Nvdec, Codec::H265)]);

    // NVDEC cannot be made: Media Foundation is the next in the order.
    let log = Log::default();
    let registry = windows_decoders(&log, false);
    assert_eq!(
        registry
            .probe_hardware_decoder(Codec::H265)
            .ok()
            .map(|found| found.backend),
        Some(Backend::MediaFoundation)
    );

    // AV1 has a software decoder, which the probe leaves out: no hardware
    // decoder of it here.
    let log = Log::default();
    let registry = windows_decoders(&log, false);
    let Err(SelectionError::NoBackend {
        failed, skipped, ..
    }) = registry.probe_hardware_decoder(Codec::Av1)
    else {
        panic!("no hardware AV1 decoder");
    };
    assert_eq!(failed.len(), 1);
    assert_eq!(failed[0].candidate.backend, Backend::Nvdec);
    assert!(skipped.iter().any(|skip| skip.backend == Backend::SoftwareAv1
        && skip.reason == SkipReason::Excluded));
    assert_eq!(logged(&log), [(Backend::Nvdec, Codec::Av1)]);

    // The software registry has nothing to find.
    assert!(
        Registry::with_software()
            .probe_hardware_decoder(Codec::H265)
            .is_err()
    );
}

/// `create_software_decoder`: the vendor decoders are not even asked.
#[test]
fn create_decoder_without_hardware_does_not_ask_the_vendor_decoders() {
    let log = Log::default();
    let registry = windows_decoders(&log, true);
    let config = DecoderConfig {
        hardware: HardwareDecode::Disabled,
        ..DecoderConfig::new(Codec::Av1)
    };
    let created = registry.create_decoder(&config).expect("a decoder");
    assert_eq!(created.candidate.backend, Backend::SoftwareAv1);
    assert!(created.failed.is_empty());
    assert_eq!(logged(&log), [(Backend::SoftwareAv1, Codec::Av1)]);
}

/// `create_decoder_excluding`: a backend the caller left out (it kept
/// failing on this stream) is not asked, and is reported as skipped; the
/// rest of the order stands.
#[test]
fn create_decoder_excluding_skips_the_left_out_backends() {
    let log = Log::default();
    let registry = windows_decoders(&log, true);

    let created = registry
        .create_decoder_excluding(&DecoderConfig::new(Codec::H264), &[Backend::Nvdec])
        .expect("a decoder");
    assert_eq!(created.candidate.backend, Backend::MediaFoundation);
    assert!(created.failed.is_empty());
    assert_eq!(logged(&log), [(Backend::MediaFoundation, Codec::H264)]);

    // Nothing left out: the same as `create_decoder`.
    let created = registry
        .create_decoder_excluding(&DecoderConfig::new(Codec::Av1), &[])
        .expect("a decoder");
    assert_eq!(created.candidate.backend, Backend::Nvdec);

    // Everything left out: the error says why each was skipped.
    let error = registry
        .create_decoder_excluding(
            &DecoderConfig::new(Codec::Av1),
            &[Backend::Nvdec, Backend::SoftwareAv1],
        )
        .expect_err("nothing left");
    let SelectionError::NoBackend { failed, skipped } = &error else {
        panic!("expected NoBackend, got {error:?}");
    };
    assert!(failed.is_empty());
    for backend in [Backend::Nvdec, Backend::SoftwareAv1] {
        assert!(
            skipped
                .iter()
                .any(|skipped| skipped.backend == backend
                    && skipped.reason == SkipReason::Excluded),
            "{backend:?} is reported as excluded"
        );
    }
}

/// "No decoder available for H.264": Media Foundation is the only H.264
/// decoder registered here, and it fails.
#[test]
fn create_decoder_reports_every_failure_when_nothing_works() {
    let log = Log::default();
    let mut registry = Registry::new(Platform::Windows);
    registry
        .register_decoder(Fake::new(
            Backend::Nvdec,
            CodecSet::ALL,
            CodecSet::EMPTY,
            &log,
        ))
        .expect("registers");
    registry
        .register_decoder(Fake::new(
            Backend::MediaFoundation,
            H26X,
            CodecSet::EMPTY,
            &log,
        ))
        .expect("registers");
    let error = registry
        .create_decoder(&DecoderConfig::new(Codec::H264))
        .expect_err("nothing");
    let SelectionError::NoBackend { failed, skipped } = &error else {
        panic!("expected NoBackend, got {error:?}");
    };
    let tried: Vec<Backend> = failed
        .iter()
        .map(|attempt| attempt.candidate.backend)
        .collect();
    assert_eq!(tried, [Backend::Nvdec, Backend::MediaFoundation]);
    assert!(
        skipped
            .iter()
            .any(|skipped| skipped.backend == Backend::OpenH264
                && skipped.reason == SkipReason::NotPresent)
    );
    assert_eq!(
        error.to_string(),
        "no backend is available: 2 candidates failed, 3 were skipped"
    );
}

#[test]
fn create_decoder_refuses_an_invalid_size() {
    let log = Log::default();
    let registry = windows_decoders(&log, true);
    let config = DecoderConfig {
        width: 70_000,
        height: 1080,
        ..DecoderConfig::new(Codec::Av1)
    };
    assert_eq!(
        registry.create_decoder(&config).expect_err("invalid"),
        SelectionError::Config(ConfigError::Size {
            width: 70_000,
            height: 1080
        })
    );
    // A size that is unknown (0 by 0) is fine.
    assert!(
        registry
            .create_decoder(&DecoderConfig::new(Codec::Av1))
            .is_ok()
    );
    assert_eq!(logged(&log), [(Backend::Nvdec, Codec::Av1)]);
}

// ── Registration ─────────────────────────────────────────────────────────

#[test]
fn a_backend_registers_once_per_direction() {
    let log = Log::default();
    let mut registry = Registry::new(Platform::Windows);
    registry
        .register_encoder(Fake::new(Backend::Amf, CodecSet::ALL, CodecSet::ALL, &log))
        .expect("registers");
    assert_eq!(
        registry.register_encoder(Fake::new(Backend::Amf, CodecSet::ALL, CodecSet::ALL, &log)),
        Err(RegistryError::Duplicate {
            backend: Backend::Amf
        })
    );
    // The same backend for the other direction is a separate registration.
    registry
        .register_decoder(Fake::new(Backend::Amf, CodecSet::ALL, CodecSet::ALL, &log))
        .expect("registers");
    assert_eq!(
        registry.register_decoder(Fake::new(Backend::Amf, CodecSet::ALL, CodecSet::ALL, &log)),
        Err(RegistryError::Duplicate {
            backend: Backend::Amf
        })
    );
}

#[test]
fn a_backend_outside_the_platform_chain_is_refused() {
    let log = Log::default();
    let all = |backend| Fake::new(backend, CodecSet::ALL, CodecSet::ALL, &log);

    let mut windows = Registry::new(Platform::Windows);
    assert_eq!(
        windows.register_encoder(all(Backend::Nvdec)),
        Err(RegistryError::NotInChain {
            backend: Backend::Nvdec
        })
    );
    assert_eq!(
        windows.register_decoder(all(Backend::Nvenc)),
        Err(RegistryError::NotInChain {
            backend: Backend::Nvenc
        })
    );
    assert_eq!(
        windows.register_encoder(all(Backend::VideoToolbox)),
        Err(RegistryError::NotInChain {
            backend: Backend::VideoToolbox
        })
    );
    assert_eq!(
        windows.register_encoder(all(Backend::SoftwareAv1)),
        Err(RegistryError::NotInChain {
            backend: Backend::SoftwareAv1
        })
    );

    let mut mac = Registry::new(Platform::MacOs);
    assert_eq!(
        mac.register_decoder(all(Backend::Nvdec)),
        Err(RegistryError::NotInChain {
            backend: Backend::Nvdec
        })
    );
    mac.register_encoder(all(Backend::VideoToolbox))
        .expect("registers");
    mac.register_decoder(all(Backend::VideoToolbox))
        .expect("registers");
}

#[test]
fn the_machine_is_what_the_backends_report() {
    use parties_encdec::selection::Direction;

    let log = Log::default();
    let mut registry = Registry::new(Platform::Windows);
    registry
        .register_encoder(Fake::new(Backend::Nvenc, H26X, H26X, &log))
        .expect("registers");
    registry
        .register_encoder(Fake::absent(Backend::Amf, &log))
        .expect("registers");
    registry
        .register_decoder(Fake::new(Backend::Nvdec, CodecSet::ALL, H26X, &log))
        .expect("ok");

    let machine = registry.machine();
    assert_eq!(machine.platform, Platform::Windows);
    assert_eq!(
        machine.reported(Backend::Nvenc, Direction::Encode),
        Some(H26X)
    );
    assert_eq!(machine.reported(Backend::Amf, Direction::Encode), None);
    assert_eq!(
        machine.reported(Backend::Nvdec, Direction::Decode),
        Some(CodecSet::ALL)
    );
    assert_eq!(machine.reported(Backend::Nvdec, Direction::Encode), None);
    assert_eq!(
        machine.reported(Backend::MediaFoundation, Direction::Decode),
        None
    );
    // Describing the machine makes nothing.
    assert!(logged(&log).is_empty());
}

/// The codecs the VideoToolbox decoder reports: those this Mac decodes in
/// hardware, `None` for none of them and on every other system.
fn video_toolbox() -> Option<CodecSet> {
    #[cfg(target_vendor = "apple")]
    return parties_encdec::DecoderFactory::codecs(
        &parties_encdec::backends::video_toolbox::VideoToolboxDecoderFactory,
    );
    #[cfg(not(target_vendor = "apple"))]
    None
}

/// What the built-in registry holds: on Windows NVENC and NVDEC when the
/// machine has an NVIDIA adapter, AMF when it has an AMD adapter (each
/// reporting every codec: the driver has the last word at `create`), Media
/// Foundation (the encoder only with a hardware adapter); on macOS the
/// VideoToolbox decoder with what the machine decodes, and its encoder of
/// H.264 and H.265; everywhere the software backends. Listing them touches no GPU and loads no vendor
/// library.
#[test]
fn builtin_registry_holds_only_what_is_implemented() {
    use parties_encdec::probe::{GpuVendor, adapters, has_hardware, has_vendor};
    use parties_encdec::selection::Direction;

    let registry = Registry::with_builtin();
    assert_eq!(registry.platform(), Platform::current());
    let machine = registry.machine();
    let adapters = adapters();
    let present =
        |vendor| (cfg!(windows) && has_vendor(&adapters, vendor)).then_some(CodecSet::ALL);
    let nvidia = present(GpuVendor::Nvidia);
    let amd = present(GpuVendor::Amd);
    let h264 = cfg!(feature = "software-h264");
    for backend in Backend::ALL {
        let expected_decode = match backend {
            Backend::SoftwareAv1 if cfg!(feature = "software-av1") => {
                Some(CodecSet::of(Codec::Av1))
            }
            Backend::OpenH264 if h264 => Some(CodecSet::of(Codec::H264)),
            Backend::MediaFoundation if cfg!(windows) => {
                Some(CodecSet::of(Codec::H264).with(Codec::H265))
            }
            Backend::Nvdec => nvidia,
            Backend::Amf => amd,
            Backend::VideoToolbox => video_toolbox(),
            _ => None,
        };
        assert_eq!(
            machine.reported(backend, Direction::Decode),
            expected_decode,
            "{backend}"
        );
        let expected_encode = match backend {
            Backend::OpenH264 if h264 => Some(CodecSet::of(Codec::H264)),
            Backend::MediaFoundation if cfg!(windows) && has_hardware(&adapters) => {
                Some(CodecSet::ALL)
            }
            Backend::Nvenc => nvidia,
            Backend::Amf => amd,
            Backend::VideoToolbox if cfg!(target_vendor = "apple") => {
                Some(CodecSet::of(Codec::H264).with(Codec::H265))
            }
            _ => None,
        };
        assert_eq!(
            machine.reported(backend, Direction::Encode),
            expected_encode,
            "{backend}"
        );
    }
}

/// The encoder plan of the built-in registry, at plan level only (nothing
/// is made): the vendor encoders first, in the order of `factory.cpp`
/// (NVENC, AMF, Media Foundation, OpenH264), each with every allowed codec,
/// the preferred one first; VideoToolbox on a Mac.
#[test]
fn builtin_encoder_plan_puts_the_vendor_encoders_first() {
    use parties_encdec::probe::{GpuVendor, adapters, has_hardware, has_vendor};
    use parties_encdec::selection::encoder_plan;

    let machine = Registry::with_builtin().machine();
    let adapters = adapters();
    let windows = cfg!(windows);
    let mut expected = Vec::new();
    for (backend, present) in [
        (
            Backend::Nvenc,
            windows && has_vendor(&adapters, GpuVendor::Nvidia),
        ),
        (
            Backend::Amf,
            windows && has_vendor(&adapters, GpuVendor::Amd),
        ),
        (Backend::MediaFoundation, windows && has_hardware(&adapters)),
    ] {
        if present {
            for codec in [Codec::Av1, Codec::H265, Codec::H264] {
                expected.push(Candidate { backend, codec });
            }
        }
    }
    if cfg!(target_vendor = "apple") {
        // No Mac encodes AV1.
        for codec in [Codec::H265, Codec::H264] {
            expected.push(Candidate {
                backend: Backend::VideoToolbox,
                codec,
            });
        }
    }
    if cfg!(feature = "software-h264") {
        expected.push(Candidate {
            backend: Backend::OpenH264,
            codec: Codec::H264,
        });
    }
    let plan = encoder_plan(&machine, Codec::Av1, CodecSet::ALL);
    assert_eq!(plan.candidates, expected);

    // A publisher narrowed to H.264 keeps the order of the backends.
    let plan = encoder_plan(&machine, Codec::H264, CodecSet::of(Codec::H264));
    let h264_only: Vec<Candidate> = expected
        .iter()
        .filter(|candidate| candidate.codec == Codec::H264)
        .copied()
        .collect();
    assert_eq!(plan.candidates, h264_only);
}

/// The decoder plans of the built-in registry: NVDEC, AMF, Media
/// Foundation, then software, as `create_decoder`; with the hardware
/// disabled (after a lost device) the vendor decoders are gone, as
/// `create_software_decoder`.
#[test]
fn builtin_decoder_plans_follow_the_factory() {
    use parties_encdec::probe::{GpuVendor, adapters, has_vendor};
    use parties_encdec::selection::decoder_plan;

    let machine = Registry::with_builtin().machine();
    let adapters = adapters();
    let windows = cfg!(windows);
    let nvidia = windows && has_vendor(&adapters, GpuVendor::Nvidia);
    let amd = windows && has_vendor(&adapters, GpuVendor::Amd);
    let backends = |codec, hardware| -> Vec<Backend> {
        decoder_plan(&machine, codec, hardware)
            .candidates
            .iter()
            .map(|candidate| candidate.backend)
            .collect()
    };
    let vendors = |codec| {
        let mut list = Vec::new();
        if video_toolbox().is_some_and(|codecs| codecs.contains(codec)) {
            list.push(Backend::VideoToolbox);
        }
        if nvidia {
            list.push(Backend::Nvdec);
        }
        if amd {
            list.push(Backend::Amf);
        }
        list
    };

    let mut h264 = vendors(Codec::H264);
    if windows {
        h264.push(Backend::MediaFoundation);
    }
    if cfg!(feature = "software-h264") {
        h264.push(Backend::OpenH264);
    }
    assert_eq!(backends(Codec::H264, HardwareDecode::Allowed), h264);
    let without: Vec<Backend> = h264
        .iter()
        .copied()
        .filter(|backend| !matches!(backend, Backend::Nvdec | Backend::Amf))
        .collect();
    assert_eq!(backends(Codec::H264, HardwareDecode::Disabled), without);

    let mut av1 = vendors(Codec::Av1);
    if cfg!(feature = "software-av1") {
        av1.push(Backend::SoftwareAv1);
    }
    assert_eq!(backends(Codec::Av1, HardwareDecode::Allowed), av1);

    let mut h265 = vendors(Codec::H265);
    if windows {
        h265.push(Backend::MediaFoundation);
    }
    assert_eq!(backends(Codec::H265, HardwareDecode::Allowed), h265);
}

/// The software registry: no H.265 decoder exists in software (the C++
/// had libhevc, which is not ported: no crate of it builds with cargo
/// alone under a permissive licence), so an H.265 stream has no decoder
/// once the hardware is out of the question.
#[test]
fn software_registry_has_no_h265_decoder() {
    let registry = Registry::with_software();
    for hardware in [HardwareDecode::Allowed, HardwareDecode::Disabled] {
        let config = DecoderConfig {
            hardware,
            ..DecoderConfig::new(Codec::H265)
        };
        assert!(matches!(
            registry.create_decoder(&config),
            Err(SelectionError::NoBackend { .. })
        ));
    }
}

/// After a device loss (`RecreateWithoutHardware`) the decoder of an
/// H.264 stream is made again with the vendor decoders skipped: in the
/// built-in registry that is the decoder of the system (Media Foundation,
/// VideoToolbox) then OpenH264 (the C++ `create_software_decoder`); in the software registry it is OpenH264.
#[cfg(feature = "software-h264")]
#[test]
fn recreating_without_hardware_lands_on_software() {
    use parties_encdec::selection::decoder_plan;

    let config = DecoderConfig {
        hardware: HardwareDecode::Disabled,
        ..DecoderConfig::new(Codec::H264)
    };
    let created = Registry::with_software()
        .create_decoder(&config)
        .expect("OpenH264");
    assert_eq!(
        created.candidate,
        Candidate {
            backend: Backend::OpenH264,
            codec: Codec::H264
        }
    );
    // The plan only: making the Media Foundation decoder is a GPU test.
    let machine = Registry::with_builtin().machine();
    let plan = decoder_plan(&machine, Codec::H264, HardwareDecode::Disabled);
    let backends: Vec<Backend> = plan.candidates.iter().map(|c| c.backend).collect();
    if cfg!(windows) {
        assert_eq!(backends, [Backend::MediaFoundation, Backend::OpenH264]);
    } else if video_toolbox().is_some_and(|codecs| codecs.contains(Codec::H264)) {
        assert_eq!(backends, [Backend::VideoToolbox, Backend::OpenH264]);
    } else {
        assert_eq!(backends, [Backend::OpenH264]);
    }
}
#[cfg(feature = "software-av1")]
#[test]
fn software_registry_makes_the_software_av1_decoder() {
    let registry = Registry::with_software();
    for hardware in [HardwareDecode::Allowed, HardwareDecode::Disabled] {
        let config = DecoderConfig {
            hardware,
            ..DecoderConfig::new(Codec::Av1)
        };
        let created = registry
            .create_decoder(&config)
            .expect("the software decoder");
        assert_eq!(
            created.candidate,
            Candidate {
                backend: Backend::SoftwareAv1,
                codec: Codec::Av1
            }
        );
        assert_eq!(
            created.instance.info(),
            DecoderInfo {
                backend: Backend::SoftwareAv1,
                codec: Codec::Av1
            }
        );
    }
}
