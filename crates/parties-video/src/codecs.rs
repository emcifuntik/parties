//! Where the pipelines get their encoders and decoders.
//!
//! Both come from `parties-encdec`'s [`Registry`], which walks its backends
//! in the order `parties-encdec` registers them. Two registries are held:
//!
//! - **primary**: what the application uses, hardware first
//!   ([`Registry::with_builtin`]);
//! - **software**: what is left once the hardware is out of the question
//!   ([`Registry::with_software`]).
//!
//! A decoder that lost its device is made anew from the primary registry
//! with [`HardwareDecode::Disabled`](parties_encdec::HardwareDecode), as
//! `parties-encdec` prescribes ([`DecodeRecovery`](parties_encdec::DecodeRecovery)).
//! An encoder has no such switch in [`EncoderConfig`], so a send pipeline
//! whose encoder lost its device, or kept failing, makes the next one from
//! the software registry for the rest of the share.

use std::sync::Arc;

use parties_encdec::{
    Backend, Created, DecoderConfig, EncoderConfig, Registry, SelectionError, VideoDecoder,
    VideoEncoder,
};

/// The two registries of a client. Cheap to clone.
#[derive(Clone, Debug)]
pub struct Codecs {
    primary: Arc<Registry>,
    software: Arc<Registry>,
}

impl Codecs {
    /// Codecs from `primary`, falling back to `software`.
    #[must_use]
    pub const fn new(primary: Arc<Registry>, software: Arc<Registry>) -> Self {
        Self { primary, software }
    }

    /// What an application uses: the built-in backends, hardware first,
    /// and the software ones as the fallback. Making this touches no GPU;
    /// making an encoder or decoder through it may.
    #[must_use]
    pub fn builtin() -> Self {
        Self::new(
            Arc::new(Registry::with_builtin()),
            Arc::new(Registry::with_software()),
        )
    }

    /// The software backends only, for both. Nothing it makes touches a
    /// GPU.
    #[must_use]
    pub fn software() -> Self {
        let software = Arc::new(Registry::with_software());
        Self::new(Arc::clone(&software), software)
    }

    /// The primary registry.
    #[must_use]
    pub fn primary(&self) -> &Registry {
        &self.primary
    }

    /// The software registry.
    #[must_use]
    pub fn software_registry(&self) -> &Registry {
        &self.software
    }

    /// Makes an encoder: from the primary registry, or from the software
    /// one with `software`.
    ///
    /// # Errors
    ///
    /// Why no backend could make one.
    pub fn create_encoder(
        &self,
        config: &EncoderConfig,
        software: bool,
    ) -> Result<Created<dyn VideoEncoder>, SelectionError> {
        if software {
            self.software.create_encoder(config)
        } else {
            self.primary.create_encoder(config)
        }
    }

    /// Makes a decoder from the primary registry.
    ///
    /// # Errors
    ///
    /// Why no backend could make one.
    pub fn create_decoder(
        &self,
        config: &DecoderConfig,
    ) -> Result<Created<dyn VideoDecoder>, SelectionError> {
        self.primary.create_decoder(config)
    }

    /// Makes a decoder from the primary registry without the backends of
    /// `excluded`: those that already failed for the stream.
    ///
    /// # Errors
    ///
    /// Why no backend could make one.
    pub fn create_decoder_excluding(
        &self,
        config: &DecoderConfig,
        excluded: &[Backend],
    ) -> Result<Created<dyn VideoDecoder>, SelectionError> {
        self.primary.create_decoder_excluding(config, excluded)
    }
}
