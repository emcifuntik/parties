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
//! on the thread that opened it). It sleeps while nothing plays. While a
//! device is open it keeps the device's ring filled to a target
//! ([`target_frames`]), looking every [`TICK`]: the device's own
//! consumption paces it, not a clock of the thread, so the two never drift
//! apart. The ring is filled to the target with the start of the cue
//! before the device starts, because WASAPI's first callback takes its
//! whole buffer (more than two periods) at once. The device is closed
//! [`LINGER`] after the last cue ended.
//!
//! When the device ran dry anyway, the thread says so in the log
//! ([`DROPOUT_LOG_INTERVAL`]): that is what a crackling cue sounds like.
//!
//! The device is the system's default output. The output device the user
//! chose for voice is the engine's to open; cues follow it once the engine
//! plays them.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, TryRecvError, TrySendError, sync_channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use parties_audio::constants::SAMPLE_RATE;
use parties_audio::device::{
    AudioBackend, DeviceChoice, PlaybackStream, ring_capacity, start_lead_frames,
};
use parties_audio::diagnostics::{DropoutLog, Dropouts};
use parties_audio::resample::Resampler;
use parties_audio::sounds::{Cue, CuePlayer, SoundBank};

use crate::services::CueSink;

/// How many cues may wait for the thread. One more is dropped: a burst of
/// sounds is noise, not information.
pub const CUE_QUEUE: usize = 16;

/// How long the thread waits between two looks at the device while one is
/// open. `std::thread::sleep` keeps it to a millisecond or so on Windows,
/// where a wait on the queue with a timeout of 10 ms was measured to last
/// 12 to 21 ms.
pub const TICK: Duration = Duration::from_millis(5);

/// How long the device stays open after the last cue ended, so that two
/// cues in a row do not open it twice.
pub const LINGER: Duration = Duration::from_millis(500);

/// The least sound queued for the first callbacks of a device, when its
/// period does not ask for more.
const LEAD_FLOOR: Duration = Duration::from_millis(30);

/// How often at most the log says that the device ran dry.
pub const DROPOUT_LOG_INTERVAL: Duration = Duration::from_secs(10);

/// The most frames mixed in one go: 100 ms, the length of a device's ring.
const MAX_FRAMES: usize = SAMPLE_RATE as usize / 10;

/// The frames of device-rate sound the resampler writes in one call.
const RESAMPLED_FRAMES: usize = 4096;

/// How much sound the thread keeps queued for a device at `sample_rate`
/// whose period is `period_frames`, in frames at that rate: what its first
/// callback takes ([`start_lead_frames`], at least [`LEAD_FLOOR`]), and
/// two [`TICK`]s more for the thread's own schedule. Never more than fits
/// in the ring with 10 ms to spare.
#[must_use]
pub fn target_frames(sample_rate: u32, period_frames: Option<u32>) -> usize {
    let frames = |duration: Duration| {
        usize::try_from(duration.as_micros() * u128::from(sample_rate) / 1_000_000)
            .unwrap_or(usize::MAX)
    };
    let first = start_lead_frames(period_frames).max(frames(LEAD_FLOOR));
    first
        .saturating_add(frames(TICK) * 2)
        .min(ring_capacity(sample_rate, 1).saturating_sub(frames(Duration::from_millis(10))))
}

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
    /// The fill kept in the ring, in frames at the rate of the device.
    target: usize,
    /// Whether the stream was started: only once its ring is filled.
    started: bool,
    /// How much of the ring's underflow count has been looked at.
    underflow_seen: u64,
    /// When the stream was started, and how many frames of time have been
    /// let pass on a device without a clock since then.
    paced_since: Instant,
    paced: u64,
    /// When the last cue ended, while none plays.
    idle_since: Option<Instant>,
}

