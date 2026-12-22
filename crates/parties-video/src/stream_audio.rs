//! The seam for the sound of a shared screen or window.
//!
//! A screen share carries the sound of what is shared as a second track
//! (`TrackKind::ScreenAudio`, linked to the screen track; `VOICE2` and the
//! stream audio of the C++ client): loopback capture of the system mix, or
//! of one process tree for a window share. The capture itself is audio
//! work of a platform, not video: WASAPI process loopback
//! (`ActivateAudioInterfaceAsync` with
//! `AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK`), or ScreenCaptureKit on
//! macOS, lives with the audio crate. **It is not implemented here.** Neither are the encoder and the
//! jitter buffer: the engine encodes what a capture hands it
//! (`parties_audio::auxiliary`), and a viewer plays it through the
//! playback chain of the audio crate.
//!
//! What lives here is the contract between a share and its sound:
//!
//! ```text
//! capture thread ─ StreamAudioSink::push ─▶ [ring, STREAM_AUDIO_QUEUE_FRAMES] ─ StreamAudioSource::read ─▶ encoder
//!    (platform)      never waits; what does not fit is dropped and counted            (the engine)
//! ```
//!
//! - **The format is fixed**: [`STREAM_AUDIO_RATE`] Hz,
//!   [`STREAM_AUDIO_CHANNELS`] channels, interleaved `f32`, in blocks of
//!   whatever size the platform gives. A capture that gets another format
//!   from its system converts before it pushes.
//! - **The capturing thread never waits.** The sink is the writing end of
//!   a lock-free ring: a push copies and returns. The ring holds
//!   [`STREAM_AUDIO_QUEUE_FRAMES`] frames; what a block has beyond the
//!   room that is left is dropped and counted ([`StreamAudioStats`]).
//! - **A share and its sound start and stop together.** When a share with
//!   sound starts, the engine makes a queue ([`stream_audio_queue`]),
//!   gives its sink to a [`StreamAudioProvider`] and keeps the
//!   [`StreamAudioCapture`] it gets next to the share's send pipeline.
//!   Dropping the capture stops it.
//! - **The sound says when it was captured**, on the clock the pictures of
//!   the share are stamped with ([`crate::clock`]), so that a viewer can
//!   show a picture when the sound captured with it plays. The sink reads
//!   that clock when a block is handed over ([`StreamAudioSink::push`]),
//!   or is told by a capture whose platform knows better
//!   ([`StreamAudioSink::push_at`]); the encoder asks the source when a
//!   frame was captured ([`StreamAudioSource::capture_time_us`]). See
//!   "The capture clock" below for how good the answer is.
//!
//! # The capture clock
//!
//! A capture hands over blocks, not samples: on Windows 10 ms at a time.
//! The last frame of a block was captured just before the hand-over, so a
//! block that ends at frame `n` of the capture and is handed over at time
//! `t` says that frame 0 was captured at `t - n / 48000` at the latest.
//! A hand-over is never early and often late (the capturing thread was
//! not scheduled at once), so the smallest such value is the best one.
//! [`CaptureClock`] keeps it:
//!
//! - a hand-over that says "earlier" is believed at once;
//! - the clock of the sound device and the clock of the pictures are two
//!   crystals, so "earliest ever" would be wrong after an hour: every
//!   [`CAPTURE_CLOCK_WINDOW_FRAMES`] frames the estimate becomes the
//!   smallest value of that window;
//! - a hand-over more than [`CAPTURE_CLOCK_GAP_US`] later than expected is
//!   a capture that stood still (the capture of Windows hands nothing
//!   over while there is nothing to hear): the estimate jumps there. If
//!   it was only a late thread, the next block puts it right.
//!
//! **How wrong a stamp can be.** Never early while the capture delivers
//! every frame. Late by what the platform
//! takes between the moment a sample exists and the hand-over of the block
//! it is in, which no hand-over undercuts: for a capture that hands a
//! block over as soon as its last frame exists that is the scheduling of
//! one thread wake-up (well under a millisecond in the best block of a
//! second); a platform that holds blocks back adds that, up to its block
//! length (10 ms on Windows), and is not corrected for here. After the
//! capture lost frames without saying so, stamps are early by the length
//! of what was lost for at most two windows (a second).
//!
//! # Writing a provider
//!
//! A platform capture whose interface is "start with a callback that gets
//! interleaved stereo at 48 kHz on the capture thread, and hand back
//! something that stops when dropped" becomes a provider in a few lines:
//! the callback owns the sink, and [`held_capture`] makes the capture of
//! the handle.
//!
//! ```
//! use parties_video::stream_audio::{
//!     StreamAudioCapture, StreamAudioError, StreamAudioProvider, StreamAudioScope,
//!     StreamAudioSink, held_capture,
//! };
//!
//! /// Stands for the handle of a platform capture: it stops when dropped.
//! struct Handle;
//! /// Stands for the platform's `start`.
//! fn start(_scope: StreamAudioScope, _on_block: impl FnMut(&[f32]) + Send + 'static) -> Result<Handle, String> {
//!     Ok(Handle)
//! }
//!
//! struct Loopback;
//!
//! impl StreamAudioProvider for Loopback {
//!     fn start(
//!         &self,
//!         scope: StreamAudioScope,
//!         mut sink: StreamAudioSink,
//!     ) -> Result<Box<dyn StreamAudioCapture>, StreamAudioError> {
//!         let handle = start(scope, move |block| {
//!             sink.push(block);
//!         })
//!         .map_err(StreamAudioError::Failed)?;
//!         Ok(held_capture(scope, handle))
//!     }
//! }
//! ```
//!
//! # Tests
//!
//! [`SyntheticStreamAudio`] is a provider without a device: a tone of a
//! known frequency on each channel, paced by the clock. It is public so
//! that the tests of other crates can share a screen with sound.

