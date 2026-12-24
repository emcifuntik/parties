//! The lock-free queues of the audio path
//! (`docs/architecture/02-target-architecture.md` section 6): samples
//! between a device callback and the audio worker, and packets between the
//! audio worker and the network.
//!
//! Each is a single-producer single-consumer ring buffer of `rtrb`, of a
//! size fixed when it is created. Reading and writing never allocate, lock
//! or enter the kernel, so both ends may live in a device callback. A ring
//! that is full drops what does not fit and counts it; a ring that is
//! empty gives what it has and the reader counts what it missed. Nothing
//! ever waits.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use parties_proto::media::AudioHeader;
use rtrb::RingBuffer;

use crate::jitter::MAX_PACKET_LEN;

/// What a ring could not carry. Shared by both ends and by whoever watches
/// them.
#[derive(Debug, Default)]
pub struct RingStats {
    overflow: AtomicU64,
    underflow: AtomicU64,
}

impl RingStats {
    /// Samples (or packets) the writer had to drop because the ring was
    /// full: the reader did not keep up.
    #[must_use]
    pub fn overflow(&self) -> u64 {
        self.overflow.load(Ordering::Relaxed)
    }

    /// Samples the reader wanted and the ring did not have: the writer did
    /// not keep up. The reader played silence for them.
    #[must_use]
    pub fn underflow(&self) -> u64 {
        self.underflow.load(Ordering::Relaxed)
    }

    fn add_overflow(&self, count: usize) {
        if count > 0 {
            self.overflow.fetch_add(count as u64, Ordering::Relaxed);
        }
    }

    fn add_underflow(&self, count: usize) {
        if count > 0 {
            self.underflow.fetch_add(count as u64, Ordering::Relaxed);
        }
    }
}

/// Creates a ring for `capacity` samples.
#[must_use]
pub fn sample_ring(capacity: usize) -> (SampleProducer, SampleConsumer) {
    let (producer, consumer) = RingBuffer::new(capacity);
    let stats = Arc::new(RingStats::default());
    (
        SampleProducer {
            inner: producer,
            stats: Arc::clone(&stats),
        },
        SampleConsumer {
            inner: consumer,
            stats,
        },
    )
}

/// The writing end of a ring of samples.
pub struct SampleProducer {
    inner: rtrb::Producer<f32>,
    stats: Arc<RingStats>,
}

impl core::fmt::Debug for SampleProducer {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("SampleProducer")
            .field("capacity", &self.capacity())
            .field("free", &self.free())
            .finish_non_exhaustive()
    }
}

impl SampleProducer {
    /// The size of the ring in samples.
    #[must_use]
    pub fn capacity(&self) -> usize {
        self.inner.buffer().capacity()
    }

    /// How many samples can be written now.
    #[must_use]
    pub fn free(&self) -> usize {
        self.inner.slots()
    }

    /// How many samples are waiting to be read.
    #[must_use]
    pub fn queued(&self) -> usize {
        self.capacity() - self.free()
    }

    /// Whether the reading end is gone.
    #[must_use]
    pub fn is_abandoned(&self) -> bool {
        self.inner.is_abandoned()
    }

    /// The counters of the ring.
    #[must_use]
    pub fn stats(&self) -> &Arc<RingStats> {
        &self.stats
    }

    /// Writes as many of `samples` as fit and returns how many. The rest is
    /// dropped and counted as overflow.
    pub fn write(&mut self, samples: &[f32]) -> usize {
        let (written, dropped) = self.inner.push_partial_slice(samples);
        self.stats.add_overflow(dropped.len());
        written.len()
    }

    /// Writes all of `samples`, or nothing when they do not fit. Returns
    /// whether they were written. Nothing is counted: the caller asked
    /// [`SampleProducer::free`] first, or tries again later.
    pub fn write_all(&mut self, samples: &[f32]) -> bool {
        self.inner.push_entire_slice(samples).is_ok()
    }

    /// Writes up to `count` samples taken from `samples` and returns how
    /// many. What does not fit is dropped and counted as overflow. For a
    /// capture callback that converts as it writes.
    pub fn write_from_iter<I>(&mut self, count: usize, samples: I) -> usize
    where
        I: Iterator<Item = f32>,
    {
        let fits = count.min(self.inner.slots());
        let written = match self.inner.write_chunk_uninit(fits) {
            Ok(chunk) => chunk.fill_from_iter(samples),
            Err(_) => 0,
        };
        self.stats.add_overflow(count - written);
        written
    }
}

