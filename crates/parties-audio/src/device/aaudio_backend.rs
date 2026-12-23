//! The devices of an Android phone, through AAudio.
//!
//! Both streams are opened for a call: the microphone with the preset
//! `VoiceCommunication`, which is what turns on the echo cancellation and
//! the noise suppression the system has, and the speakers with the usage
//! `VoiceCommunication` and the content `Speech`, so that the sound goes
//! where calls go and is what the echo is cancelled against. Which device
//! that is, the mode of the phone and the permission for the microphone are
//! not AAudio's matter but Java's: [`super::call`].
//!
//! # Formats
//!
//! 48 kHz, 32-bit float, one channel in and two out. Asked for exactly, a
//! stream has that format or does not open; the system converts for the
//! device. The rate and the channels are read back all the same, and a
//! callback goes by the channels of its stream.
//!
//! # What a callback does
//!
//! It moves samples between the device and the ring, by the code every
//! backend shares (`callback`), on a thread AAudio made for it. The error
//! callback stores one atomic.
//!
//! # A device that changes
//!
//! AAudio disconnects a stream when the route of the call moves away from
//! its device. That is [`StreamStatus::Invalidated`]: the owner opens the
//! stream again ([`super::manager`]), and it opens where the call is now.
//! The route moves some time after it was asked for, so this happens to a
//! stream that was opened and not started yet as well.

#![allow(unsafe_code)]

use core::ffi::c_void;
use core::mem::ManuallyDrop;
use core::time::Duration;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;

use ndk::audio::{
    AudioCallbackResult, AudioContentType, AudioDirection, AudioError, AudioFormat,
    AudioInputPreset, AudioPerformanceMode, AudioSharingMode, AudioStream as NdkStream,
    AudioStreamBuilder, AudioStreamState, AudioUsage,
};

use super::call::{CallAudio, CallHold, CallRouter};
use super::{
    AudioBackend, AudioStream, CaptureStream, DeviceChoice, DeviceError, DeviceInfo, DeviceList,
    Direction, PlaybackStream, StreamHealth, StreamStatus, callback, ring_capacity,
};
use crate::constants::SAMPLE_RATE;
use crate::ring::sample_ring;

/// How long a stream is left alone between its stop and its close. AAudio
/// says that no callback comes after the close, but Oboe, Google's library
/// on top of it, saw some come late, and waits this long.
const CLOSE_DELAY: Duration = Duration::from_millis(10);

/// How many bursts the buffer of a playback stream holds, which is the most
/// AAudio asks for at once. The worker keeps two periods ahead of the device
/// ([`playback_target_frames`](crate::worker::playback_target_frames)) and a
/// stream starts with three queued
/// ([`START_LEAD_PERIODS`](super::START_LEAD_PERIODS)), a burst being the
/// period. With more the ring runs dry whenever AAudio fills up; with one
/// burst nothing covers a callback that comes late.
const PLAYBACK_BUFFER_BURSTS: i32 = 2;

/// Why a stream could not be opened, started or stopped.
fn device_error(error: AudioError) -> DeviceError {
    match error {
        AudioError::InvalidFormat | AudioError::InvalidRate => {
            DeviceError::UnsupportedFormat(error.to_string())
        }
        _ => DeviceError::Backend(format!("AAudio: {error}")),
    }
}

/// What the error callback of a stream records.
fn status_of(error: AudioError) -> StreamStatus {
    match error {
        AudioError::Disconnected => StreamStatus::Invalidated,
        _ => StreamStatus::Failed,
    }
}

/// The channels of `stream`, and how many samples `frames` frames of it are.
fn samples_of(stream: &NdkStream, frames: i32) -> (usize, usize) {
    let channels = usize::try_from(stream.channel_count()).unwrap_or(0);
    (channels, usize::try_from(frames).unwrap_or(0) * channels)
}

/// What both directions ask for.
fn builder(health: &Arc<StreamHealth>) -> Result<AudioStreamBuilder, DeviceError> {
    let health = Arc::clone(health);
    Ok(AudioStreamBuilder::new()
        .map_err(device_error)?
        .sample_rate(SAMPLE_RATE as i32)
        .format(AudioFormat::PCM_Float)
        .sharing_mode(AudioSharingMode::Shared)
        .performance_mode(AudioPerformanceMode::LowLatency)
        .error_callback(Box::new(move |_, error| {
            health.set_status(status_of(error));
        })))
}

/// Closes a stream that is stopped. The `Drop` of `ndk` frees the callbacks
/// after the close, and panics when the close fails. In the sources of
/// Android 10 and 14 that is the close from a callback, which this is not,
/// and in those of 10 a stream the system no longer knows. It costs a line
/// in the log and not the thread of the devices.
fn close(stream: NdkStream) {
    if catch_unwind(AssertUnwindSafe(|| drop(stream))).is_err() {
        tracing::warn!("AAudio did not close a stream");
    }
}

/// Whether the device of `stream` went away. Waiting for no time is how
/// AAudio brings the state up to date.
fn is_disconnected(stream: &NdkStream) -> bool {
    let state = stream
        .wait_for_state_change(AudioStreamState::Unknown, 0)
        .unwrap_or_else(|_| stream.state());
    state == AudioStreamState::Disconnected
}

/// Lets AAudio ask for [`PLAYBACK_BUFFER_BURSTS`] at once at the most. The
/// system may take another size or refuse; the stream plays all the same.
/// Nothing is read from the answer: `ndk` 0.9 takes every size for an error.
fn bound_buffer(stream: &NdkStream) {
    let burst = stream.frames_per_burst();
    if burst > 0 {
        let _ = stream.set_buffer_size_in_frames(burst.saturating_mul(PLAYBACK_BUFFER_BURSTS));
    }
}

