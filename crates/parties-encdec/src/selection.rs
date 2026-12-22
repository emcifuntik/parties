//! Backend selection: which backends are tried, in which order, for which
//! codec. The pure half of the port of `encdec/src/factory.cpp`; the half
//! that calls constructors is [`crate::registry`].
//!
//! Selection is a function of a description of the machine ([`Machine`]:
//! the platform, and for every backend that is present the codecs it
//! reports) and of what is asked. It returns a [`Plan`]: the candidates in
//! the order to try them, and everything that was left out with the reason.
//! Nothing here loads a library or touches a device.
//!
//! # Encoding
//!
//! Backends are tried in this order, and the first that yields an encoder
//! wins:
//!
//! | Platform | Order | C++ |
//! |---|---|---|
//! | Windows | NVENC, AMF, Media Foundation, OpenH264 | `create_encoder` |
//! | macOS, iOS | VideoToolbox, OpenH264 | `VideoEncoderMac`, used without the factory |
//! | Other | OpenH264 | |
//!
//! The order is backend first, codec second: a machine whose NVIDIA card
//! encodes only H.264 gets NVENC H.264 even when another backend could do
//! AV1, exactly as in C++, where each backend's `init` walks the codecs
//! itself. Inside a backend the codecs are the preferred one, then the
//! others best first (AV1, H.265, H.264): [`codec_order`]. OpenH264 does
//! H.264 only, whatever is preferred.
//!
//! Three things differ from the C++ on purpose:
//!
//! - **An allowed set.** The C++ falls back to any codec. In 2.0 the
//!   publisher encodes only what every viewer can decode
//!   (`docs/rust-rewrite/08-client-design.md` section 5.3), so the request
//!   carries the set of codecs the fallback may use. With every codec
//!   allowed the order is the C++ one.
//! - **VideoToolbox uses the same codec order as the others.** The C++
//!   encoder for macOS falls back from AV1 to H.265 and nowhere else. Here
//!   it walks [`codec_order`] like every backend, which tries the same two
//!   first and then goes on to H.264 instead of failing.
//! - **OpenH264 ends the chain everywhere,** not on Windows alone. It is the
//!   same source on every system, and without it a machine whose framework
//!   refuses a size has no video at all.
//!
//! # Decoding
//!
//! | Platform | Order, filtered by what each backend handles | C++ |
//! |---|---|---|
//! | Windows | NVDEC, AMF, Media Foundation, OpenH264, software AV1 | `create_decoder`, `create_software_decoder` |
//! | macOS, iOS | VideoToolbox, OpenH264, software AV1 | `VideoDecoderIOS`, used without the factory |
//! | Other | OpenH264, software AV1 | |
//!
//! Per codec on Windows that is, as in C++: AV1 goes NVDEC, AMF, software
//! AV1; H.265 goes NVDEC, AMF, Media Foundation; H.264 goes NVDEC, AMF,
//! Media Foundation, OpenH264. The Media Foundation decoder does not
//! handle AV1 and the software decoders handle one codec each
//! ([`handled_codecs`]).
//!
//! The C++ ends the H.265 chain with libhevc, a software decoder. It is
//! not ported: in 2.0 a publisher does not send H.265 to a viewer that
//! cannot decode it in hardware (section 5.3 of the same document).
//!
//! On a machine with cards of two vendors the decoder of the card that
//! draws goes before the other's ([`prefer_vendor`]): its pictures need not
//! leave the card.
//!
//! With [`HardwareDecode::Disabled`] the vendor GPU decoders (NVDEC, AMF)
//! are skipped: this is `create_software_decoder`, used after a device
//! loss so that the decoder that just failed is not made again. The
//! decoders of the operating system stay in the chain, as Media Foundation
//! does in C++.

use crate::codec::{Backend, BackendKind, Codec, CodecSet};
use crate::config::HardwareDecode;
use crate::limits::MAX_CANDIDATES;
use crate::probe::GpuVendor;

/// The operating system a selection is made for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Platform {
    /// Windows.
    Windows,
    /// macOS.
    MacOs,
    /// iOS.
    Ios,
    /// Anything else (Linux: the server and the tools build there, and so
    /// do the software codecs).
    Other,
}

impl Platform {
    /// The platform this crate was compiled for.
    #[must_use]
    pub const fn current() -> Self {
        if cfg!(target_os = "windows") {
            Self::Windows
        } else if cfg!(target_os = "macos") {
            Self::MacOs
        } else if cfg!(target_os = "ios") {
            Self::Ios
        } else {
            Self::Other
        }
    }
}

/// Whether a backend is asked to encode or to decode.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Direction {
    /// Frames to bitstream.
    Encode,
    /// Bitstream to frames.
    Decode,
}

