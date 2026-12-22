//! Windows Media Foundation: encoding and decoding through the transforms
//! (MFTs) the OS and the GPU drivers install. Port of
//! `encdec/src/mft/mft_{encoder,decoder}.{h,cpp}`.
//!
//! This module holds what needs no device: the policies, the bookkeeping
//! of the asynchronous event model, and the arithmetic of the decoder's
//! output layout, as plain values and functions tested on every platform
//! (`tests/media_foundation.rs`). The transforms themselves are in the
//! Windows-only submodules `encoder` and `decoder`, which are thin: they
//! call Media Foundation and ask this module what to do.
//!
//! # The encoder (`MftEncoder`)
//!
//! - **Enumeration**: hardware encoders only (`MFT_ENUM_FLAG_HARDWARE |
//!   MFT_ENUM_FLAG_SORTANDFILTER`), the first one for the codec, as in C++.
//!   One candidate of the selection is one codec, so the C++ loop over the
//!   codecs is the registry's walk ([`crate::registry`]).
//! - **The DXGI device manager** shares the caller's Direct3D 11 device
//!   ([`EncoderConfig::device`](crate::config::EncoderConfig::device)) with
//!   the encoder and with the video processor that converts BGRA to NV12
//!   and scales from the capture size to the encoded size (the reason
//!   [`EncoderConfig::input_width`](crate::config::EncoderConfig::input_width)
//!   exists). Frames stay on the GPU.
//! - **Rate control and latency before the media types**, because encoders
//!   read them while negotiating the output type: low-latency mode,
//!   constant bitrate, the mean bitrate, the VBV in bytes ([`vbv_bytes`]),
//!   the keyframe safety interval, no B-pictures, quality-versus-speed 25,
//!   display content.
//! - **The asynchronous event model**: a thread waits for the transform's
//!   events. `METransformNeedInput` only records a request; a frame is fed
//!   when a request and a queued frame are both there, by whichever thread
//!   completes the pair ([`AsyncFeed`]). Exactly one `ProcessOutput` per
//!   `METransformHaveOutput`. At most [`MAX_QUEUED_INPUTS`] frames wait for
//!   the encoder; when it falls behind, the oldest is dropped.
//! - **Outputs** go into a queue of at most [`MAX_QUEUED_OUTPUTS`] access
//!   units ([`OutputQueue`]); `encode` waits up to one frame interval for
//!   the access unit of its frame ([`output_wait`]) and returns the oldest
//!   one ready. Filler NAL units are removed
//!   ([`strip_filler_nal_units`](crate::bitstream::annexb::strip_filler_nal_units)).
//! - **Forced keyframes** set `CODECAPI_AVEncVideoForceKeyFrame` just
//!   before the frame is submitted, on the thread that submits it.
//! - **Shutdown** does not depend on the driver finishing a drain: the
//!   loop gets [`ENCODER_LOOP_EXIT_TIMEOUT`] to see the drain complete,
//!   then the transform is shut down, which ends the loop's wait.
//!
//! # The decoder (`MftDecoder`)
//!
//! A synchronous transform (`MFT_ENUM_FLAG_SYNCMFT`) for H.264 or H.265 in
//! low-latency mode. Without a Direct3D device its NV12 output is in
//! system memory and is copied out as [`Surface::Nv12`](crate::frame::Surface::Nv12)
//! into a buffer of the decoder's [`Nv12Pool`](crate::frame::Nv12Pool)
//! ([`Nv12Frame::copy_surface`](crate::frame::Nv12Frame::copy_surface);
//! the coded rows below the picture are left out), the layout read by
//! [`nv12_output_layout`]. A picture is dropped when every buffer of the
//! pool is out. A refused access unit is
//! [`DecodeError::Corrupt`](crate::error::DecodeError::Corrupt).
//!
//! Driven so (`MftDecoder::new`, what the registry makes), the system's
//! transforms decode on the processor: no decode engine of any adapter ran
//! in `tests/decoder_memory.rs`. `MftDecoder::with_d3d11` gives the
//! transform a DXGI device manager on a caller's Direct3D 11 device: it
//! then decodes on that device's adapter (DXVA), takes AV1 as well, and
//! each picture is copied into a staging texture and read back (one copy
//! on the GPU, one to memory). Media Foundation's own read-back
//! (`ConvertToContiguousBuffer` of a texture) cost about 8 ms per 1080p
//! picture there, the staging copy 1.3 ms.
//!
//! The registry makes the decoder that way when the configuration names the
//! card that draws ([`DecoderConfig::card`](crate::config::DecoderConfig::card))
//! and the transform decodes on it. A picture then stays on the card: it is
//! copied once, on the GPU, from the transform's texture into a shared one
//! (`Surface::Card`). Without a card, and when the textures cannot be made,
//! the pictures go through memory as above.
//!
//! # What differs from the C++, on purpose
//!
//! - **The encoder can be asked to be made anew.** When the transform
//!   refuses a new VBV size while streaming and the bitrate has moved more
//!   than half again away from the one the VBV was sized for, the encoder
//!   reports [`VideoEncoder::needs_reinit`](crate::encoder::VideoEncoder::needs_reinit)
//!   ([`needs_reinit_after_rate_update`]), the rule the C++ applies to
//!   AMF's H.265 encoder. The C++ Media Foundation encoder logs the
//!   refusal and carries on with a VBV that no longer matches the policy.
//! - **System memory input.** Besides Direct3D 11 textures, the encoder
//!   takes [`Surface::I420`](crate::frame::Surface::I420) frames of the
//!   encoded size, converted to NV12 on the CPU and handed to the encoder
//!   without the video processor.
//! - **The decoder crops to the display aperture** when the transform
//!   reports one ([`visible_size`]): the C++ shows the coded size (1088
//!   rows for a 1080p H.264 stream).
//! - **Results instead of callbacks**: the outputs are queued and returned
//!   by `encode` (see above), where the C++ fires `on_encoded` on the event
//!   thread.

