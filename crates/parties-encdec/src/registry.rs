//! The registry of backend constructors, and the walk over the candidates
//! of a selection. With [`crate::selection`], the port of
//! `encdec/src/factory.cpp`.
//!
//! The C++ factory names every backend class and calls `init` on each in
//! turn. Here a backend is a trait object ([`EncoderFactory`],
//! [`DecoderFactory`]) that is registered, and the factory is the walk:
//!
//! 1. [`Registry::machine`] asks every registered backend which codecs it
//!    reports, which gives the [`Machine`] description.
//! 2. [`crate::selection`] turns that into the ordered candidates.
//! 3. [`Registry::create_encoder`] and [`Registry::create_decoder`] call
//!    the constructors in that order and return the first that works, with
//!    the list of what failed before it.
//!
//! A backend that is not registered is not present, so it is never tried:
//! there are no placeholders. [`Registry::with_builtin`] registers what
//! this crate implements (on Windows NVENC and NVDEC with an NVIDIA
//! adapter, AMF with an AMD adapter, Media Foundation; everywhere OpenH264
//! and the software AV1 decoder); [`Registry::with_software`] only the
//! software part.
//!
//! A failed `create` is not the end of the walk: its typed reason
//! ([`CreateError`]) goes into [`Created::failed`] or
//! [`SelectionError::NoBackend`] and the next candidate is tried, so a
//! machine whose NVIDIA driver refuses AV1 ends up on NVENC's H.265, then
//! on AMF or Media Foundation. A decoder whose device was lost is made
//! again with [`HardwareDecode::Disabled`](crate::config::HardwareDecode::Disabled),
//! which leaves the vendor decoders out of the plan and lands on Media
//! Foundation or software.
//!
//! One difference from the C++ walk: there, a backend's `init` tries its
//! codecs itself and gives up as a whole when a later step fails (NVENC
//! finds AV1, then fails to configure it, and the factory moves on to
//! AMF). Here every `(backend, codec)` pair is its own candidate, so after
//! such a failure the same backend is tried with its next codec before
//! the next backend. The order of the successful cases is the same.

use core::fmt;

use thiserror::Error;

use crate::codec::{Backend, Codec, CodecSet};
use crate::config::{DecoderConfig, EncoderConfig};
use crate::decoder::VideoDecoder;
use crate::encoder::VideoEncoder;
use crate::error::{ConfigError, CreateError};
use crate::selection::{
    Candidate, Direction, Machine, Plan, Platform, SkipReason, Skipped, decoder_order,
    decoder_plan, encoder_order, encoder_plan, handled_codecs,
};

/// Makes encoders of one backend.
pub trait EncoderFactory: Send + Sync {
    /// The backend.
    fn backend(&self) -> Backend;

    /// The codecs the backend reports for this machine, or `None` when it
    /// is not present (its library is not installed, no device of the
    /// vendor). This may load the vendor's library and ask the device, so
    /// an implementation caches the answer.
    ///
    /// The answer may be optimistic: [`create`](Self::create) has the last
    /// word, and a refusal there moves the selection on.
    fn codecs(&self) -> Option<CodecSet>;

    /// Makes an encoder of `codec` for `config`, which is already
    /// normalized ([`EncoderConfig::normalized`]).
    ///
    /// # Errors
    ///
    /// Why the backend cannot do it; the selection tries the next
    /// candidate.
    fn create(
        &self,
        config: &EncoderConfig,
        codec: Codec,
    ) -> Result<Box<dyn VideoEncoder>, CreateError>;
}

/// Makes decoders of one backend.
pub trait DecoderFactory: Send + Sync {
    /// The backend.
    fn backend(&self) -> Backend;

    /// The codecs the backend reports for this machine, or `None` when it
    /// is not present. See [`EncoderFactory::codecs`].
    fn codecs(&self) -> Option<CodecSet>;

    /// Makes a decoder for `config`.
    ///
    /// # Errors
    ///
    /// Why the backend cannot do it; the selection tries the next
    /// candidate.
    fn create(&self, config: &DecoderConfig) -> Result<Box<dyn VideoDecoder>, CreateError>;
}

/// Why a backend cannot be registered.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum RegistryError {
    /// A constructor of this backend is registered already.
    #[error("{backend} is already registered")]
    Duplicate {
        /// The backend.
        backend: Backend,
    },
    /// The backend is not in the chain of the registry's platform for this
    /// direction ([`encoder_order`], [`decoder_order`]), so it would never
    /// be tried: NVDEC registered as an encoder, VideoToolbox on Windows.
    #[error("{backend} is not in the selection order of this platform")]
    NotInChain {
        /// The backend.
        backend: Backend,
    },
}

/// A candidate that was tried and failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Attempt {
    /// What was tried.
    pub candidate: Candidate,
    /// Why it failed.
    pub error: CreateError,
}

