//! The video codec library of Parties 2.0: a port of the C++ `encdec/`
//! library (`docs/rust-rewrite/08-client-design.md` section 5.4, decision
//! D-12 in `docs/rust-rewrite/12-decisions.md`).
//!
//! This is the first pass: everything that needs no GPU. The hardware
//! backends (NVENC, NVDEC, AMF, Media Foundation, VideoToolbox) and
//! software H.264 come in later passes, on top of the vendor wrappers
//! `parties-nvcodec` and `parties-amf`; [`backends`] says what goes where.
//!
//! | Module | C++ unit | What it holds |
//! |---|---|---|
//! | [`codec`] | `encdec/include/encdec/codec.h` | [`Codec`], [`CodecSet`], [`Backend`] |
//! | [`frame`] | `DecodedFrame` of `decoder.h`, the texture argument of `encoder.h` | [`EncodedFrame`], [`GpuFrame`] and its [`Surface`] kinds, [`I420Frame`], [`NativeHandle`] |
//! | [`config`] | The arguments of `factory.h` | [`EncoderConfig`], [`DecoderConfig`], [`HardwareDecode`] |
//! | [`encoder`] | `encdec/include/encdec/encoder.h` | [`VideoEncoder`], [`EncoderInfo`] |
//! | [`decoder`] | `encdec/include/encdec/decoder.h` | [`VideoDecoder`], [`DecoderInfo`] |
//! | [`error`] | `bool` results and `context_lost()` | [`CreateError`], [`EncodeError`], [`DecodeError`] and what to do after one ([`DecodeRecovery`]) |
//! | [`rate_control`] | `encdec/include/encdec/rate_control.h` | [`make_stream_cbr_rate_control`], ported exactly |
//! | [`selection`] | `encdec/src/factory.cpp` (the order) | Which backends are tried in which order, as a pure function of a [`Machine`] |
//! | [`registry`] | `encdec/src/factory.cpp` (the calls) | [`Registry`]: the registered constructors and the walk over the candidates |
//! | [`bitstream`] | Helpers inside `mft_encoder.cpp`, `VideoDecoderIOS.mm`, `video_encoder_macos.mm` | Annex B and OBU helpers |
//! | [`backends`] | `encdec/src/*/` | The software AV1 decoder, and for every other backend its seam and the pure policies that are not in a vendor wrapper |
//! | [`limits`] | | The named bounds |
//!
//! # Shape
//!
//! - **Frames are values with a tagged surface.** A [`GpuFrame`] says where
//!   its pixels live (a Direct3D 11 texture, a Direct3D 12 resource, a
//!   CoreVideo pixel buffer, planes in memory). Native objects travel as
//!   [`NativeHandle`]s, so this crate names no `windows` or `objc2` type
//!   in its interface and frames are shared, not copied.
//! - **Results, not callbacks.** `encode` returns the access unit and
//!   `decode` returns the picture, where the C++ fires `on_encoded` and
//!   `on_decoded`.
//! - **Errors are values.** A lost device is [`DecodeError::DeviceLost`] or
//!   [`EncodeError::DeviceLost`], which the pipeline handles; nothing
//!   panics on what a peer, a driver or a caller supplies.
//! - **Selection is pure.** [`selection`] decides from a description of
//!   the machine and can be tested without one; [`registry`] holds the
//!   constructors that passes register. What is not implemented is not
//!   registered.
//! - **Policies are plain functions.** What a backend decides without its
//!   device (rate control, the re-create rule of an encoder, unit
//!   conversions) is ported as functions of their arguments and tested
//!   where the hardware is not.
//! - **Bounded.** Every queue and count has a named bound in [`limits`] or
//!   next to its use.
//!
//! # `unsafe`
//!
//! This is one of the platform crates that may use `unsafe`
//! (`docs/rust-rewrite/11-quality-and-release.md` section 3). The crate
//! denies it and allows it block by block. In this pass the only blocks
//! are in `backends::software_av1`, around the decoder's C-style
//! interface; without the feature `software-av1` the crate has none.
//!
//! # Tests
//!
//! | File in `tests/` | What it holds |
//! |---|---|
//! | `video_rate_control.rs` | `tests/video_rate_control_test.cpp`, case by case |
//! | `selection.rs`, `registry.rs` | The order and the fallbacks of `factory.cpp`, written from its behaviour: it has no C++ tests |
//! | `bitstream_annexb.rs`, `bitstream_obu.rs` | The bitstream helpers, written from their behaviour: they have no C++ tests |
//! | `backend_policies.rs` | The policy functions of the AMF, Media Foundation and VideoToolbox seams, written from their behaviour |
//! | `types.rs` | Codec numbers against the wire schema, frames, configuration, errors |
//! | `software_av1.rs` | The software AV1 decoder on bitstreams that an AV1 encoder (`rav1e`, a dev-dependency) makes in the test, compared sample by sample with the encoder's own reconstruction |
//!
//! One unit test lives next to its code, in `src/backends/software_av1.rs`:
//! the frame size limit of the decoder, which needs a private constructor
//! to be reached with a small picture.
//!
//! # Example
//!
//! Decoding with whatever this machine has, and handling a failure:
//!
//! ```
//! use parties_encdec::{
//!     Codec, DecodeRecovery, DecoderConfig, EncodedFrame, HardwareDecode, Registry,
//! };
//!
//! // The backends this build implements. Later passes register the
//! // hardware ones here.
//! let registry = Registry::with_builtin();
//! # if cfg!(not(feature = "software-av1")) { return; }
//!
//! let mut config = DecoderConfig::new(Codec::Av1);
//! let mut decoder = registry.create_decoder(&config).expect("an AV1 decoder").instance;
//!
//! // Not an AV1 access unit: the decoder refuses it, and says what to do.
//! let garbage = EncodedFrame {
//!     codec: Codec::Av1,
//!     keyframe: true,
//!     timestamp: 0,
//!     data: vec![0xff; 64],
//! };
//! match decoder.decode(&garbage) {
//!     Ok(Some(_picture)) => { /* show it */ }
//!     Ok(None) => { /* nothing to show yet */ }
//!     Err(error) => match error.recovery() {
//!         // Drop queued delta frames and ask the sender for a keyframe.
//!         DecodeRecovery::RequestKeyframe => {}
//!         // The GPU went away: make a decoder without the vendor decoders.
//!         DecodeRecovery::RecreateWithoutHardware => {
//!             config.hardware = HardwareDecode::Disabled;
//!             decoder = registry.create_decoder(&config).expect("an AV1 decoder").instance;
//!         }
//!     },
//! }
//! ```

