//! Backend selection: the order and the fallbacks of
//! `encdec/src/factory.cpp`.
//!
//! The C++ factory has no tests (it cannot run without the devices). These
//! are written from its behaviour: each test names the C++ it mirrors.

use parties_encdec::probe::GpuVendor;
use parties_encdec::selection::{
    Candidate, Direction, Machine, Plan, Platform, SkipReason, Skipped, codec_order, decoder_order,
    decoder_plan, encoder_order, encoder_plan, handled_codecs, prefer_vendor,
};
use parties_encdec::{Backend, Codec, CodecSet, HardwareDecode};

const H26X: CodecSet = CodecSet::of(Codec::H264).with(Codec::H265);
const H264: CodecSet = CodecSet::of(Codec::H264);
const AV1: CodecSet = CodecSet::of(Codec::Av1);

fn candidates(plan: &Plan) -> Vec<(Backend, Codec)> {
    plan.candidates
        .iter()
        .map(|candidate| (candidate.backend, candidate.codec))
        .collect()
}

fn skip_reason(plan: &Plan, backend: Backend, codec: Codec) -> Option<SkipReason> {
    plan.skipped
        .iter()
        .find(|skipped| skipped.backend == backend && skipped.codec == codec)
        .map(|skipped| skipped.reason)
}

/// A Windows machine with every backend present and reporting everything
/// it can handle.
fn full_windows() -> Machine {
    Machine::new(Platform::Windows)
        .with_encoder(Backend::Nvenc, CodecSet::ALL)
        .with_encoder(Backend::Amf, CodecSet::ALL)
        .with_encoder(Backend::MediaFoundation, CodecSet::ALL)
        .with_encoder(Backend::OpenH264, H264)
        .with_decoder(Backend::Nvdec, CodecSet::ALL)
        .with_decoder(Backend::Amf, CodecSet::ALL)
        .with_decoder(Backend::MediaFoundation, H26X)
        .with_decoder(Backend::OpenH264, H264)
        .with_decoder(Backend::SoftwareAv1, AV1)
}

// ── The static tables ────────────────────────────────────────────────────

/// `create_encoder`: "Tries NVENC -> AMF -> MFT", then OpenH264 as the
/// last resort.
#[test]
fn windows_encoder_order_is_nvenc_amf_mft_openh264() {
    assert_eq!(
        encoder_order(Platform::Windows),
        [
            Backend::Nvenc,
            Backend::Amf,
            Backend::MediaFoundation,
            Backend::OpenH264
        ]
    );
}

/// `create_decoder` and `create_software_decoder`: NVDEC, AMF, then the
/// per-codec tail.
#[test]
fn windows_decoder_order_is_nvdec_amf_then_the_fallbacks() {
    assert_eq!(
        decoder_order(Platform::Windows),
        [
            Backend::Nvdec,
            Backend::Amf,
            Backend::MediaFoundation,
            Backend::OpenH264,
            Backend::SoftwareAv1
        ]
    );
}

#[test]
fn apple_orders() {
    for platform in [Platform::MacOs, Platform::Ios] {
        assert_eq!(
            encoder_order(platform),
            [Backend::VideoToolbox, Backend::OpenH264]
        );
        assert_eq!(
            decoder_order(platform),
            [
                Backend::VideoToolbox,
                Backend::OpenH264,
                Backend::SoftwareAv1
            ]
        );
    }
}

#[test]
fn other_platforms_have_the_software_codecs() {
    assert_eq!(encoder_order(Platform::Other), [Backend::OpenH264]);
    assert_eq!(
        decoder_order(Platform::Other),
        [Backend::OpenH264, Backend::SoftwareAv1]
    );
}

/// The loops over `codecs[]` in `NvencEncoder::init`, `AmfEncoder::init`
/// and `MftEncoder::init`: the preferred codec, then the others in table
/// order.
#[test]
fn codec_order_is_preferred_then_the_others_best_first() {
    assert_eq!(
        codec_order(Codec::Av1),
        [Codec::Av1, Codec::H265, Codec::H264]
    );
    assert_eq!(
        codec_order(Codec::H265),
        [Codec::H265, Codec::Av1, Codec::H264]
    );
    assert_eq!(
        codec_order(Codec::H264),
        [Codec::H264, Codec::Av1, Codec::H265]
    );
}