use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use thiserror::Error;

use crate::clock::now_us;
use crate::sync::{lock, spawn_counted};

/// The sample rate of the sound of a share: 48 kHz, the clock of the audio
/// datagram and of Opus.
pub const STREAM_AUDIO_RATE: u32 = 48_000;

/// The channels of the sound of a share: two, interleaved left then right.
pub const STREAM_AUDIO_CHANNELS: usize = 2;

/// How many frames can wait between a capture and the encoder: 200 ms. A
/// platform delivers 10 ms at a time and the encoder takes them within
/// milliseconds, so the ring is nearly empty in steady state; this is
/// room for a stall of the encoding thread, after which sound older than
/// this is not worth sending.
pub const STREAM_AUDIO_QUEUE_FRAMES: usize = STREAM_AUDIO_RATE as usize / 5;

/// What sound goes with a share.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StreamAudioScope {
    /// The whole system mix, except this process (a screen share).
    System,
    /// The process tree of the shared window (a window share).
    ProcessTree {
        /// The id of the process that owns the shared window.
        process_id: u32,
    },
}

/// Why the sound of a share cannot be captured. The share goes on without
/// it.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum StreamAudioError {
    /// This platform or version cannot capture that scope (process loopback
    /// needs Windows 10 2004 or later).
    #[error("stream audio is not supported here")]
    Unsupported,
    /// The capture failed to start.
    #[error("stream audio failed to start: {0}")]
    Failed(String),
}

/// What became of the frames a capture pushed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StreamAudioStats {
    /// Frames that went into the queue.
    pub queued_frames: u64,
    /// Frames that did not fit and were dropped: the encoder did not keep
    /// up.
    pub dropped_frames: u64,
}

/// How many frames the capture clock looks for the earliest hand-over in
/// before it believes it: half a second of sound, fifty blocks of
/// Windows. Shorter, and a few badly scheduled hand-overs move the
/// stamps; longer, and frames a capture lost stay unaccounted for longer
/// (two windows at most: the loss may fall into a window that has a
/// block from before it).
pub const CAPTURE_CLOCK_WINDOW_FRAMES: u64 = STREAM_AUDIO_RATE as u64 / 2;

/// A block handed over this much later than the capture clock expects, in
/// microseconds, is a capture that stood still, not a thread that was
/// late: 100 ms, ten blocks of Windows. The stamps jump there at once.
pub const CAPTURE_CLOCK_GAP_US: i64 = 100_000;

/// [`Counters::origin_us`] before the first block.
const NO_ORIGIN: i64 = i64::MIN;

/// The length of `frames` frames, in microseconds.
const fn frames_us(frames: u64) -> i64 {
    // 1,000,000 / 48,000 is 125 / 6.
    (frames.saturating_mul(125) / 6).cast_signed()
}

/// When frame 0 of a capture was captured, estimated from when its blocks
/// were handed over. See "The capture clock" in the
/// [module documentation](self). A plain value: every time is an argument.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CaptureClock {
    /// The estimate. `None` before the first block.
    origin_us: Option<i64>,
    /// The earliest origin a block of the running window stood for.
    window_min_us: Option<i64>,
    /// The frames of the running window.
    window_frames: u64,
}

impl CaptureClock {
    /// A clock that has seen no block.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            origin_us: None,
            window_min_us: None,
            window_frames: 0,
        }
    }

    /// When frame 0 was captured, as far as is known.
    #[must_use]
    pub const fn origin_us(&self) -> Option<i64> {
        self.origin_us
    }

    /// Takes a block: it has `frames` frames, the capture has delivered
    /// `frames_until` frames with it (lost ones counted), and its last
    /// frame was captured at `captured_until_us`. Returns when frame 0 was
    /// captured.
    pub fn observe(&mut self, frames_until: u64, frames: u64, captured_until_us: i64) -> i64 {
        let stands_for = captured_until_us.saturating_sub(frames_us(frames_until));
        let origin = match self.origin_us {
            // Earlier is believed at once: nothing is handed over before
            // it exists.
            Some(origin) if stands_for >= origin => {
                if stands_for.saturating_sub(origin) > CAPTURE_CLOCK_GAP_US {
                    // The capture stood still: what follows was captured
                    // that much later than its place in the count says.
                    self.window_min_us = None;
                    self.window_frames = 0;
                    stands_for
                } else {
                    origin
                }
            }
            _ => stands_for,
        };
        let earliest = self
            .window_min_us
            .map_or(stands_for, |earliest| earliest.min(stands_for));
        self.window_min_us = Some(earliest);
        self.window_frames = self.window_frames.saturating_add(frames);
        let origin = if self.window_frames >= CAPTURE_CLOCK_WINDOW_FRAMES {
            // The best hand-over of the window: where the two clocks have
            // drifted to, and what a capture that lost frames owes.
            self.window_min_us = None;
            self.window_frames = 0;
            earliest
        } else {
            origin
        };
        self.origin_us = Some(origin);
        origin
    }
}

#[derive(Debug)]
struct Counters {
    queued: AtomicU64,
    dropped: AtomicU64,
    /// [`CaptureClock::origin_us`] as the sink last computed it, or
    /// [`NO_ORIGIN`].
    origin_us: AtomicI64,
}

impl Default for Counters {
    fn default() -> Self {
        Self {
            queued: AtomicU64::new(0),
            dropped: AtomicU64::new(0),
            origin_us: AtomicI64::new(NO_ORIGIN),
        }
    }
}

impl Counters {
    fn snapshot(&self) -> StreamAudioStats {
        StreamAudioStats {
            queued_frames: self.queued.load(Ordering::Relaxed),
            dropped_frames: self.dropped.load(Ordering::Relaxed),
        }
    }
}

