//! A hitch of the graphics card and how the share catches up after it, in
//! made-up time: the loops of the hardware encoders with the real queue
//! behind them, the turns of the encode thread, the measure of the pipeline
//! and the watch.

use std::collections::VecDeque;

use parties_encdec::EncodedFrame;
use parties_encdec::backends::media_foundation::{MAX_QUEUED_INPUTS, OutputQueue};
use parties_video::handover::HandoverMeter;
use parties_video::limits::ENCODE_TICK;

use super::link::Path;
use super::*;

/// How long a query of an encoder set to 60 frames a second waits.
const QUERY_US: i64 = 16_000;

/// How many queries in vain a call of AMF makes, and what it waits after
/// each.
const EMPTY_QUERIES: usize = 3;
const PAUSE_US: i64 = 1_000;

/// How many frames a driver of Media Foundation takes ahead of the card, in
/// these tests.
const DRIVER_FRAMES: usize = 2;

/// How a call gives what is ready.
#[derive(Clone, Copy, Debug)]
pub(super) enum Loop {
    /// AMF: it collects every unit that is owed, the one of its own frame
    /// too, and gives the oldest.
    Collects,
    /// Media Foundation: units come into the queue on their own, and it
    /// waits for one only while there is none.
    TakesOne,
}

/// When something else holds the card.
#[derive(Clone, Copy, Debug)]
pub(super) struct Busy {
    from_us: i64,
    for_us: i64,
    every_us: i64,
}

impl Busy {
    pub(super) const fn once(from_us: i64, for_us: i64) -> Self {
        Self::each(i64::MAX, from_us, for_us)
    }

    /// For `for_us` of every `every_us`, from `from_us` on.
    pub(super) const fn each(every_us: i64, from_us: i64, for_us: i64) -> Self {
        Self {
            from_us,
            for_us,
            every_us,
        }
    }

    /// When the card is free, `at_us` at the earliest.
    fn free_from(self, at_us: i64) -> i64 {
        let into_us = (at_us - self.from_us) % self.every_us;
        if (0..self.for_us).contains(&into_us) {
            at_us - into_us + self.for_us
        } else {
            at_us
        }
    }
}

/// An encoder on a card that something else holds for a while.
pub(super) struct Encoder {
    how: Loop,
    encode_us: i64,
    busy: Busy,
    /// What waits for the card: when each frame was captured and when it
    /// went in.
    driver: VecDeque<(i64, i64)>,
    /// When the card was done with the last it encoded.
    done_us: i64,
    outputs: OutputQueue,
}

impl Encoder {
    pub(super) fn new(how: Loop, encode_us: i64, busy: Busy) -> Self {
        Self {
            how,
            encode_us,
            busy,
            driver: VecDeque::new(),
            done_us: 0,
            outputs: OutputQueue::new(),
        }
    }

    /// When the oldest frame that waits for the card is encoded: one goes
    /// after the other.
    fn next_done_us(&self) -> Option<i64> {
        let &(_, given_us) = self.driver.front()?;
        let from_us = self.busy.free_from(given_us.max(self.done_us));
        Some(from_us + self.encode_us)
    }

    /// What is done at `now_us` goes into the queue.
    fn collect(&mut self, now_us: i64) {
        while let Some(done_us) = self.next_done_us().filter(|&done_us| done_us <= now_us)
            && let Some((capture_us, _)) = self.driver.pop_front()
        {
            self.done_us = done_us;
            self.outputs.push(EncodedFrame {
                codec: Codec::H264,
                keyframe: false,
                timestamp: capture_us,
                data: Vec::new(),
            });
        }
    }

    /// Without a frame, at `now_us`: the card is asked by AMF, with one
    /// query. Returns when the call was done.
    fn ask(&mut self, now_us: i64) -> i64 {
        let answered_us = match (self.how, self.next_done_us()) {
            (Loop::Collects, Some(done_us)) => done_us.clamp(now_us, now_us + QUERY_US),
            _ => now_us,
        };
        self.collect(answered_us);
        answered_us
    }

    /// The oldest unit that is done at `now_us`: when it was captured.
    /// Media Foundation puts them into the queue on its own.
    fn take_finished(&mut self, now_us: i64) -> Option<i64> {
        if matches!(self.how, Loop::TakesOne) {
            self.collect(now_us);
        }
        self.outputs.pop().map(|unit| unit.timestamp)
    }