/// `MftDecoder::init` refuses AV1, `Dav1dDecoder::init` anything but AV1,
/// and the OpenH264 classes are H.264 only.
#[test]
fn handled_codecs_follow_the_cpp_classes() {
    use Direction::{Decode, Encode};
    assert_eq!(handled_codecs(Backend::Nvenc, Encode), CodecSet::ALL);
    assert_eq!(handled_codecs(Backend::Nvenc, Decode), CodecSet::EMPTY);
    assert_eq!(handled_codecs(Backend::Nvdec, Decode), CodecSet::ALL);
    assert_eq!(handled_codecs(Backend::Nvdec, Encode), CodecSet::EMPTY);
    assert_eq!(handled_codecs(Backend::Amf, Encode), CodecSet::ALL);
    assert_eq!(handled_codecs(Backend::Amf, Decode), CodecSet::ALL);
    assert_eq!(
        handled_codecs(Backend::MediaFoundation, Encode),
        CodecSet::ALL
    );
    assert_eq!(handled_codecs(Backend::MediaFoundation, Decode), H26X);
    assert_eq!(handled_codecs(Backend::VideoToolbox, Encode), CodecSet::ALL);
    assert_eq!(handled_codecs(Backend::VideoToolbox, Decode), CodecSet::ALL);
    assert_eq!(handled_codecs(Backend::OpenH264, Encode), H264);
    assert_eq!(handled_codecs(Backend::OpenH264, Decode), H264);
    assert_eq!(handled_codecs(Backend::SoftwareAv1, Decode), AV1);
    assert_eq!(
        handled_codecs(Backend::SoftwareAv1, Encode),
        CodecSet::EMPTY
    );
}

/// Every backend in a platform's chain handles something in that
/// direction, and no backend appears twice.
#[test]
fn chains_are_consistent_with_the_handled_codecs() {
    for platform in [
        Platform::Windows,
        Platform::MacOs,
        Platform::Ios,
        Platform::Other,
    ] {
        for (order, direction) in [
            (encoder_order(platform), Direction::Encode),
            (decoder_order(platform), Direction::Decode),
        ] {
            for (index, backend) in order.iter().enumerate() {
                assert!(
                    !handled_codecs(*backend, direction).is_empty(),
                    "{backend} {direction:?}"
                );
                assert!(
                    !order[..index].contains(backend),
                    "{backend} twice on {platform:?}"
                );
            }
        }
    }
}

// ── Encoding ─────────────────────────────────────────────────────────────

/// `create_encoder` on a machine that has everything: each backend with
/// the preferred codec first, backends in order, OpenH264 with H.264 only.
#[test]
fn encoder_plan_on_a_full_windows_machine() {
    let plan = encoder_plan(&full_windows(), Codec::Av1, CodecSet::ALL);
    assert_eq!(
        candidates(&plan),
        [
            (Backend::Nvenc, Codec::Av1),
            (Backend::Nvenc, Codec::H265),
            (Backend::Nvenc, Codec::H264),
            (Backend::Amf, Codec::Av1),
            (Backend::Amf, Codec::H265),
            (Backend::Amf, Codec::H264),
            (Backend::MediaFoundation, Codec::Av1),
            (Backend::MediaFoundation, Codec::H265),
            (Backend::MediaFoundation, Codec::H264),
            (Backend::OpenH264, Codec::H264),
        ]
    );
    assert_eq!(
        plan.skipped,
        [
            Skipped {
                backend: Backend::OpenH264,
                codec: Codec::Av1,
                reason: SkipReason::CodecNotHandled
            },
            Skipped {
                backend: Backend::OpenH264,
                codec: Codec::H265,
                reason: SkipReason::CodecNotHandled
            },
        ]
    );
}

/// The order is backend first: an NVIDIA card without AV1 encoding gets
/// NVENC H.265 ahead of another backend's AV1, because `NvencEncoder::init`
/// falls back to its other codecs before the factory moves on.
#[test]
fn encoder_plan_prefers_the_backend_over_the_codec() {
    let machine = Machine::new(Platform::Windows)
        .with_encoder(Backend::Nvenc, H26X)
        .with_encoder(Backend::MediaFoundation, CodecSet::ALL)
        .with_encoder(Backend::OpenH264, H264);
    let plan = encoder_plan(&machine, Codec::Av1, CodecSet::ALL);
    assert_eq!(
        candidates(&plan),
        [
            (Backend::Nvenc, Codec::H265),
            (Backend::Nvenc, Codec::H264),
            (Backend::MediaFoundation, Codec::Av1),
            (Backend::MediaFoundation, Codec::H265),
            (Backend::MediaFoundation, Codec::H264),
            (Backend::OpenH264, Codec::H264),
        ]
    );
    assert_eq!(
        skip_reason(&plan, Backend::Nvenc, Codec::Av1),
        Some(SkipReason::CodecNotReported)
    );
    for codec in Codec::ALL {
        assert_eq!(
            skip_reason(&plan, Backend::Amf, codec),
            Some(SkipReason::NotPresent)
        );
    }
}

