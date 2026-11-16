//! Echo cancellation: the seam between the two chains, and the trait a
//! canceller is plugged in behind.
//!
//! Someone on loudspeakers sends back what the others say, a moment later,
//! unless the client takes it out of the microphone. To do that a
//! canceller needs two things: the microphone, and what the client plays
//! (the *far end*, the reference). This module carries both to it, as the
//! C++ `EchoCanceller` did (`client/include/client/echo_canceller.h`):
//!
//! ```text
//! playback chain: mix -> limiter -> [far end] ---+
//!                                               v
//! capture chain:  microphone -> input gain -> canceller -> noise suppression -> gain -> gate
//! ```
//!
//! # Where the reference comes from
//!
//! From the end of [`PlaybackChain::render`](crate::playback::PlaybackChain::render),
//! after the mix and the limiter: voices, auxiliary audio and the cues, as
//! they go to the device. Whatever the client plays in the future has to
//! go through that chain too (the sound of a watched stream above all), or
//! it comes back as echo. One thing does not yet: the desktop shell plays
//! its interface sounds on an output stream of its own, as the C++ did, so
//! the cues a user really hears are not in the reference until the engine
//! plays them through this chain.
//!
//! # No queue between threads
//!
//! The C++ ran capture and playback in two device callbacks and carried
//! the reference between them in a lock-free queue of 64 blocks. Here both
//! chains run on the audio worker ([`crate::worker`]), one after the
//! other, so the reference is handed over by a call: nothing is shared,
//! nothing can block. What is buffered is bounded twice: the stage holds
//! less than one block ([`FAR_END_BLOCK`]) while it cuts the reference
//! into blocks, and the canceller holds what it has not yet paired with
//! the microphone (the one built in keeps at most 100 blocks, one second,
//! and drops the newest beyond that).
//!
//! # Timing
//!
//! The worker hands a block over when it renders it, which is before the
//! device plays it: by what waits in the playback ring (about
//! [`PLAYBACK_TARGET_MS`](crate::worker::PLAYBACK_TARGET_MS)), the latency
//! of the two devices and the way through the room. That delay is not
//! known, and it moves: the two devices have clocks of their own. Finding
//! it and following it is the canceller's work
//! ([`EchoCanceller`]). The stage keeps the two streams in step where it
//! can know better than the canceller: when the playback device ran dry
//! and played silence that was never rendered, the worker says how much
//! ([`EchoStage::far_end_gap`]) and the stage puts that silence into the
//! reference, so the delay does not jump.
//!
//! # Idle costs nothing
//!
//! With echo cancellation off there is no canceller: nothing is built,
//! nothing is copied, and both calls return at once. The same holds while
//! no microphone runs ([`EchoStage::set_capturing`]). Turning it on builds
//! the canceller, which allocates; turning it off frees it. Both happen
//! on the worker, when a setting changes: not in steady state.

use crate::constants::FRAME_SIZE;

/// One block of the far end: 10 ms of interleaved stereo at 48 kHz.
pub const FAR_END_BLOCK: usize = FRAME_SIZE * 2;

/// The longest silence the stage puts into the reference for a playback
/// device that ran dry, in frames: half a second. After a longer gap the
/// canceller starts over instead.
pub const MAX_FAR_END_GAP_FRAMES: usize = 24_000;

/// What a canceller knows about the echo it removes. Every field is
/// `None` until the canceller has an answer.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct EchoMetrics {
    /// The delay it found between the reference and the echo in the
    /// microphone, in milliseconds.
    pub delay_ms: Option<u32>,
    /// How far below the echo that reached the microphone its output is,
    /// by its own estimate, in dB.
    pub erle_db: Option<f32>,
}

/// An acoustic echo canceller for the mono microphone, fed with the stereo
/// signal the client plays. It works in blocks of 10 ms, and must not
/// allocate while it does.
///
/// The two calls come from one thread, each when its block exists: the far
/// end when it is rendered, ahead of the device; the microphone when it
/// was captured. They alternate on average, not strictly: after a stall
/// several blocks of one kind follow each other. The delay between a
/// block of the far end and its echo in the microphone is somewhere
/// between a few tens and a few hundreds of milliseconds, and drifts.
pub trait EchoCanceller: Send {
    /// Takes one block of what is played.
    fn analyze_far_end(&mut self, stereo: &[f32; FAR_END_BLOCK]);

    /// Takes one block of the microphone and removes the echo of the far
    /// end from it in place. It is called for every block, muted or not,
    /// so that the canceller keeps adapting.
    fn process_capture(&mut self, block: &mut [f32; FRAME_SIZE]);

