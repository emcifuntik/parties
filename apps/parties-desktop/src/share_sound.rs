//! The sound of a shared screen or window: the capture of the system
//! (`parties_audio::system_capture`: WASAPI process loopback on Windows,
//! ScreenCaptureKit on macOS)
//! joined to the seam the engine starts and stops with a share
//! (`parties_video::stream_audio`).
//!
//! The capture calls back on its own thread with what there is to hear and
//! says nothing while there is nothing; the seam is a queue the engine cuts
//! into frames of 20 ms. Two things happen between them here:
//!
//! - When the capture says that silence began, one frame of silence is
//!   handed on. What was left of the last frame is sent with it, and is not
//!   joined to the sound that comes after the pause.
//! - When the capture ends by itself (the shared window's process exited,
//!   the system took the stream away), the queue is closed. The share goes
//!   on without its sound.
//!
//! Both callbacks run on the capture thread, one after the other, so the
//! lock between them is never waited for.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use parties_audio::system_capture::{self, CaptureEvent, CaptureScope, SystemCaptureError};
use parties_video::stream_audio::{
    STREAM_AUDIO_CHANNELS, STREAM_AUDIO_RATE, StreamAudioCapture, StreamAudioError,
    StreamAudioProvider, StreamAudioScope, StreamAudioSink, held_capture,
};

/// The frames of silence handed on when a pause begins: 20 ms, one frame of
/// the encoder, so that whatever part of a frame was waiting is sent.
const PAUSE_FRAMES: usize = STREAM_AUDIO_RATE as usize / 50;

/// The silence handed on when a pause begins.
const PAUSE: [f32; PAUSE_FRAMES * STREAM_AUDIO_CHANNELS] =
    [0.0; PAUSE_FRAMES * STREAM_AUDIO_CHANNELS];

/// The sound of the system as the sound of a share.
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemStreamAudio;

impl StreamAudioProvider for SystemStreamAudio {
    fn backend(&self) -> &'static str {
        if cfg!(target_os = "macos") {
            "ScreenCaptureKit"
        } else {
            "WASAPI process loopback"
        }
    }

    fn start(
        &self,
        scope: StreamAudioScope,
        sink: StreamAudioSink,
    ) -> Result<Box<dyn StreamAudioCapture>, StreamAudioError> {
        let sound = Arc::new(Mutex::new(Some(sink)));
        let events = Arc::clone(&sound);
        let capture = system_capture::start_with_events(
            capture_scope(scope),
            move |block: &[f32]| {
                if let Some(sink) = lock(&sound).as_mut() {
                    sink.push(block);
                }
            },
            move |event| match event {
                CaptureEvent::Silence => {
                    if let Some(sink) = lock(&events).as_mut() {
                        sink.push(&PAUSE);
                    }
                }
                // Dropping the writing end tells the engine that nothing
                // more comes.
                CaptureEvent::Ended(_) => drop(lock(&events).take()),
                // A break in the capture's clock: the next block follows
                // at once, and a frame that straddles it is one click.
                _ => {}
            },
        )
        .map_err(stream_error)?;
        Ok(held_capture(scope, capture))
    }
}

/// The queue of a capture. A callback that panicked left it whole: it holds
/// no invariant a panic could break.
fn lock(sound: &Mutex<Option<StreamAudioSink>>) -> MutexGuard<'_, Option<StreamAudioSink>> {
    sound.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What the capture is asked for, for what a share carries.
const fn capture_scope(scope: StreamAudioScope) -> CaptureScope {
    match scope {
        StreamAudioScope::System => CaptureScope::System,
        StreamAudioScope::ProcessTree { process_id } => CaptureScope::ProcessTree { process_id },
    }
}

/// Why the capture did not start, as the engine tells the user: that this
/// system cannot do it, or what failed.
fn stream_error(error: SystemCaptureError) -> StreamAudioError {
    match error {
        SystemCaptureError::Unsupported(_) => StreamAudioError::Unsupported,
        other => StreamAudioError::Failed(other.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use parties_audio::system_capture::Unsupported;

    use super::*;

    #[test]
    fn a_screen_takes_the_system_and_a_window_its_process_tree() {
        assert_eq!(
            capture_scope(StreamAudioScope::System),
            CaptureScope::System
        );
        assert_eq!(
            capture_scope(StreamAudioScope::ProcessTree { process_id: 4242 }),
            CaptureScope::ProcessTree { process_id: 4242 }
        );
    }

    #[test]
    fn a_system_that_cannot_capture_is_told_apart_from_a_failure() {
        assert_eq!(
            stream_error(SystemCaptureError::Unsupported(Unsupported::Platform)),
            StreamAudioError::Unsupported
        );
        let failed = stream_error(SystemCaptureError::NoSuchProcess { process_id: 7 });
        assert!(matches!(failed, StreamAudioError::Failed(text) if text.contains('7')));
    }

    #[test]
    fn a_pause_is_one_frame_of_the_encoder() {
        assert_eq!(PAUSE.len(), 960 * 2);
        assert!(PAUSE.iter().all(|sample| *sample == 0.0));
    }
}
