//! The real devices, through `cpal`: WASAPI in shared mode on Windows,
//! CoreAudio on Apple systems.
//!
//! # What a callback does
//!
//! The capture callback converts each frame of the device to one mono
//! `f32` sample (the mean of its channels) and writes it to the ring. The
//! playback callback reads stereo frames from the ring and writes them to
//! the first two channels of the device (their mean, on a mono device),
//! silence to the rest, and silence for frames the ring does not have.
//! Both count themselves in the [`StreamHealth`] of the stream. That is
//! arithmetic and atomics: no allocation, no lock, no system call.
//!
//! Two things happen on a callback thread outside that rule, and neither
//! in steady state:
//!
//! - The **first** call of a callback raises the priority of its thread
//!   (one system call), as the C++ did when a device started. `cpal` can
//!   do it itself, but only through a dependency whose licence this
//!   workspace does not take.
//! - The error callback of `cpal` runs on the same thread. It stores one
//!   atomic; the error value `cpal` built is freed there.
//!
//! # Formats
//!
//! WASAPI converts whatever a **playback** stream is given, so playback is
//! opened at 48 kHz in stereo wherever the device lists that. A
//! **capture** stream must use what the device runs at: 48 kHz is taken
//! when listed, otherwise the default format of the device, and the audio
//! worker converts ([`crate::resample`]). Sample formats other than
//! 32-bit float are converted in the callback.
//!
//! # The default device
//!
//! A stream opened on [`DeviceChoice::Default`] does not move by itself
//! when the system default changes: `cpal` reports the stream as
//! invalidated (or as lost, when no device is left), and the owner opens
//! the default device again ([`super::manager`]).

use std::str::FromStr;
use std::sync::Arc;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, Sample, SampleFormat, SizedSample};

use super::{
    AudioBackend, AudioStream, CaptureStream, DeviceChoice, DeviceError, DeviceId, DeviceInfo,
    DeviceList, Direction, PlaybackStream, StreamHealth, StreamStatus, ring_capacity,
};
use crate::constants::SAMPLE_RATE;
use crate::ring::{SampleConsumer, SampleProducer, sample_ring};

/// A format a device offers, reduced to what the choice depends on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FormatRange {
    /// The number of channels.
    pub channels: u16,
    /// The lowest sample rate.
    pub min_rate: u32,
    /// The highest sample rate.
    pub max_rate: u32,
    /// The samples are 32-bit floats: no conversion.
    pub float32: bool,
    /// The sample format is one the callbacks convert.
    pub usable: bool,
}

/// Picks, from the formats a device offers, the one to open at 48 kHz:
/// the index of the best range that contains 48 kHz and whose sample
/// format is usable. 32-bit float is preferred; then, for capture, the
/// fewest channels, and for playback stereo, then more channels, then
/// mono. `None` when no usable range contains 48 kHz: the caller takes
/// the default format of the device.
#[must_use]
pub fn pick_format(candidates: &[FormatRange], direction: Direction) -> Option<usize> {
    let channel_rank = |channels: u16| -> u32 {
        match direction {
            Direction::Capture => u32::from(channels),
            Direction::Playback => match channels {
                2 => 0,
                1 => u32::from(u16::MAX),
                more => u32::from(more),
            },
        }
    };
    candidates
        .iter()
        .enumerate()
        .filter(|(_, range)| {
            range.usable
                && range.channels > 0
                && (range.min_rate..=range.max_rate).contains(&SAMPLE_RATE)
        })
        .min_by_key(|(_, range)| (!range.float32, channel_rank(range.channels)))
        .map(|(index, _)| index)
}

const fn usable_format(format: SampleFormat) -> bool {
    matches!(
        format,
        SampleFormat::F32
            | SampleFormat::F64
            | SampleFormat::I8
            | SampleFormat::I16
            | SampleFormat::I32
            | SampleFormat::U8
            | SampleFormat::U16
    )
}

fn device_error(error: &cpal::Error, device: &DeviceId) -> DeviceError {
    match error.kind() {
        cpal::ErrorKind::DeviceNotAvailable => DeviceError::NotFound(device.clone()),
        cpal::ErrorKind::UnsupportedConfig => DeviceError::UnsupportedFormat(error.to_string()),
        _ => DeviceError::Backend(error.to_string()),
    }
}