/// What the thread works with while a device is open.
struct Mixing {
    player: CuePlayer,
    block: Vec<f32>,
    resampled: Vec<f32>,
    dropouts: DropoutLog,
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
    let mut mixing = Mixing {
        player: CuePlayer::new(bank),
        block: vec![0.0_f32; MAX_FRAMES * 2],
        resampled: vec![0.0_f32; RESAMPLED_FRAMES * 2],
        dropouts: DropoutLog::new(DROPOUT_LOG_INTERVAL),
    };
    let mut devices = devices();
    let mut open: Option<Open> = None;
    loop {
        if stopped.load(Ordering::Acquire) {
            report_dropouts(mixing.dropouts.flush());
            return;
        }
        let command = if open.is_some() {
            match queue.try_recv() {
                Ok(command) => Some(command),
                Err(TryRecvError::Empty) => None,
                Err(TryRecvError::Disconnected) => return,
            }
        } else {
            match queue.recv() {
                Ok(command) => Some(command),
                Err(_) => return,
            }
        };
        match command {
            Some(Command::Stop) => {
                report_dropouts(mixing.dropouts.flush());
                return;
            }
            Some(Command::Play(cue, volume)) => {
                if open.is_none() {
                    open = open_device(&mut *devices.backend);
                }
                if open.is_some() {
                    mixing.player.set_volume(volume);
                    mixing.player.play(cue);
                }
            }
            None => {}
        }
        let Some(device) = &mut open else { continue };
        let now = Instant::now();
        if !serve(device, &mut mixing, now, &mut devices.pace) {
            open = None;
            continue;
        }
        if mixing.player.is_idle() {
            let idle_since = *device.idle_since.get_or_insert(now);
            if now.saturating_duration_since(idle_since) >= LINGER {
                // Dropping the stream closes the device.
                open = None;
                report_dropouts(mixing.dropouts.flush());
                continue;
            }
        } else {
            device.idle_since = None;
        }
        if command.is_none() {
            std::thread::sleep(TICK);
        }
    }
}

/// Says in the log that the device ran dry.
fn report_dropouts(dropouts: Option<Dropouts>) {
    if let Some(dropouts) = dropouts {
        tracing::warn!(
            dropouts = dropouts.count,
            lost_ms = dropouts.lost_ms(),
            "the output of the interface sounds ran dry: the cues crackled"
        );
    }
}

/// Opens the default output device. It is started once its ring is
/// filled ([`serve`]).
fn open_device(backend: &mut dyn AudioBackend) -> Option<Open> {
    let stream = match backend.open_playback(&DeviceChoice::Default) {
        Ok(stream) => stream,
        Err(error) => {
            tracing::warn!(%error, "no output device for the cues");
            return None;
        }
    };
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
    let target = target_frames(stream.sample_rate, stream.period_frames);
    let underflow_seen = stream.samples.stats().underflow();
    Some(Open {
        stream,
        resampler,
        target,
        started: false,
        underflow_seen,
        paced_since: Instant::now(),
        paced: 0,
        idle_since: None,
    })
}

/// Lets time pass on a device without a clock, fills the ring to its
/// target, starts the stream the first time, and looks whether it ran dry.
/// Returns `false` when the stream did not start.
fn serve(
    device: &mut Open,
    mixing: &mut Mixing,
    now: Instant,
    pace: &mut Option<Box<dyn FnMut(usize)>>,
) -> bool {
    if device.started
        && let Some(pace) = pace
    {
        // Frames are counted from the start, so that rounding never adds
        // up.
        let elapsed = now.saturating_duration_since(device.paced_since);
        let due =
            u64::try_from(elapsed.as_micros() * u128::from(device.stream.sample_rate) / 1_000_000)
                .unwrap_or(u64::MAX);
        let frames = due.saturating_sub(device.paced);
        device.paced = due;
        pace(usize::try_from(frames).unwrap_or(usize::MAX));
    }
    top_up(device, mixing);
    if !device.started {
        if let Err(error) = device.stream.stream.start() {
            tracing::warn!(%error, "the output device for the cues did not start");
            return false;
        }
        device.started = true;
        device.paced_since = now;
    }
    // The ring counts samples of two channels at the rate of the device.
    let underflow = device.stream.samples.stats().underflow();
    let missed = underflow.saturating_sub(device.underflow_seen) / 2;
    device.underflow_seen = underflow;
    if missed > 0 {
        mixing.dropouts.add(Dropouts {
            count: 1,
            frames: missed * u64::from(SAMPLE_RATE) / u64::from(device.stream.sample_rate.max(1)),
        });
        report_dropouts(mixing.dropouts.due(now));
    }
    true
}