    /// Starts over after a break in either stream: a device was opened or
    /// replaced, so the room, the delay and the clocks may all be others.
    /// This may allocate.
    fn reset(&mut self);

    /// What the canceller knows about the echo.
    fn metrics(&self) -> EchoMetrics {
        EchoMetrics::default()
    }
}

/// Makes the canceller when echo cancellation is turned on. `None`: there
/// is none, and the switch changes nothing.
pub type EchoFactory = Box<dyn FnMut() -> Option<Box<dyn EchoCanceller>> + Send>;

/// The factory of the canceller built into this crate: AEC3
/// ([`crate::aec3`]) with the feature `aec3`, which is on by default, and
/// none without it.
#[must_use]
pub fn default_factory() -> EchoFactory {
    #[cfg(feature = "aec3")]
    {
        Box::new(|| Some(Box::new(crate::aec3::Aec3Canceller::new()) as Box<dyn EchoCanceller>))
    }
    #[cfg(not(feature = "aec3"))]
    {
        Box::new(|| None)
    }
}

/// Counters of the stage.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EchoStats {
    /// Blocks of the far end given to the canceller.
    pub far_end_blocks: u64,
    /// Blocks of the microphone the canceller processed.
    pub capture_blocks: u64,
    /// Frames of silence put into the reference for a playback device
    /// that ran dry.
    pub gap_frames: u64,
    /// Times the canceller was told to start over.
    pub resets: u64,
}

/// The seam: what the two chains talk to. See the module documentation.
pub struct EchoStage {
    factory: EchoFactory,
    canceller: Option<Box<dyn EchoCanceller>>,
    /// The switch.
    enabled: bool,
    /// Whether a microphone runs.
    capturing: bool,
    /// The block of the far end being filled.
    far: [f32; FAR_END_BLOCK],
    far_len: usize,
    stats: EchoStats,
}

impl core::fmt::Debug for EchoStage {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("EchoStage")
            .field("enabled", &self.enabled)
            .field("capturing", &self.capturing)
            .field("active", &self.canceller.is_some())
            .field("stats", &self.stats)
            .finish_non_exhaustive()
    }
}

impl Default for EchoStage {
    fn default() -> Self {
        Self::off()
    }
}

impl EchoStage {
    /// A stage that is off, with the way to make its canceller.
    #[must_use]
    pub fn new(factory: EchoFactory) -> Self {
        Self {
            factory,
            canceller: None,
            enabled: false,
            capturing: true,
            far: [0.0; FAR_END_BLOCK],
            far_len: 0,
            stats: EchoStats::default(),
        }
    }

    /// A stage without a canceller: the microphone passes unchanged
    /// whatever the switch says.
    #[must_use]
    pub fn off() -> Self {
        Self::new(Box::new(|| None))
    }

    /// A stage that is on, around this canceller.
    #[must_use]
    pub fn with(canceller: Box<dyn EchoCanceller>) -> Self {
        let mut slot = Some(canceller);
        let mut stage = Self::new(Box::new(move || slot.take()));
        stage.set_enabled(true);
        stage
    }

    /// Turns echo cancellation on or off. Turning it on builds the
    /// canceller; turning it off drops it, with what it had learned.
    /// Returns whether a canceller runs now: `false` after turning it on
    /// means that there is none to build.
    pub fn set_enabled(&mut self, enabled: bool) -> bool {
        self.enabled = enabled;
        if enabled {
            if self.canceller.is_none() {
                self.canceller = (self.factory)();
                self.far_len = 0;
            }
        } else {
            self.canceller = None;
            self.far_len = 0;
        }
        self.canceller.is_some()
    }

    /// Whether the switch is on.
    #[must_use]
    pub const fn enabled(&self) -> bool {
        self.enabled
    }

    /// Whether a canceller runs: the switch is on and there is one.
    #[must_use]
    pub const fn active(&self) -> bool {
        self.canceller.is_some()
    }

    /// Says whether a microphone runs. While none does, the far end is
    /// not looked at: there is nothing to cancel it from. When one starts,
    /// the canceller starts over.
    pub fn set_capturing(&mut self, capturing: bool) {
        if capturing && !self.capturing {
            self.reset();
        }
        self.capturing = capturing;
    }

    /// The counters.
    #[must_use]
    pub const fn stats(&self) -> EchoStats {
        self.stats
    }

    /// What the canceller knows about the echo; nothing while it is off.
    #[must_use]
    pub fn metrics(&self) -> EchoMetrics {
        self.canceller
            .as_ref()
            .map_or_else(EchoMetrics::default, |canceller| canceller.metrics())
    }