/// Makes the queue between a capture and the encoder of a share's sound:
/// room for [`STREAM_AUDIO_QUEUE_FRAMES`] frames.
#[must_use]
pub fn stream_audio_queue() -> (StreamAudioSink, StreamAudioSource) {
    let (producer, consumer) =
        rtrb::RingBuffer::new(STREAM_AUDIO_QUEUE_FRAMES * STREAM_AUDIO_CHANNELS);
    let counters = Arc::new(Counters::default());
    (
        StreamAudioSink {
            ring: producer,
            counters: Arc::clone(&counters),
            clock: CaptureClock::new(),
            handed_frames: 0,
        },
        StreamAudioSource {
            ring: consumer,
            counters,
        },
    )
}

/// Where a capture puts its sound: the writing end of the queue. It
/// belongs to the capturing thread.
pub struct StreamAudioSink {
    ring: rtrb::Producer<f32>,
    counters: Arc<Counters>,
    /// When the frames were captured.
    clock: CaptureClock,
    /// Frames handed over so far, the dropped ones included: the place of
    /// the next frame in the capture.
    handed_frames: u64,
}

impl core::fmt::Debug for StreamAudioSink {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("StreamAudioSink")
            .field("stats", &self.stats())
            .finish_non_exhaustive()
    }
}

impl StreamAudioSink {
    /// Takes a block as the platform delivered it: interleaved stereo at
    /// 48 kHz, of any length, whose last frame was captured just now.
    /// Never waits, never allocates and makes no system call beyond
    /// reading the monotonic clock. Returns how many frames went into the
    /// queue; the frames beyond the room that was left are dropped and
    /// counted, and so is half a frame at the end of a block of odd
    /// length.
    pub fn push(&mut self, interleaved: &[f32]) -> usize {
        self.push_at(interleaved, now_us())
    }

    /// [`push`](Self::push) for a capture that knows when the last frame
    /// of the block was captured, as a reading of [`crate::clock`]: a
    /// platform that stamps its blocks, converted to that clock.
    pub fn push_at(&mut self, interleaved: &[f32], captured_until_us: i64) -> usize {
        let frames = interleaved.len() / STREAM_AUDIO_CHANNELS;
        if frames > 0 {
            // Dropped frames were captured too: they keep their place.
            self.handed_frames = self.handed_frames.saturating_add(frames as u64);
            let origin = self
                .clock
                .observe(self.handed_frames, frames as u64, captured_until_us);
            self.counters.origin_us.store(origin, Ordering::Relaxed);
        }
        let fits = frames.min(self.ring.slots() / STREAM_AUDIO_CHANNELS);
        // The room only grows between the question and the write: the
        // other end only reads.
        let written = if fits > 0
            && self
                .ring
                .push_entire_slice(&interleaved[..fits * STREAM_AUDIO_CHANNELS])
                .is_ok()
        {
            fits
        } else {
            0
        };
        if written > 0 {
            self.counters
                .queued
                .fetch_add(written as u64, Ordering::Relaxed);
        }
        if frames > written {
            self.counters
                .dropped
                .fetch_add((frames - written) as u64, Ordering::Relaxed);
        }
        written
    }

    /// Whether the reading end is gone: nobody will take what is pushed.
    #[must_use]
    pub fn is_closed(&self) -> bool {
        self.ring.is_abandoned()
    }

    /// What became of the frames pushed so far.
    #[must_use]
    pub fn stats(&self) -> StreamAudioStats {
        self.counters.snapshot()
    }
}

/// Where the engine takes the sound of a share from: the reading end of
/// the queue.
pub struct StreamAudioSource {
    ring: rtrb::Consumer<f32>,
    counters: Arc<Counters>,
}

impl core::fmt::Debug for StreamAudioSource {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("StreamAudioSource")
            .field("available_frames", &self.available_frames())
            .field("stats", &self.stats())
            .finish_non_exhaustive()
    }
}

impl StreamAudioSource {
    /// How many frames wait to be read.
    #[must_use]
    pub fn available_frames(&self) -> usize {
        self.ring.slots() / STREAM_AUDIO_CHANNELS
    }

    /// Reads whole frames into the start of `output`, interleaved, as many
    /// as wait and fit. Returns how many samples were written: twice the
    /// number of frames. Never waits.
    pub fn read(&mut self, output: &mut [f32]) -> usize {
        let frames = (output.len() / STREAM_AUDIO_CHANNELS).min(self.available_frames());
        let samples = frames * STREAM_AUDIO_CHANNELS;
        if samples == 0 || self.ring.pop_entire_slice(&mut output[..samples]).is_err() {
            return 0;
        }
        samples
    }

    /// Whether the capture is gone: nothing more will be pushed.
    #[must_use]
    pub fn is_ended(&self) -> bool {
        self.ring.is_abandoned()
    }

    /// When frame `index` of the capture was captured, on
    /// [`crate::clock`]: frames are counted from the first one pushed,
    /// the dropped ones included. `None` before the first block. See "The
    /// capture clock" in the [module documentation](self) for how good
    /// the answer is; it moves by a little as the capture goes on, so ask
    /// for each frame that is stamped.
    #[must_use]
    pub fn capture_time_us(&self, index: u64) -> Option<i64> {
        match self.counters.origin_us.load(Ordering::Relaxed) {
            NO_ORIGIN => None,
            origin => Some(origin.saturating_add(frames_us(index))),
        }
    }

    /// What became of the frames the capture pushed so far.
    #[must_use]
    pub fn stats(&self) -> StreamAudioStats {
        self.counters.snapshot()
    }
}

/// A running capture of a share's sound, owned by the engine next to the
/// share's send pipeline. Dropping it stops it.
pub trait StreamAudioCapture: Send {
    /// What it captures.
    fn scope(&self) -> StreamAudioScope;

    /// Stops capturing. Idempotent.
    fn stop(&mut self);
}

