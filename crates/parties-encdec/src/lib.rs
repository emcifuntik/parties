//! The video codec library of Parties 2.0
//! (`docs/architecture/08-client-design.md` section 5.4, decision D-12 in
//! `docs/architecture/12-decisions.md`).
//!
//! The second pass brought the backends that need no vendor wrapper:
//! software H.264 (OpenH264), and Media Foundation encoding and decoding on
//! Windows. The third pass brought the vendor backends on Windows: NVENC
//! and NVDEC (on `parties-nvcodec`) and AMF encoding and decoding (on
//! `parties-amf`). NVENC and NVDEC have run on a GPU, in the client and
//! in the ignored tests; of AMF only the H.264 decoder has. On a Mac
//! VideoToolbox encodes and decodes, on Android MediaCodec decodes.
//! [`backends`] says
//! what goes where and what ran.
//!
//! | Module | What it holds |
//! |---|---|
//! | [`codec`] | [`Codec`], [`CodecSet`], [`Backend`] |
//! | [`frame`] | [`EncodedFrame`], [`GpuFrame`] and its [`Surface`] kinds, [`I420Frame`], [`NativeHandle`] |
//! | [`config`] | [`EncoderConfig`], [`DecoderConfig`], [`HardwareDecode`] |
//! | [`encoder`] | [`VideoEncoder`], [`EncoderInfo`] |
//! | [`decoder`] | [`VideoDecoder`], [`DecoderInfo`] |
//! | [`error`] | [`CreateError`], [`EncodeError`], [`DecodeError`] and what to do after one ([`DecodeRecovery`]) |
//! | [`rate_control`] | [`make_stream_cbr_rate_control`]: the constant bitrate of a stream and its buffer |
//! | [`selection`] | Which backends are tried in which order, as a pure function of a [`Machine`] |
//! | [`registry`] | [`Registry`]: the registered constructors and the walk over the candidates |
//! | [`probe`] | The display adapters and their vendors, listed through DXGI without a device |
//! | [`bitstream`] | Annex B and OBU helpers |
//! | [`convert`] | BGRA to I420, NV12 to and from I420, padding |
//! | [`backends`] | OpenH264, Media Foundation, NVENC and NVDEC, AMF, VideoToolbox, MediaCodec, the software AV1 decoder, what the vendor backends share (`vendor`), and the seams and policies of the backends still to come |
//! | `card` (Windows) | A decoded picture that stays on the graphics card: the shared textures and their lease |
//! | [`limits`] | The named bounds |
//!
//! # Shape
//!
//! - **Frames are values with a tagged surface.** A [`GpuFrame`] says where
//!   its pixels live (a Direct3D 11 texture, a shared texture on the card
//!   that draws, a CoreVideo pixel buffer, planes in memory). Native objects travel as
//!   [`NativeHandle`]s, so this crate names no `windows` or `objc2` type
//!   in its interface and frames are shared, not copied. On Windows a
//!   handle holds the `windows` crate's interface type (`ID3D11Device`,
//!   `ID3D11Texture2D`; see `backends::d3d11`). A decoded picture on the
//!   card travels by the NT handles its textures are shared by (`card`).
//! - **Results, not callbacks.** `encode` returns the access unit and `decode`
//!   returns the picture.
//! - **Errors are values.** A lost device is [`DecodeError::DeviceLost`] or
//!   [`EncodeError::DeviceLost`], which the pipeline handles; nothing
//!   panics on what a peer, a driver or a caller supplies.
//! - **Selection is pure.** [`selection`] decides from a description of
//!   the machine and can be tested without one; [`registry`] holds the
//!   constructors. What is not implemented is not registered. Describing
//!   the machine ([`Registry::machine`]) touches no GPU: the hardware
//!   factories decide from [`probe`], and `create` has the last word.
//! - **Policies are plain functions.** What a backend decides without its
//!   device (rate control, the re-create rule of an encoder, the bookkeeping
//!   of Media Foundation's asynchronous model, unit conversions) is a function
//!   of its arguments and tested where the hardware is not.
//! - **Bounded.** Every queue and count has a named bound in [`limits`] or
//!   next to its use (the Media Foundation queues in
//!   `backends::media_foundation`).
//!
//! # `unsafe`
//!
//! This is one of the platform crates that may use `unsafe`
//! (`docs/architecture/11-quality-and-release.md` section 3). The crate
//! denies it and allows it block by block, each with a `SAFETY` comment.
//! The blocks are in:
//!
//! - `backends::software_av1`, around the AV1 decoder's C-style interface;
//! - `backends::openh264`, around OpenH264's table of function pointers;
//! - `backends::video_toolbox::{decoder, encoder}`, calls into VideoToolbox,
//!   CoreMedia and CoreVideo (macOS and iOS);
//! - `backends::media_codec::{codec, image_reader}`, which say that a codec
//!   of Android and the images it renders into may move to another thread, and
//!   wait for the fence of an image; the other calls are behind the crate
//!   `ndk`;
//! - `backends::d3d11` (the staging texture of OpenH264's texture input, and
//!   the texture creation, copies and device checks of the vendor
//!   encoders, and the device of the AMF and Media Foundation decoders),
//!   `backends::card` (the shared textures of those two),
//!   `backends::media_foundation` (its `com`, `encoder` and `decoder`
//!   modules), `backends::amf::decoder` (its look for the AMD adapter) and
//!   `probe`: calls into Direct3D 11, DXGI and Media Foundation, all of it
//!   Windows only. The
//!   NVENC, NVDEC and AMF calls themselves are behind the safe interfaces
//!   of `parties-nvcodec` and `parties-amf`. COM objects are owned by the
//!   `windows` crate's reference-counted interface types; Media Foundation
//!   objects that cross threads are wrapped in a type that says why they
//!   may.
//!
//! Without the features `software-av1` and `software-h264`, and off
//! Windows, the crate has none.
//!
//! # Tests
//!
//! | File in `tests/` | What it holds |
//! |---|---|
//! | `video_rate_control.rs` | The rate control of a stream: the size of its buffer, the floor, the saturation |
//! | `selection.rs`, `registry.rs` | The order of the backends and the fallbacks. Also what the built-in and software registries hold, and the fallback after a device loss |
//! | `bitstream_annexb.rs`, `bitstream_obu.rs` | The bitstream helpers |
//! | `media_codec_flight.rs`, `media_codec_images.rs`, `media_codec_policies.rs`, `media_codec_selection.rs` | What the MediaCodec backend decides without a phone: how long a call waits, how many images are out, where the samples are, which decoder is made and in which order |
//! | `media_codec.rs` | The MediaCodec decoder itself (Android; ignored: it needs the codecs of a phone or an emulator) |
//! | `backend_policies.rs` | The policy functions of the AMF, Media Foundation and VideoToolbox backends |
//! | `types.rs` | Codec numbers against the wire schema, frames, configuration, errors |
//! | `software_av1.rs` | The software AV1 decoder on bitstreams that an AV1 encoder (`rav1e`, a dev-dependency) makes in the test, compared sample by sample with the encoder's own reconstruction |
//! | `software_h264.rs` | OpenH264 round trips with PSNR floors at several sizes (odd ones too), bitrate changes in place, forced keyframes, frame skipping, truncated and corrupted streams |
//! | `convert.rs` | The pixel conversions, sample by sample |
//! | `media_foundation.rs` | The Media Foundation policies (run everywhere), and the encoder and decoder themselves (ignored: they need a GPU) |
//! | `vendor_backends.rs` | What the NVIDIA and AMD backends share: input registration, the owed keyframe, the input checks, the meaning of a vendor failure, the decoder's state machine |
//! | `nvidia.rs` | The NVENC settings, the reading of `parties-nvcodec` errors, the factory without a device (run without a GPU), and NVENC and NVDEC themselves (ignored) |
//! | `amd.rs` | The AMF settings and re-create rule, the decoder's adapter, the reading of `parties-amf` errors, the factory without a device (run without a GPU), and the AMF encoder and decoder themselves (ignored) |
//! | `card.rs` | Pictures left on the graphics card by NVDEC, AMF and Media Foundation: byte for byte those of the memory path, not written while they are held, no handle left behind (Windows; ignored) |
//!
//! `tests/gpu_common/` holds what the GPU tests of `nvidia.rs` and
//! `amd.rs` share (devices, pictures, PSNR); it is not a test target.
//!
//! Tests that need a GPU or a hardware codec are `#[ignore = "needs a
//! GPU"]`; run them on a machine with one with
//! `cargo test -p parties-encdec -- --ignored`, or one backend at a time
//! with `cargo test -p parties-encdec --test media_foundation -- --ignored`,
//! `--test nvidia` (an NVIDIA GPU) or `--test amd` (an AMD GPU).
//!
//! One unit test lives next to its code, in `src/backends/software_av1.rs`:
//! the frame size limit of the decoder, which needs a private constructor
//! to be reached with a small picture.
//!
//! # Example
//!
//! Decoding, and handling a failure:
//!
//! ```
//! use parties_encdec::{
//!     Codec, DecodeRecovery, DecoderConfig, EncodedFrame, HardwareDecode, Registry,
//! };
//!
//! // The software backends: nothing here touches a GPU. An application
//! // uses `Registry::with_builtin()`, which puts the hardware ones first.
//! let registry = Registry::with_software();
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
//!         // The pictures cannot stay where the window draws them.
//!         DecodeRecovery::RecreateInMemory => {
//!             config.card = None;
//!             decoder = registry.create_decoder(&config).expect("an AV1 decoder").instance;
//!         }
//!     },
//! }
//! ```
#![warn(missing_docs)]