    /// Takes what was just rendered for the loudspeakers: interleaved
    /// stereo at 48 kHz, any whole number of frames, after the mix and the
    /// limiter.
    pub fn push_far_end(&mut self, mut stereo: &[f32]) {
        if !self.capturing {
            return;
        }
        let Some(canceller) = &mut self.canceller else {
            return;
        };
        while !stereo.is_empty() {
            let count = stereo.len().min(FAR_END_BLOCK - self.far_len);
            self.far[self.far_len..self.far_len + count].copy_from_slice(&stereo[..count]);
            self.far_len += count;
            stereo = &stereo[count..];
            if self.far_len == FAR_END_BLOCK {
                self.far_len = 0;
                canceller.analyze_far_end(&self.far);
                self.stats.far_end_blocks = self.stats.far_end_blocks.wrapping_add(1);
            }
        }
    }

    /// The playback device ran dry and played `frames` frames of silence
    /// that were never rendered: they belong into the reference, before
    /// what is rendered next, or everything after them is paired with the
    /// microphone that much too early. A gap beyond
    /// [`MAX_FAR_END_GAP_FRAMES`] makes the canceller start over instead.
    pub fn far_end_gap(&mut self, frames: usize) {
        const SILENCE: [f32; FAR_END_BLOCK] = [0.0; FAR_END_BLOCK];
        if !self.capturing || self.canceller.is_none() || frames == 0 {
            return;
        }
        if frames > MAX_FAR_END_GAP_FRAMES {
            self.reset();
            return;
        }
        self.stats.gap_frames = self.stats.gap_frames.wrapping_add(frames as u64);
        let mut left = frames * 2;
        while left > 0 {
            let count = left.min(FAR_END_BLOCK);
            self.push_far_end(&SILENCE[..count]);
            left -= count;
        }
    }

    /// Takes one 10 ms block of the microphone and removes the echo from
    /// it in place. Returns whether a canceller worked on it.
    pub fn process_capture(&mut self, block: &mut [f32; FRAME_SIZE]) -> bool {
        let Some(canceller) = &mut self.canceller else {
            return false;
        };
        canceller.process_capture(block);
        self.stats.capture_blocks = self.stats.capture_blocks.wrapping_add(1);
        true
    }

