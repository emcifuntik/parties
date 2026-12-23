//! What the jitter buffers of the playback chain do, for a diagnostics
//! view: per source how many frames it played, rebuilt and concealed, which
//! packets came too late, and how deep its buffer is. And how often the
//! devices lost sound: the speakers ran dry, or the microphone overran its
//! ring ([`DeviceDropouts`]).
//!
//! The audio worker is the only thread that touches the mixers
//! ([`crate::worker`]), so nobody else can read their counters. While
//! somebody looks ([`AudioDiagnostics::set_wanted`]) the worker copies them
//! into an [`AudioDiagnostics`] at most every [`PUBLISH_INTERVAL_US`];
//! whoever shows them reads the copy ([`AudioDiagnostics::sources`]).
//!
//! # What it costs
//!
//! While nobody looks, the worker reads one atomic flag a step and does
//! nothing else. While somebody does, it writes eleven atomics per source
//! four times a second. Nothing here blocks or allocates on the worker's
//! side; a reader allocates the list it returns.
//!
//! # Without a lock
//!
//! Like [`crate::stream_clock`]: the worker is the one writer and must not
//! wait. Each row is a few atomics behind a sequence number the writer
//! makes odd while it writes; a reader that sees the number odd, or
//! changed while it read, reads again.

use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use parties_proto::ids::TrackId;

use crate::mixer::SourceStats;
use crate::playback::MixKind;

/// How many sources have a row at once: the voices of a full room of 16
/// and the sound of as many streams. A further source plays all the same;
/// it is counted in [`AudioDiagnostics::unlisted`] and has no row.
pub const MAX_DIAGNOSED_SOURCES: usize = 32;

/// How often the worker copies the counters while somebody looks, in
/// microseconds: four times a second, which is more often than a view
/// that samples once a second reads them.
pub const PUBLISH_INTERVAL_US: i64 = 250_000;

/// How often a reader tries again when the writer was in its way.
const READ_ATTEMPTS: usize = 8;

/// The fields of a row, in the order they are stored.
const FIELDS: usize = 11;

/// What one source of the playback chain did so far, as last copied.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SourceDiagnostics {
    /// The mix the source is in: a voice, or the sound of a stream.
    pub kind: MixKind,
    /// Its track.
    pub track: TrackId,
    /// Frames played from their own packet.
    pub played: u64,
    /// Lost frames rebuilt from the forward error correction of the next
    /// packet.
    pub recovered: u64,
    /// Frames concealed: no packet and no successor. The frames after the
    /// last packet of a talk spurt are among them, until the buffer has
    /// run dry.
    pub concealed: u64,
    /// Packets that arrived after the frame they belong to.
    pub late: u64,
    /// Packets that arrived twice.
    pub duplicate: u64,
    /// Packets thrown away to shorten a queue: evicted from a full one,
    /// found stale at its front, or left out because it stayed long.
    pub discarded: u64,
    /// Times the buffer started over: after an overrun, a large gap, or a
    /// concealment run that ended.
    pub resyncs: u64,
    /// Packets that wait in the buffer right now, each 20 ms long.
    pub queued: u32,
    /// The root mean square of the last decoded frame, before any volume.
    pub level: f32,
}

impl SourceDiagnostics {
    /// The source of `kind` as the mixer counts it.
    #[must_use]
    pub fn of(kind: MixKind, stats: &SourceStats) -> Self {
        Self {
            kind,
            track: stats.track,
            played: stats.decode.normal,
            recovered: stats.decode.fec,
            concealed: stats.decode.plc,
            late: stats.drops.late,
            duplicate: stats.drops.duplicate,
            discarded: stats
                .drops
                .evicted
                .saturating_add(stats.drops.trimmed)
                .saturating_add(stats.drops.oversized),
            resyncs: stats.decode.resync.saturating_add(stats.decode.recentered),
            queued: u32::try_from(stats.queued).unwrap_or(u32::MAX),
            level: stats.level,
        }
    }

    /// How deep the buffer is, in milliseconds of sound.
    #[must_use]
    pub const fn buffered_ms(&self) -> u32 {
        self.queued.saturating_mul(20)
    }

