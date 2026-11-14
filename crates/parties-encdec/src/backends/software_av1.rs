//! Software AV1 decoding. Port of `encdec/src/dav1d/dav1d_decoder.{h,cpp}`
//! on `rav1d`, the Rust port of dav1d.
//!
//! # Why `rav1d`
//!
//! The C++ links dav1d. The choices in Rust, as they stood when this was
//! written:
//!
//! | Crate | Licence | Builds with cargo alone | Verdict |
//! |---|---|---|---|
//! | `rav1d` 1.1 (the port of dav1d by the Prossimo project) | BSD-2-Clause | Yes, without its `asm` feature; with it, `nasm` (x86) or a C toolchain (ARM) is needed | **Chosen** |
//! | `dav1d` 0.11 (bindings to the C library) | MIT | No: its build script looks for an installed `libdav1d` through `pkg-config`, or clones and builds dav1d with `git`, `meson`, `ninja` and `nasm` | Rejected: needs system packages |
//! | `rav1d-safe` | AGPL-3.0 or commercial | Yes | Rejected: licence |
//! | Other forks of `rav1d` (`re_rav1d`, `rusty_av1d`, ...) | BSD-2-Clause | Varies | Rejected: the same code as `rav1d`, one maintainer further away |
//!
//! `rav1d` 1.1 offers no Rust interface of its own: its public surface is
//! dav1d's C interface (`dav1d_open`, `dav1d_send_data`,
//! `dav1d_get_picture`, ...) as `unsafe extern "C"` functions written in
//! Rust. That is the only `unsafe` in this crate, and it is all in this
//! file: every call is in a small function next to a `SAFETY` comment, and
//! the rest of the file is safe code over the guards `Context`,
//! `Data` and `Picture`.
//!
//! Without assembly the decoder is the portable Rust code. The feature
//! `software-av1-asm` turns on the assembly `rav1d` inherits from dav1d,
//! for builds that have the tools. Measured once on one desktop machine
//! with `measure_1080p_decode_speed` (`tests/software_av1.rs`, synthetic
//! 1080p content, release build): a delta frame took about 26 ms without
//! the assembly and about 8 ms with it; a keyframe 71 ms and 27 ms.
//!
//! # What is the same as the C++
//!
//! - The thread count: about half of the machine's hardware threads,
//!   between 4 and 16 ([`decode_threads`]).
//! - No frame delay (`max_frame_delay = 1`): every access unit is output as
//!   soon as it is decoded, instead of being held for throughput.
//! - The decode loop: the access unit is copied into a buffer of the
//!   decoder, sent until it is consumed, and the pictures are drained
//!   after every send.
//! - What the decoder does with bytes that are not a frame: an OBU of a
//!   reserved type, or a frame before any sequence header, is skipped as
//!   the AV1 syntax says, without a picture and without an error.
//!
//! # What differs, on purpose
//!
//! - **Pictures are copied out.** The C++ hands the callback pointers into
//!   the decoder's picture. Here a picture becomes an owned
//!   [`I420Frame`], so no pointer of the decoder leaves this file.
//! - **Only 8-bit 4:2:0 comes out.** The C++ would pass the 16-bit planes
//!   of a 10-bit stream on as if they were bytes. Here such a stream is
//!   [`DecodeError::UnsupportedFormat`]; without the assembly, 10-bit
//!   decoding is not even compiled in.
//! - **A frame size limit.** The decoder refuses a bitstream that announces
//!   more than [`MAX_FRAME_PIXELS`] pixels; the C++ sets no limit.
//! - **An error while draining is reported.** The C++ stops draining at any
//!   result other than success and still returns `true`. Here a result
//!   other than "nothing more" is a [`DecodeError`].
//! - **The decoder does not log.** dav1d writes to standard error by
//!   default, and what it writes is driven by what a peer sends. The error
//!   value carries the status code instead.

use core::ffi::{c_int, c_uint};
use core::mem::MaybeUninit;
use core::ptr::NonNull;
use std::collections::VecDeque;