/// An encoder or decoder that a selection produced.
pub struct Created<T: ?Sized> {
    /// The backend and codec that won. For an encoder the codec may differ
    /// from the preferred one.
    pub candidate: Candidate,
    /// The candidates that were tried before it and failed, in order.
    pub failed: Vec<Attempt>,
    /// The encoder or decoder.
    pub instance: Box<T>,
}

impl<T: ?Sized> fmt::Debug for Created<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Created")
            .field("candidate", &self.candidate)
            .field("failed", &self.failed)
            .finish_non_exhaustive()
    }
}

/// Why a selection produced nothing.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum SelectionError {
    /// The configuration is invalid, so no backend was asked.
    #[error("invalid configuration: {0}")]
    Config(#[from] ConfigError),
    /// No candidate worked ("No encoder available", "No decoder available
    /// for ..." in the C++ log).
    #[error(
        "no backend is available: {} candidates failed, {} were skipped",
        failed.len(),
        skipped.len()
    )]
    NoBackend {
        /// Every candidate with the reason it failed, in the order tried.
        failed: Vec<Attempt>,
        /// What the selection left out, with the reasons.
        skipped: Vec<Skipped>,
    },
}

/// The registered backends of one platform.
pub struct Registry {
    platform: Platform,
    /// At most one per backend, so at most [`Backend::COUNT`].
    encoders: Vec<Box<dyn EncoderFactory>>,
    /// At most one per backend, so at most [`Backend::COUNT`].
    decoders: Vec<Box<dyn DecoderFactory>>,
}

impl Registry {
    /// A registry for `platform` with nothing registered.
    #[must_use]
    pub const fn new(platform: Platform) -> Self {
        Self {
            platform,
            encoders: Vec::new(),
            decoders: Vec::new(),
        }
    }

    /// A registry for the platform this crate was compiled for, with every
    /// backend this crate implements. On Windows: NVENC and NVDEC when
    /// [`crate::probe`] finds an NVIDIA adapter, AMF (encoder and decoder)
    /// when it finds an AMD adapter, the Media Foundation encoder when it
    /// finds a hardware adapter, and the Media Foundation decoder; then the
    /// software backends of [`with_software`](Self::with_software).
    /// [`crate::selection`] tries them in the order of `factory.cpp`:
    /// NVENC, AMF, Media Foundation, OpenH264 for encoding; NVDEC, AMF,
    /// Media Foundation, OpenH264 or the AV1 decoder for decoding.
    /// On macOS and iOS: the VideoToolbox encoder and decoder, then the
    /// software backends.
    ///
    /// Making the registry and asking it for [`machine`](Self::machine)
    /// touches no GPU and loads no vendor library: the vendor factories
    /// report every codec from the adapter list alone, and `create` asks
    /// the driver. Creating an encoder or decoder through it may touch the
    /// GPU.
    #[must_use]
    pub fn with_builtin() -> Self {
        #[allow(unused_mut)]
        let mut registry = Self::with_software();
        #[cfg(windows)]
        {
            use crate::backends::amf::{AmfDecoderFactory, AmfEncoderFactory};
            use crate::backends::media_foundation::{
                MediaFoundationDecoderFactory, MediaFoundationEncoderFactory,
            };
            use crate::backends::nvidia::{NvdecDecoderFactory, NvencEncoderFactory};
            use crate::probe::{GpuVendor, has_vendor};

            let adapters = crate::probe::adapters();
            if has_vendor(&adapters, GpuVendor::Nvidia) {
                registry
                    .encoders
                    .push(Box::new(NvencEncoderFactory::with_adapters(
                        adapters.clone(),
                    )));
                registry
                    .decoders
                    .push(Box::new(NvdecDecoderFactory::with_adapters(
                        adapters.clone(),
                    )));
            }
            if has_vendor(&adapters, GpuVendor::Amd) {
                registry
                    .encoders
                    .push(Box::new(AmfEncoderFactory::with_adapters(adapters.clone())));
                registry
                    .decoders
                    .push(Box::new(AmfDecoderFactory::with_adapters(adapters.clone())));
            }
            registry
                .encoders
                .push(Box::new(MediaFoundationEncoderFactory::with_adapters(
                    adapters,
                )));
            registry
                .decoders
                .push(Box::new(MediaFoundationDecoderFactory));
        }
        #[cfg(target_vendor = "apple")]
        {
            use crate::backends::video_toolbox::{
                VideoToolboxDecoderFactory, VideoToolboxEncoderFactory,
            };
            registry.encoders.push(Box::new(VideoToolboxEncoderFactory));
            registry.decoders.push(Box::new(VideoToolboxDecoderFactory));
        }
        registry
    }