/// Raises the priority of the thread it is first called on, once.
struct RaisePriority {
    done: bool,
}

impl RaisePriority {
    const fn new() -> Self {
        Self { done: false }
    }

    fn once(&mut self) {
        if !self.done {
            self.done = true;
            // `ThreadPriority::Max` is `THREAD_PRIORITY_HIGHEST` on
            // Windows: what `set_current_thread_highest_priority` asked
            // for. A refusal is not worth breaking the stream over.
            let _ =
                thread_priority::set_current_thread_priority(thread_priority::ThreadPriority::Max);
        }
    }
}

/// What the error callback of `cpal` does: one atomic.
fn record_error(health: &StreamHealth, error: &cpal::Error) {
    match error.kind() {
        cpal::ErrorKind::Xrun => health.note_xrun(),
        cpal::ErrorKind::RealtimeDenied => {}
        cpal::ErrorKind::DeviceNotAvailable => health.set_status(StreamStatus::Lost),
        cpal::ErrorKind::StreamInvalidated | cpal::ErrorKind::DeviceChanged => {
            health.set_status(StreamStatus::Invalidated);
        }
        _ => health.set_status(StreamStatus::Failed),
    }
}

fn build_capture<T>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    mut sink: SampleProducer,
    health: Arc<StreamHealth>,
) -> Result<cpal::Stream, cpal::Error>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    let channels = usize::from(config.channels).max(1);
    let scale = 1.0 / channels as f32;
    let error_health = Arc::clone(&health);
    let mut priority = RaisePriority::new();
    device.build_input_stream(
        config,
        move |data: &[T], _: &cpal::InputCallbackInfo| {
            priority.once();
            health.note_callback();
            let frames = data.len() / channels;
            sink.write_from_iter(
                frames,
                data.chunks_exact(channels).map(|frame| {
                    let mut sum = 0.0_f32;
                    for &sample in frame {
                        sum += f32::from_sample(sample);
                    }
                    sum * scale
                }),
            );
        },
        move |error| record_error(&error_health, &error),
        None,
    )
}

fn build_playback<T>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    mut source: SampleConsumer,
    health: Arc<StreamHealth>,
) -> Result<cpal::Stream, cpal::Error>
where
    T: SizedSample + FromSample<f32>,
{
    let channels = usize::from(config.channels).max(1);
    let error_health = Arc::clone(&health);
    let mut priority = RaisePriority::new();
    device.build_output_stream(
        config,
        move |output: &mut [T], _: &cpal::OutputCallbackInfo| {
            priority.once();
            health.note_callback();
            let frames = output.len() / channels;
            let got = source.read_stereo_frames(frames, |index, left, right| {
                let frame = &mut output[index * channels..(index + 1) * channels];
                if let [only] = frame {
                    *only = T::from_sample((left + right) * 0.5);
                } else {
                    frame[0] = T::from_sample(left);
                    frame[1] = T::from_sample(right);
                    for extra in &mut frame[2..] {
                        *extra = T::EQUILIBRIUM;
                    }
                }
            });
            if got < frames {
                for sample in &mut output[got * channels..] {
                    *sample = T::EQUILIBRIUM;
                }
                source.note_underflow((frames - got) * 2);
            }
        },
        move |error| record_error(&error_health, &error),
        None,
    )
}

/// Calls a generic builder with the sample type of a format.
macro_rules! for_format {
    ($format:expr, $builder:ident, $($argument:expr),+) => {
        match $format {
            SampleFormat::F32 => $builder::<f32>($($argument),+),
            SampleFormat::F64 => $builder::<f64>($($argument),+),
            SampleFormat::I8 => $builder::<i8>($($argument),+),
            SampleFormat::I16 => $builder::<i16>($($argument),+),
            SampleFormat::I32 => $builder::<i32>($($argument),+),
            SampleFormat::U8 => $builder::<u8>($($argument),+),
            SampleFormat::U16 => $builder::<u16>($($argument),+),
            _ => Err(cpal::Error::new(cpal::ErrorKind::UnsupportedConfig)),
        }
    };
}

struct CpalStream {
    stream: cpal::Stream,
    device: DeviceInfo,
    health: Arc<StreamHealth>,
}

impl AudioStream for CpalStream {
    fn device(&self) -> &DeviceInfo {
        &self.device
    }