/// The reading end of a ring of samples.
pub struct SampleConsumer {
    inner: rtrb::Consumer<f32>,
    stats: Arc<RingStats>,
}

impl core::fmt::Debug for SampleConsumer {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("SampleConsumer")
            .field("available", &self.available())
            .finish_non_exhaustive()
    }
}

impl SampleConsumer {
    /// The size of the ring in samples.
    #[must_use]
    pub fn capacity(&self) -> usize {
        self.inner.buffer().capacity()
    }

    /// How many samples can be read now.
    #[must_use]
    pub fn available(&self) -> usize {
        self.inner.slots()
    }

    /// Whether the writing end is gone.
    #[must_use]
    pub fn is_abandoned(&self) -> bool {
        self.inner.is_abandoned()
    }

    /// The counters of the ring.
    #[must_use]
    pub fn stats(&self) -> &Arc<RingStats> {
        &self.stats
    }

    /// Reads up to `output.len()` samples into the start of `output` and
    /// returns how many. The rest of `output` is untouched.
    pub fn read(&mut self, output: &mut [f32]) -> usize {
        let (filled, _) = self.inner.pop_partial_slice(output);
        filled.len()
    }

    /// Reads up to `max_frames` stereo frames and gives each to `frame`
    /// with its index, left and right sample. Returns how many frames were
    /// read. For a playback callback: it maps each frame to the channels
    /// and the sample format of its device, fills what is missing with
    /// silence and reports that with [`SampleConsumer::note_underflow`].
    pub fn read_stereo_frames<F>(&mut self, max_frames: usize, mut frame: F) -> usize
    where
        F: FnMut(usize, f32, f32),
    {
        let frames = max_frames.min(self.inner.slots() / 2);
        let Ok(chunk) = self.inner.read_chunk(frames * 2) else {
            return 0;
        };
        let (first, second) = chunk.as_slices();
        let mut samples = first.iter().chain(second.iter()).copied();
        for index in 0..frames {
            let (Some(left), Some(right)) = (samples.next(), samples.next()) else {
                break;
            };
            frame(index, left, right);
        }
        chunk.commit_all();
        frames
    }

    /// Counts samples the reader needed and did not get.
    pub fn note_underflow(&self, samples: usize) {
        self.stats.add_underflow(samples);
    }

    /// Throws away everything that is queued, and returns how much it was.
    #[cfg(test)]
    pub fn discard(&mut self) -> usize {
        let available = self.inner.slots();
        match self.inner.read_chunk(available) {
            Ok(chunk) => {
                chunk.commit_all();
                available
            }
            Err(_) => 0,
        }
    }
}

/// An audio packet in a queue: the header of its datagram and its Opus
/// payload, in a value of fixed size so that queuing it never allocates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AudioPacket {
    /// The header of the audio datagram.
    pub header: AudioHeader,
    outlet: u32,
    len: u16,
    data: [u8; MAX_PACKET_LEN],
}

impl AudioPacket {
    /// A packet with this header and payload. `None` when the payload is
    /// longer than [`MAX_PACKET_LEN`].
    #[must_use]
    pub fn new(header: AudioHeader, payload: &[u8]) -> Option<Self> {
        if payload.len() > MAX_PACKET_LEN {
            return None;
        }
        let mut data = [0; MAX_PACKET_LEN];
        data[..payload.len()].copy_from_slice(payload);
        Some(Self {
            header,
            outlet: 0,
            // Checked above: at most 1000.
            len: payload.len() as u16,
            data,
        })
    }

    /// The same packet, made for this number of the microphone's way out.
    #[must_use]
    pub const fn made_for(self, outlet: u32) -> Self {
        Self { outlet, ..self }
    }

    /// For which number of the microphone's way out it was made
    /// ([`Outlet`](crate::worker::Outlet)); 0 for a received packet.
    #[must_use]
    pub const fn outlet(&self) -> u32 {
        self.outlet
    }

    /// The Opus payload.
    #[must_use]
    pub fn payload(&self) -> &[u8] {
        &self.data[..usize::from(self.len)]
    }
}

