//! Android in the selection: MediaCodec before the software decoders, and
//! no encoder but OpenH264.

use parties_encdec::selection::{decoder_order, encoder_order, handled_codecs};
use parties_encdec::{
    Backend, BackendKind, Candidate, Codec, CodecSet, CreateError, DecodeError, DecoderConfig,
    DecoderFactory, DecoderInfo, Direction, EncodedFrame, GpuFrame, HardwareDecode, Machine,
    Platform, Registry, RegistryError, SelectionError, VideoDecoder, decoder_plan,
};

/// The decoders of a phone as the registry sees them. It has those of
/// `listed` and makes those of `made`.
struct Phone {
    listed: CodecSet,
    made: CodecSet,
}

struct Idle(DecoderInfo);

impl VideoDecoder for Idle {
    fn decode(&mut self, _frame: &EncodedFrame) -> Result<Option<GpuFrame>, DecodeError> {
        Ok(None)
    }

    fn info(&self) -> DecoderInfo {
        self.0
    }
}

impl DecoderFactory for Phone {
    fn backend(&self) -> Backend {
        Backend::MediaCodec
    }

    fn codecs(&self) -> Option<CodecSet> {
        Some(self.listed)
    }

    fn create(&self, config: &DecoderConfig) -> Result<Box<dyn VideoDecoder>, CreateError> {
        if self.made.contains(config.codec) {
            Ok(Box::new(Idle(DecoderInfo {
                backend: Backend::MediaCodec,
                codec: config.codec,
            })))
        } else {
            Err(CreateError::Unavailable {
                backend: Backend::MediaCodec,
                reason: "every instance is in use",
            })
        }
    }
}

const H26X: CodecSet = CodecSet::of(Codec::H264).with(Codec::H265);

fn phone(listed: CodecSet, made: CodecSet) -> Registry {
    let mut registry = Registry::new(Platform::Android);
    registry
        .register_decoder(Box::new(Phone { listed, made }))
        .expect("the backend of the platform");
    registry
}

#[test]
fn android_decodes_with_the_phone_first_and_encodes_in_software() {
    assert_eq!(
        decoder_order(Platform::Android),
        [Backend::MediaCodec, Backend::OpenH264, Backend::SoftwareAv1]
    );
    assert_eq!(encoder_order(Platform::Android), [Backend::OpenH264]);
    let codecs = |direction| handled_codecs(Backend::MediaCodec, direction);
    assert_eq!(codecs(Direction::Decode), CodecSet::ALL);
    assert_eq!(codecs(Direction::Encode), CodecSet::EMPTY);
    assert_eq!(Backend::MediaCodec.name(), "MediaCodec");
    assert_eq!(Backend::MediaCodec.kind(), BackendKind::OsFramework);
    assert!(Backend::ALL.contains(&Backend::MediaCodec));
}

/// What the phone does not have goes to the software, and H.265 to nobody.
#[test]
fn a_codec_the_phone_lacks_goes_to_the_software() {
    let machine = Machine::new(Platform::Android)
        .with_decoder(Backend::MediaCodec, H26X)
        .with_decoder(Backend::OpenH264, CodecSet::of(Codec::H264))
        .with_decoder(Backend::SoftwareAv1, CodecSet::of(Codec::Av1));
    let backends = |codec, hardware| -> Vec<Backend> {
        decoder_plan(&machine, codec, hardware)
            .candidates
            .iter()
            .map(|candidate| candidate.backend)
            .collect()
    };
    // A device that was lost leaves the decoders of the system in.
    for hardware in [HardwareDecode::Allowed, HardwareDecode::Disabled] {
        assert_eq!(
            backends(Codec::H264, hardware),
            [Backend::MediaCodec, Backend::OpenH264]
        );
        assert_eq!(backends(Codec::H265, hardware), [Backend::MediaCodec]);
        assert_eq!(backends(Codec::Av1, hardware), [Backend::SoftwareAv1]);
    }
}

/// H.265 is told to a room only when the look at the phone made a decoder.
#[test]
fn the_look_at_the_phone_needs_a_decoder_that_is_made() {
    let found = phone(H26X, H26X).probe_hardware_decoder(Codec::H265);
    assert_eq!(
        found,
        Ok(Candidate {
            backend: Backend::MediaCodec,
            codec: Codec::H265
        })
    );
    for registry in [
        phone(H26X, CodecSet::of(Codec::H264)),
        phone(CodecSet::of(Codec::H264), CodecSet::ALL),
    ] {
        assert!(matches!(
            registry.probe_hardware_decoder(Codec::H265),
            Err(SelectionError::NoBackend { .. })
        ));
    }
}

/// The decoder of the phone is refused where it would never be tried, and a
/// second time.
#[test]
fn the_phone_is_registered_once_and_on_android_only() {
    let factory = || {
        Box::new(Phone {
            listed: H26X,
            made: H26X,
        })
    };
    let backend = Backend::MediaCodec;
    assert_eq!(
        phone(H26X, H26X).register_decoder(factory()),
        Err(RegistryError::Duplicate { backend })
    );
    for platform in [Platform::Windows, Platform::Ios, Platform::Other] {
        assert_eq!(
            Registry::new(platform).register_decoder(factory()),
            Err(RegistryError::NotInChain { backend })
        );
    }
}