#[cfg(windows)]
mod com;
#[cfg(windows)]
mod decoder;
#[cfg(windows)]
mod encoder;

use std::collections::VecDeque;
use std::time::Duration;

#[cfg(windows)]
pub use decoder::{MediaFoundationDecoderFactory, MftDecoder};
#[cfg(windows)]
pub use encoder::{MediaFoundationEncoderFactory, MftEncoder};

use crate::backends::amf::{hevc_vbv_outside_reinit_ratio, query_timeout_ms_for_fps};
use crate::codec::CodecSet;
use crate::frame::EncodedFrame;
use crate::rate_control::StreamRateControl;

/// The VBV size for `CODECAPI_AVEncCommonBufferSize`, which Microsoft
/// documents in bytes, unlike the bit-based [`StreamRateControl`]
/// (`vbv_bytes`).
///
/// Hardware transforms are expected to follow the documentation; this
/// could not be cross-checked against every vendor's transform.
#[must_use]
pub const fn vbv_bytes(rate_control: &StreamRateControl) -> u32 {
    rate_control.vbv_buffer_size / 8
}

/// How many converted frames wait for an asynchronous encoder at most
/// ("Keep at most two frames waiting for the encoder").
pub const MAX_QUEUED_INPUTS: usize = 2;

/// How many encoded access units wait for the caller at most. One frame in
/// gives one access unit out, so the queue holds one or two in steady
/// state; it only fills when the caller stops calling `encode`.
pub const MAX_QUEUED_OUTPUTS: usize = 8;

/// How many `METransformNeedInput` requests are counted at most. A
/// transform asks for a handful at a time; the bound keeps a transform
/// that floods requests from growing a counter without limit.
pub const MAX_PENDING_INPUT_REQUESTS: u32 = 64;

/// How long dropping the encoder waits for its event loop to finish the
/// drain before it shuts the transform down (`ENCODER_LOOP_EXIT_TIMEOUT`).
pub const ENCODER_LOOP_EXIT_TIMEOUT: Duration = Duration::from_millis(500);

/// The duration of one frame in units of 100 ns (`10'000'000 / fps`). A
/// frame rate of 0 is taken as 30.
#[must_use]
pub const fn frame_duration_100ns(fps: u32) -> i64 {
    let fps = if fps == 0 { 30 } else { fps };
    10_000_000 / fps as i64
}

/// How long `encode` waits for the access unit of the frame it submitted:
/// one frame interval, at least 8 ms (the rule of the AMF encoder's query,
/// [`query_timeout_ms_for_fps`]). New: the C++ fires a callback whenever
/// the output comes.
#[must_use]
pub const fn output_wait(fps: u32) -> Duration {
    Duration::from_millis(query_timeout_ms_for_fps(fps) as u64)
}