/// Creates a queue for `capacity` values, for example
/// [`AudioPacket`]s or commands.
#[must_use]
pub fn queue<T>(capacity: usize) -> (QueueProducer<T>, QueueConsumer<T>) {
    let (producer, consumer) = RingBuffer::new(capacity);
    let stats = Arc::new(RingStats::default());
    (
        QueueProducer {
            inner: producer,
            stats: Arc::clone(&stats),
        },
        QueueConsumer {
            inner: consumer,
            stats,
        },
    )
}

/// The writing end of a queue of values.
pub struct QueueProducer<T> {
    inner: rtrb::Producer<T>,
    stats: Arc<RingStats>,
}

impl<T> core::fmt::Debug for QueueProducer<T> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("QueueProducer")
            .field("free", &self.inner.slots())
            .finish_non_exhaustive()
    }
}

impl<T> QueueProducer<T> {
    /// Queues a value. When the queue is full the value comes back and is
    /// counted as overflow: the newest is dropped, nothing waits.
    pub fn push(&mut self, value: T) -> Result<(), T> {
        match self.inner.push(value) {
            Ok(()) => Ok(()),
            Err(rtrb::PushError::Full(value)) => {
                self.stats.add_overflow(1);
                Err(value)
            }
        }
    }

    /// How many values can be queued now.
    #[must_use]
    pub fn free(&self) -> usize {
        self.inner.slots()
    }

    /// Whether the reading end is gone.
    #[must_use]
    pub fn is_abandoned(&self) -> bool {
        self.inner.is_abandoned()
    }

    /// The counters of the queue.
    #[must_use]
    pub fn stats(&self) -> &Arc<RingStats> {
        &self.stats
    }
}

/// The reading end of a queue of values.
pub struct QueueConsumer<T> {
    inner: rtrb::Consumer<T>,
    stats: Arc<RingStats>,
}

impl<T> core::fmt::Debug for QueueConsumer<T> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("QueueConsumer")
            .field("queued", &self.inner.slots())
            .finish_non_exhaustive()
    }
}

impl<T> QueueConsumer<T> {
    /// Takes the oldest value, if there is one.
    pub fn pop(&mut self) -> Option<T> {
        self.inner.pop().ok()
    }

    /// How many values are queued now.
    #[must_use]
    pub fn len(&self) -> usize {
        self.inner.slots()
    }

    /// Whether nothing is queued.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.inner.is_empty()
    }

    /// Whether the writing end is gone.
    #[must_use]
    pub fn is_abandoned(&self) -> bool {
        self.inner.is_abandoned()
    }

    /// The counters of the queue.
    #[must_use]
    pub fn stats(&self) -> &Arc<RingStats> {
        &self.stats
    }
}

#[cfg(test)]
mod tests {
    use parties_proto::ids::TrackId;
    use parties_proto::media::AudioFlags;

    use super::*;

    #[test]
    fn samples_come_out_in_the_order_they_went_in() {
        let (mut producer, mut consumer) = sample_ring(8);
        assert_eq!(producer.capacity(), 8);
        assert_eq!(producer.write(&[1.0, 2.0, 3.0]), 3);
        assert_eq!(producer.queued(), 3);
        assert_eq!(consumer.available(), 3);
        let mut output = [0.0; 2];
        assert_eq!(consumer.read(&mut output), 2);
        assert_eq!(output, [1.0, 2.0]);
        // Across the wrap of the ring.
        assert_eq!(producer.write(&[4.0, 5.0, 6.0, 7.0, 8.0, 9.0]), 6);
        let mut output = [0.0; 8];
        assert_eq!(consumer.read(&mut output), 7);
        assert_eq!(output, [3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0, 0.0]);
        assert_eq!(producer.stats().overflow(), 0);
    }

    #[test]
    fn a_full_ring_drops_the_newest_and_counts_it() {
        let (mut producer, mut consumer) = sample_ring(4);
        assert_eq!(producer.write(&[1.0, 2.0, 3.0, 4.0, 5.0, 6.0]), 4);
        assert_eq!(producer.stats().overflow(), 2);
        assert_eq!(consumer.stats().overflow(), 2);
        assert!(!producer.write_all(&[7.0]));
        assert_eq!(producer.stats().overflow(), 2);
        let mut output = [0.0; 4];
        assert_eq!(consumer.read(&mut output), 4);
        assert_eq!(output, [1.0, 2.0, 3.0, 4.0]);
        assert!(producer.write_all(&[7.0, 8.0]));
    }