/// The backends tried for encoding on `platform`, in order.
#[must_use]
pub const fn encoder_order(platform: Platform) -> &'static [Backend] {
    match platform {
        Platform::Windows => &[
            Backend::Nvenc,
            Backend::Amf,
            Backend::MediaFoundation,
            Backend::OpenH264,
        ],
        Platform::MacOs | Platform::Ios => &[Backend::VideoToolbox, Backend::OpenH264],
        Platform::Other => &[Backend::OpenH264],
    }
}

/// The backends tried for decoding on `platform`, in order. Each handles
/// only some codecs ([`handled_codecs`]), which is what makes the chain of
/// one codec differ from that of another.
#[must_use]
pub const fn decoder_order(platform: Platform) -> &'static [Backend] {
    match platform {
        Platform::Windows => &[
            Backend::Nvdec,
            Backend::Amf,
            Backend::MediaFoundation,
            Backend::OpenH264,
            Backend::SoftwareAv1,
        ],
        Platform::MacOs | Platform::Ios => &[
            Backend::VideoToolbox,
            Backend::OpenH264,
            Backend::SoftwareAv1,
        ],
        Platform::Other => &[Backend::OpenH264, Backend::SoftwareAv1],
    }
}

/// The codecs `backend` can handle at all in `direction`, whatever the
/// machine: what its implementation is written for.
///
/// - NVENC encodes and NVDEC decodes; AMF and VideoToolbox do both.
/// - Media Foundation encodes every codec but decodes only H.264 and
///   H.265 (`MftDecoder::init` refuses AV1).
/// - OpenH264 is H.264 only; the software AV1 decoder decodes AV1 only.
#[must_use]
pub const fn handled_codecs(backend: Backend, direction: Direction) -> CodecSet {
    const H264_ONLY: CodecSet = CodecSet::of(Codec::H264);
    const AV1_ONLY: CodecSet = CodecSet::of(Codec::Av1);
    const H26X: CodecSet = CodecSet::of(Codec::H264).with(Codec::H265);
    match (backend, direction) {
        (Backend::Nvenc, Direction::Encode)
        | (Backend::Nvdec, Direction::Decode)
        | (Backend::Amf | Backend::VideoToolbox, _)
        | (Backend::MediaFoundation, Direction::Encode) => CodecSet::ALL,
        (Backend::MediaFoundation, Direction::Decode) => H26X,
        (Backend::OpenH264, _) => H264_ONLY,
        (Backend::SoftwareAv1, Direction::Decode) => AV1_ONLY,
        (Backend::Nvenc, Direction::Decode)
        | (Backend::Nvdec | Backend::SoftwareAv1, Direction::Encode) => CodecSet::EMPTY,
    }
}

/// The codecs in the order a backend tries them: `preferred` first, then
/// the others best first (AV1, H.265, H.264). This is the two loops over
/// `codecs[]` in the `init` of the C++ NVENC, AMF and Media Foundation
/// encoders.
#[must_use]
pub fn codec_order(preferred: Codec) -> [Codec; 3] {
    let mut order = [preferred; 3];
    let others = Codec::ALL.into_iter().filter(|codec| *codec != preferred);
    for (slot, codec) in order[1..].iter_mut().zip(others) {
        *slot = codec;
    }
    order
}

/// A description of the machine: the platform, and for every backend that
/// is present the codecs it reports.
///
/// "Present" means the backend could be asked at all: the vendor's library
/// loaded and found a device, the OS framework exists, the software
/// decoder is compiled in. The codecs are what it reports for this
/// machine: an NVIDIA card of 2016 reports H.264 and H.265 for NVENC and no
/// AV1.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Machine {
    /// The operating system.
    pub platform: Platform,
    encoders: [Option<CodecSet>; Backend::COUNT],
    decoders: [Option<CodecSet>; Backend::COUNT],
}

impl Machine {
    /// A machine of `platform` with no backend present.
    #[must_use]
    pub const fn new(platform: Platform) -> Self {
        Self {
            platform,
            encoders: [None; Backend::COUNT],
            decoders: [None; Backend::COUNT],
        }
    }

    /// The machine with `backend` present for encoding and reporting
    /// `codecs`.
    #[must_use]
    pub const fn with_encoder(mut self, backend: Backend, codecs: CodecSet) -> Self {
        self.encoders[backend.index()] = Some(codecs);
        self
    }

    /// The machine with `backend` present for decoding and reporting
    /// `codecs`.
    #[must_use]
    pub const fn with_decoder(mut self, backend: Backend, codecs: CodecSet) -> Self {
        self.decoders[backend.index()] = Some(codecs);
        self
    }

    /// The codecs `backend` reports in `direction`, or `None` when it is
    /// not present.
    #[must_use]
    pub const fn reported(&self, backend: Backend, direction: Direction) -> Option<CodecSet> {
        match direction {
            Direction::Encode => self.encoders[backend.index()],
            Direction::Decode => self.decoders[backend.index()],
        }
    }
}