/// The preferred codec moves to the front inside every backend.
#[test]
fn encoder_plan_follows_the_preferred_codec() {
    let plan = encoder_plan(&full_windows(), Codec::H264, CodecSet::ALL);
    assert_eq!(
        &candidates(&plan)[..4],
        [
            (Backend::Nvenc, Codec::H264),
            (Backend::Nvenc, Codec::Av1),
            (Backend::Nvenc, Codec::H265),
            (Backend::Amf, Codec::H264),
        ]
    );
    // OpenH264 is H.264 whatever is preferred.
    assert_eq!(
        candidates(&plan).last(),
        Some(&(Backend::OpenH264, Codec::H264))
    );

    let plan = encoder_plan(&full_windows(), Codec::H265, CodecSet::ALL);
    assert_eq!(
        &candidates(&plan)[..3],
        [
            (Backend::Nvenc, Codec::H265),
            (Backend::Nvenc, Codec::Av1),
            (Backend::Nvenc, Codec::H264),
        ]
    );
}

/// "Last resort: OpenH264 software encoder (H.264 only)": a machine
/// without any hardware encoder.
#[test]
fn encoder_plan_falls_back_to_openh264() {
    let machine = Machine::new(Platform::Windows).with_encoder(Backend::OpenH264, H264);
    let plan = encoder_plan(&machine, Codec::Av1, CodecSet::ALL);
    assert_eq!(candidates(&plan), [(Backend::OpenH264, Codec::H264)]);
}

/// "No encoder available".
#[test]
fn encoder_plan_on_a_machine_with_nothing() {
    let plan = encoder_plan(&Machine::new(Platform::Windows), Codec::Av1, CodecSet::ALL);
    assert!(plan.candidates.is_empty());
    // Every backend of the chain is accounted for, with every codec.
    assert_eq!(plan.skipped.len(), 4 * 3);
    assert_eq!(
        skip_reason(&plan, Backend::Nvenc, Codec::Av1),
        Some(SkipReason::NotPresent)
    );
    assert_eq!(
        skip_reason(&plan, Backend::OpenH264, Codec::H264),
        Some(SkipReason::NotPresent)
    );
    assert_eq!(
        skip_reason(&plan, Backend::OpenH264, Codec::Av1),
        Some(SkipReason::CodecNotHandled)
    );
}

/// New in 2.0 (08 section 5.3): the fallback stays inside what the room
/// can decode.
#[test]
fn encoder_plan_stays_inside_the_allowed_codecs() {
    let allowed = CodecSet::of(Codec::Av1).with(Codec::H264);
    let plan = encoder_plan(&full_windows(), Codec::Av1, allowed);
    assert_eq!(
        candidates(&plan),
        [
            (Backend::Nvenc, Codec::Av1),
            (Backend::Nvenc, Codec::H264),
            (Backend::Amf, Codec::Av1),
            (Backend::Amf, Codec::H264),
            (Backend::MediaFoundation, Codec::Av1),
            (Backend::MediaFoundation, Codec::H264),
            (Backend::OpenH264, Codec::H264),
        ]
    );
    assert_eq!(
        skip_reason(&plan, Backend::Nvenc, Codec::H265),
        Some(SkipReason::CodecNotAllowed)
    );

    // A room that decodes H.264 only.
    let plan = encoder_plan(&full_windows(), Codec::H264, H264);
    assert!(
        plan.candidates
            .iter()
            .all(|candidate| candidate.codec == Codec::H264)
    );
    assert_eq!(plan.candidates.len(), 4);

    // Nothing allowed: nothing to try.
    let plan = encoder_plan(&full_windows(), Codec::Av1, CodecSet::EMPTY);
    assert!(plan.candidates.is_empty());
}