/// Mixes what the ring lacks of its target and writes it.
fn top_up(device: &mut Open, mixing: &mut Mixing) {
    let queued = device.stream.samples.queued() / 2;
    let missing = device.target.saturating_sub(queued);
    if missing == 0 {
        return;
    }
    // At 48 kHz: what makes `missing` frames at the rate of the device.
    let rate = device.stream.sample_rate.max(1) as usize;
    let frames = (missing * SAMPLE_RATE as usize)
        .div_ceil(rate)
        .min(MAX_FRAMES);
    let block = &mut mixing.block[..frames * 2];
    block.fill(0.0);
    mixing.player.mix_into(block, 2);
    for sample in block.iter_mut() {
        // Several cues at +6 dB may pass full scale: the player leaves
        // limiting to whoever owns the output.
        *sample = sample.clamp(-1.0, 1.0);
    }
    match &mut device.resampler {
        None => {
            // The ring has room: the target is below its size.
            device.stream.samples.write(block);
        }
        Some(resampler) => {
            let mut input = &block[..];
            // Bounded: each turn consumes input or produces output, and
            // both are finite.
            loop {
                let (consumed, produced) = resampler.process(input, &mut mixing.resampled);
                input = &input[consumed * 2..];
                device
                    .stream
                    .samples
                    .write(&mixing.resampled[..produced * 2]);
                if consumed == 0 && produced == 0 {
                    break;
                }
            }
        }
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
    fn the_ring_is_kept_ahead_of_the_first_callback_and_of_the_period() {
        // 40 ms for WASAPI's usual period of 10 ms, and for a device that
        // does not say: 30 ms for the first callback, two ticks more.
        assert_eq!(target_frames(48_000, Some(480)), 1_920);
        assert_eq!(target_frames(48_000, None), 1_920);
        // Three periods of a device that takes more at a time.
        assert_eq!(target_frames(48_000, Some(1_024)), 3_552);
        // Never more than the ring holds, less 10 ms.
        assert_eq!(target_frames(48_000, Some(4_800)), 4_320);
    }

    #[test]
    fn a_cue_plays_whole_through_callbacks_as_wasapi_makes_them() {
        use parties_audio::constants::volume_position_to_gain;

        let backend = VirtualBackend::null();
        backend.record_playback(true);
        let bank = Arc::new(SoundBank::embedded().expect("the cues"));
        let mut mixing = Mixing {
            player: CuePlayer::new(Arc::clone(&bank)),
            block: vec![0.0_f32; MAX_FRAMES * 2],
            resampled: vec![0.0_f32; RESAMPLED_FRAMES * 2],
            dropouts: DropoutLog::new(DROPOUT_LOG_INTERVAL),
        };
        let mut devices: Box<dyn AudioBackend> = Box::new(backend.clone());
        let mut device = open_device(&mut *devices).expect("the virtual speakers");
        mixing.player.play(Cue::JoinChannel);
        let now = Instant::now();
        assert!(serve(&mut device, &mut mixing, now, &mut None));
        assert!(device.started);
        // Filled before the start: the first callback takes the whole
        // buffer of WASAPI, a little more than two periods.
        assert_eq!(device.stream.samples.queued(), 1_920 * 2);
        backend.advance(1_056);
        // Then a period at a time, the thread looking after each.
        let cue = bank.samples(Cue::JoinChannel);
        while !mixing.player.is_idle() {
            assert!(serve(&mut device, &mut mixing, now, &mut None));
            backend.advance(480);
        }
        // What is left of it in the ring.
        backend.advance(device.stream.samples.queued() / 2);
        assert_eq!(device.stream.samples.stats().underflow(), 0);
        assert_eq!(mixing.dropouts.flush(), None, "nothing ran dry");
        // What was played is the cue, from its first sample, without a gap.
        let played = backend.take_played();
        let gain = volume_position_to_gain(1.0);
        assert!(played.len() / 2 >= cue.len());
        for (index, &sample) in cue.iter().enumerate() {
            assert_eq!(played[index * 2], sample * gain, "frame {index}");
        }

        // A device held up past what was queued ran dry, and says so: the
        // first time at once, then together with what follows, at most
        // every interval.
        for _ in 0..2 {
            assert!(serve(&mut device, &mut mixing, now, &mut None));
            backend.advance(2_400);
        }
        assert!(serve(&mut device, &mut mixing, now, &mut None));
        assert_eq!(device.underflow_seen, 2 * 480 * 2);
        let dropouts = mixing.dropouts.flush().expect("the second dropout");
        assert_eq!(dropouts.count, 1);
        assert_eq!(dropouts.lost_ms(), 10);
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