/// Makes stream audio captures: implemented around the capture of a
/// platform. See the module documentation for what that takes.
pub trait StreamAudioProvider: Send + Sync {
    /// Starts capturing `scope` into `sink`. The capture pushes every
    /// block it gets, on its own thread, until it is stopped or dropped.
    /// May take a moment: the engine calls it off its tasks.
    ///
    /// # Errors
    ///
    /// Why it cannot; the share goes on silent.
    fn start(
        &self,
        scope: StreamAudioScope,
        sink: StreamAudioSink,
    ) -> Result<Box<dyn StreamAudioCapture>, StreamAudioError>;

    /// What captures, for the log: "WASAPI process loopback".
    fn backend(&self) -> &'static str {
        "unnamed"
    }
}

/// A capture that runs for as long as a handle is held.
struct Held<H> {
    scope: StreamAudioScope,
    handle: Option<H>,
}

impl<H: Send> StreamAudioCapture for Held<H> {
    fn scope(&self) -> StreamAudioScope {
        self.scope
    }

    fn stop(&mut self) {
        self.handle = None;
    }
}

/// The capture of a platform whose handle stops capturing when it is
/// dropped: stopping the capture drops the handle.
#[must_use]
pub fn held_capture<H: Send + 'static>(
    scope: StreamAudioScope,
    handle: H,
) -> Box<dyn StreamAudioCapture> {
    Box::new(Held {
        scope,
        handle: Some(handle),
    })
}

// ---------------------------------------------------------------------
// The synthetic provider
// ---------------------------------------------------------------------

/// How often the synthetic capture delivers a block: 10 ms, the period of
/// a shared-mode device of Windows.
pub const SYNTHETIC_BLOCK: Duration = Duration::from_millis(10);

/// The most a synthetic capture delivers at once after its thread was
/// held up: 100 ms. Time beyond that is skipped, as a device would.
const SYNTHETIC_MAX_CATCH_UP_FRAMES: u64 = STREAM_AUDIO_RATE as u64 / 10;

/// When a synthetic tone sounds: only during the first `on_us` of every
/// `period_us` of the pipelines' clock ([`crate::clock::now_us`]), which
/// is the clock the capture time of a picture is read from. A test that
/// finds the start of a burst in what a viewer played knows when it was
/// captured, and so how far the sound is behind the pictures.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TonePulse {
    /// The length of one period, in microseconds.
    pub period_us: i64,
    /// How long the tone sounds at the start of each period.
    pub on_us: i64,
}

/// What a synthetic capture makes: a sine of its own frequency on each
/// channel.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SyntheticTone {
    /// The frequency of the left channel, in Hz.
    pub left_hz: f32,
    /// The frequency of the right channel, in Hz.
    pub right_hz: f32,
    /// The amplitude of both, 0 to 1.
    pub amplitude: f32,
    /// When the tone sounds; `None` for always.
    pub pulse: Option<TonePulse>,
}

impl SyntheticTone {
    /// 440 Hz on the left and 1,000 Hz on the right, at a quarter of full
    /// scale, always.
    pub const DEFAULT: Self = Self {
        left_hz: 440.0,
        right_hz: 1_000.0,
        amplitude: 0.25,
        pulse: None,
    };
}

impl Default for SyntheticTone {
    fn default() -> Self {
        Self::DEFAULT
    }
}

#[derive(Debug)]
struct SyntheticShared {
    tone: SyntheticTone,
    /// Why a start fails, when it is to fail.
    failing: Mutex<Option<StreamAudioError>>,
    started: AtomicU64,
    running: AtomicUsize,
    last_scope: Mutex<Option<StreamAudioScope>>,
    /// Counts the calls of [`SyntheticStreamAudio::end_running`]: a
    /// capture ends by itself when this moves.
    ends: AtomicU64,
}

/// A provider without a device, for tests and for a client without
/// capture: every capture it starts delivers a [`SyntheticTone`] in
/// blocks of [`SYNTHETIC_BLOCK`], paced by the clock, from a thread of its
/// own. Clones share their counters, so a test keeps one and gives the
/// engine another.
#[derive(Clone, Debug)]
pub struct SyntheticStreamAudio {
    shared: Arc<SyntheticShared>,
}

impl Default for SyntheticStreamAudio {
    fn default() -> Self {
        Self::new(SyntheticTone::DEFAULT)
    }
}

impl SyntheticStreamAudio {
    /// A provider whose captures deliver `tone`.
    #[must_use]
    pub fn new(tone: SyntheticTone) -> Self {
        Self {
            shared: Arc::new(SyntheticShared {
                tone,
                failing: Mutex::new(None),
                started: AtomicU64::new(0),
                running: AtomicUsize::new(0),
                last_scope: Mutex::new(None),
                ends: AtomicU64::new(0),
            }),
        }
    }

    /// A provider whose every start fails with `error`: the sound of a
    /// share cannot be had.
    #[must_use]
    pub fn failing(error: StreamAudioError) -> Self {
        let provider = Self::default();
        provider.set_failing(Some(error));
        provider
    }

    /// Makes every start from now on fail with `error`, or work again.
    pub fn set_failing(&self, error: Option<StreamAudioError>) {
        *lock(&self.shared.failing) = error;
    }

    /// How many captures were started so far.
    #[must_use]
    pub fn started(&self) -> u64 {
        self.shared.started.load(Ordering::Acquire)
    }

    /// How many captures run right now.
    #[must_use]
    pub fn running(&self) -> usize {
        self.shared.running.load(Ordering::Acquire)
    }

    /// The scope of the capture that was started last.
    #[must_use]
    pub fn last_scope(&self) -> Option<StreamAudioScope> {
        *lock(&self.shared.last_scope)
    }