/// One thing to try: a backend with a codec.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Candidate {
    /// The backend.
    pub backend: Backend,
    /// The codec.
    pub codec: Codec,
}

/// Why a backend of the platform's chain is not tried with a codec.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SkipReason {
    /// The backend never handles this codec in this direction
    /// ([`handled_codecs`]).
    CodecNotHandled,
    /// The caller does not allow this codec (encoding: it is outside the
    /// allowed set).
    CodecNotAllowed,
    /// The vendor GPU decoders are disabled
    /// ([`HardwareDecode::Disabled`]).
    HardwareDisabled,
    /// The backend is not present on this machine.
    NotPresent,
    /// The backend is present but does not report this codec.
    CodecNotReported,
    /// The caller left the backend out: it failed for this stream before
    /// ([`Registry::create_decoder_excluding`](crate::registry::Registry::create_decoder_excluding)).
    Excluded,
}

/// A backend of the platform's chain that is not tried with a codec.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Skipped {
    /// The backend.
    pub backend: Backend,
    /// The codec.
    pub codec: Codec,
    /// Why not.
    pub reason: SkipReason,
}

/// The result of a selection.
///
/// Every backend of the platform's chain appears with every codec that was
/// considered, either among the candidates or among the skipped. Both
/// lists hold at most [`MAX_CANDIDATES`] entries together.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Plan {
    /// What to try, in order. The first that works wins.
    pub candidates: Vec<Candidate>,
    /// What is not tried, in the order it would have been.
    pub skipped: Vec<Skipped>,
}

impl Plan {
    fn with_capacity() -> Self {
        Self {
            candidates: Vec::with_capacity(MAX_CANDIDATES),
            skipped: Vec::with_capacity(MAX_CANDIDATES),
        }
    }

    fn consider(&mut self, backend: Backend, codec: Codec, verdict: Option<SkipReason>) {
        match verdict {
            None => self.candidates.push(Candidate { backend, codec }),
            Some(reason) => self.skipped.push(Skipped {
                backend,
                codec,
                reason,
            }),
        }
    }
}

/// Why `backend` cannot be tried with `codec` on `machine`, as far as the
/// machine is concerned, or `None` when it can.
fn machine_verdict(
    machine: &Machine,
    backend: Backend,
    direction: Direction,
    codec: Codec,
) -> Option<SkipReason> {
    match machine.reported(backend, direction) {
        None => Some(SkipReason::NotPresent),
        Some(codecs) if !codecs.contains(codec) => Some(SkipReason::CodecNotReported),
        Some(_) => None,
    }
}

/// The encoders to try on `machine`, in order, for a stream that prefers
/// `preferred` and may fall back to any codec in `allowed`. See the
/// [module documentation](self).
#[must_use]
pub fn encoder_plan(machine: &Machine, preferred: Codec, allowed: CodecSet) -> Plan {
    let mut plan = Plan::with_capacity();
    for &backend in encoder_order(machine.platform) {
        let handled = handled_codecs(backend, Direction::Encode);
        for codec in codec_order(preferred) {
            let verdict = if !handled.contains(codec) {
                Some(SkipReason::CodecNotHandled)
            } else if !allowed.contains(codec) {
                Some(SkipReason::CodecNotAllowed)
            } else {
                machine_verdict(machine, backend, Direction::Encode, codec)
            };
            plan.consider(backend, codec, verdict);
        }
    }
    plan
}

/// The decoders to try on `machine`, in order, for a stream of `codec`.
/// See the [module documentation](self).
#[must_use]
pub fn decoder_plan(machine: &Machine, codec: Codec, hardware: HardwareDecode) -> Plan {
    let mut plan = Plan::with_capacity();
    for &backend in decoder_order(machine.platform) {
        let verdict = if !handled_codecs(backend, Direction::Decode).contains(codec) {
            Some(SkipReason::CodecNotHandled)
        } else if hardware == HardwareDecode::Disabled && backend.kind() == BackendKind::VendorGpu {
            Some(SkipReason::HardwareDisabled)
        } else {
            machine_verdict(machine, backend, Direction::Decode, codec)
        };
        plan.consider(backend, codec, verdict);
    }
    plan
}

/// Moves the decoder of `vendor`'s cards (NVDEC, AMF) to the front of the
/// candidates of a [`decoder_plan`]. The order of the rest stays, and a
/// vendor without a decoder of its own changes nothing.
pub fn prefer_vendor(plan: &mut Plan, vendor: GpuVendor) {
    let own = match vendor {
        GpuVendor::Nvidia => Backend::Nvdec,
        GpuVendor::Amd => Backend::Amf,
        GpuVendor::Intel | GpuVendor::Other(_) => return,
    };
    plan.candidates
        .sort_by_key(|candidate| candidate.backend != own);
}
