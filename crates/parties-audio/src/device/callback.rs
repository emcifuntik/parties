//! What the callback of a device does with its samples, for every backend
//! and every type of sample: the contract of a stream
//! ([`super`]) in two functions. Arithmetic and atomics alone: no
//! allocation, no lock, no log, no system call.

use super::StreamHealth;
use crate::ring::{SampleConsumer, SampleProducer};

/// Takes what a microphone gave: `data` has frames of `channels` samples,
/// each frame becomes one mono sample, the mean of its channels.
pub(super) fn capture<T: Copy>(
    data: &[T],
    channels: usize,
    sink: &mut SampleProducer,
    health: &StreamHealth,
    to_float: impl Fn(T) -> f32,
) {
    health.note_callback();
    let channels = channels.max(1);
    let scale = 1.0 / channels as f32;
    sink.write_from_iter(
        data.len() / channels,
        data.chunks_exact(channels).map(|frame| {
            let mut sum = 0.0_f32;
            for &sample in frame {
                sum += to_float(sample);
            }
            sum * scale
        }),
    );
}

/// Fills what the speakers ask for: `output` has frames of `channels`
/// samples. The stereo frames of the ring go to the first two channels
/// (their mean, on a mono device) and silence to the rest. Frames the ring
/// does not have are silence, and are counted.
pub(super) fn playback<T: Copy>(
    output: &mut [T],
    channels: usize,
    source: &mut SampleConsumer,
    health: &StreamHealth,
    from_float: impl Fn(f32) -> T,
) {
    health.note_callback();
    let channels = channels.max(1);
    let silence = from_float(0.0);
    let frames = output.len() / channels;
    let got = source.read_stereo_frames(frames, |index, left, right| {
        let frame = &mut output[index * channels..(index + 1) * channels];
        if let [only] = frame {
            *only = from_float((left + right) * 0.5);
        } else {
            frame[0] = from_float(left);
            frame[1] = from_float(right);
            frame[2..].fill(silence);
        }
    });
    if got < frames {
        output[got * channels..].fill(silence);
        source.note_underflow((frames - got) * 2);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ring::sample_ring;

    /// What the worker reads after a microphone with `channels` channels
    /// gave `data`.
    fn heard<T: Copy>(data: &[T], channels: usize, to_float: impl Fn(T) -> f32) -> Vec<f32> {
        let (mut sink, mut worker) = sample_ring(16);
        let health = StreamHealth::default();
        capture(data, channels, &mut sink, &health, to_float);
        assert_eq!(health.callbacks(), 1);
        let mut samples = vec![0.0; worker.available()];
        worker.read(&mut samples);
        samples
    }

    /// What a device with `channels` channels plays in `frames` frames when
    /// the worker queued `queued`, and how many samples were missing.
    fn played(queued: &[f32], channels: usize, frames: usize) -> (Vec<f32>, u64) {
        let (mut worker, mut source) = sample_ring(16);
        assert!(worker.write_all(queued));
        let health = StreamHealth::default();
        // What was in the buffer of the device before is never played.
        let mut output = vec![9.0; frames * channels];
        playback(&mut output, channels, &mut source, &health, |sample| sample);
        assert_eq!(health.callbacks(), 1);
        (output, source.stats().underflow())
    }

    #[test]
    fn a_frame_of_the_microphone_is_the_mean_of_its_channels() {
        assert_eq!(heard(&[0.5, -0.25], 1, |sample| sample), [0.5, -0.25]);
        assert_eq!(heard(&[0.5, 0.0, 1.0, 0.5], 2, |s| s), [0.25, 0.75]);
        assert_eq!(heard(&[1.0, 0.0, 0.0, 1.0], 4, |s| s), [0.5]);
    }

    #[test]
    fn samples_are_converted_before_they_are_mixed() {
        let halves = [16_384_i16, 16_384];
        let to_float = |sample: i16| f32::from(sample) / 32_768.0;
        assert_eq!(heard(&halves, 2, to_float), [0.5]);
    }

    #[test]
    fn stereo_goes_to_the_first_two_channels_or_is_mixed_to_one() {
        let queued = [0.5, 0.25, -0.5, -0.25];
        assert_eq!(played(&queued, 2, 2), (queued.to_vec(), 0));
        assert_eq!(played(&queued, 1, 2), (vec![0.375, -0.375], 0));
        assert_eq!(
            played(&queued, 4, 2),
            (vec![0.5, 0.25, 0.0, 0.0, -0.5, -0.25, 0.0, 0.0], 0)
        );
    }

    #[test]
    fn frames_that_are_missing_are_silence_and_are_counted() {
        assert_eq!(
            played(&[0.5, 0.25], 2, 3),
            (vec![0.5, 0.25, 0.0, 0.0, 0.0, 0.0], 4)
        );
        assert_eq!(played(&[], 1, 2), (vec![0.0, 0.0], 4));
    }

    #[test]
    fn a_device_that_names_no_channel_breaks_nothing() {
        assert_eq!(heard(&[0.5], 0, |sample| sample), [0.5]);
        let (_worker, mut source) = sample_ring(4);
        playback::<f32>(&mut [], 0, &mut source, &StreamHealth::default(), |s| s);
    }
}