    /// Makes every capture that runs end by itself, as when the
    /// application that was captured exits: each closes its queue within
    /// a block. They still count as [`Self::running`] until the engine
    /// stops them.
    pub fn end_running(&self) {
        self.shared.ends.fetch_add(1, Ordering::AcqRel);
    }
}

impl StreamAudioProvider for SyntheticStreamAudio {
    fn backend(&self) -> &'static str {
        "synthetic tone"
    }

    fn start(
        &self,
        scope: StreamAudioScope,
        sink: StreamAudioSink,
    ) -> Result<Box<dyn StreamAudioCapture>, StreamAudioError> {
        if let Some(error) = lock(&self.shared.failing).clone() {
            return Err(error);
        }
        let stop = Arc::new(AtomicBool::new(false));
        let tone = self.shared.tone;
        let flag = Arc::clone(&stop);
        let shared = Arc::clone(&self.shared);
        let ends = shared.ends.load(Ordering::Acquire);
        let thread = spawn_counted("parties-synthetic-audio", move || {
            synthesize(tone, sink, &flag, &shared.ends, ends);
        })
        .map_err(|error| StreamAudioError::Failed(error.to_string()))?;
        self.shared.started.fetch_add(1, Ordering::AcqRel);
        self.shared.running.fetch_add(1, Ordering::AcqRel);
        *lock(&self.shared.last_scope) = Some(scope);
        Ok(Box::new(SyntheticCapture {
            scope,
            stop,
            thread: Some(thread),
            shared: Arc::clone(&self.shared),
        }))
    }
}

/// What a synthetic capture has to deliver, as a function of the time: the
/// frames a device that started at `start_us` would have captured by
/// `now_us`. It reads no clock itself, so that its rate, its stalls and
/// its pulses are tested with times a test chooses.
struct Synthesizer {
    tone: SyntheticTone,
    /// When the capture started, on the pipelines' clock.
    start_us: i64,
    /// The phase step of each channel per frame.
    steps: [f64; STREAM_AUDIO_CHANNELS],
    /// Frames delivered or skipped so far: the index of the next one.
    delivered: u64,
    /// Room for the most one call delivers.
    block: Vec<f32>,
}

impl Synthesizer {
    fn new(tone: SyntheticTone, start_us: i64) -> Self {
        let rate = f64::from(STREAM_AUDIO_RATE);
        Self {
            tone,
            start_us,
            steps: [
                core::f64::consts::TAU * f64::from(tone.left_hz) / rate,
                core::f64::consts::TAU * f64::from(tone.right_hz) / rate,
            ],
            delivered: 0,
            block: vec![0.0_f32; SYNTHETIC_MAX_CATCH_UP_FRAMES as usize * STREAM_AUDIO_CHANNELS],
        }
    }

    /// Pushes what is due at `now_us` and was not delivered yet, and
    /// returns how many frames that was.
    fn deliver(&mut self, now_us: i64, sink: &mut StreamAudioSink) -> usize {
        let elapsed_us = now_us.saturating_sub(self.start_us).max(0) as u64;
        let due = (elapsed_us * u64::from(STREAM_AUDIO_RATE) / 1_000_000).max(self.delivered);
        // A stall is not caught up with: the frames in between were never
        // captured.
        if due - self.delivered > SYNTHETIC_MAX_CATCH_UP_FRAMES {
            self.delivered = due - SYNTHETIC_MAX_CATCH_UP_FRAMES;
        }
        let frames = (due - self.delivered) as usize;
        let (tone, start_us, steps, delivered) =
            (self.tone, self.start_us, self.steps, self.delivered);
        for (offset, frame) in self.block[..frames * STREAM_AUDIO_CHANNELS]
            .chunks_exact_mut(STREAM_AUDIO_CHANNELS)
            .enumerate()
        {
            let index = delivered + offset as u64;
            let sounding = tone.pulse.is_none_or(|pulse| {
                // The time this frame stands for, on the pipelines' clock.
                let at_us = start_us + (index * 1_000_000 / u64::from(STREAM_AUDIO_RATE)) as i64;
                pulse.period_us > 0 && at_us.rem_euclid(pulse.period_us) < pulse.on_us
            });
            for (sample, step) in frame.iter_mut().zip(steps) {
                *sample = if sounding {
                    // The phase is computed from the index, so that a tone
                    // is one sine however it is cut into blocks.
                    tone.amplitude * ((index as f64 * step).sin() as f32)
                } else {
                    0.0
                };
            }
        }
        // This capture knows when its frames stand for: the last one of
        // the block for the time `due` frames after the start.
        sink.push_at(
            &self.block[..frames * STREAM_AUDIO_CHANNELS],
            self.start_us.saturating_add(frames_us(due)),
        );
        self.delivered = due;
        frames
    }
}

/// The body of a synthetic capture: what a device would have delivered by
/// now, every [`SYNTHETIC_BLOCK`].
fn synthesize(
    tone: SyntheticTone,
    mut sink: StreamAudioSink,
    stop: &AtomicBool,
    ends: &AtomicU64,
    ends_at_start: u64,
) {
    let mut synthesizer = Synthesizer::new(tone, now_us());
    while !stop.load(Ordering::Acquire)
        && !sink.is_closed()
        && ends.load(Ordering::Acquire) == ends_at_start
    {
        std::thread::sleep(SYNTHETIC_BLOCK);
        synthesizer.deliver(now_us(), &mut sink);
    }
}

struct SyntheticCapture {
    scope: StreamAudioScope,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    shared: Arc<SyntheticShared>,
}

impl StreamAudioCapture for SyntheticCapture {
    fn scope(&self) -> StreamAudioScope {
        self.scope
    }

    fn stop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            // The thread looks at the flag every block.
            let _ = thread.join();
            self.shared.running.fetch_sub(1, Ordering::AcqRel);
        }
    }
}

