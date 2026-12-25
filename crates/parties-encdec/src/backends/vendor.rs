//! What the vendor backends ([`nvidia`](super::nvidia) and
//! [`amf`](super::amf)) decide without their devices: which input texture is
//! used in place and which is copied, when a forced keyframe is still owed,
//! when a card is asked for late access units, how a vendor failure becomes
//! an error of this crate, and the state of a decoder between calls.
//!
//! Everything here is plain values and functions, compiled and tested on
//! every platform (`tests/vendor_backends.rs`).

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use crate::codec::{Backend, Codec};
use crate::error::{BackendFailure, CreateError, DecodeError, EncodeError};
use crate::frame::{I420Frame, PixelFormat, SurfaceKind, SurfaceLayout};
use crate::limits::MAX_PENDING_FRAMES;

/// How many distinct input textures an encoder keeps registered with the
/// vendor runtime and reads in place: a capture pool has two to four. A
/// texture seen after the table is full is copied into a texture the encoder
/// owns.
pub const MAX_REGISTERED_INPUTS: usize = 4;

/// What an encoder does with an input texture ([`InputRegistry::route`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum InputRoute {
    /// The texture is registered already, at this index: read it in place.
    Registered(usize),
    /// The texture is new and the table has room: register it, then read it
    /// in place.
    Register,
    /// The texture is new and the table is full: copy it into the encoder's
    /// own texture and read that.
    Copy,
}

/// The input textures an encoder has registered, at most
/// [`MAX_REGISTERED_INPUTS`], recognised by a key.
///
/// The key is the identity of the texture (the address of its COM object). The
/// registration `R` holds a reference to the texture, so the address cannot be
/// reused by another texture while the entry exists. Entries are never
/// evicted; a new encoder starts empty.
#[derive(Debug)]
pub struct InputRegistry<K, R> {
    entries: Vec<(K, R)>,
}

impl<K: PartialEq, R> Default for InputRegistry<K, R> {
    fn default() -> Self {
        Self::new()
    }
}

impl<K: PartialEq, R> InputRegistry<K, R> {
    /// An empty table.
    #[must_use]
    pub fn new() -> Self {
        Self {
            entries: Vec::with_capacity(MAX_REGISTERED_INPUTS),
        }
    }

    /// What to do with the texture of `key`.
    #[must_use]
    pub fn route(&self, key: &K) -> InputRoute {
        match self.entries.iter().position(|(known, _)| known == key) {
            Some(index) => InputRoute::Registered(index),
            None if self.entries.len() < MAX_REGISTERED_INPUTS => InputRoute::Register,
            None => InputRoute::Copy,
        }
    }

    /// Adds a registration and returns its index, or gives it back when the
    /// table is full or the key is there already.
    ///
    /// # Errors
    ///
    /// The registration itself, which the caller drops (unregistering it).
    pub fn insert(&mut self, key: K, registration: R) -> Result<usize, R> {
        if self.entries.len() >= MAX_REGISTERED_INPUTS
            || self.entries.iter().any(|(known, _)| *known == key)
        {
            return Err(registration);
        }
        self.entries.push((key, registration));
        Ok(self.entries.len() - 1)
    }

    /// The registration at `index`.
    #[must_use]
    pub fn get(&self, index: usize) -> Option<&R> {
        self.entries
            .get(index)
            .map(|(_, registration)| registration)
    }

    /// How many textures are registered.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether none is.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// A forced keyframe that has not been encoded yet.
///
/// A keyframe asked for with a frame that then fails (the encoder was full, a
/// call failed) is owed to the next frame: a viewer waiting for it would
/// otherwise wait for the safety interval.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct KeyframeLatch {
    owed: bool,
}

impl KeyframeLatch {
    /// Nothing owed.
    #[must_use]
    pub const fn new() -> Self {
        Self { owed: false }
    }

    /// Whether the frame about to be encoded is a keyframe: `force`, or one
    /// owed from before. The debt is paid by asking; [`missed`](Self::missed)
    /// puts it back when the frame does not go in.
    pub const fn take(&mut self, force: bool) -> bool {
        let keyframe = force || self.owed;
        self.owed = false;
        keyframe
    }

    /// The frame of the last [`take`](Self::take) did not go in; if it was
    /// to be a keyframe, the next one is.
    pub const fn missed(&mut self, keyframe: bool) {
        self.owed |= keyframe;
    }