    fn start(&mut self) -> Result<(), DeviceError> {
        self.stream
            .play()
            .map_err(|error| device_error(&error, &self.device.id))
    }

    fn stop(&mut self) -> Result<(), DeviceError> {
        self.stream
            .pause()
            .map_err(|error| device_error(&error, &self.device.id))
    }

    fn health(&self) -> &Arc<StreamHealth> {
        &self.health
    }
}

/// The audio system of the machine.
pub struct CpalBackend {
    host: cpal::Host,
}

impl core::fmt::Debug for CpalBackend {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("CpalBackend").finish_non_exhaustive()
    }
}

impl Default for CpalBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl CpalBackend {
    /// The default audio system of the platform.
    #[must_use]
    pub fn new() -> Self {
        Self {
            host: cpal::default_host(),
        }
    }

    fn info(device: &cpal::Device) -> Option<DeviceInfo> {
        let id = device.id().ok()?.to_string();
        let name = device.description().map_or_else(
            |_| device.to_string(),
            |description| description.name().to_owned(),
        );
        Some(DeviceInfo::new(id, name))
    }

    fn resolve(
        &self,
        direction: Direction,
        choice: &DeviceChoice,
    ) -> Result<(cpal::Device, DeviceInfo), DeviceError> {
        let device = match choice {
            DeviceChoice::Default => match direction {
                Direction::Capture => self.host.default_input_device(),
                Direction::Playback => self.host.default_output_device(),
            }
            .ok_or(DeviceError::NoDevice(direction))?,
            DeviceChoice::Specific(id) => cpal::DeviceId::from_str(&id.0)
                .ok()
                .and_then(|parsed| self.host.device_by_id(&parsed))
                .ok_or_else(|| DeviceError::NotFound(id.clone()))?,
        };
        let info = Self::info(&device).ok_or(DeviceError::NoDevice(direction))?;
        Ok((device, info))
    }

    /// The format to open a device with: 48 kHz where the device lists
    /// it, its default format otherwise.
    fn format(
        device: &cpal::Device,
        info: &DeviceInfo,
        direction: Direction,
    ) -> Result<(cpal::StreamConfig, SampleFormat), DeviceError> {
        let listed: Vec<cpal::SupportedStreamConfigRange> = match direction {
            Direction::Capture => device.supported_input_configs().map(Iterator::collect),
            Direction::Playback => device.supported_output_configs().map(Iterator::collect),
        }
        .unwrap_or_default();
        let candidates: Vec<FormatRange> = listed
            .iter()
            .map(|range| FormatRange {
                channels: range.channels(),
                min_rate: range.min_sample_rate(),
                max_rate: range.max_sample_rate(),
                float32: range.sample_format() == SampleFormat::F32,
                usable: usable_format(range.sample_format()),
            })
            .collect();
        if let Some(index) = pick_format(&candidates, direction) {
            let range = &listed[index];
            return Ok((
                cpal::StreamConfig {
                    channels: range.channels(),
                    sample_rate: SAMPLE_RATE,
                    buffer_size: cpal::BufferSize::Default,
                },
                range.sample_format(),
            ));
        }
        let default = match direction {
            Direction::Capture => device.default_input_config(),
            Direction::Playback => device.default_output_config(),
        }
        .map_err(|error| device_error(&error, &info.id))?;
        if !usable_format(default.sample_format()) {
            return Err(DeviceError::UnsupportedFormat(format!(
                "{:?} samples",
                default.sample_format()
            )));
        }
        Ok((
            cpal::StreamConfig {
                channels: default.channels(),
                sample_rate: default.sample_rate(),
                buffer_size: cpal::BufferSize::Default,
            },
            default.sample_format(),
        ))
    }
}

impl AudioBackend for CpalBackend {
    fn devices(&self, direction: Direction) -> Result<DeviceList, DeviceError> {
        let unknown = DeviceId::new("");
        let (devices, default): (Vec<DeviceInfo>, _) = match direction {
            Direction::Capture => (
                self.host
                    .input_devices()
                    .map_err(|error| device_error(&error, &unknown))?
                    .filter_map(|device| Self::info(&device))
                    .collect(),
                self.host.default_input_device(),
            ),
            Direction::Playback => (
                self.host
                    .output_devices()
                    .map_err(|error| device_error(&error, &unknown))?
                    .filter_map(|device| Self::info(&device))
                    .collect(),
                self.host.default_output_device(),
            ),
        };
        Ok(DeviceList {
            devices,
            default: default
                .and_then(|device| Self::info(&device))
                .map(|info| info.id),
        })
    }