    /// A registry for the platform this crate was compiled for with the
    /// software backends only: OpenH264 (feature `software-h264`) and the
    /// AV1 decoder (feature `software-av1`). Nothing it makes touches a
    /// GPU; it is what the tests use, and what is left once the hardware
    /// is out of the question.
    #[must_use]
    pub fn with_software() -> Self {
        #[allow(unused_mut)]
        let mut registry = Self::new(Platform::current());
        #[cfg(feature = "software-h264")]
        {
            use crate::backends::openh264::{OpenH264DecoderFactory, OpenH264EncoderFactory};
            registry.encoders.push(Box::new(OpenH264EncoderFactory));
            registry.decoders.push(Box::new(OpenH264DecoderFactory));
        }
        #[cfg(feature = "software-av1")]
        registry
            .decoders
            .push(Box::new(crate::backends::software_av1::SoftwareAv1Factory));
        registry
    }

    /// The platform the registry selects for.
    #[must_use]
    pub const fn platform(&self) -> Platform {
        self.platform
    }

    /// Registers a constructor of encoders.
    ///
    /// # Errors
    ///
    /// [`RegistryError::NotInChain`] when the backend is never tried for
    /// encoding on this platform; [`RegistryError::Duplicate`] when one of
    /// this backend is registered already.
    pub fn register_encoder(
        &mut self,
        factory: Box<dyn EncoderFactory>,
    ) -> Result<(), RegistryError> {
        let backend = factory.backend();
        if !encoder_order(self.platform).contains(&backend)
            || handled_codecs(backend, Direction::Encode).is_empty()
        {
            return Err(RegistryError::NotInChain { backend });
        }
        if self.encoders.iter().any(|known| known.backend() == backend) {
            return Err(RegistryError::Duplicate { backend });
        }
        self.encoders.push(factory);
        Ok(())
    }

    /// Registers a constructor of decoders.
    ///
    /// # Errors
    ///
    /// [`RegistryError::NotInChain`] when the backend is never tried for
    /// decoding on this platform; [`RegistryError::Duplicate`] when one of
    /// this backend is registered already.
    pub fn register_decoder(
        &mut self,
        factory: Box<dyn DecoderFactory>,
    ) -> Result<(), RegistryError> {
        let backend = factory.backend();
        if !decoder_order(self.platform).contains(&backend)
            || handled_codecs(backend, Direction::Decode).is_empty()
        {
            return Err(RegistryError::NotInChain { backend });
        }
        if self.decoders.iter().any(|known| known.backend() == backend) {
            return Err(RegistryError::Duplicate { backend });
        }
        self.decoders.push(factory);
        Ok(())
    }

    /// The description of the machine: what every registered backend
    /// reports. This asks the backends, which may load vendor libraries.
    #[must_use]
    pub fn machine(&self) -> Machine {
        let mut machine = Machine::new(self.platform);
        for factory in &self.encoders {
            if let Some(codecs) = factory.codecs() {
                machine = machine.with_encoder(factory.backend(), codecs);
            }
        }
        for factory in &self.decoders {
            if let Some(codecs) = factory.codecs() {
                machine = machine.with_decoder(factory.backend(), codecs);
            }
        }
        machine
    }

    /// Makes the best available encoder for `config`
    /// (`create_encoder`): the candidates of
    /// [`encoder_plan`] in order, the
    /// first that works.
    ///
    /// # Errors
    ///
    /// [`SelectionError::Config`] when the configuration is invalid;
    /// [`SelectionError::NoBackend`] when no candidate worked.
    pub fn create_encoder(
        &self,
        config: &EncoderConfig,
    ) -> Result<Created<dyn VideoEncoder>, SelectionError> {
        let config = config.normalized()?;
        let plan = encoder_plan(
            &self.machine(),
            config.preferred_codec,
            config.allowed_codecs,
        );
        walk(plan, |candidate| {
            let factory = self
                .encoders
                .iter()
                .find(|factory| factory.backend() == candidate.backend)
                .ok_or(not_registered(candidate.backend))?;
            factory.create(&config, candidate.codec)
        })
    }

    /// Makes the best available decoder for `config` (`create_decoder`,
    /// and `create_software_decoder` when `config.hardware` is
    /// [`Disabled`](crate::config::HardwareDecode::Disabled)): the
    /// candidates of [`decoder_plan`] in
    /// order, the first that works.
    ///
    /// # Errors
    ///
    /// [`SelectionError::Config`] when the configuration is invalid;
    /// [`SelectionError::NoBackend`] when no candidate worked.
    pub fn create_decoder(
        &self,
        config: &DecoderConfig,
    ) -> Result<Created<dyn VideoDecoder>, SelectionError> {
        self.create_decoder_excluding(config, &[])
    }