    /// Owes a keyframe: something downstream lost an access unit.
    pub const fn request(&mut self) {
        self.owed = true;
    }

    /// Whether a keyframe is owed.
    #[must_use]
    pub const fn is_owed(&self) -> bool {
        self.owed
    }
}

/// How long an encoder with frames inside is asked for them whenever its
/// owner has nothing else to do, from the last frame that went in or came
/// out: the hitches of a graphics card are shorter.
pub const ASK_OFTEN_FOR: Duration = Duration::from_secs(1);

/// How often it is asked after that: a card that is held for longer costs
/// an idle share four questions a second.
pub const ASK_SELDOM_EVERY: Duration = Duration::from_millis(250);

/// When an encoder that has frames inside is to be asked for them without
/// a new one. Pure: the time is an argument.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AskPace {
    moved: Instant,
    asked: Instant,
}

impl AskPace {
    /// The pace of an encoder made at `now`.
    #[must_use]
    pub const fn new(now: Instant) -> Self {
        Self {
            moved: now,
            asked: now,
        }
    }

    /// A frame went in or came out at `now`.
    pub const fn moved(&mut self, now: Instant) {
        self.moved = now;
    }

    /// Whether to ask at `now`, which counts as asked then.
    pub fn is_due(&mut self, now: Instant) -> bool {
        let since = |then: Instant| now.saturating_duration_since(then);
        let due = since(self.moved) < ASK_OFTEN_FOR || since(self.asked) >= ASK_SELDOM_EVERY;
        if due {
            self.asked = now;
        }
        due
    }
}

/// Checks a Direct3D 11 input against what the vendor encoders read: a BGRA
/// texture exactly of the encoded size, without a crop. Neither NVENC nor AMF
/// scales.
///
/// # Errors
///
/// [`EncodeError::UnsupportedSurface`] for another pixel format,
/// [`EncodeError::FrameSize`] for another size or a crop.
pub const fn check_texture_input(
    backend: Backend,
    layout: &SurfaceLayout,
    width: u32,
    height: u32,
) -> Result<(), EncodeError> {
    if !matches!(layout.format, PixelFormat::Bgra8) {
        return Err(EncodeError::UnsupportedSurface {
            backend,
            kind: SurfaceKind::D3d11,
        });
    }
    if layout.surface_width != width
        || layout.surface_height != height
        || layout.crop_x != 0
        || layout.crop_y != 0
    {
        return Err(EncodeError::FrameSize {
            backend,
            expected_width: width,
            expected_height: height,
            width: layout.surface_width,
            height: layout.surface_height,
        });
    }
    Ok(())
}

/// Checks a system-memory input against the encoded size.
///
/// # Errors
///
/// [`EncodeError::FrameSize`] when the picture has another size.
pub const fn check_memory_input(
    backend: Backend,
    picture: &I420Frame,
    width: u32,
    height: u32,
) -> Result<(), EncodeError> {
    if picture.width() != width || picture.height() != height {
        return Err(EncodeError::FrameSize {
            backend,
            expected_width: width,
            expected_height: height,
            width: picture.width(),
            height: picture.height(),
        });
    }
    Ok(())
}