#![warn(missing_docs)]

pub mod backends;
pub mod bitstream;
pub mod codec;
pub mod config;
pub mod decoder;
pub mod encoder;
pub mod error;
pub mod frame;
pub mod limits;
pub mod rate_control;
pub mod registry;
pub mod selection;

pub use codec::{Backend, BackendKind, Codec, CodecSet, UnknownCodec};
pub use config::{DecoderConfig, EncoderConfig, HardwareDecode};
pub use decoder::{DecoderInfo, VideoDecoder};
pub use encoder::{EncoderInfo, VideoEncoder};
pub use error::{
    BackendFailure, ConfigError, CreateError, DecodeError, DecodeRecovery, EncodeError,
};
pub use frame::{
    D3d11Texture, D3d12Texture, EncodedFrame, FrameError, GpuFrame, I420Frame, NativeHandle,
    PixelBuffer, PixelFormat, Surface, SurfaceKind, SurfaceLayout,
};
pub use rate_control::{StreamRateControl, make_stream_cbr_rate_control};
pub use registry::{
    Attempt, Created, DecoderFactory, EncoderFactory, Registry, RegistryError, SelectionError,
};
pub use selection::{
    Candidate, Direction, Machine, Plan, Platform, SkipReason, Skipped, decoder_plan, encoder_plan,
};
