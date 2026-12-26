//! How long a call of the MediaCodec decoder waits for a picture: for a codec
//! that answers at once, one that holds units back, one that is late once, and
//! one that works on several units at a time.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use parties_encdec::backends::media_codec::flight::{
    FIRST_PICTURE_WAIT, Flight, MAX_OVERLAP, MAX_UNITS_IN_FLIGHT, PICTURE_WAIT,
};

/// A codec that gives each picture `holds` units late, driven as the
/// decoder drives it. Returns the longest wait of each call that ran out.
fn drive(flight: &mut Flight, holds: usize, calls: usize) -> Vec<Option<Duration>> {
    let mut inside: Vec<i64> = Vec::new();
    (0..calls)
        .map(|call| {
            inside.push(flight.unit_queued(call as i64).expect("not stalled"));
            while inside.len() > holds {
                assert!(flight.picture_came(inside.remove(0)).is_some());
            }
            let ran_out = flight.waits().then(|| flight.longest_wait());
            if ran_out.is_some() {
                flight.waited_in_vain();
            }
            ran_out
        })
        .collect()
}

#[test]
fn a_codec_that_answers_at_once_is_always_waited_for() {
    let mut flight = Flight::new();
    assert_eq!(drive(&mut flight, 0, 5), [None; 5]);
    let time = flight.unit_queued(7).expect("a time");
    assert!(flight.waits());
    assert_eq!(flight.picture_came(time), Some(7));
    assert!(!flight.waits());
}

/// Two units deep: two calls wait in vain, the first of them longer, and no
/// call after them.
#[test]
fn a_codec_that_holds_units_back_is_waited_for_only_while_it_is_learned() {
    let mut flight = Flight::new();
    assert_eq!(
        drive(&mut flight, 2, 6),
        [
            Some(FIRST_PICTURE_WAIT),
            Some(PICTURE_WAIT),
            None,
            None,
            None,
            None
        ]
    );
    assert!(FIRST_PICTURE_WAIT > PICTURE_WAIT);
}

/// A codec that was late once is waited for again from the next unit on.
#[test]
fn the_depth_falls_when_the_codec_catches_up() {
    let mut flight = Flight::new();
    drive(&mut flight, 0, 1);
    let late = flight.unit_queued(1).expect("a time");
    flight.waited_in_vain();
    assert!(!flight.waits(), "one unit may stay in this codec");

    // It came out before the next unit goes in: the codec holds none.
    assert_eq!(flight.picture_came(late), Some(1));
    let own = flight.unit_queued(2).expect("a time");
    assert!(flight.waits(), "no unit stays in it any more");
    assert_eq!(flight.picture_came(own), Some(2));
    assert!(!flight.waits());
}

/// A phone in time, in microseconds: a stream of units, a codec that takes
/// some time for each and gives a picture only when `holds` more units went
/// in, and calls that do what those of the decoder do.
struct Phone {
    flight: Flight,
    began: Instant,
    /// The time from one unit of the stream to the next.
    every: u64,
    holds: usize,
    /// The units without a picture yet: the time each was given, and when
    /// the codec is done with it.
    inside: VecDeque<(i64, u64)>,
    /// When the codec takes up the next unit.
    free_at: u64,
    now: u64,
}

/// What a codec needs for a unit.
#[derive(Clone, Copy)]
struct Pace {
    /// Until it takes up the next one.
    work: u64,
    /// From the start of its work to the picture.
    through: u64,
    /// For the call to copy the picture out of the codec.
    copy: u64,
}

impl Pace {
    /// One unit after the other.
    const fn serial(ms: u64) -> Self {
        Self::overlapping(ms, ms)
    }

    const fn overlapping(work_ms: u64, through_ms: u64) -> Self {
        Self {
            work: work_ms * 1_000,
            through: through_ms * 1_000,
            copy: 0,
        }
    }

    const fn with_copy(self, ms: u64) -> Self {
        Self {
            copy: ms * 1_000,
            ..self
        }
    }
}

/// What one call did.
#[derive(Debug, PartialEq, Eq)]
struct Answer {
    /// The unit whose picture it returned.
    picture: Option<i64>,
    in_vain: bool,
}