/// What a vendor call's failure means, independent of the SDK it came
/// from. Each vendor module classifies its SDK's errors into this; the
/// conversions into the errors of the crate are here, once.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Failure {
    /// The device is gone (a driver reset, a removed GPU, a timeout).
    DeviceLost,
    /// The vendor runtime is not usable on this machine.
    Unavailable(&'static str),
    /// The hardware has no encoder or decoder for the codec.
    UnsupportedCodec,
    /// The stream is valid but of a kind the backend does not output.
    UnsupportedFormat(&'static str),
    /// The session (encoder or decoder object) cannot continue, but the
    /// device can: the backend opens a new session on the same device.
    SessionLost {
        /// The SDK function that failed.
        operation: &'static str,
        /// What it returned.
        code: i64,
    },
    /// One call failed; the session can go on.
    Failed {
        /// The SDK function that failed.
        operation: &'static str,
        /// What it returned.
        code: i64,
    },
}

impl Failure {
    /// The failure as a [`BackendFailure`]: its operation and code when it
    /// has them, its reason and `-1` otherwise.
    #[must_use]
    pub const fn failure(self, backend: Backend) -> BackendFailure {
        match self {
            Self::SessionLost { operation, code } | Self::Failed { operation, code } => {
                BackendFailure {
                    backend,
                    operation,
                    code,
                }
            }
            Self::DeviceLost => BackendFailure {
                backend,
                operation: "device lost",
                code: -1,
            },
            Self::Unavailable(reason) | Self::UnsupportedFormat(reason) => BackendFailure {
                backend,
                operation: reason,
                code: -1,
            },
            Self::UnsupportedCodec => BackendFailure {
                backend,
                operation: "unsupported codec",
                code: -1,
            },
        }
    }

    /// The error of a failed `create`.
    #[must_use]
    pub const fn create_error(self, backend: Backend, codec: Codec) -> CreateError {
        match self {
            Self::DeviceLost => CreateError::DeviceLost { backend },
            Self::Unavailable(reason) | Self::UnsupportedFormat(reason) => {
                CreateError::Unavailable { backend, reason }
            }
            Self::UnsupportedCodec => CreateError::UnsupportedCodec { backend, codec },
            Self::SessionLost { .. } | Self::Failed { .. } => {
                CreateError::Backend(self.failure(backend))
            }
        }
    }

    /// The error of a failed `encode`. A lost session is reported as a lost
    /// device: the encoder is unusable and the pipeline makes a new one,
    /// which is what [`EncodeError::DeviceLost`] asks for.
    #[must_use]
    pub const fn encode_error(self, backend: Backend) -> EncodeError {
        match self {
            Self::DeviceLost | Self::SessionLost { .. } => EncodeError::DeviceLost { backend },
            _ => EncodeError::Backend(self.failure(backend)),
        }
    }
}

/// Where a vendor decoder stands between two calls.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SessionState {
    /// Decoding.
    Ready,
    /// The last call lost the decoder object but not the device: a new one
    /// is opened before the next access unit.
    Reopen,
    /// The device is lost: every call fails with
    /// [`DecodeError::DeviceLost`] until the pipeline drops the decoder.
    Lost,
}

/// The state machine of a vendor decoder: the pictures a call produced,
/// returned one per call ([`VideoDecoder::decode`](crate::decoder::VideoDecoder::decode)
/// returns at most one), and what a failure leaves behind.
///
/// A backend drives it in three steps per access unit:
///
/// 1. [`begin`](Self::begin) says whether to go on, and whether to open a
///    new decoder object first;
/// 2. the vendor's callbacks hand pictures to [`picture`](Self::picture);
/// 3. [`finish`](Self::finish) takes the result of the vendor call and
///    returns what `decode` returns.
///
/// After a failure the pictures still queued are dropped: they are older
/// than the access unit that broke the stream, and the pipeline asks for a
/// keyframe anyway. At most [`MAX_PENDING_FRAMES`] pictures wait; when a
/// call produces more, the oldest is dropped (counted in
/// [`dropped`](Self::dropped)).
#[derive(Debug)]
pub struct DecodeSession<T> {
    backend: Backend,
    state: SessionState,
    pending: VecDeque<T>,
    dropped: u64,
}

impl<T> DecodeSession<T> {
    /// A session that is ready.
    #[must_use]
    pub fn new(backend: Backend) -> Self {
        Self {
            backend,
            state: SessionState::Ready,
            pending: VecDeque::with_capacity(MAX_PENDING_FRAMES),
            dropped: 0,
        }
    }

    /// The state.
    #[must_use]
    pub const fn state(&self) -> SessionState {
        self.state
    }

    /// Before an access unit: `Ok(true)` when a new decoder object must be
    /// opened first ([`reopened`](Self::reopened) once it is).
    ///
    /// # Errors
    ///
    /// [`DecodeError::DeviceLost`] once the device is lost.
    pub const fn begin(&self) -> Result<bool, DecodeError> {
        match self.state {
            SessionState::Ready => Ok(false),
            SessionState::Reopen => Ok(true),
            SessionState::Lost => Err(DecodeError::DeviceLost {
                backend: self.backend,
            }),
        }
    }

    /// A new decoder object is open.
    pub fn reopened(&mut self) {
        if self.state == SessionState::Reopen {
            self.state = SessionState::Ready;
        }
    }