use rav1d::include::dav1d::data::Dav1dData;
use rav1d::include::dav1d::dav1d::{Dav1dContext, Dav1dLogger, Dav1dSettings};
use rav1d::include::dav1d::headers::DAV1D_PIXEL_LAYOUT_I420;
use rav1d::include::dav1d::picture::Dav1dPicture;
use rav1d::src::lib::{
    dav1d_close, dav1d_data_create, dav1d_data_unref, dav1d_default_settings, dav1d_get_picture,
    dav1d_open, dav1d_picture_unref, dav1d_send_data,
};

use crate::codec::{Backend, Codec, CodecSet};
use crate::config::DecoderConfig;
use crate::decoder::{DecoderInfo, VideoDecoder};
use crate::error::{BackendFailure, CreateError, DecodeError};
use crate::frame::{EncodedFrame, GpuFrame, I420Frame};
use crate::limits::{MAX_ENCODED_FRAME_BYTES, MAX_FRAME_PIXELS, MAX_PENDING_FRAMES};
use crate::registry::DecoderFactory;

/// The fewest threads the decoder uses.
pub const MIN_DECODE_THREADS: u32 = 4;

/// The most threads the decoder uses.
pub const MAX_DECODE_THREADS: u32 = 16;

/// How many threads the decoder uses on a machine with `hardware_threads`
/// hardware threads: about half of them, between [`MIN_DECODE_THREADS`]
/// and [`MAX_DECODE_THREADS`]. An unknown count (0) gives the minimum.
#[must_use]
pub const fn decode_threads(hardware_threads: usize) -> u32 {
    let half = hardware_threads / 2;
    if half < MIN_DECODE_THREADS as usize {
        MIN_DECODE_THREADS
    } else if half > MAX_DECODE_THREADS as usize {
        MAX_DECODE_THREADS
    } else {
        half as u32
    }
}

/// dav1d's "try again": on a send, the output must be drained first; on a
/// get, there is no picture yet.
const TRY_AGAIN: c_int = -libc::EAGAIN;

/// dav1d's result for a stream it was not compiled to decode (here: more
/// than 8 bits per sample).
const NOT_COMPILED_IN: c_int = -libc::ENOPROTOOPT;

/// dav1d's result for a frame larger than the frame size limit.
const OUT_OF_RANGE: c_int = -libc::ERANGE;

/// dav1d's result for an invalid argument or an invalid bitstream.
const INVALID: c_int = -libc::EINVAL;

/// The error for a failed call into the decoder.
fn failure(operation: &'static str, code: c_int) -> BackendFailure {
    BackendFailure {
        backend: Backend::SoftwareAv1,
        operation,
        code: i64::from(code),
    }
}

/// The error for a stream the decoder does not output.
const fn unsupported(reason: &'static str) -> DecodeError {
    DecodeError::UnsupportedFormat {
        backend: Backend::SoftwareAv1,
        reason,
    }
}

/// The [`DecodeError`] for a negative result of the decoder.
fn decode_error(operation: &'static str, code: c_int) -> DecodeError {
    match code {
        NOT_COMPILED_IN => unsupported("more than 8 bits per sample"),
        OUT_OF_RANGE => unsupported("a frame larger than the supported size"),
        _ => DecodeError::Corrupt(failure(operation, code)),
    }
}

/// An open decoder context. Closed when dropped.
struct Context(Dav1dContext);

// SAFETY: `Dav1dContext` is a raw `Arc<Rav1dContext>`. The decoder shares
// that same `Arc` with its own worker threads, so the context is built to
// be used from several threads, and dav1d's interface allows calls from
// any thread as long as they do not overlap. `Context` is not `Sync` and
// is only reached through `&mut SoftwareAv1Decoder`, so calls never
// overlap.
#[allow(unsafe_code)]
unsafe impl Send for Context {}