    fn fields(&self) -> [u64; FIELDS] {
        [
            (u64::from(kind_code(self.kind)) << 32) | u64::from(self.track.0),
            self.played,
            self.recovered,
            self.concealed,
            self.late,
            self.duplicate,
            self.discarded,
            self.resyncs,
            u64::from(self.queued),
            u64::from(self.level.to_bits()),
            1,
        ]
    }

    fn from_fields(fields: &[u64; FIELDS]) -> Option<Self> {
        // The last field says that the row holds a source.
        if fields[FIELDS - 1] == 0 {
            return None;
        }
        Some(Self {
            kind: kind_of((fields[0] >> 32) as u32)?,
            track: TrackId(fields[0] as u32),
            played: fields[1],
            recovered: fields[2],
            concealed: fields[3],
            late: fields[4],
            duplicate: fields[5],
            discarded: fields[6],
            resyncs: fields[7],
            queued: u32::try_from(fields[8]).unwrap_or(u32::MAX),
            level: f32::from_bits(fields[9] as u32),
        })
    }
}

const fn kind_code(kind: MixKind) -> u32 {
    match kind {
        MixKind::Voice => 1,
        MixKind::Aux => 2,
        MixKind::Stream => 3,
    }
}

const fn kind_of(code: u32) -> Option<MixKind> {
    match code {
        1 => Some(MixKind::Voice),
        2 => Some(MixKind::Aux),
        3 => Some(MixKind::Stream),
        _ => None,
    }
}

#[derive(Debug)]
struct Row {
    /// Odd while the writer is inside.
    sequence: AtomicU32,
    fields: [AtomicU64; FIELDS],
}

impl Default for Row {
    fn default() -> Self {
        Self {
            sequence: AtomicU32::new(0),
            fields: core::array::from_fn(|_| AtomicU64::new(0)),
        }
    }
}

impl Row {
    fn write(&self, fields: &[u64; FIELDS]) {
        self.sequence.fetch_add(1, Ordering::SeqCst);
        for (slot, value) in self.fields.iter().zip(fields) {
            slot.store(*value, Ordering::SeqCst);
        }
        self.sequence.fetch_add(1, Ordering::SeqCst);
    }

    /// The row as one consistent value. `None` when the writer was in the
    /// way every time.
    fn read(&self) -> Option<[u64; FIELDS]> {
        for _ in 0..READ_ATTEMPTS {
            let before = self.sequence.load(Ordering::SeqCst);
            if before % 2 == 1 {
                core::hint::spin_loop();
                continue;
            }
            let fields: [u64; FIELDS] =
                core::array::from_fn(|index| self.fields[index].load(Ordering::SeqCst));
            if self.sequence.load(Ordering::SeqCst) == before {
                return Some(fields);
            }
        }
        None
    }
}

/// The counters of the playback chain's sources, as the worker last copied
/// them. See the [module documentation](self).
#[derive(Debug)]
pub struct AudioDiagnostics {
    /// Whether somebody looks: the worker copies only then.
    wanted: AtomicBool,
    rows: [Row; MAX_DIAGNOSED_SOURCES],
    /// How many rows the last copy filled.
    used: AtomicUsize,
    /// Sources the last copy had no row for.
    unlisted: AtomicU32,
    /// How many copies the worker made since the start.
    published: AtomicU64,
    /// What the devices lost: counted whether or not somebody looks.
    playback_dropouts: AtomicU64,
    playback_lost_frames: AtomicU64,
    capture_overruns: AtomicU64,
    capture_lost_frames: AtomicU64,
}

impl Default for AudioDiagnostics {
    fn default() -> Self {
        Self {
            wanted: AtomicBool::new(false),
            rows: core::array::from_fn(|_| Row::default()),
            used: AtomicUsize::new(0),
            unlisted: AtomicU32::new(0),
            published: AtomicU64::new(0),
            playback_dropouts: AtomicU64::new(0),
            playback_lost_frames: AtomicU64::new(0),
            capture_overruns: AtomicU64::new(0),
            capture_lost_frames: AtomicU64::new(0),
        }
    }
}