/// `MFSetAttributeSize` and `MFSetAttributeRatio`: two 32-bit values packed
/// into the 64-bit attribute, the first in the high half.
#[must_use]
pub const fn pack_pair(high: u32, low: u32) -> u64 {
    ((high as u64) << 32) | low as u64
}

/// `MFGetAttributeSize`: the inverse of [`pack_pair`].
#[must_use]
pub const fn unpack_pair(value: u64) -> (u32, u32) {
    ((value >> 32) as u32, value as u32)
}

/// Whether the encoder must be made anew after a bitrate change: the
/// transform refused the new VBV size (`vbv_applied` is false) and
/// `bitrate` is more than half again away, up or down, from the bitrate
/// the VBV was last sized for. See the [module documentation](self).
#[must_use]
pub const fn needs_reinit_after_rate_update(
    vbv_applied: bool,
    bitrate: u32,
    sized_for: u32,
) -> bool {
    !vbv_applied && hevc_vbv_outside_reinit_ratio(bitrate, sized_for)
}

/// The row pitch of the NV12 picture a decoder transform wrote into a
/// buffer of `buffer_len` bytes, and the offset of its chroma plane: the
/// inference of `MftDecoder::collect_output`.
///
/// The pitch is the type's default stride when it reports one, else the
/// width; when the buffer is larger than a tightly packed picture and the
/// pitch is still the width, the pitch is derived from the buffer length
/// (`len * 2 / (height * 3)`). The chroma plane starts after `height`
/// rows. `None` when the size is 0 or the arithmetic would overflow.
#[must_use]
pub fn nv12_output_layout(
    default_stride: Option<u32>,
    width: u32,
    height: u32,
    buffer_len: usize,
) -> Option<(usize, usize)> {
    if width == 0 || height == 0 {
        return None;
    }
    let (w, h) = (width as usize, height as usize);
    let mut stride = match default_stride {
        Some(stride) if stride != 0 => stride as usize,
        _ => w,
    };
    let tight = w.checked_mul(h)?.checked_mul(3)? / 2;
    if buffer_len > tight && stride == w {
        stride = buffer_len.checked_mul(2)? / h.checked_mul(3)?;
    }
    if stride < w {
        return None;
    }
    Some((stride, stride.checked_mul(h)?))
}

/// The visible size of a decoded picture: the display aperture of the
/// output type when it reports one that fits in the coded size, else the
/// coded size. The aperture's offset is not used: the decoders of Media
/// Foundation report it as 0, and a picture is copied from its top-left
/// corner.
#[must_use]
pub const fn visible_size(coded: (u32, u32), aperture: Option<(u32, u32)>) -> (u32, u32) {
    match aperture {
        Some((width, height))
            if width != 0 && height != 0 && width <= coded.0 && height <= coded.1 =>
        {
            (width, height)
        }
        _ => coded,
    }
}

/// What the Media Foundation encoder factory reports for a machine with
/// these display adapters: every codec when one of them is hardware (the
/// transforms are hardware ones only, as in C++), nothing otherwise. Which
/// codec the adapter's encoder really takes is found by `create`.
#[must_use]
pub fn encoder_codecs(adapters: &[crate::probe::Adapter]) -> Option<CodecSet> {
    crate::probe::has_hardware(adapters).then_some(CodecSet::ALL)
}

/// The size of an `MFVideoArea` read from a media type's
/// `MF_MT_MINIMUM_DISPLAY_APERTURE` blob: two `MFOffset`s (4 bytes each)
/// then a `SIZE` of two little-endian `i32`. `None` for a short blob or a
/// size that is not positive.
#[must_use]
pub fn aperture_from_blob(blob: &[u8]) -> Option<(u32, u32)> {
    let size = blob.get(8..16)?;
    let cx = i32::from_le_bytes(size.get(..4)?.try_into().ok()?);
    let cy = i32::from_le_bytes(size.get(4..)?.try_into().ok()?);
    Some((u32::try_from(cx).ok()?, u32::try_from(cy).ok()?)).filter(|&(w, h)| w != 0 && h != 0)
}