impl Context {
    /// Opens a decoder with the settings of the C++ `Dav1dDecoder::init`,
    /// and a limit on the pixels of a frame.
    fn open(threads: u32, max_frame_pixels: u32) -> Result<Self, CreateError> {
        let mut settings = MaybeUninit::<Dav1dSettings>::uninit();
        // SAFETY: `settings` is valid to write a `Dav1dSettings` to, which
        // is all `dav1d_default_settings` does with the pointer.
        #[allow(unsafe_code)]
        unsafe {
            dav1d_default_settings(NonNull::from(&mut settings).cast());
        }
        // SAFETY: `dav1d_default_settings` wrote a complete value.
        #[allow(unsafe_code)]
        let mut settings = unsafe { settings.assume_init() };
        settings.n_threads = c_int::try_from(threads).unwrap_or(MAX_DECODE_THREADS as c_int);
        settings.max_frame_delay = 1;
        settings.frame_size_limit = max_frame_pixels as c_uint;
        // SAFETY: `Dav1dLogger::new` asks that a callback, if there is
        // one, be safe to call. There is none: logging is off.
        #[allow(unsafe_code)]
        let silent = unsafe { Dav1dLogger::new(None, None) };
        settings.logger = silent;

        let mut context: Option<Dav1dContext> = None;
        // SAFETY: `context` is valid to write to and `settings` is valid
        // to read from, for the duration of the call.
        #[allow(unsafe_code)]
        let result = unsafe {
            dav1d_open(
                Some(NonNull::from(&mut context)),
                Some(NonNull::from(&mut settings)),
            )
        };
        match context {
            Some(context) if result.0 == 0 => Ok(Self(context)),
            _ => Err(CreateError::Backend(failure("dav1d_open", result.0))),
        }
    }

    /// Feeds `data` to the decoder, which takes what it consumed out of
    /// it. Returns dav1d's result: 0, [`TRY_AGAIN`] or an error.
    fn send(&mut self, data: &mut Data) -> c_int {
        // SAFETY: `self.0` came from `dav1d_open` and is closed only in
        // `drop`. `data.0` is valid to read from and write to, and holds
        // either nothing or a buffer from `dav1d_data_create`.
        #[allow(unsafe_code)]
        let result = unsafe { dav1d_send_data(Some(self.0), Some(NonNull::from(&mut data.0))) };
        result.0
    }

    /// Takes the next decoded picture, if there is one. `Err` carries
    /// dav1d's result: [`TRY_AGAIN`] when there is none yet, or an error.
    fn picture(&mut self) -> Result<Picture, c_int> {
        let mut picture = Dav1dPicture::default();
        // SAFETY: `self.0` came from `dav1d_open` and is closed only in
        // `drop`. `picture` is valid to write to.
        #[allow(unsafe_code)]
        let result = unsafe { dav1d_get_picture(Some(self.0), Some(NonNull::from(&mut picture))) };
        if result.0 == 0 {
            Ok(Picture(picture))
        } else {
            Err(result.0)
        }
    }
}

impl Drop for Context {
    fn drop(&mut self) {
        let mut context = Some(self.0);
        // SAFETY: `context` is valid to read from and write to, and holds
        // a context from `dav1d_open` that has not been closed: this is
        // the only place that closes it, and it runs once. Closing also
        // flushes, as the C++ destructor does.
        #[allow(unsafe_code)]
        unsafe {
            dav1d_close(Some(NonNull::from(&mut context)));
        }
    }
}

/// An input buffer of the decoder. Whatever the decoder has not taken is
/// released when dropped.
struct Data(Dav1dData);

impl Data {
    /// A buffer holding a copy of `bytes`, stamped with `timestamp`.
    /// `None` when the decoder cannot allocate it (or `bytes` is empty,
    /// which dav1d does not accept).
    fn copy_of(bytes: &[u8], timestamp: i64) -> Option<Self> {
        if bytes.is_empty() {
            return None;
        }
        let mut data = Dav1dData::default();
        // SAFETY: `data` is valid to write to.
        #[allow(unsafe_code)]
        let buffer = unsafe { dav1d_data_create(Some(NonNull::from(&mut data)), bytes.len()) };
        // From here on `data` owns a buffer (or nothing), and the guard
        // releases it on every path.
        let mut data = Self(data);
        let buffer = NonNull::new(buffer)?;
        // SAFETY: `dav1d_data_create` returned a non-null pointer, so it
        // points to a fresh allocation of `bytes.len()` bytes that nothing
        // else refers to yet; `bytes` is a different allocation.
        #[allow(unsafe_code)]
        unsafe {
            core::ptr::copy_nonoverlapping(bytes.as_ptr(), buffer.as_ptr(), bytes.len());
        }
        data.0.m.timestamp = timestamp;
        Some(data)
    }