    /// Encodes the frame captured at `capture_us`, from `now_us`. Returns
    /// when the call was done, and when the frame it gave was captured.
    fn encode(&mut self, now_us: i64, capture_us: i64) -> (i64, Option<i64>) {
        let mut at_us = now_us;
        self.collect(at_us);
        if matches!(self.how, Loop::TakesOne)
            && self.driver.len() >= DRIVER_FRAMES + MAX_QUEUED_INPUTS
        {
            // The oldest that waits in front of the driver is given up.
            self.driver.remove(DRIVER_FRAMES);
        }
        self.driver.push_back((capture_us, now_us));
        match self.how {
            Loop::Collects => {
                let mut empty = 0;
                while let Some(done_us) = self.next_done_us()
                    && empty < EMPTY_QUERIES
                {
                    if done_us <= at_us + QUERY_US {
                        at_us = at_us.max(done_us);
                        self.collect(at_us);
                    } else {
                        at_us += QUERY_US + PAUSE_US;
                        empty += 1;
                    }
                }
            }
            Loop::TakesOne => {
                if self.outputs.is_empty()
                    && let Some(done_us) = self.next_done_us()
                {
                    at_us = done_us.clamp(at_us, at_us + QUERY_US);
                    self.collect(at_us);
                }
            }
        }
        (at_us, self.outputs.pop().map(|unit| unit.timestamp))
    }

    /// How many frames are inside.
    fn inside(&self) -> usize {
        self.driver.len() + self.outputs.len()
    }
}

/// The encode thread: the encoder, and what came out of it.
pub(super) struct EncodeThread {
    encoder: Encoder,
    pub(super) path: Path,
    meter: HandoverMeter,
    /// For each frame, when it was captured and when it was handed over.
    pub(super) sent: Vec<(i64, i64)>,
}

impl EncodeThread {
    fn send(&mut self, now_us: i64, capture_us: i64) {
        self.meter.add(now_us, capture_us);
        self.path.send(now_us);
        self.sent.push((capture_us, now_us));
    }

    fn send_finished(&mut self, now_us: i64) {
        while let Some(capture_us) = self.encoder.take_finished(now_us) {
            self.send(now_us, capture_us);
        }
    }

    /// The frame captured at `capture_us` goes into the encoder at
    /// `taken_us` if it is admitted, and what comes out to the transport.
    /// Returns when the thread was done with it.
    fn pass(&mut self, stats: &mut SendStats, taken_us: i64, capture_us: i64) -> i64 {
        self.send_finished(taken_us);
        self.path.feedback(taken_us);
        if !self.path.admits(taken_us) {
            stats.drops.add_n(SendDrop::Admission, 1);
            return taken_us;
        }
        stats.frames_submitted += 1;
        let (done_us, out) = self.encoder.encode(taken_us, capture_us);
        self.meter
            .on_encoded(capture_us, taken_us, done_us, out.is_none());
        if let Some(out_us) = out {
            self.send(done_us, out_us);
        }
        self.send_finished(done_us);
        done_us
    }

    /// No frame comes from `from_us` to `until_us`. Returns when the thread
    /// is free then: a query that runs is waited for.
    fn idle(&mut self, from_us: i64, until_us: i64) -> i64 {
        let tick_us = i64::try_from(ENCODE_TICK.as_micros()).unwrap();
        let mut free_us = from_us;
        while free_us + tick_us < until_us {
            free_us = self.encoder.ask(free_us + tick_us);
            self.send_finished(free_us);
            self.path.feedback(free_us);
        }
        free_us
    }
}

/// `seconds` of a source of `fps` a second through `encoder` and `path`,
/// and a second in which it stands still.
pub(super) fn share_through(
    encoder: Encoder,
    path: Path,
    fps: i64,
    seconds: i64,
) -> (Shared, EncodeThread) {
    let mut shared = Shared::starts(ShareKind::Screen);
    let mut thread = EncodeThread {
        encoder,
        path,
        meter: HandoverMeter::default(),
        sent: Vec::new(),
    };
    let mut idle_from_us = 0;
    let mut published_us = 0;
    let mut waiting: Option<i64> = None;
    for index in 0..seconds * fps {
        let capture_us = shared.now_us.max(1 + index * SECOND_US / fps);
        // The encode thread takes the newest frame when it is done.
        if let Some(before_us) = waiting.take() {
            if idle_from_us <= capture_us {
                idle_from_us = thread.pass(&mut shared.stats, idle_from_us, before_us);
            } else {
                shared.stats.drops.add_n(SendDrop::Superseded, 1);
            }
        }
        shared.stats.frames_paced += 1;
        idle_from_us = thread.idle(idle_from_us, capture_us);
        if idle_from_us <= capture_us {
            idle_from_us = thread.pass(&mut shared.stats, capture_us, capture_us);
        } else {
            waiting = Some(capture_us);
        }
        shared.now_us = capture_us;
        if capture_us - published_us >= STATS_INTERVAL_US {
            published_us = capture_us;
            shared.stats.at_us = capture_us;
            shared.stats.handover = thread.meter.stats(capture_us);
            shared.stats.controller = thread.path.stats();
        }
        shared.ask();
    }
    let end_us = idle_from_us.max(shared.now_us);
    thread.idle(end_us, end_us + SECOND_US);
    (shared, thread)
}

