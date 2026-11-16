//! The seam for the sound of a shared screen or window.
//!
//! A screen share carries the sound of what is shared as a second track
//! (`TrackKind::ScreenAudio`, linked to the screen track; `VOICE2` and the
//! stream audio of the C++ client): loopback capture of the system mix, or
//! of one process tree for a window share. The capture itself is audio
//! work of a platform, not video: WASAPI process loopback
//! (`ActivateAudioInterfaceAsync` with
//! `AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK`) lives with the audio
//! crate. **It is not implemented here.** Neither are the encoder and the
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

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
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

#[derive(Debug, Default)]
struct Counters {
    queued: AtomicU64,
    dropped: AtomicU64,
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
    /// 48 kHz, of any length. Never waits, never allocates and makes no
    /// system call. Returns how many frames went into the queue; the
    /// frames beyond the room that was left are dropped and counted, and
    /// so is half a frame at the end of a block of odd length.
    pub fn push(&mut self, interleaved: &[f32]) -> usize {
        let frames = interleaved.len() / STREAM_AUDIO_CHANNELS;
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
}

impl StreamAudioProvider for SyntheticStreamAudio {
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
        let thread = spawn_counted("parties-synthetic-audio", move || {
            synthesize(tone, sink, &flag);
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

/// The body of a synthetic capture: what a device would have delivered by
/// now, every [`SYNTHETIC_BLOCK`].
fn synthesize(tone: SyntheticTone, mut sink: StreamAudioSink, stop: &AtomicBool) {
    let start_us = now_us();
    let rate = f64::from(STREAM_AUDIO_RATE);
    let steps = [
        core::f64::consts::TAU * f64::from(tone.left_hz) / rate,
        core::f64::consts::TAU * f64::from(tone.right_hz) / rate,
    ];
    let mut delivered = 0u64;
    let mut block = vec![0.0_f32; SYNTHETIC_MAX_CATCH_UP_FRAMES as usize * STREAM_AUDIO_CHANNELS];
    while !stop.load(Ordering::Acquire) && !sink.is_closed() {
        std::thread::sleep(SYNTHETIC_BLOCK);
        let elapsed_us = now_us().saturating_sub(start_us).max(0) as u64;
        let due = elapsed_us * u64::from(STREAM_AUDIO_RATE) / 1_000_000;
        // A stall is not caught up with: the frames in between were never
        // captured.
        if due.saturating_sub(delivered) > SYNTHETIC_MAX_CATCH_UP_FRAMES {
            delivered = due - SYNTHETIC_MAX_CATCH_UP_FRAMES;
        }
        let frames = (due - delivered) as usize;
        for (offset, frame) in block[..frames * STREAM_AUDIO_CHANNELS]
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
        sink.push(&block[..frames * STREAM_AUDIO_CHANNELS]);
        delivered = due;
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

    #[test]
    fn the_synthetic_capture_delivers_its_tones_at_the_rate_of_the_clock() {
        let provider = SyntheticStreamAudio::default();
        let (sink, mut source) = stream_audio_queue();
        let began = now_us();
        let mut capture = provider
            .start(StreamAudioScope::System, sink)
            .expect("the synthetic capture starts");
        assert_eq!((provider.started(), provider.running()), (1, 1));
        assert_eq!(provider.last_scope(), Some(StreamAudioScope::System));
        let mut samples = Vec::new();
        let mut piece = [0.0_f32; 1_920];
        while now_us() - began < 300_000 {
            let count = source.read(&mut piece);
            samples.extend_from_slice(&piece[..count]);
            std::thread::sleep(Duration::from_millis(2));
        }
        capture.stop();
        assert_eq!(provider.running(), 0);
        assert!(source.is_ended());
        let elapsed_us = (now_us() - began) as usize;
        let frames = samples.len() / 2;
        // What the clock says, give or take what was in the air.
        let expected = elapsed_us * STREAM_AUDIO_RATE as usize / 1_000_000;
        assert!(
            frames + 4_800 > expected && frames <= expected,
            "{frames} frames in {elapsed_us} us"
        );
        assert_eq!(source.stats().dropped_frames, 0);
        let left: Vec<f32> = samples.iter().step_by(2).copied().collect();
        let right: Vec<f32> = samples.iter().skip(1).step_by(2).copied().collect();
        assert!(share_of(&left, 440.0) > 0.95, "{}", share_of(&left, 440.0));
        assert!(share_of(&right, 1_000.0) > 0.95);
        assert!(share_of(&left, 1_000.0) < 0.01);
        assert!(share_of(&right, 440.0) < 0.01);
    }

    #[test]
    fn a_pulsed_tone_sounds_at_the_start_of_each_period_of_the_clock() {
        let pulse = TonePulse {
            period_us: 100_000,
            on_us: 20_000,
        };
        let provider = SyntheticStreamAudio::new(SyntheticTone {
            pulse: Some(pulse),
            ..SyntheticTone::DEFAULT
        });
        let (sink, mut source) = stream_audio_queue();
        let mut capture = provider
            .start(StreamAudioScope::System, sink)
            .expect("the synthetic capture starts");
        std::thread::sleep(Duration::from_millis(150));
        capture.stop();
        let mut samples = vec![0.0_f32; 2 * STREAM_AUDIO_QUEUE_FRAMES];
        let count = source.read(&mut samples);
        samples.truncate(count);
        let sounding = samples
            .chunks_exact(2)
            .filter(|frame| frame[0] != 0.0 || frame[1] != 0.0)
            .count();
        let frames = samples.len() / 2;
        // A fifth of the time, give or take a burst at either end.
        assert!(sounding > 0 && sounding < frames);
        assert!(
            sounding <= frames / 5 + 960 && sounding + 960 >= frames / 5,
            "{sounding} of {frames} frames sound"
        );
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