    /// A break in either stream: a device was opened, closed or replaced.
    /// What is half assembled goes, and the canceller starts over.
    pub fn reset(&mut self) {
        self.far_len = 0;
        if let Some(canceller) = &mut self.canceller {
            canceller.reset();
            self.stats.resets = self.stats.resets.wrapping_add(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;

    /// What a canceller was given.
    #[derive(Default)]
    struct Seen {
        far: Vec<f32>,
        capture_blocks: usize,
        resets: usize,
        built: usize,
    }

    /// Remembers what it is given and halves the microphone.
    struct Probe(Arc<Mutex<Seen>>);

    impl EchoCanceller for Probe {
        fn analyze_far_end(&mut self, stereo: &[f32; FAR_END_BLOCK]) {
            self.0.lock().expect("seen").far.extend_from_slice(stereo);
        }

        fn process_capture(&mut self, block: &mut [f32; FRAME_SIZE]) {
            self.0.lock().expect("seen").capture_blocks += 1;
            for sample in block.iter_mut() {
                *sample *= 0.5;
            }
        }

        fn reset(&mut self) {
            self.0.lock().expect("seen").resets += 1;
        }

        fn metrics(&self) -> EchoMetrics {
            EchoMetrics {
                delay_ms: Some(70),
                erle_db: None,
            }
        }
    }

    fn probed() -> (EchoStage, Arc<Mutex<Seen>>) {
        let seen = Arc::new(Mutex::new(Seen::default()));
        let made = Arc::clone(&seen);
        let stage = EchoStage::new(Box::new(move || {
            made.lock().expect("seen").built += 1;
            Some(Box::new(Probe(Arc::clone(&made))) as Box<dyn EchoCanceller>)
        }));
        (stage, seen)
    }

    #[test]
    fn off_builds_nothing_and_touches_nothing() {
        let (mut stage, seen) = probed();
        let mut block = [0.25; FRAME_SIZE];
        stage.push_far_end(&[0.5; 2_000]);
        stage.far_end_gap(480);
        assert!(!stage.process_capture(&mut block));
        stage.reset();
        assert_eq!(block, [0.25; FRAME_SIZE]);
        assert!(!stage.enabled() && !stage.active());
        assert_eq!(stage.stats(), EchoStats::default());
        assert_eq!(stage.metrics(), EchoMetrics::default());
        let seen = seen.lock().expect("seen");
        assert_eq!((seen.built, seen.far.len(), seen.capture_blocks), (0, 0, 0));
    }

    #[test]
    fn the_switch_builds_the_canceller_and_drops_it() {
        let (mut stage, seen) = probed();
        assert!(stage.set_enabled(true));
        assert!(stage.set_enabled(true), "on twice builds once");
        assert_eq!(seen.lock().expect("seen").built, 1);
        let mut block = [0.25; FRAME_SIZE];
        assert!(stage.process_capture(&mut block));
        assert_eq!(block, [0.125; FRAME_SIZE]);
        assert_eq!(stage.metrics().delay_ms, Some(70));

        assert!(!stage.set_enabled(false));
        assert!(!stage.process_capture(&mut block));
        assert_eq!(block, [0.125; FRAME_SIZE]);
        // On again: a new canceller, which has learned nothing.
        assert!(stage.set_enabled(true));
        assert_eq!(seen.lock().expect("seen").built, 2);
    }

    #[test]
    fn a_stage_without_a_canceller_stays_off() {
        let mut stage = EchoStage::off();
        assert!(!stage.set_enabled(true));
        assert!(stage.enabled() && !stage.active());
        let mut block = [0.25; FRAME_SIZE];
        assert!(!stage.process_capture(&mut block));
        assert_eq!(block, [0.25; FRAME_SIZE]);
    }

    #[test]
    fn the_far_end_arrives_in_whole_blocks_whatever_the_pieces() {
        let (mut stage, seen) = probed();
        stage.set_enabled(true);
        let signal: Vec<f32> = (0..FAR_END_BLOCK * 5 + 300).map(|i| i as f32).collect();
        // Pieces that do not line up with the blocks.
        for piece in signal.chunks(2 * 173) {
            stage.push_far_end(piece);
        }
        assert_eq!(stage.stats().far_end_blocks, 5);
        assert_eq!(
            seen.lock().expect("seen").far,
            signal[..FAR_END_BLOCK * 5],
            "whole blocks, in order; the rest waits"
        );
    }

    #[test]
    fn a_gap_of_the_device_is_silence_in_the_reference() {
        let (mut stage, seen) = probed();
        stage.set_enabled(true);
        stage.push_far_end(&[1.0; 200]);
        stage.far_end_gap(700);
        stage.push_far_end(&[2.0; FAR_END_BLOCK * 2]);
        assert_eq!(stage.stats().gap_frames, 700);
        {
            let seen = seen.lock().expect("seen");
            assert!(seen.far[..200].iter().all(|&sample| sample == 1.0));
            assert!(seen.far[200..1_600].iter().all(|&sample| sample == 0.0));
            assert!(seen.far[1_600..].iter().all(|&sample| sample == 2.0));
        }
        // Too long a gap: start over instead.
        stage.far_end_gap(MAX_FAR_END_GAP_FRAMES + 1);
        assert_eq!(stage.stats().gap_frames, 700);
        assert_eq!(stage.stats().resets, 1);
        assert_eq!(seen.lock().expect("seen").resets, 1);
    }

    #[test]
    fn without_a_microphone_the_far_end_is_not_looked_at() {
        let (mut stage, seen) = probed();
        stage.set_enabled(true);
        stage.set_capturing(false);
        stage.push_far_end(&[1.0; FAR_END_BLOCK * 3]);
        stage.far_end_gap(480);
        assert_eq!(stage.stats().far_end_blocks, 0);
        assert!(seen.lock().expect("seen").far.is_empty());
        // The microphone starts: the canceller starts over, and listens.
        stage.set_capturing(true);
        assert_eq!(seen.lock().expect("seen").resets, 1);
        stage.set_capturing(true);
        assert_eq!(seen.lock().expect("seen").resets, 1, "it was running");
        stage.push_far_end(&[1.0; FAR_END_BLOCK]);
        assert_eq!(stage.stats().far_end_blocks, 1);
    }

    #[test]
    fn a_stage_around_a_canceller_is_on() {
        let seen = Arc::new(Mutex::new(Seen::default()));
        let mut stage = EchoStage::with(Box::new(Probe(Arc::clone(&seen))));
        assert!(stage.enabled() && stage.active());
        let mut block = [1.0; FRAME_SIZE];
        assert!(stage.process_capture(&mut block));
        assert_eq!(stage.stats().capture_blocks, 1);
    }
}