/// The most frames a hitch leaves on the card: what AMF takes, without
/// B-frames.
const MAX_LEFT: i64 = 16;

/// What a frame is late by besides its encode: nothing, but for the rounding
/// of the made-up times.
const KEPT_US: i64 = 1;

/// When the hitch of a test begins.
pub(super) const HITCH_US: i64 = 10 * SECOND_US;

#[test]
fn a_share_catches_up_after_a_hitch_and_nothing_is_told() {
    for how in [Loop::Collects, Loop::TakesOne] {
        for fps in [15, 20, 30, 60] {
            for hitch_us in [400_000, SECOND_US] {
                for encode_us in [4_000, 15_000] {
                    let what = format!("{how:?}, {fps}, {hitch_us}, {encode_us}");
                    let over_us = HITCH_US + hitch_us;
                    let encoder = Encoder::new(how, encode_us, Busy::once(HITCH_US, hitch_us));
                    let path = Path::with_room(fps);
                    let (shared, thread) = share_through(encoder, path, fps, 30);
                    assert_eq!(thread.encoder.inside(), 0, "{what}");
                    let sent = &thread.sent;
                    assert!(sent.is_sorted_by(|(a, _), (b, _)| a < b), "{what}");
                    // What was captured in the hitch comes when the card is
                    // done with it; the frames after that are as late as
                    // those before the hitch, and wait for no other frame.
                    let caught_up_us = over_us + 2 * MAX_LEFT * encode_us;
                    let latest = |from_us: i64, to_us: i64| {
                        let sent = sent.iter().filter(|(at, _)| (from_us..to_us).contains(at));
                        sent.map(|(at, out)| out - at).max()
                    };
                    let before = latest(0, HITCH_US - SECOND_US);
                    assert!(before <= Some(encode_us + KEPT_US), "{what}: {before:?}");
                    let after = latest(caught_up_us, i64::MAX);
                    assert!(after <= before, "{what}: {after:?}, {before:?}");
                    // A hitch of a second is not told by itself.
                    assert!(shared.turns.is_empty(), "{what}: {:?}", shared.turns);
                    assert_eq!(shared.watch.state(), KeepingUp::default(), "{what}");
                    assert_eq!(shared.stats.handover.stalls, 0, "{what}");
                }
            }
        }
    }
}

#[test]
fn a_card_that_stays_busy_is_told_and_is_over_ten_good_seconds_later() {
    for how in [Loop::Collects, Loop::TakesOne] {
        for fps in [15, 20, 30, 60] {
            let over_us = HITCH_US + 6 * SECOND_US;
            let encoder = Encoder::new(how, 4_000, Busy::once(HITCH_US, 6 * SECOND_US));
            let (shared, _) = share_through(encoder, Path::with_room(fps), fps, 30);
            let [(began_us, Turn::Began), (ended_us, Turn::Ended)] = shared.turns[..] else {
                panic!("{how:?}, {fps}: {:?}", shared.turns);
            };
            assert!((HITCH_US..over_us + SECOND_US).contains(&began_us));
            let good_us = i64::from(GOOD_SECONDS) * SECOND_US;
            assert!(
                ended_us <= over_us + good_us + 2 * SECOND_US,
                "{how:?}, {fps}"
            );
        }
    }
}

#[test]
fn a_card_that_gives_nothing_is_told_while_it_lasts() {
    for how in [Loop::Collects, Loop::TakesOne] {
        for fps in [15, 20, 30, 60] {
            let (from_us, for_us) = (5 * SECOND_US, 30 * SECOND_US);
            let encoder = Encoder::new(how, 4_000, Busy::once(from_us, for_us));
            let (shared, _) = share_through(encoder, Path::with_room(fps), fps, 60);
            let [(began_us, Turn::Began), (ended_us, Turn::Ended)] = shared.turns[..] else {
                panic!("{how:?}, {fps}: {:?}", shared.turns);
            };
            assert!(
                began_us <= from_us + 7 * SECOND_US,
                "{how:?}, {fps}: {began_us}"
            );
            assert!(ended_us > from_us + for_us, "{how:?}, {fps}: {ended_us}");
        }
    }
}

#[test]
fn an_encoder_too_slow_for_its_source_is_told() {
    // The card is free, and an encode takes three frame intervals.
    for how in [Loop::Collects, Loop::TakesOne] {
        for fps in [15, 20, 30, 60] {
            let encoder = Encoder::new(how, 3 * SECOND_US / fps, Busy::once(0, 0));
            let (shared, _) = share_through(encoder, Path::with_room(fps), fps, 30);
            assert_eq!(shared.turned(), [Turn::Began], "{how:?}, {fps}");
        }
    }
}
