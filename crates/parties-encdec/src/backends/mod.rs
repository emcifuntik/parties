//! The backends: one module per implementation of
//! [`VideoEncoder`](crate::encoder::VideoEncoder) or
//! [`VideoDecoder`](crate::decoder::VideoDecoder).
//!
//! A backend that is not implemented is not registered
//! ([`Registry::with_builtin`](crate::registry::Registry::with_builtin)), so
//! selection never returns something that cannot work.
//!
//! | Module | Backend | State |
//! |---|---|---|
//! | `software_av1` | Software AV1 decoding | Complete (feature `software-av1`) |
//! | `openh264` | OpenH264: software H.264 encoding and decoding | Complete (feature `software-h264`), tested |
//! | [`media_foundation`] | Media Foundation: hardware encoding of AV1, H.265, H.264; decoding of H.264, H.265 | Written (Windows); its policies tested everywhere, the transforms only by ignored GPU tests. Of those, the H.264 decoder ran at 2160 lines (`tests/decode_4k.rs`, 2026-11-15) and the H.265 decoder at 1792 and 1080 lines (`tests/decode_h265.rs`, 2026-11-16); the encoders never ran. The decoder hands out NV12 in memory. Driven so, without a device, it decodes on the processor (no decode engine ran, `tests/decoder_memory.rs`, 2026-11-16); the system H.265 transform gives no picture of a 2160-line stream, and the decoder refuses an H.265 stream above 3200 x 1792. `MftDecoder::with_d3d11` decodes on the device's adapter (DXVA), AV1 too, and reads each picture back; it passed `tests/decode_4k.rs` (H.264, AV1) and `tests/decode_h265.rs` at 2160 and 1080 lines. The registry makes the decoder that way when it is told which card draws, and the pictures then stay on the card |
//! | [`nvidia`] | NVENC encoding and NVDEC decoding of AV1, H.265, H.264 | Written (Windows), registered when an NVIDIA adapter is present; its policies tested everywhere, the sessions only by ignored GPU tests. NVENC encoded the first real share (`docs/architecture/08-client-design.md` section 5.2.1); NVDEC decoded for a viewer the same day, and its 2160-line tests pass (`tests/decode_4k.rs`); NVENC H.265 to NVDEC passes at 2160 and 1080 lines (`tests/decode_h265.rs`, 2026-11-16). NVDEC leaves its pictures on the card that draws and copies them to memory, as NV12, on another; its decoders share one CUDA context, made without a reserved stack and gone with the last decoder (227 MB of graphics memory for a 1080p stream, 517 MB before; `tests/decoder_memory.rs`) |
//! | [`amf`] | AMD AMF encoding and decoding of AV1, H.265, H.264 | Written (Windows), registered when an AMD adapter is present; its policies tested everywhere, the sessions only by ignored GPU tests. Of those, the H.264 decoder ran at 2160 lines on an integrated Radeon (`tests/decode_4k.rs`, 2026-11-15) and the H.265 decoder at 2160 and 1080 lines (`tests/decode_h265.rs`, 2026-11-16); the encoders and AV1 never ran. On the card that draws the decoder leaves its pictures there (H.264, `tests/amd.rs`, 2026-12-21); otherwise it copies them to system memory, as NV12 |
//! | [`video_toolbox`] | VideoToolbox: decoding of AV1, H.265, H.264 and encoding of H.265, H.264 in hardware | Both are written (macOS, iOS) and registered. H.264 and AV1 match the software decoders bit by bit on an Apple M5 (`tests/video_toolbox.rs`, 2026-12-22), and a stream was watched with it in the client the same day; H.265 gives the right colours on a small clip. What the encoder makes was decoded again by both decoders and compared (`tests/video_toolbox_encode.rs`) |
//! | [`media_codec`] | MediaCodec: decoding of AV1, H.265, H.264 with the decoders of the phone | Written (Android); registered by the application, which knows the decoders of the phone. Its policies are tested on every platform, the decoder against the software decoders in the emulator of Android 16 (H.264 and H.265 on what the emulator calls hardware, AV1 on its software decoder), never on a phone |
//! | [`vendor`] | | What NVENC, NVDEC and AMF share: input registration, the owed keyframe, error classification, the decoder state machine |
//! | `d3d11` | | Windows: what a [`NativeHandle`](crate::frame::NativeHandle) holds for the encoders, the textures the encoders copy into, the staging texture of OpenH264's texture input |
//! | `card` | | Windows: the shared textures AMF and Media Foundation copy their pictures into, on the card that draws |
//! | [`hresult`] | | The `HRESULT`s that mean a lost device |
//!
//! There is no software H.265 decoder: no crate decodes H.265 under a
//! permissive licence with cargo alone (`libde265` bindings are LGPL and need
//! the system library; FFmpeg bindings are LGPL or GPL and need the system
//! library; libhevc has no crate; no pure-Rust H.265 decoder is complete).
//! Selection reflects it: in the software registry an H.265 stream has no
//! decoder. A client tells a room it decodes H.265 only once
//! [`Registry::probe_hardware_decoder`](crate::Registry::probe_hardware_decoder)
//! made a hardware decoder of it.
//!
//! The policy modules compile on every platform: they are plain arithmetic
//! and are tested where the hardware is not.
pub mod amf;
#[cfg(windows)]
pub(crate) mod card;
#[cfg(windows)]
pub mod d3d11;
pub mod hresult;
pub mod media_codec;
pub mod media_foundation;
pub mod nvidia;
#[cfg(feature = "software-h264")]
pub mod openh264;
#[cfg(feature = "software-av1")]
pub mod software_av1;
pub mod vendor;
pub mod video_toolbox;
