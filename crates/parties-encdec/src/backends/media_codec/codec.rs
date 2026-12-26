//! One codec of the system that runs: its pictures are in buffers that are
//! read, or are rendered into a surface.
//!
//! The codec tells by itself, on a thread of its own, when a buffer is ready
//! and when it failed, and the decoder waits for that. The other way, asking
//! it, has two traps in the crate `ndk` 0.9: a codec the system took away
//! answers with a number that is read as that of a buffer (1101, in
//! `NdkMediaCodec.cpp` of Android 16), and reading a buffer that is not
//! there panics. Told, every number comes as what it is.

use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use ndk::media::media_codec::{AsyncNotifyCallback, BufferInfo, MediaCodec, MediaCodecDirection};
use ndk::media::media_format::MediaFormat;
use ndk::media_error::MediaError;
use ndk::native_window::NativeWindow;

use super::picture_layout::{Crop, OutputFormat};
use super::{HardwareDecoder, color_format_to_ask_for, largest_unit, mime_type};
use crate::codec::Backend;
use crate::error::{BackendFailure, CreateError, DecodeError};

const BACKEND: Backend = Backend::MediaCodec;

/// How many buffers of one direction may be ready at once. Phones have up to
/// a few dozen (assumed); a codec that names more is broken.
const MAX_READY_BUFFERS: usize = 64;

/// `KEY_PRIORITY`: the picture is wanted now, not at the best efficiency.
const REAL_TIME: i32 = 0;

/// The codec did what it must not, which has no status of the system's.
const MISBEHAVED: i32 = -1;

/// A call or the codec itself failed.
#[derive(Clone, Copy, Debug)]
pub(super) struct Failure {
    operation: &'static str,
    status: i32,
}

impl Failure {
    pub(super) const fn misbehaved(operation: &'static str) -> Self {
        Self {
            operation,
            status: MISBEHAVED,
        }
    }

    pub(super) fn of(operation: &'static str) -> impl FnOnce(MediaError) -> Self {
        move |error| Self {
            operation,
            status: error.into(),
        }
    }

    fn backend(self) -> BackendFailure {
        BackendFailure {
            backend: BACKEND,
            operation: self.operation,
            code: self.status.into(),
        }
    }

    /// A failure on the way to the image. A codec the system took back shows here too, and ends in memory as well.
    pub(super) fn of_images(self) -> DecodeError {
        DecodeError::NotOnTheCard(self.backend())
    }
}

impl From<Failure> for CreateError {
    fn from(failure: Failure) -> Self {
        Self::Backend(failure.backend())
    }
}

impl From<Failure> for DecodeError {
    fn from(failure: Failure) -> Self {
        // The system gave the hardware to somebody else.
        if failure.status == i32::from(MediaError::CodecErrorReclaimed) {
            Self::DeviceLost { backend: BACKEND }
        } else {
            Self::Corrupt(failure.backend())
        }
    }
}

/// What comes out of a codec.
#[derive(Clone, Copy, Debug)]
pub(super) enum Output {
    /// The buffers after it are in this format.
    Format(OutputFormat),
    /// A buffer is ready, and is the decoder's until it is given back.
    Buffer(OutputBuffer),
}

/// A buffer with a picture, or an empty one.
#[derive(Clone, Copy, Debug)]
pub(super) struct OutputBuffer {
    index: usize,
    size: usize,
    /// The time its access unit was given.
    pub(super) time_us: i64,
}

impl OutputBuffer {
    fn of(index: usize, info: &BufferInfo) -> Self {
        Self {
            index,
            size: usize::try_from(info.size()).unwrap_or(0),
            time_us: info.presentation_time_us(),
        }
    }

    pub(super) const fn is_empty(&self) -> bool {
        self.size == 0
    }
}

/// What the codec told and nobody took yet.
#[derive(Debug, Default)]
struct Told {
    /// The free input buffers, at most [`MAX_READY_BUFFERS`].
    inputs: VecDeque<usize>,
    /// In the order it came, at most [`MAX_READY_BUFFERS`].
    outputs: VecDeque<Output>,
    /// The first failure. Nothing works after it.
    failure: Option<Failure>,
}

impl Told {
    fn fail(&mut self, failure: Failure) {
        self.failure.get_or_insert(failure);
    }

