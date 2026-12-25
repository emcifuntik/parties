//! The video of the phone: a watched stream is decoded by the decoders of
//! the phone, and what they cannot do on the processor. Nothing is filmed
//! or shared yet.

use std::sync::{Arc, OnceLock};

use parties_core::video::{DrawingCard, SyntheticSources, VideoHost};
use parties_encdec::{
    Backend, Codec, CodecSet, CreateError, DecoderConfig, DecoderFactory, Registry, RegistryError,
    VideoDecoder,
};
use parties_video::Codecs;

/// The video of a client whose `registry` has the decoders `ask` finds in
/// addition. A room is told of H.265, which nothing decodes on the
/// processor, once a decoder of it could be made. The decoders of the phone
/// leave their pictures where the window draws them as long as `drawing_card`
/// has one.
///
/// # Errors
///
/// `registry` is not that of Android, or has decoders of the phone already.
pub fn host<F: DecoderFactory + 'static>(
    mut registry: Registry,
    ask: impl Fn() -> F + Send + Sync + 'static,
    drawing_card: impl Fn() -> Option<DrawingCard> + Send + Sync + 'static,
) -> Result<VideoHost, RegistryError> {
    registry.register_decoder(Box::new(AskedOnce {
        ask,
        found: OnceLock::new(),
    }))?;
    let codecs = Codecs::new(Arc::new(registry), Arc::new(Registry::with_software()));
    let on_the_processor = VideoHost::synthetic().decode_codecs();
    Ok(VideoHost::new(codecs, on_the_processor, SyntheticSources)
        .with_hardware_decode(CodecSet::of(Codec::H265))
        .with_drawing_card(drawing_card))
}

/// The decoders of the phone, which it is asked for once, on the thread that
/// first wants to know. That is one of the engine's, soon after the start,
/// when it looks at what the client can encode; the window does not wait for
/// the answer.
struct AskedOnce<A, F> {
    ask: A,
    found: OnceLock<F>,
}

impl<A: Fn() -> F, F> AskedOnce<A, F> {
    fn found(&self) -> &F {
        self.found.get_or_init(&self.ask)
    }
}

impl<A: Fn() -> F + Send + Sync, F: DecoderFactory> DecoderFactory for AskedOnce<A, F> {
    fn backend(&self) -> Backend {
        Backend::MediaCodec
    }

    fn codecs(&self) -> Option<CodecSet> {
        self.found().codecs()
    }

    fn create(&self, config: &DecoderConfig) -> Result<Box<dyn VideoDecoder>, CreateError> {
        self.found().create(config)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use parties_encdec::{Machine, Platform};

    use super::*;

    /// A phone that lists H.264 and makes nothing.
    struct Busy;

    impl DecoderFactory for Busy {
        fn backend(&self) -> Backend {
            Backend::MediaCodec
        }

        fn codecs(&self) -> Option<CodecSet> {
            Some(CodecSet::of(Codec::H264))
        }

        fn create(&self, _config: &DecoderConfig) -> Result<Box<dyn VideoDecoder>, CreateError> {
            Err(CreateError::Unavailable {
                backend: Backend::MediaCodec,
                reason: "every instance is in use",
            })
        }
    }

    #[test]
    fn the_phone_is_asked_once_and_only_when_a_decoder_is_wanted() {
        let asked = Arc::new(AtomicUsize::new(0));
        let mut registry = Registry::new(Platform::Android);
        registry
            .register_decoder(Box::new(AskedOnce {
                ask: {
                    let asked = Arc::clone(&asked);
                    move || {
                        asked.fetch_add(1, Ordering::Relaxed);
                        Busy
                    }
                },
                found: OnceLock::new(),
            }))
            .expect("the backend of the platform");
        assert_eq!(asked.load(Ordering::Relaxed), 0, "nobody watches");

        let listed = Machine::new(Platform::Android)
            .with_decoder(Backend::MediaCodec, Busy.codecs().unwrap());
        assert_eq!(registry.machine(), listed);
        let config = DecoderConfig::new(Codec::H264);
        assert!(registry.create_decoder(&config).is_err());
        assert_eq!(asked.load(Ordering::Relaxed), 1);
    }

    /// Until a decoder of H.265 was made, no publisher picks it for us.
    #[test]
    fn a_room_is_told_what_the_processor_decodes_and_no_h265_yet() {
        let host = host(Registry::new(Platform::Android), || Busy, || None).expect("a host");
        let codecs = host.decode_codecs();
        assert_eq!(codecs, CodecSet::of(Codec::H264).with(Codec::Av1));
        let looked_for = format!("hardware_decode: {:?}", CodecSet::of(Codec::H265));
        assert!(format!("{host:?}").contains(&looked_for), "{host:?}");
    }

    #[test]
    fn another_system_has_no_decoders_of_a_phone() {
        let refused = host(Registry::new(Platform::Other), || Busy, || None);
        assert!(refused.is_err());
    }
}