impl AudioDiagnostics {
    /// A table nobody looks at, without a row.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Says whether somebody looks. While nobody does the worker copies
    /// nothing, and what the table holds is from before.
    pub fn set_wanted(&self, wanted: bool) {
        self.wanted.store(wanted, Ordering::Release);
    }

    /// Whether somebody looks.
    #[must_use]
    pub fn wanted(&self) -> bool {
        self.wanted.load(Ordering::Acquire)
    }

    /// How many copies the worker made since the start: it stands still
    /// while nobody looks.
    #[must_use]
    pub fn published(&self) -> u64 {
        self.published.load(Ordering::Acquire)
    }

    /// Sources the last copy had no row for
    /// ([`MAX_DIAGNOSED_SOURCES`]).
    #[must_use]
    pub fn unlisted(&self) -> u32 {
        self.unlisted.load(Ordering::Acquire)
    }

    /// The sources as last copied, in the order of the mixes. A row the
    /// writer was in the way of is left out for this time.
    #[must_use]
    pub fn sources(&self) -> Vec<SourceDiagnostics> {
        let used = self.used.load(Ordering::SeqCst).min(MAX_DIAGNOSED_SOURCES);
        self.rows[..used]
            .iter()
            .filter_map(|row| SourceDiagnostics::from_fields(&row.read()?))
            .collect()
    }

    /// Copies the counters anew. For the one writer.
    pub fn publish(&self, sources: impl Iterator<Item = SourceDiagnostics>) {
        let mut used = 0;
        let mut unlisted = 0_u32;
        for source in sources {
            match self.rows.get(used) {
                Some(row) => {
                    row.write(&source.fields());
                    used += 1;
                }
                None => unlisted = unlisted.saturating_add(1),
            }
        }
        let before = self.used.swap(used, Ordering::SeqCst);
        for row in self.rows.iter().take(before).skip(used) {
            row.write(&[0; FIELDS]);
        }
        self.unlisted.store(unlisted, Ordering::Release);
        self.published.fetch_add(1, Ordering::AcqRel);
    }

    /// The playback device ran dry: it played `frames` frames (at 48 kHz)
    /// of silence that were never rendered. For the one writer, once per
    /// step that found it so.
    pub fn note_playback_dropout(&self, frames: u64) {
        self.playback_dropouts.fetch_add(1, Ordering::Relaxed);
        self.playback_lost_frames
            .fetch_add(frames, Ordering::Relaxed);
    }

    /// The capture ring was full: `frames` frames (at 48 kHz) of the
    /// microphone were dropped. For the one writer, once per step that
    /// found it so.
    pub fn note_capture_overrun(&self, frames: u64) {
        self.capture_overruns.fetch_add(1, Ordering::Relaxed);
        self.capture_lost_frames
            .fetch_add(frames, Ordering::Relaxed);
    }

    /// What the devices lost since the table was made, by every worker
    /// that wrote to it.
    #[must_use]
    pub fn dropouts(&self) -> DeviceDropouts {
        DeviceDropouts {
            playback: Dropouts {
                count: self.playback_dropouts.load(Ordering::Relaxed),
                frames: self.playback_lost_frames.load(Ordering::Relaxed),
            },
            capture: Dropouts {
                count: self.capture_overruns.load(Ordering::Relaxed),
                frames: self.capture_lost_frames.load(Ordering::Relaxed),
            },
        }
    }

    /// Empties the table: nothing is played. For the one writer.
    pub fn clear(&self) {
        if self.used.load(Ordering::SeqCst) != 0 {
            let before = self.used.swap(0, Ordering::SeqCst);
            for row in self.rows.iter().take(before) {
                row.write(&[0; FIELDS]);
            }
        }
    }
}

/// Sound a device lost, in gaps.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Dropouts {
    /// How many gaps: a worker step that found new loss counts one.
    pub count: u64,
    /// How much was lost, in frames at 48 kHz.
    pub frames: u64,
}

impl Dropouts {
    /// How much was lost, in whole milliseconds.
    #[must_use]
    pub const fn lost_ms(&self) -> u64 {
        self.frames * 1_000 / crate::constants::SAMPLE_RATE as u64
    }