impl Drop for SyntheticCapture {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Hands `blocks` blocks of 10 ms to `clock`, the first of which ends
    /// at frame `from + 480`, each `late_us(n)` after its last frame was
    /// captured by a capture that started at `start_us`. Returns the
    /// origin after each.
    fn hand_over(
        clock: &mut CaptureClock,
        start_us: i64,
        from: u64,
        blocks: u64,
        late_us: impl Fn(u64) -> i64,
    ) -> Vec<i64> {
        (0..blocks)
            .map(|n| {
                let until = from + (n + 1) * 480;
                clock.observe(until, 480, start_us + frames_us(until) + late_us(n))
            })
            .collect()
    }

    #[test]
    fn the_capture_clock_believes_the_earliest_hand_over() {
        let mut clock = CaptureClock::new();
        assert_eq!(clock.origin_us(), None);
        // Every block is late by 0.3 to 2.3 ms, the fourth by nothing.
        let origins = hand_over(&mut clock, 5_000_000, 0, 50, |n| {
            if n == 3 {
                0
            } else {
                300 + (n.cast_signed() % 5) * 500
            }
        });
        // The first block is all there is to go by.
        assert_eq!(origins[0], 5_000_300);
        // The punctual one is believed at once, and nothing later moves it.
        assert!(origins[3..].iter().all(|&origin| origin == 5_000_000));
        assert_eq!(clock.origin_us(), Some(5_000_000));
    }

    #[test]
    fn the_capture_clock_follows_a_device_that_runs_slow_or_fast() {
        // The sound device counts a little slower than the clock of the
        // pictures: every block ends 3 us later than the count says, and
        // is handed over 0.2 ms after that. An estimate that only ever
        // went down would be 3 ms early after ten seconds; this one is
        // within a window's worth.
        let mut clock = CaptureClock::new();
        let origins = hand_over(&mut clock, 0, 0, 1_000, |n| n.cast_signed() * 3 + 200);
        let truth_at_end = 999 * 3;
        let last = *origins.last().expect("blocks");
        assert!(
            last <= truth_at_end + 200 && last >= truth_at_end - 300 - 200,
            "{last} us at a drift that reached {truth_at_end} us"
        );
        // And the other way, a device that runs fast, is followed at
        // once: every block says "earlier".
        let mut clock = CaptureClock::new();
        let origins = hand_over(&mut clock, 0, 0, 1_000, |n| 200 - n.cast_signed() * 3);
        assert_eq!(*origins.last().expect("blocks"), 200 - 999 * 3);
    }

    #[test]
    fn a_capture_that_stood_still_moves_the_clock_at_once_and_a_late_thread_does_not() {
        let mut clock = CaptureClock::new();
        hand_over(&mut clock, 1_000_000, 0, 20, |_| 100);
        assert_eq!(clock.origin_us(), Some(1_000_100));
        // One block is handed over 60 ms late, and the ones that waited
        // behind it right after: the stamps stay where they are.
        let origins = hand_over(&mut clock, 1_000_000, 20 * 480, 1, |_| 60_000);
        assert_eq!(origins, [1_000_100]);
        // Three seconds without a block (nothing to hear), then sound
        // again: its frames follow in the count, and were captured three
        // seconds later than the count says.
        let origins = hand_over(&mut clock, 4_000_000, 21 * 480, 5, |_| 100);
        assert!(origins.iter().all(|&origin| origin == 4_000_100));
        // A thread that was held for 150 ms looks the same for one block,
        // and the next block puts it right.
        let origins = hand_over(&mut clock, 4_000_000, 26 * 480, 1, |_| 150_000);
        assert_eq!(origins, [4_150_000]);
        let origins = hand_over(&mut clock, 4_000_000, 27 * 480, 1, |_| 100);
        assert_eq!(origins, [4_000_100]);
    }

    #[test]
    fn frames_a_capture_lost_are_accounted_for_within_two_windows() {
        let mut clock = CaptureClock::new();
        hand_over(&mut clock, 0, 0, 10, |_| 0);
        // 40 ms of sound never came: every block from now on stands for
        // 40 ms later than its place in the count.
        let origins = hand_over(&mut clock, 40_000, 10 * 480, 110, |_| 0);
        assert_eq!(origins[0], 0, "not at once: it could be a late thread");
        assert_eq!(*origins.last().expect("blocks"), 40_000);
        let moved = origins
            .iter()
            .position(|&origin| origin == 40_000)
            .expect("it moves");
        // The window that held blocks from before the loss, and one more.
        assert!(moved < 100, "after {moved} blocks");
    }

    #[test]
    fn the_source_says_when_a_frame_was_captured() {
        let (mut sink, source) = stream_audio_queue();
        assert_eq!(source.capture_time_us(0), None);
        let block = vec![0.0_f32; 480 * STREAM_AUDIO_CHANNELS];
        // The first 10 ms, whose last frame was captured at 2 s.
        sink.push_at(&block, 2_000_000);
        assert_eq!(source.capture_time_us(0), Some(1_990_000));
        assert_eq!(source.capture_time_us(480), Some(2_000_000));
        assert_eq!(source.capture_time_us(48_000), Some(2_990_000));
        // A block the queue has no room for keeps its place in the count.
        let big = vec![0.0_f32; STREAM_AUDIO_QUEUE_FRAMES * STREAM_AUDIO_CHANNELS];
        sink.push_at(&big, 2_200_000);
        assert!(sink.stats().dropped_frames > 0);
        assert_eq!(source.capture_time_us(480), Some(2_000_000));
        // Pushed without a time, a block was captured now.
        let (mut sink, source) = stream_audio_queue();
        let before = now_us();
        sink.push(&block);
        let origin = source.capture_time_us(480).expect("a block was pushed");
        assert!(origin >= before && origin <= now_us());
    }

