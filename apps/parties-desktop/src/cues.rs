//! Playing the interface sounds: a small output of its own.
//!
//! `parties-audio` has the cues and a player that mixes them
//! ([`CuePlayer`]); the engine's audio service does not play them (its
//! devices run only while the user is in a voice room, and it has no way
//! in for a cue). So the shell plays them, as the C++ `SoundPlayer` did,
//! on an output stream of its own that is open only while a cue sounds:
//!
//! ```text
//! play(cue) -> queue -> cue thread: CuePlayer -> (resampler) -> ring -> output device
//! ```
//!
//! The thread owns the audio backend (some systems want a stream to stay
//! on the thread that opened it). It sleeps while nothing plays; while a
//! cue plays it mixes [`TICK`] at a time, paced by the clock, and closes
//! the device [`LINGER`] after the last cue ended.
//!
//! The device is the system's default output. The output device the user
//! chose for voice is the engine's to open; cues follow it once the engine
//! plays them.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, TrySendError, sync_channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use parties_audio::constants::SAMPLE_RATE;
use parties_audio::device::{AudioBackend, DeviceChoice, PlaybackStream};
use parties_audio::resample::Resampler;
use parties_audio::sounds::{Cue, CuePlayer, SoundBank};

use crate::services::CueSink;

/// How many cues may wait for the thread. One more is dropped: a burst of
/// sounds is noise, not information.
pub const CUE_QUEUE: usize = 16;

/// How much the thread mixes at a time.
pub const TICK: Duration = Duration::from_millis(10);

/// How long the device stays open after the last cue ended, so that two
/// cues in a row do not open it twice.
pub const LINGER: Duration = Duration::from_millis(500);

/// The most frames mixed in one go: 100 ms, the length of a device's ring.
/// Time beyond that passed while the thread was held up, and is skipped.
const MAX_FRAMES: usize = SAMPLE_RATE as usize / 10;

/// How much sound is put ahead of the device when it opens, so that its
/// first callback finds something.
const LEAD: Duration = Duration::from_millis(20);

/// The frames of device-rate sound the resampler writes in one call.
const RESAMPLED_FRAMES: usize = 4096;

/// The devices cues play on.
pub struct CueDevices {
    /// The audio system.
    pub backend: Box<dyn AudioBackend>,
    /// For devices without a clock of their own (the synthetic ones of the
    /// tests): lets that many frames of time pass on them.
    pub pace: Option<Box<dyn FnMut(usize)>>,
}

/// Makes the devices, on the thread that owns them from then on.
pub type CueDevicesFactory = Box<dyn FnOnce() -> CueDevices + Send>;

enum Command {
    Play(Cue, f32),
    Stop,
}

/// The output of the interface sounds.
pub struct CueOutput {
    commands: SyncSender<Command>,
    /// Set when the output is stopped: the thread looks at it before it
    /// waits, so that a full queue cannot keep the news from it.
    stopped: Arc<AtomicBool>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl core::fmt::Debug for CueOutput {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("CueOutput").finish_non_exhaustive()
    }
}

impl CueOutput {
    /// Starts the thread. No device is opened before the first cue.
    ///
    /// # Errors
    ///
    /// What the system reports when the thread cannot be started.
    pub fn start(devices: CueDevicesFactory) -> std::io::Result<Self> {
        let (commands, queue) = sync_channel(CUE_QUEUE);
        let stopped = Arc::new(AtomicBool::new(false));
        let thread = std::thread::Builder::new()
            .name("parties-cues".to_owned())
            .spawn({
                let stopped = Arc::clone(&stopped);
                move || run(devices, &queue, &stopped)
            })?;
        Ok(Self {
            commands,
            stopped,
            thread: Mutex::new(Some(thread)),
        })
    }

    /// Stops the thread and closes the device. Cues asked for afterwards
    /// are not played.
    pub fn stop(&self) {
        self.stopped.store(true, Ordering::Release);
        // Wakes a thread that waits. When the queue is full the thread is
        // not waiting: it sees the flag before it takes the next cue.
        let _ = self.commands.try_send(Command::Stop);
        let thread = self
            .thread
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(thread) = thread {
            let _ = thread.join();
        }
    }
}