    fn open_capture(&mut self, choice: &DeviceChoice) -> Result<CaptureStream, DeviceError> {
        let (device, info) = self.resolve(Direction::Capture, choice)?;
        let (config, format) = Self::format(&device, &info, Direction::Capture)?;
        let sample_rate = config.sample_rate;
        let (producer, consumer) = sample_ring(ring_capacity(sample_rate, 1));
        let health = Arc::new(StreamHealth::default());
        let stream = for_format!(
            format,
            build_capture,
            &device,
            config,
            producer,
            Arc::clone(&health)
        )
        .map_err(|error| device_error(&error, &info.id))?;
        Ok(CaptureStream {
            stream: Box::new(CpalStream {
                stream,
                device: info,
                health,
            }),
            samples: consumer,
            sample_rate,
        })
    }

    fn open_playback(&mut self, choice: &DeviceChoice) -> Result<PlaybackStream, DeviceError> {
        let (device, info) = self.resolve(Direction::Playback, choice)?;
        let (config, format) = Self::format(&device, &info, Direction::Playback)?;
        let sample_rate = config.sample_rate;
        let (producer, consumer) = sample_ring(ring_capacity(sample_rate, 2));
        let health = Arc::new(StreamHealth::default());
        let stream = for_format!(
            format,
            build_playback,
            &device,
            config,
            consumer,
            Arc::clone(&health)
        )
        .map_err(|error| device_error(&error, &info.id))?;
        // WASAPI says its period; a host that cannot say leaves it unknown.
        let period_frames = stream.buffer_size().ok().filter(|&frames| frames > 0);
        Ok(PlaybackStream {
            stream: Box::new(CpalStream {
                stream,
                device: info,
                health,
            }),
            samples: producer,
            sample_rate,
            period_frames,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn range(channels: u16, min_rate: u32, max_rate: u32, float32: bool) -> FormatRange {
        FormatRange {
            channels,
            min_rate,
            max_rate,
            float32,
            usable: true,
        }
    }

    #[test]
    fn a_microphone_is_opened_at_48_khz_with_the_fewest_channels() {
        let candidates = [
            range(2, 48_000, 48_000, true),
            range(1, 48_000, 48_000, true),
            range(1, 44_100, 44_100, true),
        ];
        assert_eq!(pick_format(&candidates, Direction::Capture), Some(1));
    }

    #[test]
    fn float_samples_are_preferred_over_fewer_channels() {
        let candidates = [
            range(1, 8_000, 96_000, false),
            range(2, 8_000, 96_000, true),
        ];
        assert_eq!(pick_format(&candidates, Direction::Capture), Some(1));
    }

    #[test]
    fn speakers_are_opened_in_stereo_then_wider_then_mono() {
        let candidates = [
            range(1, 48_000, 48_000, true),
            range(6, 48_000, 48_000, true),
            range(2, 44_100, 192_000, true),
        ];
        assert_eq!(pick_format(&candidates, Direction::Playback), Some(2));
        assert_eq!(pick_format(&candidates[..2], Direction::Playback), Some(1));
        assert_eq!(pick_format(&candidates[..1], Direction::Playback), Some(0));
    }

    #[test]
    fn a_device_without_48_khz_gets_its_default_format() {
        // A hands-free headset: 16 kHz only.
        let candidates = [range(1, 16_000, 16_000, true)];
        assert_eq!(pick_format(&candidates, Direction::Capture), None);
        assert_eq!(pick_format(&[], Direction::Playback), None);
    }

    #[test]
    fn formats_the_callbacks_cannot_convert_are_passed_over() {
        let mut odd = range(1, 48_000, 48_000, false);
        odd.usable = false;
        assert_eq!(pick_format(&[odd], Direction::Capture), None);
        assert_eq!(
            pick_format(&[odd, range(2, 48_000, 48_000, false)], Direction::Capture),
            Some(1)
        );
        assert!(usable_format(SampleFormat::F32));
        assert!(usable_format(SampleFormat::I16));
        assert!(!usable_format(SampleFormat::I24));
    }
}