/// The input side of an asynchronous encoder: the frames waiting to be
/// fed and the requests (`METransformNeedInput`) waiting for a frame.
/// `T` is the sample type; this is plain bookkeeping, tested with numbers.
///
/// Both the event loop and `encode` touch it under one lock. Whoever makes
/// a request and a frame meet takes the frame out with
/// [`take_next`](Self::take_next) and feeds it after releasing the lock, so that
/// neither thread blocks on the other's call into the transform. Only one
/// thread feeds at a time ([`begin_feeding`](Self::begin_feeding)); one that
/// finds the other feeding leaves its request or frame to it, and the
/// feeder takes everything that meets before it stops.
#[derive(Debug)]
pub struct AsyncFeed<T> {
    queue: VecDeque<T>,
    requests: u32,
    feeding: bool,
}

impl<T> Default for AsyncFeed<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> AsyncFeed<T> {
    /// Nothing queued, nothing requested.
    #[must_use]
    pub fn new() -> Self {
        Self {
            queue: VecDeque::with_capacity(MAX_QUEUED_INPUTS),
            requests: 0,
            feeding: false,
        }
    }

    /// The transform asked for one more frame.
    pub fn request(&mut self) {
        self.requests = (self.requests + 1).min(MAX_PENDING_INPUT_REQUESTS);
    }

    /// A frame is ready to be fed. When [`MAX_QUEUED_INPUTS`] frames wait
    /// already, the oldest is dropped and returned: it is the one not worth
    /// sending.
    pub fn push(&mut self, frame: T) -> Option<T> {
        let dropped = if self.queue.len() >= MAX_QUEUED_INPUTS {
            self.queue.pop_front()
        } else {
            None
        };
        self.queue.push_back(frame);
        dropped
    }

    /// Takes the feeder's role. `false` when another thread feeds: it will
    /// take what this thread added.
    pub fn begin_feeding(&mut self) -> bool {
        if self.feeding {
            false
        } else {
            self.feeding = true;
            true
        }
    }

    /// The next frame to feed, when a request and a frame meet; it uses up
    /// the request.
    pub fn take_next(&mut self) -> Option<T> {
        if self.requests == 0 {
            return None;
        }
        let frame = self.queue.pop_front()?;
        self.requests -= 1;
        Some(frame)
    }

    /// Gives up the feeder's role. Call it under the same lock as the
    /// [`take_next`](Self::take_next) that returned `None`.
    pub fn end_feeding(&mut self) {
        self.feeding = false;
    }

    /// How many frames wait.
    #[must_use]
    pub fn queued(&self) -> usize {
        self.queue.len()
    }

    /// How many requests wait.
    #[must_use]
    pub const fn requests(&self) -> u32 {
        self.requests
    }

    /// Drops every waiting frame.
    pub fn clear(&mut self) {
        self.queue.clear();
    }
}

/// The access units an encoder made that the caller has not taken yet,
/// oldest first, at most [`MAX_QUEUED_OUTPUTS`].
///
/// An access unit cannot be dropped without breaking the stream after it,
/// so a full queue drops the oldest and remembers that the next frame must
/// be a keyframe ([`take_keyframe_needed`](Self::take_keyframe_needed)).
#[derive(Debug, Default)]
pub struct OutputQueue {
    frames: VecDeque<EncodedFrame>,
    keyframe_needed: bool,
    dropped: u64,
}

impl OutputQueue {
    /// An empty queue.
    #[must_use]
    pub fn new() -> Self {
        Self {
            frames: VecDeque::with_capacity(MAX_QUEUED_OUTPUTS),
            keyframe_needed: false,
            dropped: 0,
        }
    }

    /// Adds an access unit.
    pub fn push(&mut self, frame: EncodedFrame) {
        if self.frames.len() >= MAX_QUEUED_OUTPUTS {
            self.frames.pop_front();
            self.dropped = self.dropped.saturating_add(1);
            self.keyframe_needed = true;
        }
        self.frames.push_back(frame);
    }

    /// The oldest access unit.
    pub fn pop(&mut self) -> Option<EncodedFrame> {
        self.frames.pop_front()
    }

    /// Whether an access unit was dropped since the last call, so that the
    /// next frame must be a keyframe.
    pub fn take_keyframe_needed(&mut self) -> bool {
        core::mem::take(&mut self.keyframe_needed)
    }

    /// How many access units are waiting.
    #[must_use]
    pub fn len(&self) -> usize {
        self.frames.len()
    }

    /// Whether none is waiting.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.frames.is_empty()
    }

    /// How many access units were dropped in all.
    #[must_use]
    pub const fn dropped(&self) -> u64 {
        self.dropped
    }
}
