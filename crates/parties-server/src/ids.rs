//! Assigning identifiers (`docs/rust-rewrite/03-protocol-v2.md` section 5.2).
//!
//! Users, roles, channels, join codes, bans, audit entries and sessions get a
//! 64-bit time-sortable identifier: 42 bits of milliseconds since
//! 2026-01-01T00:00:00Z, 22 bits of sequence. One [`IdGenerator`] assigns all
//! of them, so an identifier is unique across kinds and the identifiers of a
//! server sort in the order they were assigned.
//!
//! The generator never goes back: when the clock does not move, or moves
//! backwards, it counts up the sequence, and when the sequence of one
//! millisecond is used up it borrows the next millisecond. After a restart it
//! resumes after the largest identifier the database holds, so a clock that
//! was set back between two runs cannot make it assign an identifier twice.
//!
//! Track identifiers are 32 bits and live only as long as the process: see
//! [`TrackIds`].

use core::fmt;

use parties_perm::Timestamp;
use parties_proto::ids::{EPOCH_UNIX_MS, SEQUENCE_BITS, TimeSortableId, TrackId};

/// Assigns time-sortable identifiers in strictly increasing order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct IdGenerator {
    /// The timestamp and the sequence of the last identifier assigned.
    last: Option<(u64, u32)>,
}

impl IdGenerator {
    /// A generator that has assigned nothing yet.
    #[must_use]
    pub const fn new() -> Self {
        Self { last: None }
    }

    /// A generator that continues after `raw`, the largest identifier
    /// assigned so far. 0 stands for "none".
    #[must_use]
    pub const fn resume_after(raw: u64) -> Self {
        match TimeSortableId::from_raw(raw) {
            Some(id) => Self {
                last: Some((id.timestamp_ms(), id.sequence())),
            },
            None => Self::new(),
        }
    }

    /// The next identifier, as its integer form. It is never 0 and always
    /// greater than every identifier assigned before.
    pub fn next(&mut self, now: Timestamp) -> u64 {
        let clock = now
            .0
            .saturating_sub(EPOCH_UNIX_MS)
            .min(TimeSortableId::MAX_TIMESTAMP_MS);
        let (mut timestamp, mut sequence) = match self.last {
            Some((last, sequence)) if clock <= last => {
                if sequence < TimeSortableId::MAX_SEQUENCE {
                    (last, sequence + 1)
                } else {
                    (last.saturating_add(1), 0)
                }
            }
            _ => (clock, 0),
        };
        // The identifier 0 stands for "none".
        if timestamp == 0 && sequence == 0 {
            sequence = 1;
        }
        // Past the year 2165 the timestamp no longer fits; stay at the last
        // millisecond and keep the sequence moving.
        if timestamp > TimeSortableId::MAX_TIMESTAMP_MS {
            timestamp = TimeSortableId::MAX_TIMESTAMP_MS;
            sequence = TimeSortableId::MAX_SEQUENCE;
        }
        self.last = Some((timestamp, sequence));
        (timestamp << SEQUENCE_BITS) | u64::from(sequence)
    }
}

/// Identifies a ban. Time-sortable, like the identifiers of the protocol.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BanId(pub u64);

impl fmt::Display for BanId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

/// Assigns track identifiers.
///
/// A track id is the only identifier on the media plane, where it travels as
/// a variable-length integer, so small numbers are cheaper. The ids count up
/// from 1 and wrap around; an id that is still in use is skipped. An id is
/// not handed out again right after its track ended, so a late packet of the
/// old track is not taken for one of the new track.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrackIds {
    next: u32,
}

impl Default for TrackIds {
    fn default() -> Self {
        Self::new()
    }
}

impl TrackIds {
    /// A generator that starts at 1.
    #[must_use]
    pub const fn new() -> Self {
        Self { next: 1 }
    }

    /// The next free id. `in_use` says whether an id belongs to a published
    /// track. Returns `None` when every id is in use, which the bound on
    /// tracks per session makes unreachable.
    pub fn next(&mut self, in_use: impl Fn(TrackId) -> bool) -> Option<TrackId> {
        // The loop is bounded by the number of tracks that can exist plus
        // one, and that number is far below what a `u32` holds.
        for _ in 0..=u32::MAX {
            let candidate = TrackId(self.next);
            self.next = self.next.checked_add(1).unwrap_or(1);
            if candidate.0 != 0 && !in_use(candidate) {
                return Some(candidate);
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const T0: u64 = EPOCH_UNIX_MS + 1000;

    #[test]
    fn identifiers_increase_and_carry_the_time() {
        let mut ids = IdGenerator::new();
        let first = ids.next(Timestamp(T0));
        let second = ids.next(Timestamp(T0));
        let third = ids.next(Timestamp(T0 + 5));
        assert!(first < second && second < third);
        let first = TimeSortableId::from_raw(first).expect("not zero");
        assert_eq!(first.unix_ms(), T0);
        assert_eq!(first.sequence(), 0);
        let third = TimeSortableId::from_raw(third).expect("not zero");
        assert_eq!(third.unix_ms(), T0 + 5);
    }

    #[test]
    fn a_clock_before_the_epoch_or_going_back_never_repeats_an_identifier() {
        let mut ids = IdGenerator::new();
        let first = ids.next(Timestamp(0));
        assert_ne!(first, 0, "0 stands for none");
        let second = ids.next(Timestamp(0));
        assert!(second > first);
        let later = ids.next(Timestamp(T0));
        let back = ids.next(Timestamp(T0 - 500));
        assert!(back > later);
    }

    #[test]
    fn a_used_up_sequence_borrows_the_next_millisecond() {
        let last = (1u64 << SEQUENCE_BITS) | u64::from(TimeSortableId::MAX_SEQUENCE);
        let mut ids = IdGenerator::resume_after(last);
        let next = ids.next(Timestamp(EPOCH_UNIX_MS));
        assert_eq!(next, 2u64 << SEQUENCE_BITS);
    }

    #[test]
    fn a_generator_resumes_after_the_largest_identifier() {
        let mut ids = IdGenerator::new();
        let assigned = ids.next(Timestamp(T0 + 10_000));
        let mut resumed = IdGenerator::resume_after(assigned);
        // The clock was set back between the two runs.
        assert!(resumed.next(Timestamp(T0)) > assigned);
    }

    #[test]
    fn the_end_of_the_timestamp_range_does_not_wrap() {
        let mut ids = IdGenerator::new();
        let id = ids.next(Timestamp(u64::MAX));
        assert!(id < 1 << 63 || id >> SEQUENCE_BITS == TimeSortableId::MAX_TIMESTAMP_MS);
        let again = ids.next(Timestamp(u64::MAX));
        assert!(again >= id);
    }

    #[test]
    fn track_ids_skip_zero_and_ids_in_use_and_wrap() {
        let mut tracks = TrackIds::new();
        assert_eq!(tracks.next(|_| false), Some(TrackId(1)));
        assert_eq!(tracks.next(|id| id == TrackId(2)), Some(TrackId(3)));
        let mut tracks = TrackIds { next: u32::MAX };
        assert_eq!(tracks.next(|_| false), Some(TrackId(u32::MAX)));
        assert_eq!(tracks.next(|_| false), Some(TrackId(1)));
    }
}
