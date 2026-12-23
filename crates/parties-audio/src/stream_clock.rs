//! Which moment of a watched stream its sound plays right now: what the
//! pictures of the stream are timed by
//! (`docs/architecture/08-client-design.md` section 5.2, "Sound and
//! pictures on one clock").
//!
//! A sender that shares a screen with its sound stamps every audio packet
//! with the time its first sample was captured, on the clock the capture
//! times of its pictures are read from
//! ([`AudioFlags::CAPTURE_CLOCK`](parties_proto::media::AudioFlags::CAPTURE_CLOCK),
//! `docs/architecture/03-protocol-v2.md` section 6.2). The jitter buffer
//! keeps the stamp with the packet ([`crate::jitter`]), the stream mix
//! knows which sample of which packet it mixes next
//! ([`VoiceMixer::playheads`](crate::mixer::VoiceMixer::playheads)), and
//! the audio worker knows how much sound is still in front of that sample
//! on its way to the device. Together that is a [`StreamClockReading`]:
//! *the sound captured at this moment is handed to the output device at
//! that time*. The worker writes one per watched stream into a
//! [`StreamClocks`] after every block it renders; whoever shows the
//! pictures reads it.
//!
//! # Without a lock
//!
//! The worker is the one writer and must not wait, and a reader is on
//! another thread. Each entry is a few atomics behind a sequence number
//! the writer makes odd while it writes: a reader that sees the number
//! odd, or changed while it read, reads again. Nothing here blocks or
//! allocates.
//!
//! # What "handed to the device" is
//!
//! The time is that at which the device takes the sample out of the
//! playback ring, counted as if the device took sound evenly: the time of
//! the reading plus what is queued in front of the sample. What the
//! device does with it afterwards (its own buffer, a converter, the
//! distance to the listener) is not known here and not added; it is the
//! same for everything the device plays.

use core::sync::atomic::{AtomicI64, AtomicU8, AtomicU32, AtomicUsize, Ordering};

use parties_proto::ids::TrackId;

/// How many streams have a clock at once: 16, the most streams a session
/// watches. The sound of a further stream plays all the same; its pictures
/// are shown as they arrive.
pub const MAX_STREAM_CLOCKS: usize = 16;

/// How often a reader tries again when the writer was in its way before
/// it gives the entry up for this time. The writer holds an entry for a
/// few stores, so the second try succeeds; the bound keeps a reader from
/// spinning if the writer's thread was stopped in the middle.
const READ_ATTEMPTS: usize = 8;

/// An entry holds nothing.
const EMPTY: u8 = 0;
/// The stream has a source in the mix that plays nothing right now, or
/// plays sound without a stamp.
const SILENT: u8 = 1;
/// The stream plays stamped sound.
const PLAYING: u8 = 2;

/// The sound captured at one moment, and when it is handed to the output
/// device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StreamClockReading {
    /// A moment of the sender's capture clock, in samples at 48 kHz, as
    /// the audio datagrams carry it; it wraps.
    pub timestamp: u32,
    /// When the sample captured then is handed to the output device, in
    /// microseconds on the clock the worker is stepped with
    /// ([`crate::clock`] for a worker on its thread).
    pub at_us: i64,
}

#[derive(Debug, Default)]
struct Entry {
    /// Odd while the writer is inside.
    sequence: AtomicU32,
    state: AtomicU8,
    track: AtomicU32,
    timestamp: AtomicU32,
    at_us: AtomicI64,
}

impl Entry {
    fn write(&self, state: u8, track: u32, timestamp: u32, at_us: i64) {
        self.sequence.fetch_add(1, Ordering::SeqCst);
        self.state.store(state, Ordering::SeqCst);
        self.track.store(track, Ordering::SeqCst);
        self.timestamp.store(timestamp, Ordering::SeqCst);
        self.at_us.store(at_us, Ordering::SeqCst);
        self.sequence.fetch_add(1, Ordering::SeqCst);
    }

    /// The entry as one consistent value: its state, its track and its
    /// reading. `None` when the writer was in the way every time.
    fn read(&self) -> Option<(u8, u32, StreamClockReading)> {
        for _ in 0..READ_ATTEMPTS {
            let before = self.sequence.load(Ordering::SeqCst);
            if before % 2 == 1 {
                core::hint::spin_loop();
                continue;
            }
            let state = self.state.load(Ordering::SeqCst);
            let track = self.track.load(Ordering::SeqCst);
            let timestamp = self.timestamp.load(Ordering::SeqCst);
            let at_us = self.at_us.load(Ordering::SeqCst);
            if self.sequence.load(Ordering::SeqCst) == before {
                return Some((state, track, StreamClockReading { timestamp, at_us }));
            }
        }
        None
    }
}

/// The clocks of the watched streams: written by the audio worker, read by
/// anyone. See the [module documentation](self).
#[derive(Debug, Default)]
pub struct StreamClocks {
    entries: [Entry; MAX_STREAM_CLOCKS],
    /// How many entries the last writing filled.
    used: AtomicUsize,
}