    /// How many bytes the decoder has not taken yet.
    const fn remaining(&self) -> usize {
        self.0.sz
    }
}

impl Drop for Data {
    fn drop(&mut self) {
        // SAFETY: `self.0` is valid to read from and write to, and holds
        // either nothing or the reference `dav1d_data_create` gave, which
        // is released here exactly once.
        #[allow(unsafe_code)]
        unsafe {
            dav1d_data_unref(Some(NonNull::from(&mut self.0)));
        }
    }
}

/// A decoded picture. Its reference is released when dropped.
struct Picture(Dav1dPicture);

impl Picture {
    /// Copies the picture into an owned frame.
    fn to_frame(&self) -> Result<GpuFrame, DecodeError> {
        let picture = &self.0;
        if picture.p.bpc != 8 {
            return Err(unsupported("more than 8 bits per sample"));
        }
        if picture.p.layout != DAV1D_PIXEL_LAYOUT_I420 {
            return Err(unsupported("a chroma layout other than 4:2:0"));
        }
        let malformed = || DecodeError::Corrupt(failure("dav1d_get_picture", INVALID));
        let width = u32::try_from(picture.p.w).map_err(|_| malformed())?;
        let height = u32::try_from(picture.p.h).map_err(|_| malformed())?;
        if width == 0
            || height == 0
            || u64::from(width) * u64::from(height) > u64::from(MAX_FRAME_PIXELS)
        {
            return Err(unsupported("a frame larger than the supported size"));
        }
        // Strides are positive for the pictures dav1d allocates itself.
        let y_stride = usize::try_from(picture.stride[0]).map_err(|_| malformed())?;
        let uv_stride = usize::try_from(picture.stride[1]).map_err(|_| malformed())?;
        let (chroma_width, chroma_height) = (width.div_ceil(2), height.div_ceil(2));
        if y_stride < width as usize || uv_stride < chroma_width as usize {
            return Err(malformed());
        }
        let [Some(y), Some(u), Some(v)] = picture.data else {
            return Err(malformed());
        };
        // The bytes from the first sample of a plane to the last sample of
        // its last row. The size check above keeps this far from overflow.
        let plane_len = |stride: usize, row_len: u32, rows: u32| {
            stride * (rows as usize - 1) + row_len as usize
        };
        // SAFETY: the picture came from a successful `dav1d_get_picture`
        // and is 8-bit 4:2:0, so `data[0]` points to `h` rows of
        // `stride[0]` bytes whose first `w` bytes are samples, and
        // `data[1]` and `data[2]` each to `(h + 1) / 2` rows of
        // `stride[1]` bytes whose first `(w + 1) / 2` bytes are samples.
        // The strides were checked to be at least a row long, so each
        // length below stays inside its plane. The decoder does not write
        // to a picture it has output, and the planes live until the
        // picture is unreferenced, which is when `self` is dropped: after
        // these borrows end.
        #[allow(unsafe_code)]
        let (y, u, v) = unsafe {
            (
                core::slice::from_raw_parts(
                    y.as_ptr().cast::<u8>(),
                    plane_len(y_stride, width, height),
                ),
                core::slice::from_raw_parts(
                    u.as_ptr().cast::<u8>(),
                    plane_len(uv_stride, chroma_width, chroma_height),
                ),
                core::slice::from_raw_parts(
                    v.as_ptr().cast::<u8>(),
                    plane_len(uv_stride, chroma_width, chroma_height),
                ),
            )
        };
        let frame = I420Frame::from_planes(width, height, y, y_stride, u, v, uv_stride)
            .map_err(|_| malformed())?;
        Ok(GpuFrame::from_i420(frame, picture.m.timestamp))
    }
}