    /// What was lost since `earlier`, a reading of the same counters.
    #[must_use]
    pub const fn since(&self, earlier: &Self) -> Self {
        Self {
            count: self.count.saturating_sub(earlier.count),
            frames: self.frames.saturating_sub(earlier.frames),
        }
    }
}

/// What the devices of the audio worker lost
/// ([`AudioDiagnostics::dropouts`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DeviceDropouts {
    /// The speakers ran dry: they played silence the worker had not
    /// rendered in time. Heard as clicks and crackle.
    pub playback: Dropouts,
    /// The microphone overran its ring: the worker did not read it in
    /// time, and the newest sound was dropped.
    pub capture: Dropouts,
}

/// Gathers the dropouts of a device for a log that says so at most every
/// `interval`: the first at once, then what came meanwhile.
#[derive(Debug)]
pub struct DropoutLog {
    interval: Duration,
    pending: Dropouts,
    reported_at: Option<Instant>,
}

impl DropoutLog {
    /// A log that speaks at most every `interval`.
    #[must_use]
    pub const fn new(interval: Duration) -> Self {
        Self {
            interval,
            pending: Dropouts {
                count: 0,
                frames: 0,
            },
            reported_at: None,
        }
    }

    /// Adds what was lost.
    pub const fn add(&mut self, lost: Dropouts) {
        self.pending.count = self.pending.count.saturating_add(lost.count);
        self.pending.frames = self.pending.frames.saturating_add(lost.frames);
    }

    /// What to report now: everything gathered since the last report, when
    /// there is some and the last report is at least `interval` old.
    pub fn due(&mut self, now: Instant) -> Option<Dropouts> {
        if self.pending.count == 0 {
            return None;
        }
        if self
            .reported_at
            .is_some_and(|at| now.saturating_duration_since(at) < self.interval)
        {
            return None;
        }
        self.reported_at = Some(now);
        Some(core::mem::take(&mut self.pending))
    }