/// `VideoEncoderMac::init`: AV1 falls back to H.265 on Apple Silicon. Here
/// VideoToolbox walks the common codec order, which starts the same way.
#[test]
fn encoder_plan_on_apple() {
    for platform in [Platform::MacOs, Platform::Ios] {
        let machine = Machine::new(platform)
            .with_encoder(Backend::VideoToolbox, CodecSet::ALL)
            .with_encoder(Backend::OpenH264, H264);
        let plan = encoder_plan(&machine, Codec::Av1, CodecSet::ALL);
        assert_eq!(
            candidates(&plan),
            [
                (Backend::VideoToolbox, Codec::Av1),
                (Backend::VideoToolbox, Codec::H265),
                (Backend::VideoToolbox, Codec::H264),
                (Backend::OpenH264, Codec::H264),
            ]
        );
    }
    // A machine that reports no AV1 encoder (Apple Silicon up to M4).
    let machine = Machine::new(Platform::MacOs).with_encoder(Backend::VideoToolbox, H26X);
    let plan = encoder_plan(&machine, Codec::Av1, CodecSet::ALL);
    assert_eq!(
        candidates(&plan),
        [
            (Backend::VideoToolbox, Codec::H265),
            (Backend::VideoToolbox, Codec::H264),
        ]
    );
}

/// Backends of another platform are not in the chain at all, whatever the
/// machine description claims.
#[test]
fn encoder_plan_ignores_backends_of_other_platforms() {
    let machine = Machine::new(Platform::MacOs)
        .with_encoder(Backend::Nvenc, CodecSet::ALL)
        .with_encoder(Backend::VideoToolbox, H264);
    let plan = encoder_plan(&machine, Codec::H264, CodecSet::ALL);
    assert_eq!(candidates(&plan), [(Backend::VideoToolbox, Codec::H264)]);
    assert!(
        plan.skipped
            .iter()
            .all(|skipped| skipped.backend != Backend::Nvenc)
    );

    let machine = Machine::new(Platform::Other).with_encoder(Backend::Nvenc, CodecSet::ALL);
    let plan = encoder_plan(&machine, Codec::H264, CodecSet::ALL);
    assert!(plan.candidates.is_empty());
    assert!(
        plan.skipped
            .iter()
            .all(|skipped| skipped.backend != Backend::Nvenc)
    );
}

// ── Decoding ─────────────────────────────────────────────────────────────

/// `create_decoder(AV1)`: "NVDEC -> AMF -> dav1d".
#[test]
fn decoder_plan_av1_on_windows() {
    let plan = decoder_plan(&full_windows(), Codec::Av1, HardwareDecode::Allowed);
    assert_eq!(
        candidates(&plan),
        [
            (Backend::Nvdec, Codec::Av1),
            (Backend::Amf, Codec::Av1),
            (Backend::SoftwareAv1, Codec::Av1),
        ]
    );
    assert_eq!(
        skip_reason(&plan, Backend::MediaFoundation, Codec::Av1),
        Some(SkipReason::CodecNotHandled),
        "MftDecoder::init refuses AV1"
    );
    assert_eq!(
        skip_reason(&plan, Backend::OpenH264, Codec::Av1),
        Some(SkipReason::CodecNotHandled)
    );
}

/// `create_decoder(H265)`: NVDEC, AMF, then "MFT first". The libhevc tail
/// of the C++ is not ported (08 section 5.3).
#[test]
fn decoder_plan_h265_on_windows() {
    let plan = decoder_plan(&full_windows(), Codec::H265, HardwareDecode::Allowed);
    assert_eq!(
        candidates(&plan),
        [
            (Backend::Nvdec, Codec::H265),
            (Backend::Amf, Codec::H265),
            (Backend::MediaFoundation, Codec::H265),
        ]
    );
}

/// `create_decoder(H264)`: NVDEC, AMF, then "MFT first, then OpenH264".
#[test]
fn decoder_plan_h264_on_windows() {
    let plan = decoder_plan(&full_windows(), Codec::H264, HardwareDecode::Allowed);
    assert_eq!(
        candidates(&plan),
        [
            (Backend::Nvdec, Codec::H264),
            (Backend::Amf, Codec::H264),
            (Backend::MediaFoundation, Codec::H264),
            (Backend::OpenH264, Codec::H264),
        ]
    );
    assert_eq!(
        skip_reason(&plan, Backend::SoftwareAv1, Codec::H264),
        Some(SkipReason::CodecNotHandled)
    );
}