const AT_30: u64 = 33_000;
const AT_60: u64 = 16_667;

/// A codec that is not late.
const ON_TIME: Pace = Pace::serial(8);

impl Phone {
    fn new(every: u64, holds: usize) -> Self {
        Self {
            flight: Flight::new(),
            began: Instant::now(),
            every,
            holds,
            inside: VecDeque::new(),
            free_at: 0,
            now: 0,
        }
    }

    fn clock(&self) -> Instant {
        self.began + Duration::from_micros(self.now)
    }

    /// When the unit `unit` comes out of a stream without a gap.
    fn arrival(&self, unit: i64) -> u64 {
        unit.unsigned_abs() * self.every
    }

    /// When the next picture is ready, if one comes without another unit.
    fn next_ready(&self) -> Option<u64> {
        let (_, done) = self.inside.front()?;
        (self.inside.len() > self.holds).then_some(*done)
    }

    fn take_ready(&mut self, newest: &mut Option<i64>) {
        while self.next_ready().is_some_and(|ready| ready <= self.now) {
            let (time_us, _) = self.inside.pop_front().expect("one is ready");
            *newest = self.flight.picture_came(time_us).or(*newest);
        }
    }

    /// The call for the unit `unit`, which comes when it is due.
    fn call(&mut self, unit: i64, pace: Pace) -> Answer {
        self.call_at(self.arrival(unit), unit, pace)
    }

    /// The call for the unit `unit`, which comes at `arrives`: then, or when
    /// the call before it is over.
    fn call_at(&mut self, arrives: u64, unit: i64, pace: Pace) -> Answer {
        self.now = self.now.max(arrives);
        self.flight.call_starts(self.clock());
        let (mut picture, mut in_vain) = (None, false);
        self.take_ready(&mut picture);
        let time_us = self.flight.unit_queued(unit).expect("not stalled");
        let begins = self.free_at.max(self.now);
        self.free_at = begins + pace.work;
        self.inside.push_back((time_us, begins + pace.through));

        let longest = self.flight.longest_wait().as_micros();
        let deadline = self.now + u64::try_from(longest).expect("some milliseconds");
        let mut waited = false;
        loop {
            self.take_ready(&mut picture);
            if !self.flight.waits() {
                break;
            }
            waited = true;
            match self.next_ready().filter(|ready| *ready <= deadline) {
                Some(ready) => self.now = ready,
                None => {
                    self.now = deadline;
                    self.flight.waited_in_vain();
                    in_vain = true;
                    break;
                }
            }
        }
        if picture.is_some() {
            self.now += pace.copy;
        }
        self.flight.call_ends(self.clock(), waited);
        Answer { picture, in_vain }
    }

    /// The calls for `units`, which come when they are due. Returns how old
    /// each picture was when it was handed out: the time since its unit came.
    fn delays(&mut self, units: core::ops::Range<i64>, pace: Pace) -> Vec<u64> {
        let mut delays = Vec::new();
        for unit in units {
            if let Some(picture) = self.call(unit, pace).picture {
                delays.push(self.now - self.arrival(picture));
            }
        }
        delays
    }
}

/// The picture of its own unit, without a wait in vain.
const fn own(unit: i64) -> Answer {
    Answer {
        picture: Some(unit),
        in_vain: false,
    }
}

#[test]
fn one_late_picture_makes_no_later_one_late() {
    let mut phone = Phone::new(AT_30, 0);
    for unit in 0..5 {
        assert_eq!(phone.call(unit, ON_TIME), own(unit));
    }
    let late = phone.call(5, Pace::serial(50));
    assert_eq!((late.picture, late.in_vain), (None, true));
    // It is not out yet when the next unit comes, 40 ms after it, so that
    // call returns it. No call after that is late.
    let after = phone.call(6, ON_TIME);
    assert_eq!((after.picture, after.in_vain), (Some(5), false));
    for unit in 7..40 {
        assert_eq!(phone.call(unit, ON_TIME), own(unit));
    }
}