pub mod backends;
pub mod bitstream;
#[cfg(windows)]
pub mod card;
pub mod codec;
pub mod config;
pub mod convert;
pub mod decoder;
pub mod encoder;
pub mod error;
pub mod frame;
pub mod limits;
pub mod probe;
pub mod rate_control;
pub mod registry;
pub mod selection;

pub use codec::{Backend, BackendKind, Codec, CodecSet, UnknownCodec};
pub use config::{DecoderConfig, DrawingCard, EncoderConfig, HardwareDecode};
pub use decoder::{DecoderInfo, StopToken, VideoDecoder};
pub use encoder::{EncoderInfo, VideoEncoder};
pub use error::{
    BackendFailure, ConfigError, CreateError, DecodeError, DecodeRecovery, EncodeError,
};
pub use frame::{
    D3d11Texture, EncodedFrame, FrameError, GpuFrame, HardwareBuffer, I420Frame, NativeHandle,
    Nv12Frame, Nv12Pool, PixelBuffer, PixelFormat, Surface, SurfaceKind, SurfaceLayout,
};
pub use rate_control::{StreamRateControl, make_stream_cbr_rate_control};
pub use registry::{
    Attempt, Created, DecoderFactory, EncoderFactory, Registry, RegistryError, SelectionError,
};
pub use selection::{
    Candidate, Direction, Machine, Plan, Platform, SkipReason, Skipped, decoder_plan, encoder_plan,
    prefer_vendor,
};
