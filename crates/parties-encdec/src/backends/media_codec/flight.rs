//! The access units a codec has taken and not answered yet, and how long a
//! call waits for the answer.
//!
//! [`decode`](crate::VideoDecoder::decode) is to return the picture of the
//! unit it is given, but a codec works beside the caller, and the decoder of
//! a phone may hold a few units back for good. So a call waits for the
//! picture of its unit, and when none comes in time it learns that this
//! codec is one unit deeper. From then on that many units may stay
//! unanswered without a wait.
//!
//! A codec that was only late once looks the same at that moment. It is told
//! apart when the next unit comes: what a codec holds for good is still in it
//! then, and what was late has come out. So the depth falls to what is left
//! in the codec before each unit.
//!
//! A codec may also take a unit long before it is done with the one before:
//! 5 ms of work each, and 30 ms from the input to the output. Whoever waits
//! for each picture gets no more than one in 30 ms from it, and falls behind a
//! stream of 60. That is seen from the calls: when one starts right after the
//! last ended, units are waiting for it. When a few such calls together lose a
//! whole picture on the stream, one more unit may stay in the codec, so that
//! its work overlaps. Calls that are quick enough work off what waits by
//! themselves, and get no delay for it. The way back is the one above, but
//! not at once: such a codec has that unit in it when the next one comes, and
//! when it has not for [`SPARE_CALLS`] in a row, it does not need it. After a
//! [`PAUSE`] of the stream it goes at once.

use core::time::Duration;
use std::collections::VecDeque;
use std::time::Instant;

/// How long a call waits for a picture: a little more than a frame of a
/// stream of 30 pictures a second. The decoder of a phone that is slower for
/// good does not follow such a stream. One that is slower once costs that
/// call its picture. A later one returns it, and as soon as the codec is
/// empty when a unit comes, each call waits for its own again.
pub const PICTURE_WAIT: Duration = Duration::from_millis(40);

/// How long the first call of a codec waits: the codec allocates its
/// buffers and powers the hardware up with the first unit. An estimate; no
/// phone was measured.
pub const FIRST_PICTURE_WAIT: Duration = Duration::from_millis(250);

/// How many units may be in a codec without a picture coming out: the most
/// pictures H.264 and H.265 let a decoder hold back (`max_dec_frame_buffering`,
/// `sps_max_dec_pic_buffering_minus1` + 1). One that holds more has stalled.
pub const MAX_UNITS_IN_FLIGHT: usize = 16;

/// How soon after the end of a call the next one starts when its unit was
/// waiting already. Between two calls the caller only hands a picture on. An
/// estimate; no phone was measured.
pub const RIGHT_AFTER: Duration = Duration::from_millis(1);

/// How many calls, each [`RIGHT_AFTER`] the one before, it takes at least to
/// call them too slow: the time of one or two says little, for overlapped
/// pictures come out in groups.
pub const CALLS_IN_A_ROW: u32 = 3;

/// How long a picture lasts at 60 a second, the usual rate of a share. Calls
/// that take no longer keep up.
pub const PICTURE_AT_60: Duration = Duration::from_micros(16_667);

/// The most units that stay in the codec for the sake of overlapping: with
/// the unit of the call four at once, enough for a codec that takes 60 ms and
/// a stream of 60 pictures a second. One that is slow and works on one unit
/// after the other gains nothing by it, and gets no more delay than this.
pub const MAX_OVERLAP: usize = 3;

/// How many calls without hurry have to find fewer units in the codec than may
/// overlap before fewer may. It counts calls and not time: at 60 pictures a
/// second they are half a second, and at most a little over three in a slow
/// stream, for calls further apart have a [`PAUSE`] between them. Each way back
/// costs a picture, which is passed over for the one after it, and a codec that
/// takes about as long as a picture lasts would go back and forth.
pub const SPARE_CALLS: u32 = 30;

/// Longer than pictures of a stream that goes on are apart, even at 15 a
/// second. After it no units overlap: a share that changes now and then would
/// show each change only with the next one.
pub const PAUSE: Duration = Duration::from_millis(100);

/// The distance between the times the units are given, in microseconds.
/// They only have to grow; these look like a stream of 60 pictures a second.
const UNIT_DISTANCE_US: i64 = 16_667;

/// An access unit in the codec.
#[derive(Clone, Copy, Debug)]
struct Unit {
    /// The time the codec was given for it.
    time_us: i64,
    /// The timestamp of the caller.
    timestamp: i64,
}

/// The units in one codec, oldest first. See the
/// [module documentation](self).
#[derive(Debug, Default)]
pub struct Flight {
    /// At most [`MAX_UNITS_IN_FLIGHT`].
    units: VecDeque<Unit>,
    next_time_us: i64,
    /// How many units may be unanswered without a wait.
    depth: usize,
    /// Whether a picture came, or a wait ran out: the codec has started.
    started: bool,
    /// When the last call ended.
    last_end: Option<Instant>,
    /// The call that runs began [`RIGHT_AFTER`] the last.
    is_hurried: bool,
    row: Row,
    /// The row that ended was too slow.
    is_behind: bool,
    overlap: Overlap,
}