    #[test]
    fn a_capture_callback_writes_while_it_converts() {
        let (mut producer, mut consumer) = sample_ring(3);
        let device = [10_i16, 20, 30, 40, 50, 60, 70, 80];
        // Stereo frames mixed down to mono.
        let written = producer.write_from_iter(
            4,
            device
                .chunks_exact(2)
                .map(|frame| f32::from(frame[0] + frame[1]) / 2.0),
        );
        assert_eq!(written, 3);
        assert_eq!(producer.stats().overflow(), 1);
        let mut output = [0.0; 3];
        consumer.read(&mut output);
        assert_eq!(output, [15.0, 35.0, 55.0]);
    }

    #[test]
    fn a_playback_callback_reads_stereo_frames() {
        let (mut producer, mut consumer) = sample_ring(16);
        producer.write(&[1.0, -1.0, 2.0, -2.0, 3.0, -3.0]);
        let mut device = [9.0_f32; 4 * 3];
        let frames = consumer.read_stereo_frames(4, |index, left, right| {
            // A device with three channels: left, right, and one unused.
            device[index * 3] = left;
            device[index * 3 + 1] = right;
            device[index * 3 + 2] = 0.0;
        });
        assert_eq!(frames, 3);
        for sample in &mut device[frames * 3..] {
            *sample = 0.0;
        }
        consumer.note_underflow((4 - frames) * 2);
        assert_eq!(
            device,
            [
                1.0, -1.0, 0.0, 2.0, -2.0, 0.0, 3.0, -3.0, 0.0, 0.0, 0.0, 0.0
            ]
        );
        assert_eq!(consumer.stats().underflow(), 2);
        assert_eq!(consumer.available(), 0);
    }

    #[test]
    fn half_a_stereo_frame_stays_in_the_ring() {
        let (mut producer, mut consumer) = sample_ring(16);
        producer.write(&[1.0, 2.0, 3.0]);
        let mut seen = Vec::new();
        assert_eq!(
            consumer.read_stereo_frames(8, |_, left, right| seen.push((left, right))),
            1
        );
        assert_eq!(seen, [(1.0, 2.0)]);
        assert_eq!(consumer.available(), 1);
        assert_eq!(consumer.discard(), 1);
        assert_eq!(consumer.available(), 0);
    }

    #[test]
    fn each_end_sees_the_other_one_leave() {
        let (producer, consumer) = sample_ring(4);
        assert!(!producer.is_abandoned());
        drop(consumer);
        assert!(producer.is_abandoned());
        let (producer, consumer) = sample_ring(4);
        drop(producer);
        assert!(consumer.is_abandoned());
    }

    fn header(seq: u16) -> AudioHeader {
        AudioHeader {
            track: TrackId(3),
            seq,
            timestamp: u32::from(seq) * 960,
            flags: AudioFlags::EMPTY,
            level: 30,
        }
    }

    #[test]
    fn a_packet_keeps_its_header_and_payload() {
        let packet = AudioPacket::new(header(7), &[1, 2, 3]).expect("a short payload");
        assert_eq!(packet.header, header(7));
        assert_eq!(packet.payload(), [1, 2, 3]);
        assert!(AudioPacket::new(header(7), &[0; MAX_PACKET_LEN]).is_some());
        assert!(AudioPacket::new(header(7), &[0; MAX_PACKET_LEN + 1]).is_none());
        assert_eq!(
            AudioPacket::new(header(7), &[]).expect("empty").payload(),
            [0u8; 0]
        );
    }

    #[test]
    fn a_full_queue_gives_the_value_back() {
        let (mut producer, mut consumer) = queue::<u32>(2);
        assert_eq!(producer.push(1), Ok(()));
        assert_eq!(producer.push(2), Ok(()));
        assert_eq!(producer.push(3), Err(3));
        assert_eq!(producer.stats().overflow(), 1);
        assert_eq!(consumer.len(), 2);
        assert_eq!(consumer.pop(), Some(1));
        assert_eq!(consumer.pop(), Some(2));
        assert_eq!(consumer.pop(), None);
        assert!(consumer.is_empty());
        assert_eq!(producer.free(), 2);
    }
}
