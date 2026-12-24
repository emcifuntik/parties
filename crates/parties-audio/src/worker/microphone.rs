//! The microphone's side of the worker: from the ring of the device to
//! packets for the network.

use core::sync::atomic::Ordering;

use super::{CAPTURE_READ, CaptureInput, MAX_CAPTURE_BLOCKS_PER_STEP, WorkerCore, WorkerEvent};
use crate::constants::{FRAME_SIZE, SAMPLE_RATE};
use crate::device::Direction;
use crate::device::manager::CaptureEnd;
use crate::resample::Resampler;
use crate::ring::AudioPacket;

impl WorkerCore {
    /// Reads this microphone from now on. What was heard of the one before is
    /// not sent any more.
    pub(super) fn set_capture(&mut self, end: Option<CaptureEnd>) {
        self.input = None;
        self.forget_microphone();
        // Without a microphone the far end is not looked at.
        self.echo.set_capturing(false);
        if let Some(end) = end {
            let resampler = if end.sample_rate == SAMPLE_RATE {
                None
            } else {
                match Resampler::new(end.sample_rate, SAMPLE_RATE, 1) {
                    Some(resampler) => Some(resampler),
                    None => {
                        self.emit(WorkerEvent::StreamRefused {
                            direction: Direction::Capture,
                            sample_rate: end.sample_rate,
                        });
                        return;
                    }
                }
            };
            let overflow_seen = end.samples.stats().overflow();
            self.input = Some(CaptureInput {
                end,
                resampler,
                overflow_seen,
            });
            // Another microphone, another room: the canceller
            // starts over.
            self.echo.set_capturing(true);
        }
    }

    /// Forgets all sound of the microphone that was not sent: what the ring
    /// of the device, the converter and the chain hold, and that the gate
    /// was open.
    fn forget_microphone(&mut self) {
        let mut passed = self.block_len as u64;
        self.block_len = 0;
        self.capture.forget_sound();
        if let Some(input) = &mut self.input {
            let mut read = [0.0_f32; CAPTURE_READ];
            let mut frames = 0;
            loop {
                match input.end.samples.read(&mut read) {
                    0 => break,
                    count => frames += count as u64,
                }
            }
            passed += frames * u64::from(SAMPLE_RATE) / u64::from(input.end.sample_rate.max(1));
            if let Some(resampler) = &mut input.resampler {
                resampler.forget();
            }
        }
        // It passed in time all the same.
        self.capture_clock = self.capture_clock.wrapping_add(passed as u32);
    }

    /// Runs one full block of the microphone through the capture chain.
    /// Returns whether a packet went to the network queue.
    fn process_block(&mut self) -> bool {
        let outcome = self
            .capture
            .process(&mut self.block, self.capture_clock, &mut self.echo);
        self.capture_clock = self.capture_clock.wrapping_add(FRAME_SIZE as u32);
        self.shared
            .input_level
            .store(outcome.level.rms.to_bits(), Ordering::Relaxed);
        self.shared
            .transmitting
            .store(outcome.transmitting, Ordering::Relaxed);
        self.shared.capture_blocks.fetch_add(1, Ordering::Relaxed);
        let transmitting = outcome.transmitting;
        let mut sent = false;
        if let Some(packet) = outcome.packet {
            // The microphone test: the user hears the packet a room gets.
            if self.loopback {
                self.playback.push_monitor(&packet.header, packet.payload);
            }
            // A full queue drops the packet; the queue counts it.
            if let Some(queued) = AudioPacket::new(packet.header, packet.payload)
                .map(|queued| queued.made_for(self.sound_for))
                && self.outgoing.push(queued).is_ok()
            {
                self.shared.packets_sent.fetch_add(1, Ordering::Relaxed);
                sent = true;
            }
        }
        self.diagnostics
            .note_suppression(self.capture.suppression());
        if transmitting != self.was_transmitting {
            self.was_transmitting = transmitting;
            self.emit(WorkerEvent::Transmitting(transmitting));
        }
        sent
    }

    /// Feeds samples at 48 kHz into the block being filled. Returns
    /// whether a packet was sent.
    fn feed(&mut self, mut samples: &[f32], blocks_left: &mut usize) -> bool {
        let mut sent = false;
        while !samples.is_empty() {
            let count = samples.len().min(FRAME_SIZE - self.block_len);
            self.block[self.block_len..self.block_len + count].copy_from_slice(&samples[..count]);
            self.block_len += count;
            samples = &samples[count..];
            if self.block_len == FRAME_SIZE {
                self.block_len = 0;
                sent |= self.process_block();
                *blocks_left = blocks_left.saturating_sub(1);
            }
        }
        sent
    }

    pub(super) fn step_capture(&mut self) {
        let outlet = self.outlet.number();
        if outlet != self.sound_for {
            self.sound_for = outlet;
            self.forget_microphone();
        }
        let Some(mut input) = self.input.take() else {
            return;
        };
        // What a full ring dropped is newer than what the ring holds now:
        // it is accounted for after the ring has been read.
        let overflow = input.end.samples.stats().overflow();
        let dropped = overflow.wrapping_sub(input.overflow_seen);
        input.overflow_seen = overflow;

        let mut sent = false;
        let mut blocks_left = MAX_CAPTURE_BLOCKS_PER_STEP;
        while blocks_left > 0 {
            let mut read = [0.0_f32; CAPTURE_READ];
            let count = input.end.samples.read(&mut read);
            if count == 0 {
                break;
            }
            match &mut input.resampler {
                None => sent |= self.feed(&read[..count], &mut blocks_left),
                Some(resampler) => {
                    let mut rest = &read[..count];
                    loop {
                        let mut converted = core::mem::take(&mut self.converted_scratch);
                        let (consumed, produced) = resampler.process(rest, &mut converted);
                        sent |= self.feed(&converted[..produced], &mut blocks_left);
                        self.converted_scratch = converted;
                        rest = &rest[consumed..];
                        if rest.is_empty() && produced == 0 {
                            break;
                        }
                        if consumed == 0 && produced == 0 {
                            break;
                        }
                    }
                }
            }
        }
        // Samples a full ring dropped still passed in time.
        if dropped > 0 {
            let at_48k = dropped.saturating_mul(u64::from(SAMPLE_RATE))
                / u64::from(input.end.sample_rate.max(1));
            self.capture_clock = self.capture_clock.wrapping_add(at_48k as u32);
            self.diagnostics.note_capture_overrun(at_48k);
        }
        self.input = Some(input);

        if sent && let Some(wake) = &self.wake {
            wake();
        }
    }
}

#[cfg(test)]
mod tests;