    #[test]
    fn a_block_goes_through_whole_and_in_order() {
        let (mut sink, mut source) = stream_audio_queue();
        let block: Vec<f32> = (0..960).map(|n| n as f32).collect();
        assert_eq!(sink.push(&block), 480);
        assert_eq!(source.available_frames(), 480);
        // Read in pieces that do not line up with the block.
        let mut read = Vec::new();
        let mut piece = [0.0_f32; 250];
        loop {
            let count = source.read(&mut piece);
            if count == 0 {
                break;
            }
            assert_eq!(count % STREAM_AUDIO_CHANNELS, 0);
            read.extend_from_slice(&piece[..count]);
        }
        assert_eq!(read, block);
        assert_eq!(
            source.stats(),
            StreamAudioStats {
                queued_frames: 480,
                dropped_frames: 0
            }
        );
    }

    #[test]
    fn what_does_not_fit_is_dropped_and_counted_and_nothing_waits() {
        let (mut sink, mut source) = stream_audio_queue();
        let block = vec![0.5_f32; 4_800 * STREAM_AUDIO_CHANNELS];
        // The queue holds two such blocks; the third does not fit.
        assert_eq!(sink.push(&block), 4_800);
        assert_eq!(sink.push(&block), 4_800);
        assert_eq!(sink.push(&block), 0);
        assert_eq!(source.available_frames(), STREAM_AUDIO_QUEUE_FRAMES);
        // Room for a part of a block: whole frames of its start.
        let mut out = vec![0.0_f32; 201];
        assert_eq!(source.read(&mut out), 200);
        assert_eq!(sink.push(&block), 100);
        let stats = sink.stats();
        assert_eq!(stats.queued_frames, 9_700);
        assert_eq!(stats.dropped_frames, 4_800 + 4_700);
        // Half a frame at the end of a block is not sound.
        let mut drained = vec![0.0_f32; 2 * STREAM_AUDIO_QUEUE_FRAMES];
        while source.read(&mut drained) > 0 {}
        assert_eq!(sink.push(&[0.1, 0.2, 0.3]), 1);
        assert_eq!(source.read(&mut out), 2);
        assert_eq!(out[..2], [0.1, 0.2]);
    }

    #[test]
    fn each_end_knows_when_the_other_is_gone() {
        let (sink, source) = stream_audio_queue();
        assert!(!sink.is_closed() && !source.is_ended());
        drop(source);
        assert!(sink.is_closed());
        let (sink, source) = stream_audio_queue();
        drop(sink);
        assert!(source.is_ended());
    }

    #[test]
    fn a_held_capture_stops_by_dropping_its_handle() {
        struct Handle(Arc<AtomicBool>);
        impl Drop for Handle {
            fn drop(&mut self) {
                self.0.store(true, Ordering::Release);
            }
        }
        let stopped = Arc::new(AtomicBool::new(false));
        let scope = StreamAudioScope::ProcessTree { process_id: 7 };
        let mut capture = held_capture(scope, Handle(Arc::clone(&stopped)));
        assert_eq!(capture.scope(), scope);
        assert!(!stopped.load(Ordering::Acquire));
        capture.stop();
        assert!(stopped.load(Ordering::Acquire));
        capture.stop();
    }

    /// The share of the energy of `samples` that a sine of `hz` holds.
    fn share_of(samples: &[f32], hz: f32) -> f64 {
        let step = core::f64::consts::TAU * f64::from(hz) / f64::from(STREAM_AUDIO_RATE);
        let (mut sine, mut cosine, mut energy) = (0.0, 0.0, 0.0);
        for (index, &sample) in samples.iter().enumerate() {
            let sample = f64::from(sample);
            sine += sample * (index as f64 * step).sin();
            cosine += sample * (index as f64 * step).cos();
            energy += sample * sample;
        }
        if energy == 0.0 {
            return 0.0;
        }
        2.0 * (sine * sine + cosine * cosine) / (samples.len() as f64 * energy)
    }

    /// Lets `synthesizer` deliver at `start_us` plus each of `at_us`, and
    /// reads the queue empty after each: what a reader that keeps up
    /// gets. Returns the samples and how many frames each call delivered.
    fn deliver_at(
        synthesizer: &mut Synthesizer,
        sink: &mut StreamAudioSink,
        source: &mut StreamAudioSource,
        start_us: i64,
        at_us: impl IntoIterator<Item = i64>,
    ) -> (Vec<f32>, Vec<usize>) {
        let mut samples = Vec::new();
        let mut delivered = Vec::new();
        let mut piece = vec![0.0_f32; 2 * STREAM_AUDIO_QUEUE_FRAMES];
        for at in at_us {
            delivered.push(synthesizer.deliver(start_us + at, sink));
            let count = source.read(&mut piece);
            samples.extend_from_slice(&piece[..count]);
        }
        (samples, delivered)
    }

    #[test]
    fn the_synthetic_capture_delivers_its_tones_at_the_rate_of_the_clock() {
        // The clock is the test's: blocks of 10 ms, one of them late by
        // 7 ms and the next early by as much, for 300 ms.
        let start_us = 5_000_000;
        let mut synthesizer = Synthesizer::new(SyntheticTone::DEFAULT, start_us);
        let (mut sink, mut source) = stream_audio_queue();
        let times = (1..=30).map(|block| match block {
            12 => 127_000,
            _ => block * 10_000,
        });
        let (samples, delivered) =
            deliver_at(&mut synthesizer, &mut sink, &mut source, start_us, times);
        // What the clock says, to the frame: 300 ms at 48 kHz, whatever
        // the blocks were.
        assert_eq!(samples.len() / 2, 14_400);
        assert_eq!(delivered.iter().sum::<usize>(), 14_400);
        assert_eq!(
            (delivered[10], delivered[11], delivered[12]),
            (480, 816, 144)
        );
        assert_eq!(source.stats().dropped_frames, 0);
        // The last frame of the last block stands for the time of the
        // clock.
        assert_eq!(source.capture_time_us(14_400), Some(start_us + 300_000));
        let left: Vec<f32> = samples.iter().step_by(2).copied().collect();
        let right: Vec<f32> = samples.iter().skip(1).step_by(2).copied().collect();
        assert!(share_of(&left, 440.0) > 0.95, "{}", share_of(&left, 440.0));
        assert!(share_of(&right, 1_000.0) > 0.95);
        assert!(share_of(&left, 1_000.0) < 0.01);
        assert!(share_of(&right, 440.0) < 0.01);
        // A clock that does not move delivers nothing.
        assert_eq!(synthesizer.deliver(start_us + 300_000, &mut sink), 0);
    }