    /// A picture came out of the vendor decoder.
    pub fn picture(&mut self, picture: T) {
        if self.pending.len() >= MAX_PENDING_FRAMES {
            self.pending.pop_front();
            self.dropped = self.dropped.saturating_add(1);
        }
        self.pending.push_back(picture);
    }

    /// The vendor call ended with `result`: what `decode` returns.
    ///
    /// # Errors
    ///
    /// The error of the failure; see [`DecodeError::recovery`] for what the
    /// pipeline does next.
    pub fn finish(&mut self, result: Result<(), Failure>) -> Result<Option<T>, DecodeError> {
        let Err(failure) = result else {
            return Ok(self.pending.pop_front());
        };
        self.pending.clear();
        Err(match failure {
            Failure::DeviceLost => {
                self.state = SessionState::Lost;
                DecodeError::DeviceLost {
                    backend: self.backend,
                }
            }
            Failure::SessionLost { .. } => {
                self.state = SessionState::Reopen;
                DecodeError::Corrupt(failure.failure(self.backend))
            }
            Failure::UnsupportedFormat(reason) => DecodeError::UnsupportedFormat {
                backend: self.backend,
                reason,
            },
            Failure::Failed { .. } | Failure::Unavailable(_) | Failure::UnsupportedCodec => {
                DecodeError::Corrupt(failure.failure(self.backend))
            }
        })
    }

    /// The oldest picture that is waiting, for `flush`.
    pub fn take_pending(&mut self) -> Option<T> {
        self.pending.pop_front()
    }

    /// How many pictures are waiting.
    #[must_use]
    pub fn pending(&self) -> usize {
        self.pending.len()
    }

    /// How many pictures were dropped because too many were waiting.
    #[must_use]
    pub const fn dropped(&self) -> u64 {
        self.dropped
    }
}

/// Copies an NV12 picture whose rows are reached through two functions
/// into an [`I420Frame`]: `luma(row)` gives at least `width` bytes of a
/// luma row, `chroma(row)` at least `2 * ceil(width / 2)` bytes of
/// interleaved U and V. The vendor decoders' system-memory paths read
/// their pictures this way (a CUDA pinned buffer, an AMF host surface);
/// it is their one copy into the crate's frame.
///
/// `None` when the size is outside the bounds of the crate or a row is
/// missing or short.
pub fn nv12_rows_to_i420<'a>(
    width: u32,
    height: u32,
    luma: impl Fn(u32) -> Option<&'a [u8]>,
    chroma: impl Fn(u32) -> Option<&'a [u8]>,
) -> Option<I420Frame> {
    let (w, h) = (width as usize, height as usize);
    let (cw, ch) = (width.div_ceil(2) as usize, height.div_ceil(2));
    let mut y = Vec::with_capacity(w.checked_mul(h)?);
    for row in 0..height {
        y.extend_from_slice(luma(row)?.get(..w)?);
    }
    let chroma_len = cw.checked_mul(ch as usize)?;
    let mut u = Vec::with_capacity(chroma_len);
    let mut v = Vec::with_capacity(chroma_len);
    for row in 0..ch {
        let pairs = chroma(row)?.get(..cw * 2)?;
        for pair in pairs.chunks_exact(2) {
            u.push(pair[0]);
            v.push(pair[1]);
        }
    }
    I420Frame::from_planes(width, height, &y, w, &u, &v, cw).ok()
}

/// Whether a vendor encoder must be made anew after a bitrate change whose
/// VBV size the runtime refused: the rule of the Media Foundation encoder
/// ([`needs_reinit_after_rate_update`](super::media_foundation::needs_reinit_after_rate_update)),
/// applied to NVENC when the driver refuses the reconfiguration.
#[must_use]
pub const fn needs_reinit_after_refusal(applied: bool, bitrate: u32, sized_for: u32) -> bool {
    super::media_foundation::needs_reinit_after_rate_update(applied, bitrate, sized_for)
}

/// Who picks the profile and the level of an encoded stream.
///
/// Neither vendor encoder is given one: the NVENC preset and the AMF
/// low-latency usage leave both to the driver, which derives the level from
/// the size, the frame rate and the bitrate. The value is here so that a test
/// states it. Which profile a given driver picks has not been measured.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ProfileLevel {
    /// The driver chooses from the size, frame rate and bitrate.
    DriverChooses,
}