/// Opens the stream and reads its rate back. The callbacks take the samples
/// for 32-bit floats, so a stream of another format is closed again here,
/// before it can be started.
fn open(builder: AudioStreamBuilder) -> Result<(NdkStream, u32), DeviceError> {
    let stream = builder.open_stream().map_err(device_error)?;
    let format = stream.format();
    if format != AudioFormat::PCM_Float {
        close(stream);
        return Err(DeviceError::UnsupportedFormat(format!("{format:?}")));
    }
    let rate = stream.sample_rate();
    match u32::try_from(rate) {
        Ok(known) if known > 0 => Ok((stream, known)),
        _ => {
            close(stream);
            Err(DeviceError::UnsupportedFormat(format!("{rate} Hz")))
        }
    }
}

/// An open stream of the call. Dropped, it stops and closes, and then it
/// lets go of the call, which so never ends under an open stream.
struct CallStream {
    /// Taken out once, when this is dropped.
    stream: ManuallyDrop<NdkStream>,
    device: DeviceInfo,
    health: Arc<StreamHealth>,
    _call: CallHold,
}

impl Drop for CallStream {
    fn drop(&mut self) {
        // A stream that is disconnected may refuse the stop. It calls nobody.
        let _ = self.stream.request_stop();
        std::thread::sleep(CLOSE_DELAY);
        // SAFETY: the stream is taken only here, in the `drop` that runs once,
        // and nothing uses the field after it.
        close(unsafe { ManuallyDrop::take(&mut self.stream) });
    }
}

impl AudioStream for CallStream {
    fn device(&self) -> &DeviceInfo {
        &self.device
    }

    fn start(&mut self) -> Result<(), DeviceError> {
        let result = self.stream.request_start().map_err(device_error);
        let disconnected = result.is_err() && is_disconnected(&self.stream);
        self.health.started(result, disconnected)
    }

    fn stop(&mut self) -> Result<(), DeviceError> {
        self.stream.request_stop().map_err(device_error)
    }

    fn health(&self) -> &Arc<StreamHealth> {
        &self.health
    }
}

/// The sound of the phone.
#[derive(Debug)]
pub struct AaudioBackend {
    router: CallRouter,
}

impl AaudioBackend {
    /// The sound of the phone, whose call is `call`'s.
    #[must_use]
    pub fn new(call: impl CallAudio + 'static) -> Self {
        Self {
            router: CallRouter::new(call),
        }
    }
}

impl AudioBackend for AaudioBackend {
    fn devices(&self, direction: Direction) -> Result<DeviceList, DeviceError> {
        self.router.devices(direction)
    }

    fn open_capture(&mut self, choice: &DeviceChoice) -> Result<CaptureStream, DeviceError> {
        let (device, call) = self.router.enter_capture(choice)?;
        let health = Arc::new(StreamHealth::default());
        let (mut sink, samples) = sample_ring(ring_capacity(SAMPLE_RATE, 1));
        let callback_health = Arc::clone(&health);
        let builder = builder(&health)?
            .direction(AudioDirection::Input)
            .input_preset(AudioInputPreset::VoiceCommunication)
            .channel_count(1)
            .data_callback(Box::new(
                move |stream: &NdkStream, audio: *mut c_void, frames: i32| {
                    let (channels, count) = samples_of(stream, frames);
                    if count > 0 {
                        // SAFETY: AAudio passes a buffer that holds `frames`
                        // frames of the stream and is nobody else's until the
                        // callback returns. The stream was checked to have
                        // 32-bit floats before it was started (`open`).
                        let data = unsafe {
                            core::slice::from_raw_parts(audio.cast::<f32>().cast_const(), count)
                        };
                        callback::capture(data, channels, &mut sink, &callback_health, |s| s);
                    }
                    AudioCallbackResult::Continue
                },
            ));
        let (stream, sample_rate) = open(builder)?;
        Ok(CaptureStream {
            stream: Box::new(CallStream {
                stream: ManuallyDrop::new(stream),
                device,
                health,
                _call: call,
            }),
            samples,
            sample_rate,
        })
    }

    fn open_playback(&mut self, choice: &DeviceChoice) -> Result<PlaybackStream, DeviceError> {
        let (device, call) = self.router.enter_playback(choice)?;
        let health = Arc::new(StreamHealth::default());
        let (samples, mut source) = sample_ring(ring_capacity(SAMPLE_RATE, 2));
        let callback_health = Arc::clone(&health);
        let builder = builder(&health)?
            .direction(AudioDirection::Output)
            .usage(AudioUsage::VoiceCommunication)
            .content_type(AudioContentType::Speech)
            .channel_count(2)
            .data_callback(Box::new(
                move |stream: &NdkStream, audio: *mut c_void, frames: i32| {
                    let (channels, count) = samples_of(stream, frames);
                    if count > 0 {
                        // SAFETY: AAudio passes a buffer with room for
                        // `frames` frames of the stream, which is nobody
                        // else's until the callback returns; what it holds
                        // before is some float. The stream was checked to have
                        // 32-bit floats before it was started (`open`).
                        let output =
                            unsafe { core::slice::from_raw_parts_mut(audio.cast::<f32>(), count) };
                        callback::playback(output, channels, &mut source, &callback_health, |s| s);
                    }
                    AudioCallbackResult::Continue
                },
            ));
        let (stream, sample_rate) = open(builder)?;
        bound_buffer(&stream);
        let period_frames = u32::try_from(stream.frames_per_burst())
            .ok()
            .filter(|&frames| frames > 0);
        Ok(PlaybackStream {
            stream: Box::new(CallStream {
                stream: ManuallyDrop::new(stream),
                device,
                health,
                _call: call,
            }),
            samples,
            sample_rate,
            period_frames,
        })
    }
}