/// `create_software_decoder`: "skips NVDEC/AMF. Used after GPU context
/// loss to avoid re-triggering the same failure." Media Foundation stays.
#[test]
fn decoder_plan_without_hardware_skips_the_vendor_decoders() {
    let machine = full_windows();
    let expectations = [
        (Codec::Av1, vec![(Backend::SoftwareAv1, Codec::Av1)]),
        (Codec::H265, vec![(Backend::MediaFoundation, Codec::H265)]),
        (
            Codec::H264,
            vec![
                (Backend::MediaFoundation, Codec::H264),
                (Backend::OpenH264, Codec::H264),
            ],
        ),
    ];
    for (codec, expected) in expectations {
        let plan = decoder_plan(&machine, codec, HardwareDecode::Disabled);
        assert_eq!(candidates(&plan), expected, "{codec}");
        for backend in [Backend::Nvdec, Backend::Amf] {
            assert_eq!(
                skip_reason(&plan, backend, codec),
                Some(SkipReason::HardwareDisabled),
                "{backend} {codec}"
            );
        }
    }
}

/// A machine with an AMD card only, whose decoder reports no AV1.
#[test]
fn decoder_plan_follows_what_the_machine_reports() {
    let machine = Machine::new(Platform::Windows)
        .with_decoder(Backend::Amf, H26X)
        .with_decoder(Backend::MediaFoundation, H26X)
        .with_decoder(Backend::SoftwareAv1, AV1);
    let plan = decoder_plan(&machine, Codec::Av1, HardwareDecode::Allowed);
    assert_eq!(candidates(&plan), [(Backend::SoftwareAv1, Codec::Av1)]);
    assert_eq!(
        skip_reason(&plan, Backend::Nvdec, Codec::Av1),
        Some(SkipReason::NotPresent)
    );
    assert_eq!(
        skip_reason(&plan, Backend::Amf, Codec::Av1),
        Some(SkipReason::CodecNotReported)
    );

    let plan = decoder_plan(&machine, Codec::H264, HardwareDecode::Allowed);
    assert_eq!(
        candidates(&plan),
        [
            (Backend::Amf, Codec::H264),
            (Backend::MediaFoundation, Codec::H264),
        ]
    );
    assert_eq!(
        skip_reason(&plan, Backend::OpenH264, Codec::H264),
        Some(SkipReason::NotPresent)
    );
}

/// A claim the backend cannot keep is masked: Media Foundation reporting
/// AV1 for decoding is still not tried with AV1.
#[test]
fn decoder_plan_masks_what_a_backend_never_handles() {
    let machine =
        Machine::new(Platform::Windows).with_decoder(Backend::MediaFoundation, CodecSet::ALL);
    let plan = decoder_plan(&machine, Codec::Av1, HardwareDecode::Allowed);
    assert!(plan.candidates.is_empty());
    assert_eq!(
        skip_reason(&plan, Backend::MediaFoundation, Codec::Av1),
        Some(SkipReason::CodecNotHandled)
    );
}

/// "No decoder available for ...".
#[test]
fn decoder_plan_on_a_machine_with_nothing() {
    for codec in Codec::ALL {
        let plan = decoder_plan(
            &Machine::new(Platform::Windows),
            codec,
            HardwareDecode::Allowed,
        );
        assert!(plan.candidates.is_empty(), "{codec}");
        assert_eq!(
            plan.skipped.len(),
            decoder_order(Platform::Windows).len(),
            "{codec}"
        );
    }
}

/// `VideoDecoderIOS`: VideoToolbox, and for AV1 the software decoder when
/// VideoToolbox has none ("VT doesn't support AV1 on this device").
#[test]
fn decoder_plan_on_apple() {
    for platform in [Platform::MacOs, Platform::Ios] {
        let machine = Machine::new(platform)
            .with_decoder(Backend::VideoToolbox, CodecSet::ALL)
            .with_decoder(Backend::OpenH264, H264)
            .with_decoder(Backend::SoftwareAv1, AV1);
        let plan = decoder_plan(&machine, Codec::Av1, HardwareDecode::Allowed);
        assert_eq!(
            candidates(&plan),
            [
                (Backend::VideoToolbox, Codec::Av1),
                (Backend::SoftwareAv1, Codec::Av1),
            ]
        );
        let plan = decoder_plan(&machine, Codec::H265, HardwareDecode::Allowed);
        assert_eq!(candidates(&plan), [(Backend::VideoToolbox, Codec::H265)]);
        // VideoToolbox is the OS framework, not a vendor decoder: it stays
        // when the vendor decoders are disabled.
        let plan = decoder_plan(&machine, Codec::H264, HardwareDecode::Disabled);
        assert_eq!(
            candidates(&plan),
            [
                (Backend::VideoToolbox, Codec::H264),
                (Backend::OpenH264, Codec::H264),
            ]
        );
    }
}

