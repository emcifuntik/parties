//! The named bounds of the crate. Every queue, buffer and count that can
//! grow with what a peer, a file or a caller supplies is checked against
//! one of these.
//!
//! The bitstream comes from a peer, and a software decoder allocates what the
//! bitstream asks for.

use parties_proto::limits::MAX_VIDEO_FRAME_STREAM_LEN;

/// The longest side of a frame, in pixels: 8192 (8K DCI wide). No backend
/// is asked to encode or decode anything wider or taller.
pub const MAX_FRAME_DIMENSION: u32 = 8192;

/// The most pixels in one frame: 8192 x 4320 (8K DCI). The software
/// decoder refuses a bitstream that announces more, so that a hostile
/// stream of a few bytes cannot make it allocate gigabytes of pictures.
pub const MAX_FRAME_PIXELS: u32 = 8192 * 4320;

/// The longest encoded frame a decoder accepts, in bytes: 4 MiB. It is the
/// limit of one video frame stream on the wire
/// ([`parties_proto::limits::MAX_VIDEO_FRAME_STREAM_LEN`]), so nothing a
/// peer can send legally is refused.
pub const MAX_ENCODED_FRAME_BYTES: usize = MAX_VIDEO_FRAME_STREAM_LEN as usize;

/// How many decoded frames a decoder holds for the caller between calls.
///
/// A decoder returns at most one frame per call. The streams of Parties
/// carry one shown frame per access unit, so normally none is left over;
/// a stream that shows several frames per access unit fills this queue,
/// and when it is full the oldest frame is dropped (the newest picture is
/// the one a live view wants).
pub const MAX_PENDING_FRAMES: usize = 4;

/// How many picture buffers a decoder that hands out pictures in system
/// memory ([`Nv12Frame`](crate::frame::Nv12Frame)) has out at once: its own
/// pending pictures ([`MAX_PENDING_FRAMES`]), the one a pipeline is showing
/// and the one it is handing over, and one the window still holds. A
/// picture that would need one more is dropped and counted
/// ([`Nv12Pool::exhausted`](crate::frame::Nv12Pool::exhausted)); nothing is
/// allocated past the bound.
pub const NV12_POOL_BUFFERS: usize = MAX_PENDING_FRAMES + 3;

/// How many shared textures a decoder that leaves its pictures on the
/// graphics card has for one picture size ([`crate::card`]): the one it
/// writes, the one that waits to be shown, the one that is shown, and what
/// the frames in flight of the windows that draw it still read (two each,
/// for the main window; a stream in a window of its own shares most of
/// them). While all of them are out a picture is decoded and not handed
/// out. At 2160 lines they are 75 MB of graphics memory.
#[cfg(windows)]
pub const CARD_TEXTURES: usize = 6;

/// How many images a decoder of Android has whose pictures stay in the
/// hardware buffers it wrote them in
/// ([`HardwareBuffer`](crate::frame::HardwareBuffer)): the one that is
/// handed out now, the one that waits in the pipeline to be shown, the one
/// the window shows, and the two that frames of the window in flight still
/// read. While all of them are out a picture is decoded and not handed out.
/// The codec has the buffers it needs for itself beyond them.
pub const HARDWARE_BUFFER_IMAGES: usize = 5;

/// How many encoded access units of a hardware encoder that works on its
/// own wait for the caller at most
/// ([`OutputQueue`](crate::backends::media_foundation::OutputQueue)). One
/// frame in gives one access unit out, so the queue holds one or two in
/// steady state. Units that come late, several at once after a hitch of the
/// graphics card, wait in it until the caller takes them, all of them
/// ([`take_finished`](crate::encoder::VideoEncoder::take_finished)); of more
/// than this the oldest are dropped and the next frame is a keyframe.
pub const MAX_QUEUED_OUTPUTS: usize = 8;

/// How many `(backend, codec)` pairs a selection can hold: every backend
/// with every codec.
pub const MAX_CANDIDATES: usize = crate::codec::Backend::COUNT * crate::codec::Codec::ALL.len();
