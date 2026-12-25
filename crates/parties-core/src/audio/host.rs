//! Where the audio devices come from: the seam to the platform
//! (`docs/architecture/08-client-design.md` sections 2 and 4).
//!
//! The engine talks to devices through [`AudioBackend`], the trait of
//! `parties-audio`. The shell supplies the backend of the operating system
//! (`parties_audio::device::cpal_backend::CpalBackend`); a client without
//! a shell, and every test, runs on a synthetic one
//! ([`VirtualBackend`]): a microphone that captures what it is fed and
//! speakers that keep what they are given, with no hardware behind them.
//!
//! A backend may hold handles that must stay on the thread that made them,
//! so the platform does not hand over a backend but a way to make one
//! ([`AudioHostFactory`]). The engine calls it on the thread that owns the
//! devices from then on.

use core::time::Duration;

use parties_audio::constants::SAMPLE_RATE;
use parties_audio::device::virtual_device::VirtualBackend;
use parties_audio::device::{
    AudioBackend, CaptureStream, DeviceChoice, DeviceError, DeviceList, Direction, PlaybackStream,
};

/// The most frames a synthetic device moves in one go: 100 ms, the length
/// of the ring between a device and the audio worker. Time beyond that
/// passed while the thread that paces it was held up, and is skipped.
const MAX_PACED_FRAMES: u64 = SAMPLE_RATE as u64 / 10;

/// Makes the [`AudioHost`] of an engine, on the thread that will own it.
pub type AudioHostFactory = Box<dyn FnOnce() -> AudioHost + Send>;

/// The audio devices an engine runs on.
pub struct AudioHost {
    pub(crate) backend: Box<dyn AudioBackend>,
    /// For devices without a clock of their own: lets that much time pass
    /// on them.
    pub(crate) pace: Option<Box<dyn FnMut(Duration)>>,
}

impl core::fmt::Debug for AudioHost {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("AudioHost")
            .field("paced", &self.pace.is_some())
            .finish_non_exhaustive()
    }
}

impl AudioHost {
    /// Devices that run by themselves: their callbacks fire in real time.
    /// This is what a shell passes, around the backend of the operating
    /// system.
    #[must_use]
    pub fn devices(backend: impl AudioBackend + 'static) -> Self {
        Self {
            backend: Box::new(backend),
            pace: None,
        }
    }

    /// Synthetic devices. A [`VirtualBackend`] has no clock: the engine
    /// lets real time pass on it while its streams run, at 48 kHz. The
    /// caller keeps a clone to feed the microphone
    /// ([`VirtualBackend::feed_capture`]), to read what was played
    /// ([`VirtualBackend::take_played`]), and to plug devices in and out.
    #[must_use]
    pub fn synthetic(backend: VirtualBackend) -> Self {
        let clock = backend.clone();
        let mut elapsed_total = Duration::ZERO;
        let mut advanced = 0u64;
        Self {
            backend: Box::new(backend),
            pace: Some(Box::new(move |elapsed| {
                elapsed_total = elapsed_total.saturating_add(elapsed);
                // Frames are counted from the total, so that rounding never
                // adds up to drift.
                let due =
                    u64::try_from(elapsed_total.as_micros() * u128::from(SAMPLE_RATE) / 1_000_000)
                        .unwrap_or(u64::MAX);
                let frames = due.saturating_sub(advanced).min(MAX_PACED_FRAMES);
                advanced = due;
                if frames > 0 {
                    // At most 4,800: it fits any `usize`.
                    clock.advance(frames as usize);
                }
            })),
        }
    }

    /// A microphone that hears nothing and speakers nobody listens to: the
    /// devices of a client without a user, and what the engine falls back
    /// to when the platform names none.
    #[must_use]
    pub fn silent() -> Self {
        Self::synthetic(VirtualBackend::null())
    }
}

/// The backend of a host, as the device manager of `parties-audio` wants
/// it: a type that implements the trait.
pub(crate) struct HostBackend(pub Box<dyn AudioBackend>);

impl AudioBackend for HostBackend {
    fn devices(&self, direction: Direction) -> Result<DeviceList, DeviceError> {
        self.0.devices(direction)
    }

    fn open_capture(&mut self, choice: &DeviceChoice) -> Result<CaptureStream, DeviceError> {
        self.0.open_capture(choice)
    }

    fn open_playback(&mut self, choice: &DeviceChoice) -> Result<PlaybackStream, DeviceError> {
        self.0.open_playback(choice)
    }

    fn has_news(&self) -> bool {
        self.0.has_news()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_synthetic_host_moves_real_time_into_frames_without_drift() {
        let backend = VirtualBackend::null();
        let mut host = AudioHost::synthetic(backend.clone());
        let mut capture = host
            .backend
            .open_capture(&DeviceChoice::Default)
            .expect("the virtual microphone opens");
        capture.stream.start().expect("it starts");
        let pace = host.pace.as_mut().expect("a synthetic host is paced");

        // 1,000 steps of a third of a millisecond are a third of a second:
        // 16,000 frames, read as they come.
        let mut frames = 0;
        let mut block = [0.0_f32; 4_800];
        for _ in 0..1_000 {
            pace(Duration::from_nanos(333_333));
            frames += capture.samples.read(&mut block);
        }
        assert!((15_999..=16_000).contains(&frames), "{frames} frames");

        // A stall is not caught up with: at most 100 ms pass at once.
        pace(Duration::from_secs(30));
        assert_eq!(capture.samples.read(&mut block), 4_800);
        pace(Duration::from_millis(10));
        assert_eq!(capture.samples.read(&mut block), 480);
    }
}