impl StreamClocks {
    /// A table without a clock.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// What the sound of `track` plays, when it plays stamped sound.
    /// `None` for a stream that is not in the mix, is silent, plays sound
    /// without a stamp, or has no entry because the table is full. A
    /// reading says nothing about how old it is: compare its time with
    /// the clock.
    #[must_use]
    pub fn reading(&self, track: TrackId) -> Option<StreamClockReading> {
        self.entries.iter().find_map(|entry| match entry.read() {
            Some((PLAYING, found, reading)) if found == track.0 => Some(reading),
            _ => None,
        })
    }

    /// Whether no stream has an entry.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.used.load(Ordering::SeqCst) == 0
    }

    /// Writes the clocks anew: for every source of the stream mix, the
    /// stamp of the sample it mixes next (`None` while it plays nothing
    /// that has one), all of them handed to the device at `at_us`. Sources
    /// beyond [`MAX_STREAM_CLOCKS`] get none. For the one writer.
    pub fn publish(&self, at_us: i64, playheads: impl Iterator<Item = (TrackId, Option<u32>)>) {
        let mut used = 0;
        for ((track, playhead), entry) in playheads.zip(&self.entries) {
            match playhead {
                Some(timestamp) => entry.write(PLAYING, track.0, timestamp, at_us),
                None => entry.write(SILENT, track.0, 0, at_us),
            }
            used += 1;
        }
        let before = self.used.swap(used, Ordering::SeqCst);
        for entry in self.entries.iter().take(before).skip(used) {
            entry.write(EMPTY, 0, 0, 0);
        }
    }

    /// Empties the table: nothing is played (no device, deafened). For
    /// the one writer.
    pub fn clear(&self) {
        if !self.is_empty() {
            self.publish(0, core::iter::empty());
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;

    use super::*;

    #[test]
    fn a_reading_is_of_the_track_that_plays() {
        let clocks = StreamClocks::new();
        assert!(clocks.is_empty());
        assert_eq!(clocks.reading(TrackId(7)), None);
        clocks.publish(
            5_000,
            [(TrackId(7), Some(96_000)), (TrackId(9), None)].into_iter(),
        );
        assert_eq!(
            clocks.reading(TrackId(7)),
            Some(StreamClockReading {
                timestamp: 96_000,
                at_us: 5_000
            })
        );
        // In the mix and silent, and not in the mix: both have no clock.
        assert_eq!(clocks.reading(TrackId(9)), None);
        assert_eq!(clocks.reading(TrackId(1)), None);
        assert!(!clocks.is_empty());
    }

    #[test]
    fn a_source_that_left_the_mix_leaves_the_table() {
        let clocks = StreamClocks::new();
        clocks.publish(
            1,
            [(TrackId(1), Some(10)), (TrackId(2), Some(20))].into_iter(),
        );
        // The first source is gone: the second moved up, and its old
        // entry holds nothing.
        clocks.publish(2, [(TrackId(2), Some(30))].into_iter());
        assert_eq!(clocks.reading(TrackId(1)), None);
        assert_eq!(
            clocks.reading(TrackId(2)).map(|reading| reading.timestamp),
            Some(30)
        );
        clocks.clear();
        assert!(clocks.is_empty());
        assert_eq!(clocks.reading(TrackId(2)), None);
    }

    #[test]
    fn sources_beyond_the_table_have_no_clock() {
        let clocks = StreamClocks::new();
        let many = (0..MAX_STREAM_CLOCKS as u32 + 3).map(|track| (TrackId(track), Some(track)));
        clocks.publish(1, many);
        assert!(clocks.reading(TrackId(0)).is_some());
        assert!(
            clocks
                .reading(TrackId(MAX_STREAM_CLOCKS as u32 - 1))
                .is_some()
        );
        assert_eq!(clocks.reading(TrackId(MAX_STREAM_CLOCKS as u32)), None);
    }

    #[test]
    fn a_reader_never_sees_half_of_a_writing() {
        // The writer keeps the stamp and the time in step; a reader on
        // another thread must never see one of one writing with the other
        // of the next.
        let clocks = Arc::new(StreamClocks::new());
        let stop = Arc::new(AtomicBool::new(false));
        let writer = {
            let (clocks, stop) = (Arc::clone(&clocks), Arc::clone(&stop));
            std::thread::spawn(move || {
                let mut round = 0u32;
                while !stop.load(Ordering::Relaxed) {
                    round = round.wrapping_add(1);
                    clocks.publish(
                        i64::from(round) * 3,
                        [(TrackId(4), Some(round))].into_iter(),
                    );
                }
            })
        };
        let mut read = 0u32;
        let started = std::time::Instant::now();
        while read < 200_000 && started.elapsed() < core::time::Duration::from_secs(5) {
            if let Some(reading) = clocks.reading(TrackId(4)) {
                assert_eq!(reading.at_us, i64::from(reading.timestamp) * 3);
                read += 1;
            }
        }
        stop.store(true, Ordering::Relaxed);
        writer.join().expect("the writer ends");
        assert!(read > 0);
    }
}
