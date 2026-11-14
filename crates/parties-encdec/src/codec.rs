//! Codec and backend identifiers. Port of `encdec/include/encdec/codec.h`.
//!
//! | C++ | Here |
//! |---|---|
//! | `VideoCodecId` (re-exported from `parties/video_common.h`) | [`Codec`], with the same numbers, convertible to and from the wire types of `parties-proto` |
//! | `Backend` | [`Backend`]: `Libhevc` is gone (2.0 needs no software H.265 decoder, `docs/rust-rewrite/08-client-design.md` section 5.3) and `VideoToolbox` is new (the Apple code had no `Backend` value because it bypassed the factory) |
//! | `backend_name`, `codec_name` | [`Backend::name`], [`Codec::name`], same strings |
//!
//! The wire schema already names the codecs twice: the byte of the video
//! frame header ([`parties_proto::media::VideoCodecId`], an open set, so
//! that a server forwards what it does not know) and the control-plane
//! enumeration ([`parties_proto::v2::VideoCodec`], with an `Unspecified`
//! value). A codec library needs a closed set it can `match` on, so
//! [`Codec`] is its own type whose discriminants are the wire numbers; the
//! conversions below and a test (`tests/codec.rs`) keep the three from
//! drifting.

use core::fmt;

use parties_proto::media::VideoCodecId;
use parties_proto::v2;
use thiserror::Error;

/// A video codec this library can name. The discriminant is the `codec`
/// byte of the video frame header.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[repr(u8)]
pub enum Codec {
    /// AV1.
    Av1 = 1,
    /// H.265 (HEVC).
    H265 = 2,
    /// H.264 (AVC).
    H264 = 3,
}

impl Codec {
    /// Every codec, best first: the order the C++ backends try them in
    /// (AV1, then H.265, then H.264).
    pub const ALL: [Self; 3] = [Self::Av1, Self::H265, Self::H264];

    /// The name for logs and the diagnostics overlay (`codec_name`).
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Av1 => "AV1",
            Self::H265 => "H.265",
            Self::H264 => "H.264",
        }
    }

    /// The `codec` byte of the video frame header.
    #[must_use]
    pub const fn wire(self) -> u8 {
        self as u8
    }

    /// The codec of a `codec` byte, or `None` for a number this library
    /// does not know.
    #[must_use]
    pub const fn from_wire(byte: u8) -> Option<Self> {
        match byte {
            1 => Some(Self::Av1),
            2 => Some(Self::H265),
            3 => Some(Self::H264),
            _ => None,
        }
    }

    /// The position of the codec in [`Codec::ALL`].
    const fn index(self) -> u8 {
        match self {
            Self::Av1 => 0,
            Self::H265 => 1,
            Self::H264 => 2,
        }
    }
}

impl fmt::Display for Codec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// A codec number this library does not know.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
#[error("unknown video codec {0}")]
pub struct UnknownCodec(pub u8);

impl From<Codec> for VideoCodecId {
    fn from(codec: Codec) -> Self {
        Self(codec.wire())
    }
}

impl TryFrom<VideoCodecId> for Codec {
    type Error = UnknownCodec;

    fn try_from(id: VideoCodecId) -> Result<Self, Self::Error> {
        Self::from_wire(id.0).ok_or(UnknownCodec(id.0))
    }
}

impl From<Codec> for v2::VideoCodec {
    fn from(codec: Codec) -> Self {
        match codec {
            Codec::Av1 => Self::Av1,
            Codec::H265 => Self::H265,
            Codec::H264 => Self::H264,
        }
    }
}

impl TryFrom<v2::VideoCodec> for Codec {
    type Error = UnknownCodec;

    fn try_from(codec: v2::VideoCodec) -> Result<Self, Self::Error> {
        match codec {
            v2::VideoCodec::Av1 => Ok(Self::Av1),
            v2::VideoCodec::H265 => Ok(Self::H265),
            v2::VideoCodec::H264 => Ok(Self::H264),
            v2::VideoCodec::Unspecified => Err(UnknownCodec(0)),
        }
    }
}

/// A set of codecs: what a backend reports, what a room can decode.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct CodecSet(u8);

impl CodecSet {
    /// No codec.
    pub const EMPTY: Self = Self(0);
    /// Every codec.
    pub const ALL: Self = Self(0b111);