impl CueSink for CueOutput {
    fn play(&self, cue: Cue, volume: f32) {
        if let Err(TrySendError::Full(_)) = self.commands.try_send(Command::Play(cue, volume)) {
            tracing::debug!(?cue, "too many cues are waiting: one was dropped");
        }
    }

    fn stop(&self) {
        Self::stop(self);
    }
}

impl Drop for CueOutput {
    fn drop(&mut self) {
        self.stop();
    }
}

/// An open output device.
struct Open {
    stream: PlaybackStream,
    /// From 48 kHz to the rate of the device, when they differ.
    resampler: Option<Resampler>,
    /// When the stream was opened, moved back by the lead.
    since: Instant,
    /// How many frames were mixed since then.
    mixed: u64,
    /// When the last cue ended, while none plays.
    idle_since: Option<Instant>,
}

/// The thread of the output.
fn run(devices: CueDevicesFactory, queue: &Receiver<Command>, stopped: &AtomicBool) {
    let bank = match SoundBank::embedded() {
        Ok(bank) => Arc::new(bank),
        Err(error) => {
            tracing::error!(%error, "the cues could not be decoded: none will play");
            return;
        }
    };
    let mut player = CuePlayer::new(bank);
    let mut devices = devices();
    let mut open: Option<Open> = None;
    let mut block = vec![0.0_f32; MAX_FRAMES * 2];
    let mut resampled = vec![0.0_f32; RESAMPLED_FRAMES * 2];
    loop {
        if stopped.load(Ordering::Acquire) {
            return;
        }
        let command = if open.is_some() {
            match queue.recv_timeout(TICK) {
                Ok(command) => Some(command),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => return,
            }
        } else {
            match queue.recv() {
                Ok(command) => Some(command),
                Err(_) => return,
            }
        };
        match command {
            Some(Command::Stop) => return,
            Some(Command::Play(cue, volume)) => {
                if open.is_none() {
                    open = open_device(&mut *devices.backend);
                }
                if open.is_some() {
                    player.set_volume(volume);
                    player.play(cue);
                }
            }
            None => {}
        }
        let Some(device) = &mut open else { continue };
        let now = Instant::now();
        mix(
            device,
            &mut player,
            now,
            &mut block,
            &mut resampled,
            &mut devices.pace,
        );
        if player.is_idle() {
            let idle_since = *device.idle_since.get_or_insert(now);
            if now.saturating_duration_since(idle_since) >= LINGER {
                // Dropping the stream closes the device.
                open = None;
            }
        } else {
            device.idle_since = None;
        }
    }
}

/// Opens the default output device and starts it.
fn open_device(backend: &mut dyn AudioBackend) -> Option<Open> {
    let mut stream = match backend.open_playback(&DeviceChoice::Default) {
        Ok(stream) => stream,
        Err(error) => {
            tracing::warn!(%error, "no output device for the cues");
            return None;
        }
    };
    if let Err(error) = stream.stream.start() {
        tracing::warn!(%error, "the output device for the cues did not start");
        return None;
    }
    let resampler = if stream.sample_rate == SAMPLE_RATE {
        None
    } else {
        let resampler = Resampler::new(SAMPLE_RATE, stream.sample_rate, 2);
        if resampler.is_none() {
            tracing::warn!(
                rate = stream.sample_rate,
                "the output device has a rate the cues cannot be played at"
            );
            return None;
        }
        resampler
    };
    let now = Instant::now();
    Some(Open {
        stream,
        resampler,
        since: now.checked_sub(LEAD).unwrap_or(now),
        mixed: 0,
        idle_since: None,
    })
}

