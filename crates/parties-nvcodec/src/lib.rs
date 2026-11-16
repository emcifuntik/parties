//! A Rust wrapper for the NVIDIA Video Codec SDK: NVENC encoding and NVDEC
//! (cuvid) decoding of H.264, HEVC and AV1.
//!
//! The crate is thin, loads the NVIDIA libraries at run time, and wraps
//! every SDK object in a type that releases it when dropped. It knows
//! nothing of Parties and can be used on its own; in Parties it is one of
//! the two vendor wrappers the codec library is ported onto
//! (`docs/rust-rewrite/08-client-design.md` section 5.4, decision D-12).
//!
//! | Module | What it holds |
//! |---|---|
//! | [`nvenc`] | [`Nvenc`](nvenc::Nvenc), sessions, capabilities, the low-latency configuration, input buffers, registered textures, bitstream buffers |
//! | [`nvdec`] | [`Cuvid`](nvdec::Cuvid), capabilities, the parser and the decoder, decoding to system memory and into Direct3D 12 textures, the sequence policy |
//! | [`cuda`] | [`Cuda`](cuda::Cuda), devices and contexts: where a decoder, or an encoder fed from system memory, lives; the context every decoder of a process can share ([`Cuda::shared_context`](cuda::Cuda::shared_context)), and its options and limits |
//! | [`sys`] | The C interface: generated bindings of the two SDK headers, and the hand-written CUDA subset |
//!
//! # Availability
//!
//! Nothing is linked. [`Cuda::load`](cuda::Cuda::load),
//! [`Nvenc::load`](nvenc::Nvenc::load) and
//! [`Cuvid::load`](nvdec::Cuvid::load) open `nvcuda.dll`,
//! `nvEncodeAPI64.dll` and `nvcuvid.dll` from the Windows system directory
//! when they are called. A machine without the driver, with a driver older
//! than the bindings, or without a usable GPU gets
//! [`Error::NotAvailable`] with the reason ([`Unavailable`]).
//!
//! Only Windows on x86-64 is supported. On every other target the crate
//! compiles and each of the three entry points returns
//! [`Unavailable::UnsupportedPlatform`]; since everything else is reached
//! through them, nothing else can be called.
//!
//! A library is unloaded when the last handle to it, and the last object
//! created through it, is dropped. Keep a handle for as long as the
//! application may encode or decode, so that the libraries are not loaded
//! and initialised again for every session.
//!
//! # Ownership and threads
//!
//! No raw handle leaves the crate. Sessions, buffers, registrations, the
//! parser, the decoder and CUDA contexts are values; dropping one releases
//! its handle, in any order, because each keeps what it depends on alive.
//!
//! The handles to the libraries, CUDA contexts and decoded Direct3D 12
//! frames are `Send + Sync`. The objects that carry state (the encoder and
//! its buffers, the parser, the decoders) are `Send` and are driven through
//! `&mut self`: the SDK asks that calls into one session or one decoder do
//! not overlap. An encoder session takes a lock as well, so that its
//! buffers can be dropped on any thread while it encodes.
//!
//! # Copies
//!
//! The paths that share surfaces come first, as the performance rules of
//! this project ask (`docs/rust-rewrite/02-target-architecture.md` section
//! 10):
//!
//! | Path | Copies of the picture |
//! |---|---|
//! | [`Encoder::register_d3d11_texture`](nvenc::Encoder::register_d3d11_texture) | None: the encoder reads the texture |
//! | [`Bitstream`](nvenc::Bitstream) | None here: it borrows the driver's buffer, and the caller copies it once to where it goes |
//! | [`D3d12Decoder`](nvdec::D3d12Decoder) | One, on the GPU, from the decoder's private surface into a texture Direct3D can sample; never to host memory |
//! | [`InputBuffer`](nvenc::InputBuffer), [`HostDecoder`](nvdec::HostDecoder) | One upload, one download: the system-memory fallbacks |
//!
//! # Example
//!
//! Encode from system memory and decode again:
//!
//! ```no_run
//! use parties_nvcodec::cuda::Cuda;
//! use parties_nvcodec::nvdec::{Cuvid, HostDecoder};
//! use parties_nvcodec::nvenc::{
//!     BufferFormat, ConstantBitrate, EncoderConfig, FrameRate, Input, Nvenc, Picture,
//! };
//! use parties_nvcodec::Codec;
//!
//! # fn main() -> parties_nvcodec::Result<()> {
//! let cuda = Cuda::load()?;
//! let context = cuda.create_context(&cuda.device(0)?)?;
//!
//! let frame_rate = FrameRate::fps(60);
//! // Constant bitrate with a buffer of two frame intervals.
//! let rate = ConstantBitrate::with_buffer_of_frames(4_000_000, frame_rate, 2, 50_000);
//! let config = EncoderConfig::low_latency(Codec::Av1, 1280, 720, frame_rate, rate, 7200);
//! let mut encoder = Nvenc::load()?.open_session_cuda(&context)?.into_encoder(&config)?;
//! let mut input = encoder.create_input_buffer(BufferFormat::Nv12)?;
//! let mut output = encoder.create_bitstream_buffer()?;
//!
//! let mut decoder = HostDecoder::new(&Cuvid::load(&cuda)?, &context, Codec::Av1)?;
//!
//! let luma = vec![128u8; 1280 * 720];
//! let chroma = vec![128u8; 1280 * 360];
//! for frame in 0..120u64 {
//!     input.write_nv12(&luma, 1280, &chroma, 1280)?;
//!     let picture = Picture { timestamp: frame, force_keyframe: false };
//!     let bitstream = encoder.encode(Input::Buffer(&input), &mut output, &picture)?;
//!     decoder.decode(&bitstream, frame as i64, |decoded| {
//!         assert_eq!((decoded.width, decoded.height), (1280, 720));
//!     })?;
//!     if frame == 60 {
//!         // Without a new session and without a keyframe.
//!         let lower = ConstantBitrate::with_buffer_of_frames(2_000_000, frame_rate, 2, 50_000);
//!         drop(bitstream);
//!         encoder.set_bitrate(lower)?;
//!     }
//! }
//! # Ok(())
//! # }
//! ```
//!
//! # What is not here
//!
//! The encode path is synchronous and returns the bitstream of every
//! picture at once; B-frames, lookahead and the asynchronous mode are not
//! wrapped. The encoder takes Direct3D 11 textures and system memory, not
//! Direct3D 12 or CUDA resources. The decoder outputs 8-bit 4:2:0. A crash
//! inside the driver is not caught: the C++ decoder wraps the parser call
//! in a structured exception handler, which Rust does not have.
//!
//! # Where the bindings come from
//!
//! - [`sys::nvenc`] is generated by bindgen from `nvEncodeAPI.h`, and
//!   [`sys::cuvid`] from `cuviddec.h` and `nvcuvid.h`, of the NVIDIA Video
//!   Codec SDK 13.0 as checked into `encdec/src/nvidia/` of the Parties
//!   repository. The three headers are "Copyright (c) 2010-2024 NVIDIA
//!   Corporation" and each carries the MIT licence, limited to that header;
//!   the notice is reproduced in `LICENSE-NVIDIA` at the root of this
//!   crate. Names, values and layouts are taken over; the headers' comments
//!   are not (`--no-doc-comments`), and the documentation of this crate is
//!   its own.
//! - That copy of `cuviddec.h` has been extended by hand, in the Parties
//!   repository, with the structure and constants of the opaque decode
//!   output of a newer SDK; the two entry points of that path
//!   (`cuvidRegisterDecodeSurfaces`, `cuvidDecodePictureAsync`) are declared
//!   in `bindgen/cuvid.h` of this crate, after
//!   `encdec/src/nvidia/nvidia_loader.h`.
//! - [`sys::cuda`] is written by hand after
//!   `encdec/src/nvidia/cuda_drvapi.h`, itself a hand-written subset of the
//!   CUDA driver interface, plus the signatures of four more functions of
//!   that interface (`cuDriverGetVersion`, `cuDeviceGetName`,
//!   `cuDeviceTotalMem`, `cuMemGetInfo`). No file of the CUDA Toolkit was
//!   used or is needed.
//! - `src/nvdec/kernel/nv12_to_rgba.ptx` is the output of NVIDIA's compiler
//!   for `nv12_to_rgba.cu` next to it, which is Parties' own code.
//!
//! `bindgen/generate.ps1` regenerates the two generated modules; building
//! the crate needs neither libclang nor the headers.

#[cfg(not(target_pointer_width = "64"))]
compile_error!("parties-nvcodec describes a 64-bit ABI; the NVIDIA libraries it loads are 64-bit");

mod codec;
pub mod cuda;
mod error;
mod library;
pub mod nvdec;
pub mod nvenc;
pub mod sys;

pub use codec::{Codec, Guid};
pub use error::{ApiVersion, CudaError, Error, NvencStatus, Result, Unavailable};
