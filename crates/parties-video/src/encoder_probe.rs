//! Which encoder a share gets on this machine, asked before anything is
//! shared: what a settings page shows next to the choice of the codec.
//!
//! [`probe_encoder`] makes an encoder the way a send pipeline makes the
//! first encoder of a share ([`crate::send`]), drops it at once and says
//! what it was: the codec (which may be another than the preferred one),
//! the backend, and the display adapter it runs on when that can be told
//! ([`adapter_of`]). Like the pipeline it falls back to the software
//! codecs when the primary ones make nothing.
//!
//! The device matters. The hardware encoders of Windows take textures and
//! refuse a configuration without the Direct3D 11 device those live on:
//! a share of a screen or a window hands its encoder the device of the
//! capture, a share of a camera has none and is encoded by software. A
//! probe is given the device of the share it asks about, or none; without
//! one it answers what a share without one gets, which on Windows is the
//! software encoder whatever the graphics card.
//!
//! The adapters come from [`graphics_adapters`]: DXGI's list with the
//! names the system shows. `parties-encdec` lists the same adapters by
//! vendor only ([`parties_encdec::probe::adapters`]); the names are read
//! here, where they are shown.
//!
//! # What touches the GPU
//!
//! [`graphics_adapters`] does not: it makes a DXGI factory and reads each
//! adapter's description, no device. [`probe_encoder`] does, as making an
//! encoder does: a hardware backend loads the vendor's library and opens a
//! session on the device, which may take a noticeable time. Call it off
//! any thread that must not wait.
//!
//! # `unsafe`
//!
//! The DXGI listing on Windows; each block is allowed one at a time and
//! carries a `SAFETY:` comment.

use parties_encdec::probe::GpuVendor;
use parties_encdec::{
    Attempt, Backend, BackendKind, Codec, CodecSet, EncoderConfig, NativeHandle, Registry,
    SelectionError, Skipped,
};
use parties_media::VIDEO_DEFAULT_BITRATE;

use crate::codecs::Codecs;

/// The width of the picture a probe asks an encoder for, in pixels: 720p,
/// a size every backend takes.
pub const PROBE_WIDTH: u32 = 1280;

/// The height of the picture a probe asks an encoder for, in pixels.
pub const PROBE_HEIGHT: u32 = 720;

/// The frame rate a probe asks an encoder for: that of a share by default
/// ([`SendConfig::new`](crate::send::SendConfig::new)).
pub const PROBE_FPS: u32 = 30;

/// A display adapter, by what the system calls it.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct GraphicsAdapter {
    /// Its PCI vendor id (0x10DE NVIDIA, 0x1002 and 0x1022 AMD, 0x8086
    /// Intel).
    pub vendor_id: u32,
    /// Its name as the system reports it ("NVIDIA GeForce RTX 4070").
    pub name: String,
    /// Whether it is a software rasterizer (the "Microsoft Basic Render
    /// Driver"), which has no video engine.
    pub software: bool,
}

impl GraphicsAdapter {
    /// The vendor, as `parties-encdec` names it.
    #[must_use]
    pub const fn vendor(&self) -> GpuVendor {
        GpuVendor::from_pci_id(self.vendor_id)
    }
}