    #[test]
    fn a_synthetic_capture_that_stood_still_skips_what_it_never_captured() {
        let start_us = 5_000_000;
        let mut synthesizer = Synthesizer::new(SyntheticTone::DEFAULT, start_us);
        let (mut sink, mut source) = stream_audio_queue();
        let (before, _) = deliver_at(
            &mut synthesizer,
            &mut sink,
            &mut source,
            start_us,
            [10_000, 20_000],
        );
        assert_eq!(before.len() / 2, 960);
        // Half a second without a block: the last 100 ms are delivered,
        // the 380 ms before them never were captured.
        let (after, delivered) = deliver_at(
            &mut synthesizer,
            &mut sink,
            &mut source,
            start_us,
            [520_000],
        );
        assert_eq!(delivered, [SYNTHETIC_MAX_CATCH_UP_FRAMES as usize]);
        assert_eq!(source.stats().dropped_frames, 0);
        // What came after the stall is the tone where it would have been:
        // frame 20,160 of the sine, not frame 960.
        let step = core::f64::consts::TAU * 440.0 / f64::from(STREAM_AUDIO_RATE);
        let expected = SyntheticTone::DEFAULT.amplitude * ((20_160.0 * step).sin() as f32);
        assert!(
            (after[0] - expected).abs() < 1e-6,
            "{} against {expected}",
            after[0]
        );
        // And the pace is the clock's again.
        let (next, _) = deliver_at(
            &mut synthesizer,
            &mut sink,
            &mut source,
            start_us,
            [530_000],
        );
        assert_eq!(next.len() / 2, 480);
    }

    #[test]
    fn the_thread_of_a_synthetic_capture_delivers_until_it_is_stopped() {
        let provider = SyntheticStreamAudio::default();
        let (sink, mut source) = stream_audio_queue();
        let mut capture = provider
            .start(StreamAudioScope::System, sink)
            .expect("the synthetic capture starts");
        assert_eq!((provider.started(), provider.running()), (1, 1));
        assert_eq!(provider.last_scope(), Some(StreamAudioScope::System));
        // Sound comes, however long the machine takes for it: the rate
        // and the tones are the synthesizer's, tested above on a clock
        // of their own.
        let mut frames = 0;
        let mut piece = [0.0_f32; 1_920];
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        while frames < 4_800 {
            assert!(
                std::time::Instant::now() < deadline,
                "{frames} frames of a running capture"
            );
            let count = source.read(&mut piece);
            assert!(piece[..count].iter().all(|sample| sample.abs() <= 0.25));
            frames += count / 2;
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(!source.is_ended());
        capture.stop();
        assert_eq!(provider.running(), 0);
        assert!(source.is_ended());
    }

    #[test]
    fn a_pulsed_tone_sounds_at_the_start_of_each_period_of_the_clock() {
        let pulse = TonePulse {
            period_us: 100_000,
            on_us: 20_000,
        };
        let tone = SyntheticTone {
            pulse: Some(pulse),
            ..SyntheticTone::DEFAULT
        };
        // A capture that starts 30 ms into a period of the clock.
        let start_us = 7_030_000;
        let mut synthesizer = Synthesizer::new(tone, start_us);
        let (mut sink, mut source) = stream_audio_queue();
        let (samples, _) = deliver_at(
            &mut synthesizer,
            &mut sink,
            &mut source,
            start_us,
            (1..=30).map(|block| block * 10_000),
        );
        let sounding: Vec<bool> = samples
            .chunks_exact(2)
            .map(|frame| frame[0] != 0.0 || frame[1] != 0.0)
            .collect();
        assert_eq!(sounding.len(), 14_400);
        // Silent until the next period of the clock begins, 70 ms in;
        // then 20 ms of every 100.
        for (index, sounds) in sounding.iter().enumerate() {
            let at_us = start_us + (index as i64 * 1_000_000 / i64::from(STREAM_AUDIO_RATE));
            let expected = at_us.rem_euclid(pulse.period_us) < pulse.on_us;
            // A sine passes through zero: a frame of a burst may be
            // silent, a frame outside one never sounds.
            assert!(expected || !sounds, "frame {index} sounds outside a burst");
        }
        let first = sounding.iter().position(|sounds| *sounds).expect("a burst");
        assert!(
            (3_360..3_362).contains(&first),
            "the first burst at frame {first}"
        );
        let count = sounding.iter().filter(|sounds| **sounds).count();
        // Three bursts of 960 frames, less the zero crossings of the two
        // sines.
        assert!((2_800..=2_880).contains(&count), "{count} frames sound");
    }

    #[test]
    fn a_failing_provider_says_why() {
        let provider = SyntheticStreamAudio::failing(StreamAudioError::Unsupported);
        let (sink, _source) = stream_audio_queue();
        assert_eq!(
            provider.start(StreamAudioScope::System, sink).err(),
            Some(StreamAudioError::Unsupported)
        );
        assert_eq!(provider.started(), 0);
        provider.set_failing(None);
        let (sink, _source) = stream_audio_queue();
        assert!(provider.start(StreamAudioScope::System, sink).is_ok());
    }
}