    /// [`create_decoder`](Self::create_decoder) with the backends of
    /// `excluded` left out: those a pipeline already saw fail for this
    /// stream (a decoder that could not be made, or that kept failing), so
    /// that the next one in the order is made instead of the same again.
    /// They appear in [`SelectionError::NoBackend`]'s `skipped` as
    /// [`SkipReason::Excluded`].
    ///
    /// # Errors
    ///
    /// As [`create_decoder`](Self::create_decoder).
    pub fn create_decoder_excluding(
        &self,
        config: &DecoderConfig,
        excluded: &[Backend],
    ) -> Result<Created<dyn VideoDecoder>, SelectionError> {
        config.validate()?;
        let mut plan = decoder_plan(&self.machine(), config.codec, config.hardware);
        #[cfg(windows)]
        if let Some(vendor) = config
            .card
            .and_then(|card| crate::probe::vendor_of(card.adapter))
        {
            crate::selection::prefer_vendor(&mut plan, vendor);
        }
        if !excluded.is_empty() {
            exclude(&mut plan, excluded);
        }
        walk(plan, |candidate| {
            let factory = self
                .decoders
                .iter()
                .find(|factory| factory.backend() == candidate.backend)
                .ok_or(not_registered(candidate.backend))?;
            factory.create(config)
        })
    }

    /// Whether a decoder of `codec` that is not a software one can be made
    /// on this machine now: the hardware candidates of
    /// [`decoder_plan`] in order, the first that is made wins and is
    /// dropped at once. The software backends are left out
    /// ([`SkipReason::Excluded`]).
    ///
    /// This is how a client finds out that it may tell a room it decodes a
    /// codec no software decoder of this crate takes (H.265,
    /// [`crate::backends`]). It touches the GPU as making a decoder does
    /// (the vendor's library is loaded, a context or a device is made, the
    /// driver is asked whether it decodes the codec), and nothing is kept:
    /// call it once, off any thread that must not wait, and keep the
    /// answer.
    ///
    /// # Errors
    ///
    /// [`SelectionError::NoBackend`] when no hardware decoder of the codec
    /// could be made, with why each failed.
    pub fn probe_hardware_decoder(&self, codec: Codec) -> Result<Candidate, SelectionError> {
        let config = DecoderConfig::new(codec);
        let mut plan = decoder_plan(&self.machine(), codec, config.hardware);
        let software: Vec<Backend> = decoder_order(self.platform)
            .iter()
            .copied()
            .filter(|backend| backend.kind() == crate::codec::BackendKind::Software)
            .collect();
        exclude(&mut plan, &software);
        walk(plan, |candidate| {
            let factory = self
                .decoders
                .iter()
                .find(|factory| factory.backend() == candidate.backend)
                .ok_or(not_registered(candidate.backend))?;
            factory.create(&config)
        })
        .map(|created| created.candidate)
    }
}

impl fmt::Debug for Registry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let encoders: Vec<Backend> = self.encoders.iter().map(|f| f.backend()).collect();
        let decoders: Vec<Backend> = self.decoders.iter().map(|f| f.backend()).collect();
        f.debug_struct("Registry")
            .field("platform", &self.platform)
            .field("encoders", &encoders)
            .field("decoders", &decoders)
            .finish()
    }
}

/// The error for a candidate whose backend is not registered. The plan is
/// made from what the registered backends report, so this cannot happen;
/// it is an error value instead of a panic all the same.
const fn not_registered(backend: Backend) -> CreateError {
    CreateError::Unavailable {
        backend,
        reason: "no constructor is registered",
    }
}

/// Moves the candidates of the `excluded` backends from the plan's
/// candidates to its skipped ones, in their place in the order.
fn exclude(plan: &mut Plan, excluded: &[Backend]) {
    let (kept, left_out): (Vec<Candidate>, Vec<Candidate>) = plan
        .candidates
        .iter()
        .partition(|candidate| !excluded.contains(&candidate.backend));
    plan.candidates = kept;
    plan.skipped
        .extend(left_out.into_iter().map(|candidate| Skipped {
            backend: candidate.backend,
            codec: candidate.codec,
            reason: SkipReason::Excluded,
        }));
}

/// Tries the candidates of `plan` in order and returns the first that
/// `create` makes.
fn walk<T: ?Sized>(
    plan: Plan,
    mut create: impl FnMut(Candidate) -> Result<Box<T>, CreateError>,
) -> Result<Created<T>, SelectionError> {
    let mut failed = Vec::with_capacity(plan.candidates.len());
    for candidate in plan.candidates {
        match create(candidate) {
            Ok(instance) => {
                return Ok(Created {
                    candidate,
                    failed,
                    instance,
                });
            }
            Err(error) => failed.push(Attempt { candidate, error }),
        }
    }
    Err(SelectionError::NoBackend {
        failed,
        skipped: plan.skipped,
    })
}