/// The display adapters of the machine in the system's order, at most
/// [`MAX_ADAPTERS`](parties_encdec::probe::MAX_ADAPTERS): DXGI's list on Windows, read without making a device;
/// empty when DXGI is not there or fails, and on other platforms.
#[must_use]
pub fn graphics_adapters() -> Vec<GraphicsAdapter> {
    #[cfg(windows)]
    {
        dxgi_adapters()
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

#[cfg(windows)]
fn dxgi_adapters() -> Vec<GraphicsAdapter> {
    use windows::Win32::Graphics::Dxgi::{
        CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, IDXGIFactory1,
    };

    // SAFETY: no precondition; the factory is released when dropped.
    #[allow(unsafe_code)]
    let Ok(factory) = (unsafe { CreateDXGIFactory1::<IDXGIFactory1>() }) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for index in 0..parties_encdec::probe::MAX_ADAPTERS as u32 {
        // SAFETY: a live factory; an index past the last adapter returns
        // `DXGI_ERROR_NOT_FOUND`, which ends the loop.
        #[allow(unsafe_code)]
        let Ok(adapter) = (unsafe { factory.EnumAdapters1(index) }) else {
            break;
        };
        // SAFETY: a live adapter; the description is a plain value.
        #[allow(unsafe_code)]
        let Ok(description) = (unsafe { adapter.GetDesc1() }) else {
            continue;
        };
        found.push(GraphicsAdapter {
            vendor_id: description.VendorId,
            name: adapter_name(&description.Description),
            software: description.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0,
        });
    }
    found
}

/// The name in the fixed UTF-16 field of an adapter's description: up to
/// its first NUL, without the spaces some drivers pad it with.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
fn adapter_name(field: &[u16]) -> String {
    let length = field
        .iter()
        .position(|unit| *unit == 0)
        .unwrap_or(field.len());
    String::from_utf16_lossy(&field[..length]).trim().to_owned()
}

/// The name of the adapter an encoder of `backend` runs on, when the
/// backend tells which of `adapters` that is:
///
/// - NVENC: the first hardware NVIDIA adapter;
/// - AMF: the first hardware AMD adapter;
/// - Media Foundation: the hardware adapter, when there is exactly one (on
///   a machine with several, the system picks the transform, and which
///   adapter is behind it is not told);
/// - anything else (the software encoders, VideoToolbox): `None`.
#[must_use]
pub fn adapter_of(backend: Backend, adapters: &[GraphicsAdapter]) -> Option<&str> {
    let mut hardware = adapters.iter().filter(|adapter| !adapter.software);
    let adapter = match backend {
        Backend::Nvenc => hardware.find(|adapter| adapter.vendor() == GpuVendor::Nvidia),
        Backend::Amf => hardware.find(|adapter| adapter.vendor() == GpuVendor::Amd),
        Backend::MediaFoundation => match (hardware.next(), hardware.next()) {
            (Some(only), None) => Some(only),
            _ => None,
        },
        _ => None,
    };
    adapter.map(|adapter| adapter.name.as_str())
}

/// The encoder a share that prefers `preferred` gets on this machine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProbedEncoder {
    /// The codec that was asked for.
    pub preferred: Codec,
    /// The codec the encoder makes: `preferred` when a backend makes it and
    /// it is allowed, otherwise the best one that could be made.
    pub codec: Codec,
    /// The backend that encodes.
    pub backend: Backend,
    /// The name of the adapter it runs on, when known ([`adapter_of`]).
    pub device: Option<String>,
}

impl ProbedEncoder {
    /// Whether the encoder is a hardware one: anything but the software
    /// backends.
    #[must_use]
    pub const fn hardware(&self) -> bool {
        !matches!(self.backend.kind(), BackendKind::Software)
    }
}

/// The configuration of the first encoder of a share, as the send pipeline
/// fills it: the probe's size and rate, the default bitrate, the device of
/// the share.
fn probe_config(
    preferred: Codec,
    allowed: CodecSet,
    device: Option<&NativeHandle>,
) -> EncoderConfig {
    let mut config = EncoderConfig::new(PROBE_WIDTH, PROBE_HEIGHT);
    config.fps = PROBE_FPS;
    config.bitrate = VIDEO_DEFAULT_BITRATE;
    config.device = device.cloned();
    config.preferred_codec = preferred;
    config.allowed_codecs = allowed;
    if !allowed.contains(preferred) {
        // A preferred codec outside the allowed set: the best allowed, as
        // the send pipeline takes it.
        if let Some(best) = allowed.iter().next() {
            config.preferred_codec = best;
        }
    }
    config
}

/// What `registry` makes for `config`: the encoder is dropped before this
/// returns, and what it said it was is kept.
fn probe_registry(
    registry: &Registry,
    config: &EncoderConfig,
) -> Result<(Backend, Codec), SelectionError> {
    let created = registry.create_encoder(config)?;
    for attempt in &created.failed {
        log_attempt(attempt);
    }
    let info = created.instance.info();
    Ok((info.backend, info.codec))
}

fn log_attempt(attempt: &Attempt) {
    tracing::info!(
        backend = %attempt.candidate.backend,
        codec = %attempt.candidate.codec,
        error = %attempt.error,
        "encoder probe: a backend made no encoder"
    );
}

/// Says at INFO why a registry made nothing.
fn log_failure(registry: &'static str, error: &SelectionError) {
    match error {
        SelectionError::NoBackend { failed, skipped } => {
            for attempt in failed {
                log_attempt(attempt);
            }
            tracing::info!(
                registry,
                failed = failed.len(),
                skipped = skipped.len(),
                "encoder probe: no backend of the registry made an encoder"
            );
        }
        SelectionError::Config(error) => {
            tracing::info!(registry, %error, "encoder probe: the configuration was refused");
        }
    }
}

/// `first` with what `second` tried or left out beyond it: the error of a
/// probe that asked two registries.
fn merge_errors(first: SelectionError, second: SelectionError) -> SelectionError {
    match (first, second) {
        (
            SelectionError::NoBackend {
                mut failed,
                mut skipped,
            },
            SelectionError::NoBackend {
                failed: more_failed,
                skipped: more_skipped,
            },
        ) => {
            for attempt in more_failed {
                if !failed
                    .iter()
                    .any(|known| known.candidate == attempt.candidate)
                {
                    failed.push(attempt);
                }
            }
            // What one registry left out and the other tried was tried.
            let tried = |entry: &Skipped| {
                failed.iter().any(|attempt| {
                    attempt.candidate.backend == entry.backend
                        && attempt.candidate.codec == entry.codec
                })
            };
            skipped.retain(|entry| !tried(entry));
            for entry in more_skipped {
                let known = skipped
                    .iter()
                    .any(|known| known.backend == entry.backend && known.codec == entry.codec);
                if !known && !tried(&entry) {
                    skipped.push(entry);
                }
            }
            SelectionError::NoBackend { failed, skipped }
        }
        // An invalid configuration is the same for both.
        (first, _) => first,
    }
}

/// Finds the encoder a share that prefers `preferred` gets when the room
/// allows `allowed`.
///
/// An encoder is made the way a send pipeline makes the first encoder of
/// a share: [`PROBE_WIDTH`] x [`PROBE_HEIGHT`] at [`PROBE_FPS`] frames a
/// second and the default bitrate, on `device` (the Direct3D 11 device a
/// share of a screen hands its encoder, see the module documentation;
/// `None` for a share without one), with a
/// preferred codec outside `allowed` replaced by the best allowed one;
/// from the primary registry of `codecs` and, when that makes none, from
/// the software registry. It is dropped at once. `adapters`
/// ([`graphics_adapters`]) name the device of the answer.
///
/// What was found, and why a backend made nothing, is logged at INFO.
///
/// Making an encoder touches the GPU: call this off any thread that must
/// not wait.
///
/// # Errors
///
/// [`SelectionError::Config`] when `allowed` is empty;
/// [`SelectionError::NoBackend`] when neither registry made an encoder,
/// with what both tried and left out.
pub fn probe_encoder(
    codecs: &Codecs,
    preferred: Codec,
    allowed: CodecSet,
    device: Option<&NativeHandle>,
    adapters: &[GraphicsAdapter],
) -> Result<ProbedEncoder, SelectionError> {
    let config = probe_config(preferred, allowed, device);
    let primary = codecs.primary();
    let software = codecs.software_registry();
    let made = match probe_registry(primary, &config) {
        Ok(made) => made,
        Err(error) => {
            log_failure("primary", &error);
            if core::ptr::eq(primary, software) {
                // One registry for both: there is nothing else to ask.
                return Err(error);
            }
            match probe_registry(software, &config) {
                Ok(made) => made,
                Err(second) => {
                    log_failure("software", &second);
                    return Err(merge_errors(error, second));
                }
            }
        }
    };
    let (backend, codec) = made;
    let probed = ProbedEncoder {
        preferred,
        codec,
        backend,
        device: adapter_of(backend, adapters).map(str::to_owned),
    };
    tracing::info!(
        preferred = %probed.preferred,
        codec = %probed.codec,
        backend = %probed.backend,
        device = probed.device.as_deref().unwrap_or("unknown"),
        hardware = probed.hardware(),
        "encoder probe: found"
    );
    Ok(probed)
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::{Arc, Mutex};

    use parties_encdec::{
        CreateError, EncodeError, EncodedFrame, EncoderFactory, EncoderInfo, GpuFrame, Platform,
        VideoEncoder,
    };

    use super::*;

    /// An encoder that encodes nothing: a probe only asks what it is.
    struct IdleEncoder(EncoderInfo);

    impl VideoEncoder for IdleEncoder {
        fn encode(
            &mut self,
            _frame: &GpuFrame,
            _force_keyframe: bool,
        ) -> Result<Option<EncodedFrame>, EncodeError> {
            Ok(None)
        }

        fn set_bitrate(&mut self, _bits_per_second: u32) {}

        fn info(&self) -> EncoderInfo {
            self.0
        }
    }

    /// What a configuration asked an encoder for.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    struct Request {
        width: u32,
        height: u32,
        fps: u32,
        bitrate: u32,
        on_a_device: bool,
    }

    /// What a scripted backend was asked, shared with the test.
    #[derive(Default)]
    struct Asked {
        attempts: AtomicU64,
        last: Mutex<Option<Request>>,
    }

    /// A backend that reports `codecs` and makes them, or refuses each.
    struct Scripted {
        backend: Backend,
        codecs: CodecSet,
        refuses: bool,
        asked: Arc<Asked>,
    }

    impl Scripted {
        fn making(backend: Backend, codecs: CodecSet) -> (Self, Arc<Asked>) {
            Self::new(backend, codecs, false)
        }

        fn refusing(backend: Backend, codecs: CodecSet) -> (Self, Arc<Asked>) {
            Self::new(backend, codecs, true)
        }

        fn new(backend: Backend, codecs: CodecSet, refuses: bool) -> (Self, Arc<Asked>) {
            let asked = Arc::new(Asked::default());
            let factory = Self {
                backend,
                codecs,
                refuses,
                asked: Arc::clone(&asked),
            };
            (factory, asked)
        }
    }

    impl EncoderFactory for Scripted {
        fn backend(&self) -> Backend {
            self.backend
        }

        fn codecs(&self) -> Option<CodecSet> {
            Some(self.codecs)
        }

        fn create(
            &self,
            config: &EncoderConfig,
            codec: Codec,
        ) -> Result<Box<dyn VideoEncoder>, CreateError> {
            self.asked.attempts.fetch_add(1, Ordering::AcqRel);
            *self.asked.last.lock().expect("no test panicked with it") = Some(Request {
                width: config.width,
                height: config.height,
                fps: config.fps,
                bitrate: config.bitrate,
                on_a_device: config.device.is_some(),
            });
            if self.refuses {
                return Err(CreateError::Unavailable {
                    backend: self.backend,
                    reason: "scripted to refuse",
                });
            }
            Ok(Box::new(IdleEncoder(EncoderInfo {
                backend: self.backend,
                codec,
                width: config.width,
                height: config.height,
            })))
        }
    }

    /// A Windows registry of scripted backends.
    fn registry(factories: Vec<Scripted>) -> Arc<Registry> {
        let mut registry = Registry::new(Platform::Windows);
        for factory in factories {
            registry
                .register_encoder(Box::new(factory))
                .expect("a backend of the Windows chain, once");
        }
        Arc::new(registry)
    }

    fn empty() -> Arc<Registry> {
        registry(Vec::new())
    }

    fn adapter(vendor_id: u32, name: &str) -> GraphicsAdapter {
        GraphicsAdapter {
            vendor_id,
            name: name.to_owned(),
            software: false,
        }
    }

    fn basic_render_driver() -> GraphicsAdapter {
        GraphicsAdapter {
            vendor_id: 0x1414,
            name: "Microsoft Basic Render Driver".to_owned(),
            software: true,
        }
    }

    /// A laptop: an integrated Intel adapter, a discrete NVIDIA one.
    fn laptop() -> Vec<GraphicsAdapter> {
        vec![
            adapter(0x8086, "Intel(R) Iris(R) Xe Graphics"),
            adapter(0x10DE, "NVIDIA GeForce RTX 4070"),
            basic_render_driver(),
        ]
    }

    #[test]
    fn the_preferred_codec_is_taken_from_the_first_backend_that_makes_it() {
        let (nvenc, asked) = Scripted::making(Backend::Nvenc, CodecSet::ALL);
        let (software, software_asked) =
            Scripted::making(Backend::OpenH264, CodecSet::of(Codec::H264));
        let codecs = Codecs::new(registry(vec![nvenc]), registry(vec![software]));
        for preferred in Codec::ALL {
            let probed = probe_encoder(&codecs, preferred, CodecSet::ALL, None, &laptop())
                .expect("the scripted NVENC makes every codec");
            assert_eq!(
                probed,
                ProbedEncoder {
                    preferred,
                    codec: preferred,
                    backend: Backend::Nvenc,
                    device: Some("NVIDIA GeForce RTX 4070".to_owned()),
                }
            );
            assert!(probed.hardware());
        }
        // One encoder for each probe, made as the first one of a share:
        // 720p at 30 frames a second, the default bitrate, no device.
        assert_eq!(asked.attempts.load(Ordering::Acquire), 3);
        assert_eq!(
            *asked.last.lock().expect("not poisoned"),
            Some(Request {
                width: 1280,
                height: 720,
                fps: 30,
                bitrate: VIDEO_DEFAULT_BITRATE,
                on_a_device: false,
            })
        );
        // The software registry is not asked while the primary one answers.
        assert_eq!(software_asked.attempts.load(Ordering::Acquire), 0);
    }

    #[test]
    fn the_device_of_the_share_reaches_the_encoder() {
        let (nvenc, asked) = Scripted::making(Backend::Nvenc, CodecSet::ALL);
        let codecs = Codecs::new(registry(vec![nvenc]), empty());
        // Any payload stands for the device: the scripted backend only
        // looks whether there is one.
        let device = NativeHandle::new(7_u8);
        probe_encoder(&codecs, Codec::Av1, CodecSet::ALL, Some(&device), &laptop())
            .expect("the scripted NVENC makes AV1");
        let last = asked.last.lock().expect("not poisoned").expect("asked");
        assert!(last.on_a_device);
    }

    #[test]
    fn a_preferred_codec_that_is_not_allowed_gives_the_best_allowed_one() {
        let (nvenc, _) = Scripted::making(Backend::Nvenc, CodecSet::ALL);
        let codecs = Codecs::new(registry(vec![nvenc]), empty());
        let allowed = CodecSet::of(Codec::H264).with(Codec::H265);
        let probed = probe_encoder(&codecs, Codec::Av1, allowed, None, &laptop()).expect("H.265");
        assert_eq!(probed.preferred, Codec::Av1);
        assert_eq!(probed.codec, Codec::H265);
        // A backend that does not report the preferred codec makes its best.
        let (amf, _) = Scripted::making(Backend::Amf, CodecSet::of(Codec::H264));
        let codecs = Codecs::new(registry(vec![amf]), empty());
        let probed = probe_encoder(&codecs, Codec::Av1, CodecSet::ALL, None, &[]).expect("H.264");
        assert_eq!(
            (probed.codec, probed.backend, probed.device),
            (Codec::H264, Backend::Amf, None)
        );
    }

    #[test]
    fn a_backend_that_refuses_falls_to_the_next() {
        let (nvenc, nvenc_asked) = Scripted::refusing(Backend::Nvenc, CodecSet::ALL);
        let (mft, mft_asked) = Scripted::making(Backend::MediaFoundation, CodecSet::ALL);
        let codecs = Codecs::new(registry(vec![nvenc, mft]), empty());
        let adapters = [adapter(0x8086, "Intel(R) UHD Graphics 770")];
        let probed = probe_encoder(&codecs, Codec::H265, CodecSet::ALL, None, &adapters)
            .expect("Media Foundation makes it");
        assert_eq!(
            probed,
            ProbedEncoder {
                preferred: Codec::H265,
                codec: Codec::H265,
                backend: Backend::MediaFoundation,
                device: Some("Intel(R) UHD Graphics 770".to_owned()),
            }
        );
        assert!(probed.hardware());
        // NVENC was asked for every codec before the next backend was.
        assert_eq!(nvenc_asked.attempts.load(Ordering::Acquire), 3);
        assert_eq!(mft_asked.attempts.load(Ordering::Acquire), 1);
    }

    #[test]
    fn a_primary_registry_with_nothing_gives_the_software_encoder() {
        // Nothing registered at all.
        let (software, asked) = Scripted::making(Backend::OpenH264, CodecSet::of(Codec::H264));
        let codecs = Codecs::new(empty(), registry(vec![software]));
        let probed = probe_encoder(&codecs, Codec::Av1, CodecSet::ALL, None, &laptop())
            .expect("the software registry makes H.264");
        assert_eq!(
            probed,
            ProbedEncoder {
                preferred: Codec::Av1,
                codec: Codec::H264,
                backend: Backend::OpenH264,
                device: None,
            }
        );
        assert!(!probed.hardware());
        assert_eq!(asked.attempts.load(Ordering::Acquire), 1);

        // Hardware that refuses everything.
        let (nvenc, nvenc_asked) = Scripted::refusing(Backend::Nvenc, CodecSet::ALL);
        let (software, _) = Scripted::making(Backend::OpenH264, CodecSet::of(Codec::H264));
        let codecs = Codecs::new(registry(vec![nvenc]), registry(vec![software]));
        let probed = probe_encoder(&codecs, Codec::H265, CodecSet::ALL, None, &laptop())
            .expect("the software registry makes H.264");
        assert_eq!(
            (probed.codec, probed.backend),
            (Codec::H264, Backend::OpenH264)
        );
        assert_eq!(nvenc_asked.attempts.load(Ordering::Acquire), 3);
    }

    #[test]
    fn nothing_at_all_is_the_error_with_what_both_registries_tried() {
        let codecs = Codecs::new(empty(), empty());
        let error = probe_encoder(&codecs, Codec::Av1, CodecSet::ALL, None, &laptop())
            .expect_err("nothing is registered");
        let SelectionError::NoBackend { failed, .. } = &error else {
            panic!("expected no backend, got {error:?}");
        };
        assert!(failed.is_empty());

        let (nvenc, _) = Scripted::refusing(Backend::Nvenc, CodecSet::ALL);
        let (software, software_asked) =
            Scripted::refusing(Backend::OpenH264, CodecSet::of(Codec::H264));
        let codecs = Codecs::new(registry(vec![nvenc]), registry(vec![software]));
        let error = probe_encoder(&codecs, Codec::Av1, CodecSet::ALL, None, &laptop())
            .expect_err("both refuse");
        let SelectionError::NoBackend { failed, skipped } = &error else {
            panic!("expected no backend, got {error:?}");
        };
        let tried: Vec<(Backend, Codec)> = failed
            .iter()
            .map(|attempt| (attempt.candidate.backend, attempt.candidate.codec))
            .collect();
        assert_eq!(
            tried,
            [
                (Backend::Nvenc, Codec::Av1),
                (Backend::Nvenc, Codec::H265),
                (Backend::Nvenc, Codec::H264),
                (Backend::OpenH264, Codec::H264),
            ]
        );
        // What was tried in the end is not also listed as left out.
        assert!(
            !skipped
                .iter()
                .any(|entry| entry.backend == Backend::OpenH264 && entry.codec == Codec::H264),
            "{skipped:?}"
        );
        assert_eq!(software_asked.attempts.load(Ordering::Acquire), 1);

        // No codec is allowed: the configuration is refused, nothing asked.
        let (nvenc, asked) = Scripted::making(Backend::Nvenc, CodecSet::ALL);
        let codecs = Codecs::new(registry(vec![nvenc]), empty());
        let error = probe_encoder(&codecs, Codec::Av1, CodecSet::EMPTY, None, &laptop())
            .expect_err("nothing is allowed");
        assert!(matches!(error, SelectionError::Config(_)), "{error:?}");
        assert_eq!(asked.attempts.load(Ordering::Acquire), 0);
    }

    #[test]
    fn one_registry_for_both_is_asked_once() {
        let (nvenc, asked) = Scripted::refusing(Backend::Nvenc, CodecSet::of(Codec::H264));
        let both = registry(vec![nvenc]);
        let codecs = Codecs::new(Arc::clone(&both), both);
        probe_encoder(&codecs, Codec::H264, CodecSet::ALL, None, &[]).expect_err("it refuses");
        assert_eq!(asked.attempts.load(Ordering::Acquire), 1);
    }

    #[test]
    fn the_adapter_of_a_backend_is_the_one_of_its_vendor() {
        let laptop = laptop();
        assert_eq!(
            adapter_of(Backend::Nvenc, &laptop),
            Some("NVIDIA GeForce RTX 4070")
        );
        // No AMD adapter; two hardware adapters, so Media Foundation's is
        // not told; the software encoder runs on none.
        assert_eq!(adapter_of(Backend::Amf, &laptop), None);
        assert_eq!(adapter_of(Backend::MediaFoundation, &laptop), None);
        assert_eq!(adapter_of(Backend::OpenH264, &laptop), None);
        assert_eq!(adapter_of(Backend::VideoToolbox, &laptop), None);

        // Both PCI ids of AMD; the first of two cards of a vendor.
        let amd = [
            basic_render_driver(),
            adapter(0x1022, "AMD Radeon(TM) Graphics"),
            adapter(0x1002, "AMD Radeon RX 7800 XT"),
        ];
        assert_eq!(
            adapter_of(Backend::Amf, &amd),
            Some("AMD Radeon(TM) Graphics")
        );
        assert_eq!(adapter_of(Backend::Nvenc, &amd), None);

        // Exactly one hardware adapter: Media Foundation runs on it; the
        // software rasterizer does not count.
        let desktop = [
            adapter(0x8086, "Intel(R) Arc(TM) A770 Graphics"),
            basic_render_driver(),
        ];
        assert_eq!(
            adapter_of(Backend::MediaFoundation, &desktop),
            Some("Intel(R) Arc(TM) A770 Graphics")
        );

        // A software adapter of a vendor is not that vendor's hardware.
        let software_only = [
            GraphicsAdapter {
                software: true,
                ..adapter(0x10DE, "NVIDIA in name only")
            },
            basic_render_driver(),
        ];
        for backend in [Backend::Nvenc, Backend::Amf, Backend::MediaFoundation] {
            assert_eq!(adapter_of(backend, &software_only), None);
            assert_eq!(adapter_of(backend, &[]), None);
        }
    }

    #[test]
    fn an_adapter_name_ends_at_its_first_nul() {
        let mut field = [0_u16; 128];
        for (slot, unit) in field
            .iter_mut()
            .zip("NVIDIA GeForce RTX 4070  ".encode_utf16())
        {
            *slot = unit;
        }
        assert_eq!(adapter_name(&field), "NVIDIA GeForce RTX 4070");
        assert_eq!(adapter_name(&[0; 128]), "");
        // A field filled to its end has no NUL.
        assert_eq!(adapter_name(&[u16::from(b'x'); 128]).len(), 128);
    }

    /// Only lists: a DXGI factory and the adapters' descriptions, no device.
    #[test]
    fn the_adapters_of_this_machine_are_listed_within_the_bound() {
        let adapters = graphics_adapters();
        assert!(adapters.len() <= parties_encdec::probe::MAX_ADAPTERS);
        // The names are what `parties-encdec` counts the vendors of.
        let vendors = parties_encdec::probe::adapters();
        assert_eq!(adapters.len(), vendors.len());
        for (named, counted) in adapters.iter().zip(&vendors) {
            assert_eq!(named.vendor(), counted.vendor);
            assert_eq!(named.software, counted.software);
        }
    }

    /// The real OpenH264, which touches no GPU: H.264 whatever is preferred.
    #[cfg(windows)]
    #[test]
    fn the_software_codecs_answer_h264_for_every_preferred_codec() {
        let codecs = Codecs::software();
        for preferred in Codec::ALL {
            let probed = probe_encoder(&codecs, preferred, CodecSet::ALL, None, &laptop())
                .expect("OpenH264 makes H.264");
            assert_eq!(
                probed,
                ProbedEncoder {
                    preferred,
                    codec: Codec::H264,
                    backend: Backend::OpenH264,
                    device: None,
                }
            );
            assert!(!probed.hardware());
        }
        // H.264 is not allowed: the software codecs have nothing else.
        let allowed = CodecSet::of(Codec::Av1).with(Codec::H265);
        let error =
            probe_encoder(&codecs, Codec::Av1, allowed, None, &[]).expect_err("no AV1 encoder");
        assert!(
            matches!(error, SelectionError::NoBackend { .. }),
            "{error:?}"
        );
    }
}