    /// The set of one codec.
    #[must_use]
    pub const fn of(codec: Codec) -> Self {
        Self(1 << codec.index())
    }

    /// The set with `codec` added.
    #[must_use]
    pub const fn with(self, codec: Codec) -> Self {
        Self(self.0 | Self::of(codec).0)
    }

    /// The set with `codec` removed.
    #[must_use]
    pub const fn without(self, codec: Codec) -> Self {
        Self(self.0 & !Self::of(codec).0)
    }

    /// The codecs in both sets.
    #[must_use]
    pub const fn intersection(self, other: Self) -> Self {
        Self(self.0 & other.0)
    }

    /// Whether `codec` is in the set.
    #[must_use]
    pub const fn contains(self, codec: Codec) -> bool {
        self.0 & Self::of(codec).0 != 0
    }

    /// Whether the set is empty.
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// The codecs of the set, best first ([`Codec::ALL`] order).
    pub fn iter(self) -> impl Iterator<Item = Codec> {
        Codec::ALL
            .into_iter()
            .filter(move |codec| self.contains(*codec))
    }
}

impl FromIterator<Codec> for CodecSet {
    fn from_iter<I: IntoIterator<Item = Codec>>(codecs: I) -> Self {
        codecs.into_iter().fold(Self::EMPTY, Self::with)
    }
}

impl From<Codec> for CodecSet {
    fn from(codec: Codec) -> Self {
        Self::of(codec)
    }
}

impl fmt::Debug for CodecSet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_set().entries(self.iter()).finish()
    }
}

/// An encoder or decoder implementation (`Backend`, `codec.h`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Backend {
    /// NVIDIA Video Codec SDK, encode.
    Nvenc,
    /// NVIDIA Video Codec SDK, decode.
    Nvdec,
    /// AMD Advanced Media Framework, encode and decode.
    Amf,
    /// Windows Media Foundation transforms, encode and decode.
    MediaFoundation,
    /// Apple VideoToolbox, encode and decode.
    VideoToolbox,
    /// Cisco OpenH264: software H.264, encode and decode.
    OpenH264,
    /// The software AV1 decoder (dav1d in C++, its Rust port here).
    SoftwareAv1,
}

/// What kind of implementation a [`Backend`] is. Backend selection uses it
/// for the rule of `create_software_decoder`: after a device loss the
/// vendor decoders are skipped, the rest stay.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BackendKind {
    /// Talks to one vendor's GPU through that vendor's SDK.
    VendorGpu,
    /// The codec framework of the operating system, which picks hardware
    /// or software on its own.
    OsFramework,
    /// Runs on the CPU.
    Software,
}

impl Backend {
    /// How many backends there are.
    pub const COUNT: usize = 7;

    /// Every backend, in declaration order.
    pub const ALL: [Self; Self::COUNT] = [
        Self::Nvenc,
        Self::Nvdec,
        Self::Amf,
        Self::MediaFoundation,
        Self::VideoToolbox,
        Self::OpenH264,
        Self::SoftwareAv1,
    ];

    /// The name for logs and the diagnostics overlay (`backend_name`).
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Nvenc => "NVENC",
            Self::Nvdec => "NVDEC",
            Self::Amf => "AMF",
            Self::MediaFoundation => "MFT",
            Self::VideoToolbox => "VideoToolbox",
            Self::OpenH264 => "OpenH264",
            Self::SoftwareAv1 => "Software",
        }
    }

    /// What kind of implementation the backend is.
    #[must_use]
    pub const fn kind(self) -> BackendKind {
        match self {
            Self::Nvenc | Self::Nvdec | Self::Amf => BackendKind::VendorGpu,
            Self::MediaFoundation | Self::VideoToolbox => BackendKind::OsFramework,
            Self::OpenH264 | Self::SoftwareAv1 => BackendKind::Software,
        }
    }

    /// The position of the backend in [`Backend::ALL`].
    #[must_use]
    pub const fn index(self) -> usize {
        match self {
            Self::Nvenc => 0,
            Self::Nvdec => 1,
            Self::Amf => 2,
            Self::MediaFoundation => 3,
            Self::VideoToolbox => 4,
            Self::OpenH264 => 5,
            Self::SoftwareAv1 => 6,
        }
    }
}

impl fmt::Display for Backend {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}