    /// Everything gathered and not yet reported, whatever the time: for
    /// the last word before a device closes.
    pub fn flush(&mut self) -> Option<Dropouts> {
        (self.pending.count > 0).then(|| core::mem::take(&mut self.pending))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::jitter::{DecodeStats, DropStats};

    fn source(kind: MixKind, track: u32, played: u64) -> SourceDiagnostics {
        SourceDiagnostics::of(
            kind,
            &SourceStats {
                track: TrackId(track),
                decode: DecodeStats {
                    normal: played,
                    fec: 2,
                    plc: 3,
                    resync: 1,
                    recentered: 1,
                },
                drops: DropStats {
                    late: 4,
                    duplicate: 5,
                    oversized: 1,
                    evicted: 2,
                    trimmed: 3,
                },
                queued: 3,
                level: 0.25,
            },
        )
    }

    #[test]
    fn a_source_reads_as_it_was_published() {
        let table = AudioDiagnostics::new();
        assert!(table.sources().is_empty());
        assert_eq!(table.published(), 0);
        table.publish(
            [
                source(MixKind::Voice, 7, 100),
                source(MixKind::Stream, 9, 50),
            ]
            .into_iter(),
        );
        let read = table.sources();
        assert_eq!(read.len(), 2);
        assert_eq!(read[0], source(MixKind::Voice, 7, 100));
        assert_eq!(read[1].kind, MixKind::Stream);
        assert_eq!(read[1].track, TrackId(9));
        assert_eq!(read[0].played, 100);
        assert_eq!(read[0].recovered, 2);
        assert_eq!(read[0].concealed, 3);
        assert_eq!(read[0].late, 4);
        assert_eq!(read[0].duplicate, 5);
        assert_eq!(read[0].discarded, 6);
        assert_eq!(read[0].resyncs, 2);
        assert_eq!(read[0].buffered_ms(), 60);
        assert!((read[0].level - 0.25).abs() < f32::EPSILON);
        assert_eq!(table.published(), 1);
    }

    #[test]
    fn a_source_that_left_has_no_row_and_the_table_is_bounded() {
        let table = AudioDiagnostics::new();
        let many = u32::try_from(MAX_DIAGNOSED_SOURCES).unwrap() + 5;
        table.publish((0..many).map(|track| source(MixKind::Voice, track, 1)));
        assert_eq!(table.sources().len(), MAX_DIAGNOSED_SOURCES);
        assert_eq!(table.unlisted(), 5);
        table.publish(core::iter::once(source(MixKind::Voice, 3, 1)));
        let read = table.sources();
        assert_eq!(read.len(), 1);
        assert_eq!(read[0].track, TrackId(3));
        assert_eq!(table.unlisted(), 0);
        table.clear();
        assert!(table.sources().is_empty());
    }

    #[test]
    fn a_reader_never_sees_half_a_row() {
        // The writer alternates two rows whose fields all agree with each
        // other; a reader on another thread must never see a mix.
        let table = Arc::new(AudioDiagnostics::new());
        let stop = Arc::new(AtomicBool::new(false));
        let writer = {
            let (table, stop) = (Arc::clone(&table), Arc::clone(&stop));
            std::thread::spawn(move || {
                let mut round = 0_u64;
                while !stop.load(Ordering::Relaxed) {
                    round += 1;
                    let stats = SourceStats {
                        track: TrackId(1),
                        decode: DecodeStats {
                            normal: round,
                            fec: round,
                            plc: round,
                            resync: 0,
                            recentered: 0,
                        },
                        drops: DropStats {
                            late: round,
                            duplicate: round,
                            ..DropStats::default()
                        },
                        queued: 0,
                        level: 0.0,
                    };
                    table.publish(core::iter::once(SourceDiagnostics::of(
                        MixKind::Voice,
                        &stats,
                    )));
                }
            })
        };
        let mut seen = 0_u32;
        while seen < 20_000 {
            for row in table.sources() {
                assert_eq!(row.played, row.recovered);
                assert_eq!(row.played, row.concealed);
                assert_eq!(row.played, row.late);
                assert_eq!(row.played, row.duplicate);
                seen += 1;
            }
            if table.published() == 0 {
                std::thread::yield_now();
            }
        }
        stop.store(true, Ordering::Relaxed);
        writer.join().unwrap();
    }

    #[test]
    fn dropouts_are_counted_whether_or_not_somebody_looks() {
        let table = AudioDiagnostics::new();
        assert_eq!(table.dropouts(), DeviceDropouts::default());
        table.note_playback_dropout(480);
        table.note_playback_dropout(96);
        table.note_capture_overrun(4_800);
        let read = table.dropouts();
        assert_eq!(
            read.playback,
            Dropouts {
                count: 2,
                frames: 576
            }
        );
        assert_eq!(read.playback.lost_ms(), 12);
        assert_eq!(read.capture.lost_ms(), 100);
        let before = read;
        table.note_playback_dropout(48);
        assert_eq!(
            table.dropouts().playback.since(&before.playback),
            Dropouts {
                count: 1,
                frames: 48
            }
        );
    }

    #[test]
    fn the_dropout_log_speaks_at_once_and_then_at_most_every_interval() {
        let mut log = DropoutLog::new(Duration::from_secs(10));
        let start = Instant::now();
        assert_eq!(log.due(start), None, "nothing to say");
        log.add(Dropouts {
            count: 1,
            frames: 48,
        });
        assert_eq!(
            log.due(start),
            Some(Dropouts {
                count: 1,
                frames: 48
            }),
            "the first dropout is told at once"
        );
        for _ in 0..3 {
            log.add(Dropouts {
                count: 1,
                frames: 96,
            });
        }
        assert_eq!(log.due(start + Duration::from_secs(5)), None, "too soon");
        assert_eq!(
            log.due(start + Duration::from_secs(10)),
            Some(Dropouts {
                count: 3,
                frames: 288
            }),
            "what came meanwhile, together"
        );
        assert_eq!(log.due(start + Duration::from_secs(30)), None);
        log.add(Dropouts {
            count: 2,
            frames: 10,
        });
        assert_eq!(
            log.flush(),
            Some(Dropouts {
                count: 2,
                frames: 10
            })
        );
        assert_eq!(log.flush(), None);
    }
}