    fn output(&mut self, output: Output) {
        if self.outputs.len() < MAX_READY_BUFFERS {
            self.outputs.push_back(output);
        } else {
            self.fail(Failure::misbehaved("more output buffers than a codec has"));
        }
    }

    fn input(&mut self, index: usize) {
        if self.inputs.len() < MAX_READY_BUFFERS {
            self.inputs.push_back(index);
        } else {
            self.fail(Failure::misbehaved("more input buffers than a codec has"));
        }
    }
}

/// Where the thread of the codec leaves what it tells.
#[derive(Debug, Default)]
struct Mailbox {
    told: Mutex<Told>,
    changed: Condvar,
}

impl Mailbox {
    fn told(&self) -> MutexGuard<'_, Told> {
        self.told.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn tell(&self, what: impl FnOnce(&mut Told)) {
        what(&mut self.told());
        self.changed.notify_all();
    }

    /// The callbacks of a codec that end here. They run on its thread and do
    /// nothing but write down.
    fn callbacks(self: &Arc<Self>) -> AsyncNotifyCallback {
        let (input, output, format, error) = (
            Arc::clone(self),
            Arc::clone(self),
            Arc::clone(self),
            Arc::clone(self),
        );
        AsyncNotifyCallback {
            on_input_available: Some(Box::new(move |index| {
                input.tell(|told| told.input(index));
            })),
            on_output_available: Some(Box::new(move |index, info| {
                let buffer = OutputBuffer::of(index, info);
                output.tell(|told| told.output(Output::Buffer(buffer)));
            })),
            on_format_changed: Some(Box::new(move |changed| {
                let changed = output_format(changed);
                format.tell(|told| told.output(Output::Format(changed)));
            })),
            on_error: Some(Box::new(move |status, _, _| {
                let failure = Failure::of("the codec")(status);
                error.tell(|told| told.fail(failure));
            })),
        }
    }
}

/// What `format` says about the pictures.
fn output_format(format: &MediaFormat) -> OutputFormat {
    let crop = format
        .rect("crop")
        .map(|(left, top, right, bottom)| Crop {
            left,
            top,
            right,
            bottom,
        })
        .or_else(|| {
            Some(Crop {
                left: format.i32("crop-left")?,
                top: format.i32("crop-top")?,
                right: format.i32("crop-right")?,
                bottom: format.i32("crop-bottom")?,
            })
        });
    OutputFormat {
        color_format: format.i32("color-format"),
        width: format.i32("width"),
        height: format.i32("height"),
        stride: format.i32("stride"),
        slice_height: format.i32("slice-height"),
        crop,
    }
}

/// What `decoder` is asked for. The stream itself describes what it is: the
/// keyframes carry their parameter sets. A layout is named only for pictures
/// that are read: that of a surface is the codec's own.
fn input_format(
    decoder: &HardwareDecoder,
    (width, height): (u32, u32),
    is_read: bool,
) -> MediaFormat {
    let side = |length: u32| i32::try_from(length).unwrap_or(i32::MAX);
    let mut format = MediaFormat::new();
    format.set_str("mime", mime_type(decoder.codec));
    format.set_i32("width", side(width));
    format.set_i32("height", side(height));
    format.set_i32("max-input-size", largest_unit(width, height));
    if is_read {
        let color_format = color_format_to_ask_for(&decoder.color_formats);
        format.set_i32("color-format", color_format);
    }
    format.set_i32("priority", REAL_TIME);
    if decoder.low_latency {
        format.set_i32("low-latency", 1);
    }
    format
}

/// A codec that was started. Dropping it stops it, frees what it holds and
/// waits for its thread.
#[derive(Debug)]
pub(super) struct RunningCodec {
    codec: MediaCodec,
    mailbox: Arc<Mailbox>,
}

// SAFETY: a codec of the system belongs to no thread: a call is a message to
// the thread the codec has for itself. The callbacks are `Send`, and only one
// thread at a time has this value, which is not `Sync`.
#[allow(unsafe_code)]
unsafe impl Send for RunningCodec {}