impl Drop for Picture {
    fn drop(&mut self) {
        // SAFETY: `self.0` is valid to read from and write to, and holds
        // the references a successful `dav1d_get_picture` gave, which are
        // released here exactly once: `Dav1dPicture` cannot be copied.
        #[allow(unsafe_code)]
        unsafe {
            dav1d_picture_unref(Some(NonNull::from(&mut self.0)));
        }
    }
}

/// The software AV1 decoder (`Dav1dDecoder`).
///
/// It decodes on its own threads ([`decode_threads`]) and outputs
/// [`Surface::I420`](crate::frame::Surface::I420) frames. It holds at most
/// [`MAX_PENDING_FRAMES`] decoded frames between calls.
pub struct SoftwareAv1Decoder {
    /// Decoded frames the caller has not taken yet, oldest first.
    pending: VecDeque<GpuFrame>,
    dropped_frames: u64,
    context: Context,
}

impl SoftwareAv1Decoder {
    /// Makes a decoder for `config` (`Dav1dDecoder::init`). The size in
    /// the configuration is not used: the decoder follows the bitstream.
    ///
    /// # Errors
    ///
    /// [`CreateError::UnsupportedCodec`] when the codec is not AV1;
    /// [`CreateError::Config`] when the announced size is outside the
    /// bounds of the crate; [`CreateError::Backend`] when the decoder
    /// cannot start (it could not allocate or start its threads).
    pub fn new(config: &DecoderConfig) -> Result<Self, CreateError> {
        Self::with_pixel_limit(config, MAX_FRAME_PIXELS)
    }

    /// [`new`](Self::new) with another limit on the pixels of a frame, so
    /// that the limit can be tested with small pictures.
    fn with_pixel_limit(
        config: &DecoderConfig,
        max_frame_pixels: u32,
    ) -> Result<Self, CreateError> {
        if config.codec != Codec::Av1 {
            return Err(CreateError::UnsupportedCodec {
                backend: Backend::SoftwareAv1,
                codec: config.codec,
            });
        }
        config.validate()?;
        let hardware_threads = std::thread::available_parallelism().map_or(0, usize::from);
        Ok(Self {
            pending: VecDeque::with_capacity(MAX_PENDING_FRAMES),
            dropped_frames: 0,
            context: Context::open(decode_threads(hardware_threads), max_frame_pixels)?,
        })
    }

    /// How many decoded frames were dropped because the caller had not
    /// taken [`MAX_PENDING_FRAMES`] earlier ones. It stays 0 for streams
    /// with one shown frame per access unit.
    #[must_use]
    pub const fn dropped_frames(&self) -> u64 {
        self.dropped_frames
    }

    /// Moves every picture the decoder has ready into the pending queue
    /// (`Dav1dDecoder::drain`). Returns how many there were.
    fn drain(&mut self) -> Result<usize, DecodeError> {
        let mut drained = 0;
        loop {
            let picture = match self.context.picture() {
                Ok(picture) => picture,
                Err(TRY_AGAIN) => return Ok(drained),
                Err(code) => return Err(decode_error("dav1d_get_picture", code)),
            };
            let frame = picture.to_frame()?;
            if self.pending.len() == MAX_PENDING_FRAMES {
                self.pending.pop_front();
                self.dropped_frames = self.dropped_frames.saturating_add(1);
            }
            self.pending.push_back(frame);
            drained += 1;
        }
    }
}

impl VideoDecoder for SoftwareAv1Decoder {
    fn decode(&mut self, frame: &EncodedFrame) -> Result<Option<GpuFrame>, DecodeError> {
        if frame.codec != Codec::Av1 {
            return Err(DecodeError::WrongCodec {
                expected: Codec::Av1,
                got: frame.codec,
            });
        }
        if frame.data.len() > MAX_ENCODED_FRAME_BYTES {
            return Err(DecodeError::FrameTooLarge {
                len: frame.data.len(),
                max: MAX_ENCODED_FRAME_BYTES,
            });
        }
        let mut data = Data::copy_of(&frame.data, frame.timestamp)
            .ok_or(DecodeError::Corrupt(failure("dav1d_data_create", INVALID)))?;

        while data.remaining() > 0 {
            let result = self.context.send(&mut data);
            if result < 0 && result != TRY_AGAIN {
                return Err(decode_error("dav1d_send_data", result));
            }
            let drained = self.drain()?;
            // "Try again" means the decoder wants its output taken first.
            // If there was none to take, it would say the same forever.
            if result == TRY_AGAIN && drained == 0 {
                return Err(DecodeError::Corrupt(failure("dav1d_send_data", result)));
            }
        }
        Ok(self.pending.pop_front())
    }