#[test]
fn decoder_plan_on_other_platforms() {
    let machine = Machine::new(Platform::Other).with_decoder(Backend::SoftwareAv1, AV1);
    let plan = decoder_plan(&machine, Codec::Av1, HardwareDecode::Allowed);
    assert_eq!(
        plan.candidates,
        [Candidate {
            backend: Backend::SoftwareAv1,
            codec: Codec::Av1
        }]
    );
    let plan = decoder_plan(&machine, Codec::H264, HardwareDecode::Allowed);
    assert!(plan.candidates.is_empty());
}

// ── Properties of every plan ─────────────────────────────────────────────

/// Over every machine that can be described with "present with all /
/// present with H.264 only / absent" per backend, every request:
/// - a candidate is always handled, reported and (for encoding) allowed;
/// - a vendor decoder is never a candidate with hardware disabled;
/// - every backend of the chain is accounted for exactly once per codec;
/// - nothing exceeds the bound.
#[test]
fn every_plan_is_sound_and_complete() {
    use parties_encdec::BackendKind;
    use parties_encdec::limits::MAX_CANDIDATES;

    let options = [None, Some(H264), Some(CodecSet::ALL)];
    let platforms = [
        Platform::Windows,
        Platform::MacOs,
        Platform::Ios,
        Platform::Other,
    ];
    // Every combination for the backends: 3^7 machines per direction.
    let combinations = options.len().pow(Backend::COUNT as u32);
    for platform in platforms {
        for combination in 0..combinations {
            let mut machine = Machine::new(platform);
            let mut rest = combination;
            for backend in Backend::ALL {
                if let Some(codecs) = options[rest % options.len()] {
                    machine = machine
                        .with_encoder(backend, codecs)
                        .with_decoder(backend, codecs);
                }
                rest /= options.len();
            }

            for preferred in Codec::ALL {
                for allowed in [CodecSet::ALL, H264, H26X, CodecSet::EMPTY] {
                    let plan = encoder_plan(&machine, preferred, allowed);
                    assert!(plan.candidates.len() + plan.skipped.len() <= MAX_CANDIDATES);
                    assert_eq!(
                        plan.candidates.len() + plan.skipped.len(),
                        encoder_order(platform).len() * Codec::ALL.len()
                    );
                    for candidate in &plan.candidates {
                        let Candidate { backend, codec } = *candidate;
                        assert!(encoder_order(platform).contains(&backend));
                        assert!(handled_codecs(backend, Direction::Encode).contains(codec));
                        assert!(allowed.contains(codec));
                        assert!(
                            machine
                                .reported(backend, Direction::Encode)
                                .is_some_and(|codecs| codecs.contains(codec))
                        );
                    }
                }
            }

            for codec in Codec::ALL {
                for hardware in [HardwareDecode::Allowed, HardwareDecode::Disabled] {
                    let plan = decoder_plan(&machine, codec, hardware);
                    assert_eq!(
                        plan.candidates.len() + plan.skipped.len(),
                        decoder_order(platform).len()
                    );
                    for candidate in &plan.candidates {
                        assert_eq!(candidate.codec, codec);
                        let backend = candidate.backend;
                        assert!(decoder_order(platform).contains(&backend));
                        assert!(handled_codecs(backend, Direction::Decode).contains(codec));
                        assert!(
                            machine
                                .reported(backend, Direction::Decode)
                                .is_some_and(|codecs| codecs.contains(codec))
                        );
                        if hardware == HardwareDecode::Disabled {
                            assert_ne!(backend.kind(), BackendKind::VendorGpu);
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn the_decoder_of_the_card_that_draws_goes_first() {
    let order = |vendor, codec| {
        let mut plan = decoder_plan(&full_windows(), codec, HardwareDecode::Allowed);
        prefer_vendor(&mut plan, vendor);
        plan.candidates
            .iter()
            .map(|candidate| candidate.backend)
            .collect::<Vec<_>>()
    };
    let usual = [Backend::Nvdec, Backend::Amf, Backend::MediaFoundation];
    assert_eq!(order(GpuVendor::Nvidia, Codec::H265), usual);
    // Media Foundation may decode on the processor: a card without a
    // decoder of its own here does not put it before the other card's.
    assert_eq!(order(GpuVendor::Intel, Codec::H265), usual);
    assert_eq!(
        order(GpuVendor::Amd, Codec::H265),
        [Backend::Amf, Backend::Nvdec, Backend::MediaFoundation]
    );
}