/// Mixes what is due by `now` and gives it to the device.
fn mix(
    device: &mut Open,
    player: &mut CuePlayer,
    now: Instant,
    block: &mut [f32],
    resampled: &mut [f32],
    pace: &mut Option<Box<dyn FnMut(usize)>>,
) {
    // Frames are counted from the start, so that rounding never adds up.
    let elapsed = now.saturating_duration_since(device.since);
    let due = u64::try_from(elapsed.as_micros() * u128::from(SAMPLE_RATE) / 1_000_000)
        .unwrap_or(u64::MAX);
    let frames = usize::try_from(due.saturating_sub(device.mixed))
        .unwrap_or(MAX_FRAMES)
        .min(MAX_FRAMES);
    device.mixed = due;
    if frames == 0 {
        return;
    }
    let block = &mut block[..frames * 2];
    block.fill(0.0);
    player.mix_into(block, 2);
    for sample in block.iter_mut() {
        // Several cues at +6 dB may pass full scale: the player leaves
        // limiting to whoever owns the output.
        *sample = sample.clamp(-1.0, 1.0);
    }
    let mut written_frames = 0;
    match &mut device.resampler {
        None => {
            // A ring that is full drops the rest: the device is behind.
            written_frames += device.stream.samples.write(block) / 2;
        }
        Some(resampler) => {
            let mut input = &block[..];
            // Bounded: each turn consumes input or produces output, and
            // both are finite.
            loop {
                let (consumed, produced) = resampler.process(input, resampled);
                input = &input[consumed * 2..];
                written_frames += device.stream.samples.write(&resampled[..produced * 2]) / 2;
                if consumed == 0 && produced == 0 {
                    break;
                }
            }
        }
    }
    if let Some(pace) = pace {
        pace(written_frames);
    }
}

#[cfg(test)]
mod tests {
    use parties_audio::device::Direction;
    use parties_audio::device::virtual_device::VirtualBackend;

    use super::*;

    fn output(backend: &VirtualBackend) -> CueOutput {
        let devices = backend.clone();
        CueOutput::start(Box::new(move || {
            let clock = devices.clone();
            CueDevices {
                backend: Box::new(devices),
                pace: Some(Box::new(move |frames| clock.advance(frames))),
            }
        }))
        .expect("a thread")
    }

    /// Waits until the virtual speakers have played something audible.
    fn heard(backend: &VirtualBackend) -> f32 {
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut peak = 0.0_f32;
        while Instant::now() < deadline && peak < 0.01 {
            std::thread::sleep(Duration::from_millis(5));
            for sample in backend.take_played() {
                peak = peak.max(sample.abs());
            }
        }
        peak
    }

    #[test]
    fn a_cue_reaches_the_speakers_and_the_device_closes_after_it() {
        let backend = VirtualBackend::null();
        backend.record_playback(true);
        let output = output(&backend);
        assert_eq!(backend.opened(Direction::Playback), 0, "nothing played yet");

        output.play(Cue::Mute, 1.0);
        assert!(heard(&backend) >= 0.01, "the cue is audible");
        assert_eq!(backend.opened(Direction::Playback), 1);

        // A second cue while the first still sounds uses the same stream.
        output.play(Cue::Unmute, 1.0);
        assert!(heard(&backend) >= 0.01);
        assert_eq!(backend.opened(Direction::Playback), 1);
        output.stop();
        // Stopped: nothing more is played, and asking is harmless.
        output.play(Cue::Deafen, 1.0);
        let _ = backend.take_played();
        std::thread::sleep(Duration::from_millis(50));
        assert!(backend.take_played().is_empty());
    }

    #[test]
    fn a_device_at_another_rate_gets_the_cue_resampled() {
        let backend = VirtualBackend::null();
        backend.set_rates(48_000, 44_100);
        backend.record_playback(true);
        let output = output(&backend);
        output.play(Cue::JoinChannel, 1.0);
        assert!(heard(&backend) >= 0.01);
        output.stop();
    }

    #[test]
    fn at_volume_zero_the_cue_is_silent() {
        let backend = VirtualBackend::null();
        backend.record_playback(true);
        let output = output(&backend);
        output.play(Cue::Mute, 0.0);
        let deadline = Instant::now() + Duration::from_millis(300);
        let mut peak = 0.0_f32;
        let mut frames = 0;
        while Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
            for sample in backend.take_played() {
                peak = peak.max(sample.abs());
                frames += 1;
            }
        }
        assert!(frames > 0, "the stream ran");
        assert!(peak < 1e-6, "and played silence: {peak}");
        output.stop();
    }

    #[test]
    fn a_burst_of_cues_is_bounded() {
        let backend = VirtualBackend::null();
        let output = output(&backend);
        for _ in 0..(CUE_QUEUE * 8) {
            output.play(Cue::UserJoined, 1.0);
        }
        output.stop();
    }
}