impl RunningCodec {
    /// Makes the codec of `decoder` for pictures of about `size` and starts
    /// it. With a `surface` its pictures are rendered ([`Self::render`]),
    /// without one they are read ([`Self::read`]).
    pub(super) fn start(
        decoder: &HardwareDecoder,
        size: (u32, u32),
        surface: Option<&NativeWindow>,
    ) -> Result<Self, CreateError> {
        let mut codec =
            MediaCodec::from_codec_name(&decoder.name).ok_or(CreateError::Unavailable {
                backend: BACKEND,
                reason: "the system did not make the decoder it lists",
            })?;
        let mailbox = Arc::<Mailbox>::default();
        codec
            .set_async_notify_callback(Some(mailbox.callbacks()))
            .map_err(Failure::of("AMediaCodec_setAsyncNotifyCallback"))?;
        let format = input_format(decoder, size, surface.is_none());
        codec
            .configure(&format, surface, MediaCodecDirection::Decoder)
            .map_err(Failure::of("AMediaCodec_configure"))?;
        codec.start().map_err(Failure::of("AMediaCodec_start"))?;
        Ok(Self { codec, mailbox })
    }

    /// The next thing that came out, without a wait.
    pub(super) fn output(&self) -> Result<Option<Output>, Failure> {
        let mut told = self.mailbox.told();
        match told.failure {
            Some(failure) => Err(failure),
            None => Ok(told.outputs.pop_front()),
        }
    }

    /// A free input buffer, without a wait.
    pub(super) fn input(&self) -> Option<usize> {
        self.mailbox.told().inputs.pop_front()
    }

    /// Waits until something came out, the codec failed, or, `for_input`, an
    /// input buffer is free. `false` when nothing of it happened by
    /// `deadline`.
    pub(super) fn wait(&self, deadline: Instant, for_input: bool) -> bool {
        let left = deadline.saturating_duration_since(Instant::now());
        let nothing_new = |told: &mut Told| {
            let input = for_input && !told.inputs.is_empty();
            told.failure.is_none() && told.outputs.is_empty() && !input
        };
        let (_told, waited) = self
            .mailbox
            .changed
            .wait_timeout_while(self.mailbox.told(), left, nothing_new)
            .unwrap_or_else(PoisonError::into_inner);
        !waited.timed_out()
    }

    /// Gives the codec the access unit `data` in the input buffer `index`.
    pub(super) fn queue(&self, index: usize, data: &[u8], time_us: i64) -> Result<(), DecodeError> {
        let buffer = self
            .codec
            .input_buffer(index)
            .ok_or(Failure::misbehaved("AMediaCodec_getInputBuffer"))?;
        let room = buffer.len();
        let Some(filled) = buffer.get_mut(..data.len()) else {
            return Err(DecodeError::FrameTooLarge {
                len: data.len(),
                max: room,
            });
        };
        filled.write_copy_of_slice(data);
        self.codec
            .queue_input_buffer_by_index(index, 0, data.len(), time_us.cast_unsigned(), 0)
            .map_err(Failure::of("AMediaCodec_queueInputBuffer"))?;
        Ok(())
    }

    /// Hands the bytes of `output` to `read` and gives the buffer back,
    /// whatever comes of it.
    pub(super) fn read<T>(
        &self,
        output: OutputBuffer,
        read: impl FnOnce(&[u8]) -> Result<T, DecodeError>,
    ) -> Result<T, DecodeError> {
        // The system hands the buffer out from its picture on, so that the
        // offset it names too is not added.
        let result = self
            .codec
            .output_buffer(output.index)
            .ok_or_else(|| Failure::misbehaved("AMediaCodec_getOutputBuffer").into())
            .and_then(|bytes| read(&bytes[..output.size.min(bytes.len())]));
        self.give_back(output)?;
        result
    }

    /// Renders `output` into the surface, as a picture of the time
    /// `time_ns`.
    pub(super) fn render(&self, output: OutputBuffer, time_ns: i64) -> Result<(), Failure> {
        self.codec
            .release_output_buffer_at_time_by_index(output.index, time_ns)
            .map_err(Failure::of("AMediaCodec_releaseOutputBufferAtTime"))
    }

    /// Gives a buffer back unread, and unrendered.
    pub(super) fn give_back(&self, output: OutputBuffer) -> Result<(), Failure> {
        self.codec
            .release_output_buffer_by_index(output.index, false)
            .map_err(Failure::of("AMediaCodec_releaseOutputBuffer"))
    }
}