/// The units that came meanwhile are answered one late, until the calls are
/// as far as the stream.
#[test]
fn a_late_first_picture_makes_no_later_one_late() {
    let mut phone = Phone::new(AT_30, 0);
    let first = phone.call(0, Pace::serial(300));
    assert_eq!((first.picture, first.in_vain), (None, true));
    let caught_up = (1..40)
        .find(|&unit| phone.call(unit, ON_TIME) == own(unit))
        .expect("it catches up");
    assert!(
        caught_up <= 300 / 25 + 1,
        "33 ms a unit and 8 ms a picture: {caught_up}"
    );
    for unit in caught_up + 1..80 {
        assert_eq!(phone.call(unit, ON_TIME), own(unit));
    }
}

#[test]
fn a_codec_that_holds_units_back_is_not_waited_for_in_vain_once_it_is_known() {
    for holds in [1, 2] {
        let mut phone = Phone::new(AT_30, holds);
        let learned = i64::try_from(holds).expect("one or two");
        for unit in 0..learned {
            let answer = phone.call(unit, ON_TIME);
            assert_eq!((answer.picture, answer.in_vain), (None, true));
        }
        for unit in learned..40 {
            assert_eq!(phone.call(unit, ON_TIME), own(unit - learned), "{unit}");
        }
    }
}

/// 5 ms of work and a long way through: waited for one by one such a codec
/// gives too few pictures for the stream.
#[test]
fn a_codec_that_overlaps_its_work_keeps_up() {
    for (every, through_ms) in [(AT_60, 30), (AT_60, 45), (AT_30, 30), (AT_30, 45)] {
        let what = format!("{through_ms} ms through, a unit every {every} us");
        let mut phone = Phone::new(every, 0);
        let pace = Pace::overlapping(5, through_ms);
        let delays = phone.delays(0..300, pace);
        // While it is learned the calls fall behind by some units.
        let most = delays.iter().max().expect("pictures");
        assert!(*most <= through_ms * 1_000 + 8 * AT_60, "{what}: {most}");
        // Then every picture is handed out when it is done.
        assert!(delays.len() >= 290, "{what}: {} pictures", delays.len());
        let settled = &delays[150..];
        assert!(
            settled.iter().all(|delay| *delay == through_ms * 1_000),
            "{what}: {settled:?}"
        );
    }
}

/// A codec that is quick is waited for at any rate of the stream.
#[test]
fn a_quick_codec_gets_no_unit_of_delay() {
    for every in [AT_60, AT_30] {
        let mut phone = Phone::new(every, 0);
        for unit in 0..300 {
            assert_eq!(phone.call(unit, ON_TIME), own(unit));
        }
    }
}

/// A codec that is through with a unit about when the next one comes, and calls
/// that copy the picture besides: the calls end up now before and now after the
/// next unit. Few pictures are passed over for it, and the delay stays small.
#[test]
fn a_codec_as_fast_as_the_stream_does_not_go_back_and_forth() {
    for (every, through_ms) in [
        (AT_60, 14),
        (AT_60, 17),
        (AT_60, 33),
        (AT_30, 30),
        (AT_30, 32),
    ] {
        for copy_ms in [0, 3] {
            let what = format!("{through_ms} and {copy_ms} ms, a unit every {every} us");
            let pace = Pace::overlapping(5, through_ms).with_copy(copy_ms);
            let delays = Phone::new(every, 0).delays(0..300, pace);
            assert!(delays.len() >= 290, "{what}: {} pictures", delays.len());
            let most = delays[150..].iter().max().expect("pictures");
            let at_once = (through_ms + copy_ms) * 1_000;
            assert!(*most <= at_once + 2 * every, "{what}: {most}");
        }
    }
}