/// The units that may stay in the codec so that its work overlaps.
#[derive(Debug, Default)]
struct Overlap {
    units: usize,
    /// How many calls in a row found fewer than that in the codec, and the
    /// most they found.
    spare_calls: u32,
    most_found: usize,
}

impl Overlap {
    fn of(units: usize) -> Self {
        Self {
            units,
            ..Self::default()
        }
    }

    /// A call without hurry found `left` units in the codec.
    fn found(&mut self, left: usize) {
        if left >= self.units {
            self.spare_calls = 0;
            self.most_found = 0;
            return;
        }
        self.spare_calls += 1;
        self.most_found = self.most_found.max(left);
        if self.spare_calls >= SPARE_CALLS {
            *self = Self::of(self.most_found);
        }
    }
}

/// Calls without a pause between them.
#[derive(Debug, Default)]
struct Row {
    /// When the first of them began.
    start: Option<Instant>,
    calls: u32,
    /// Whether one of them waited for a picture. Without that the time went
    /// elsewhere, and more units in the codec would not win it back.
    waited: bool,
}

impl Row {
    fn of(start: Instant) -> Self {
        Self {
            start: Some(start),
            ..Self::default()
        }
    }

    /// Whether these calls lost a whole picture on the stream, and waited: a
    /// smaller loss is worked off by the next pause.
    fn is_too_slow(&self, now: Instant) -> bool {
        let took = self
            .start
            .map_or(Duration::ZERO, |start| now.saturating_duration_since(start));
        self.waited && self.calls >= CALLS_IN_A_ROW && took > PICTURE_AT_60 * (self.calls + 1)
    }
}

impl Flight {
    /// Of a codec that was just made.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// A call begins, at `now`.
    pub fn call_starts(&mut self, now: Instant) {
        let since_last = self.last_end.map(|end| now.saturating_duration_since(end));
        self.is_hurried = since_last.is_some_and(|since| since <= RIGHT_AFTER);
        if since_last.is_some_and(|since| since > PAUSE) {
            self.overlap = Overlap::default();
        }
        if !self.is_hurried {
            self.is_behind = false;
        }
        if !self.is_hurried || self.row.start.is_none() {
            self.row = Row::of(now);
        }
    }

    /// The call ends, at `now`. `waited` says whether its picture was not
    /// there at once.
    pub fn call_ends(&mut self, now: Instant, waited: bool) {
        self.last_end = Some(now);
        self.row.calls += 1;
        self.row.waited |= waited;
        if self.row.is_too_slow(now) {
            self.is_behind = true;
            self.row = Row::default();
        }
    }

    /// A unit goes into the codec, after the pictures that are ready were
    /// taken. Returns the time to give it, larger than every one before, or
    /// `None` when the codec has stalled.
    ///
    /// The units that are in the codec now are all it can hold for good: it
    /// is waited for as one that holds no more. When the calls do not keep up
    /// one more may stay.
    pub fn unit_queued(&mut self, timestamp: i64) -> Option<i64> {
        if self.units.len() >= MAX_UNITS_IN_FLIGHT {
            return None;
        }
        let left = self.units.len();
        // While units wait, a codec that ran empty was not given enough.
        if !self.is_hurried {
            self.overlap.found(left);
        }
        self.depth = self.depth.min(left).max(self.overlap.units);
        if core::mem::take(&mut self.is_behind) && self.depth < MAX_OVERLAP {
            self.depth += 1;
            self.overlap = Overlap::of(self.depth);
        }
        let time_us = self.next_time_us;
        self.next_time_us = time_us.checked_add(UNIT_DISTANCE_US)?;
        self.units.push_back(Unit { time_us, timestamp });
        Some(time_us)
    }

    /// A picture came with the time `time_us`. Returns the timestamp of its
    /// unit, or `None` when it belongs to no unit in the codec. The units
    /// before it are answered too: the streams have no B-frames, so a unit
    /// that was passed over gets no picture any more.
    ///
    /// The time may be off by less than half the distance of two units, for
    /// codecs that count in another unit than microseconds.
    pub fn picture_came(&mut self, time_us: i64) -> Option<i64> {
        self.started = true;
        let latest = time_us.saturating_add(UNIT_DISTANCE_US / 2);
        let mut timestamp = None;
        while let Some(unit) = self.units.front().filter(|unit| unit.time_us <= latest) {
            timestamp = Some(unit.timestamp);
            self.units.pop_front();
        }
        timestamp
    }

    /// Whether the call goes on waiting for a picture.
    #[must_use]
    pub fn waits(&self) -> bool {
        self.units.len() > self.depth
    }

    /// The longest a call waits.
    #[must_use]
    pub const fn longest_wait(&self) -> Duration {
        if self.started {
            PICTURE_WAIT
        } else {
            FIRST_PICTURE_WAIT
        }
    }

    /// The wait ran out: this codec holds one unit more than was known. The
    /// calls so far say nothing of how fast it is with that.
    pub fn waited_in_vain(&mut self) {
        self.started = true;
        self.depth += 1;
        self.row = Row::default();
        self.is_behind = false;
    }
}