    fn flush(&mut self) -> Result<Option<GpuFrame>, DecodeError> {
        self.drain()?;
        Ok(self.pending.pop_front())
    }

    fn info(&self) -> DecoderInfo {
        DecoderInfo {
            backend: Backend::SoftwareAv1,
            codec: Codec::Av1,
        }
    }
}

impl core::fmt::Debug for SoftwareAv1Decoder {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("SoftwareAv1Decoder")
            .field("pending", &self.pending.len())
            .field("dropped_frames", &self.dropped_frames)
            .finish_non_exhaustive()
    }
}

/// Makes [`SoftwareAv1Decoder`]s for the [`Registry`](crate::registry::Registry).
#[derive(Clone, Copy, Debug, Default)]
pub struct SoftwareAv1Factory;

impl DecoderFactory for SoftwareAv1Factory {
    fn backend(&self) -> Backend {
        Backend::SoftwareAv1
    }

    fn codecs(&self) -> Option<CodecSet> {
        Some(CodecSet::of(Codec::Av1))
    }

    fn create(&self, config: &DecoderConfig) -> Result<Box<dyn VideoDecoder>, CreateError> {
        Ok(Box::new(SoftwareAv1Decoder::new(config)?))
    }
}

#[cfg(test)]
mod tests {
    //! The one thing the tests in `tests/software_av1.rs` cannot reach:
    //! the frame size limit, which they could only hit with a picture of
    //! more than [`MAX_FRAME_PIXELS`] pixels. Here the limit is lowered
    //! instead.

    use rav1e::prelude::{ChromaSampling, Config, Context, EncoderConfig, EncoderStatus};

    use super::*;

    /// One grey keyframe of `width` by `height`, encoded here.
    fn keyframe(width: usize, height: usize) -> EncodedFrame {
        let mut config = EncoderConfig::with_speed_preset(10);
        config.width = width;
        config.height = height;
        config.bit_depth = 8;
        config.chroma_sampling = ChromaSampling::Cs420;
        config.low_latency = true;
        let mut context: Context<u8> = Config::new()
            .with_encoder_config(config)
            .with_threads(1)
            .new_context()
            .expect("a valid encoder configuration");
        context
            .send_frame(context.new_frame())
            .expect("the encoder takes the frame");
        context.flush();
        loop {
            match context.receive_packet() {
                Ok(packet) => {
                    return EncodedFrame {
                        codec: Codec::Av1,
                        keyframe: true,
                        timestamp: 0,
                        data: packet.data,
                    };
                }
                Err(EncoderStatus::Encoded) => {}
                Err(status) => panic!("the encoder failed: {status:?}"),
            }
        }
    }

    #[test]
    fn a_frame_with_more_pixels_than_the_limit_is_refused() {
        let frame = keyframe(64, 48);
        let config = DecoderConfig::new(Codec::Av1);

        // One pixel short of the frame.
        let mut decoder =
            SoftwareAv1Decoder::with_pixel_limit(&config, 64 * 48 - 1).expect("the decoder starts");
        assert_eq!(
            decoder.decode(&frame).expect_err("over the limit"),
            unsupported("a frame larger than the supported size")
        );

        // Exactly the frame.
        let mut decoder =
            SoftwareAv1Decoder::with_pixel_limit(&config, 64 * 48).expect("the decoder starts");
        let picture = decoder
            .decode(&frame)
            .expect("within the limit")
            .expect("a picture");
        assert_eq!((picture.width, picture.height), (64, 48));
    }
}