/// Ten units come at once after a gap. A codec that is quick works them off
/// without a delay; one that overlaps its work gets its delay back after them.
#[test]
fn a_burst_is_worked_off_and_leaves_no_delay() {
    for pace in [ON_TIME, Pace::overlapping(5, 15)] {
        let mut phone = Phone::new(AT_60, 0);
        for unit in 0..20 {
            assert_eq!(phone.call(unit, pace), own(unit));
        }
        let together = phone.arrival(29);
        for unit in 20..30 {
            assert_eq!(phone.call_at(together, unit, pace), own(unit));
        }
        for unit in 30..200 {
            assert_eq!(phone.call(unit, pace), own(unit));
        }
        assert_eq!(phone.now, phone.arrival(199) + pace.through);
    }

    // Quick enough for 30 pictures a second, and not for a burst.
    let pace = Pace::overlapping(5, 30);
    let mut phone = Phone::new(AT_30, 0);
    let before = phone.delays(0..20, pace);
    assert!(before.iter().all(|delay| *delay == pace.through));
    let together = phone.arrival(29);
    let mut overlapped = false;
    for unit in 20..30 {
        overlapped |= phone.call_at(together, unit, pace) != own(unit);
    }
    assert!(overlapped, "300 ms of waiting would be too much");
    phone.delays(30..80, pace);
    for unit in 80..110 {
        assert_eq!(phone.call(unit, pace), own(unit));
    }
}

/// A busy stretch, and then a share that changes now and then: a change is
/// shown when it comes, and not with the one after it.
#[test]
fn after_a_pause_each_call_returns_its_own_picture() {
    for through_ms in [20, 30] {
        for apart in [300_000, 1_000_000] {
            let pace = Pace::overlapping(5, through_ms);
            let mut phone = Phone::new(AT_60, 0);
            let mut overlapped = false;
            for unit in 0..120 {
                overlapped |= phone.call(unit, pace) != own(unit);
            }
            assert!(overlapped, "{through_ms} ms through and 60 a second");
            let mut arrives = phone.arrival(119);
            for unit in 120..160 {
                arrives += apart;
                assert_eq!(phone.call_at(arrives, unit, pace), own(unit));
            }
        }
    }
}

/// A codec that is too slow and works on one unit after the other is not
/// helped by more of them, and does not get ever more.
#[test]
fn a_codec_that_is_too_slow_gets_only_so_many_units() {
    let mut phone = Phone::new(AT_60, 0);
    for unit in 0..100 {
        phone.call(unit, Pace::serial(25));
        assert!(phone.inside.len() <= MAX_OVERLAP, "{unit}");
    }
}

/// A picture answers the units before it too: a unit without a picture (a
/// broken one) does not count as held back for ever.
#[test]
fn a_picture_answers_every_unit_before_it() {
    let mut flight = Flight::new();
    let times: Vec<i64> = (10..14)
        .map(|timestamp| flight.unit_queued(timestamp).expect("a time"))
        .collect();
    assert!(times.windows(2).all(|pair| pair[0] < pair[1]), "{times:?}");
    assert_eq!(flight.picture_came(times[2]), Some(12));
    assert_eq!(flight.picture_came(times[1]), None, "answered already");
    assert_eq!(flight.picture_came(times[3]), Some(13));
    assert!(!flight.waits());
    assert_eq!(flight.picture_came(i64::MAX), None, "nothing is in it");
}

/// Codecs that count in 90 kHz give a time back that is a little off.
#[test]
fn a_time_that_was_rounded_finds_its_unit() {
    let mut flight = Flight::new();
    for timestamp in 0..4 {
        flight.unit_queued(timestamp).expect("a time");
    }
    let second = {
        let mut other = Flight::new();
        other.unit_queued(0);
        other.unit_queued(1).expect("a time")
    };
    assert_eq!(flight.picture_came(second - 11), Some(1));
    assert_eq!(flight.picture_came(second * 2 + 11), Some(2));
    assert_eq!(flight.picture_came(-1_000_000), None);
}

#[test]
fn a_codec_that_only_takes_has_stalled() {
    let mut flight = Flight::new();
    let mut last = -1;
    for timestamp in 0..MAX_UNITS_IN_FLIGHT as i64 {
        last = flight.unit_queued(timestamp).expect("room");
    }
    assert_eq!(flight.unit_queued(99), None);
    assert!(flight.picture_came(last).is_some());
    assert!(
        flight.unit_queued(99).is_some(),
        "a picture proves it alive"
    );
}
