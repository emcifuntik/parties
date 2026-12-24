//! A hitch of the graphics card, and what the hardware encoders keep
//! inside after it, in made-up time: their loops with the real queue
//! behind them, the measure of the pipeline and the watch.

use std::collections::VecDeque;

use parties_encdec::EncodedFrame;
use parties_encdec::backends::media_foundation::{MAX_QUEUED_INPUTS, OutputQueue};
use parties_video::handover::HandoverMeter;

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
enum Loop {
    /// AMF: it collects every unit that is owed, the one of its own frame
    /// too, and gives the oldest.
    Collects,
    /// Media Foundation: units come into the queue on their own, and it
    /// waits for one only while there is none.
    TakesOne,
}

/// An encoder on a card that something else holds for a while.
struct Encoder {
    how: Loop,
    encode_us: i64,
    /// The card is held from the first to the second.
    busy_us: (i64, i64),
    /// What waits for the card: when each frame was captured and when it
    /// went in.
    driver: VecDeque<(i64, i64)>,
    /// When the card was done with the last it encoded.
    done_us: i64,
    outputs: OutputQueue,
}

impl Encoder {
    fn new(how: Loop, encode_us: i64, busy_us: (i64, i64)) -> Self {
        Self {
            how,
            encode_us,
            busy_us,
            driver: VecDeque::new(),
            done_us: 0,
            outputs: OutputQueue::new(),
        }
    }

    /// When the oldest frame that waits for the card is encoded: one goes
    /// after the other.
    fn next_done_us(&self) -> Option<i64> {
        let &(_, given_us) = self.driver.front()?;
        let mut from_us = given_us.max(self.done_us);
        if (self.busy_us.0..self.busy_us.1).contains(&from_us) {
            from_us = self.busy_us.1;
        }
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

/// The frame captured at `capture_us` goes into the encoder at `taken_us`,
/// and what comes out to the transport. Returns when the call was done.
fn pass(encoder: &mut Encoder, meter: &mut HandoverMeter, taken_us: i64, capture_us: i64) -> i64 {
    let (done_us, out) = encoder.encode(taken_us, capture_us);
    meter.on_encoded(capture_us, taken_us, done_us, out.is_none());
    if let Some(out_us) = out {
        meter.add(done_us, out_us);
    }
    done_us
}

/// `seconds` of a source of `fps` a second through `encoder`. Also returns
/// how many frames were inside it in the end.
fn share_through(mut encoder: Encoder, fps: i64, seconds: i64) -> (Shared, usize) {
    let mut shared = Shared::starts(ShareKind::Screen);
    let mut meter = HandoverMeter::default();
    let mut idle_from_us = 0;
    let mut published_us = 0;
    let mut waiting: Option<i64> = None;
    for index in 0..seconds * fps {
        let capture_us = shared.now_us.max(1 + index * SECOND_US / fps);
        // The encode thread takes the newest frame when it is done.
        if let Some(before_us) = waiting.take() {
            if idle_from_us <= capture_us {
                shared.stats.frames_submitted += 1;
                idle_from_us = pass(&mut encoder, &mut meter, idle_from_us, before_us);
            } else {
                shared.stats.drops.add_n(SendDrop::Superseded, 1);
            }
        }
        shared.stats.frames_paced += 1;
        if idle_from_us <= capture_us {
            shared.stats.frames_submitted += 1;
            idle_from_us = pass(&mut encoder, &mut meter, capture_us, capture_us);
        } else {
            waiting = Some(capture_us);
        }
        shared.now_us = capture_us;
        if capture_us - published_us >= STATS_INTERVAL_US {
            published_us = capture_us;
            shared.stats.at_us = capture_us;
            shared.stats.handover = meter.stats(capture_us);
        }
        shared.ask();
    }
    (shared, encoder.inside())
}

/// When the hitch of a test begins.
const HITCH_US: i64 = 10 * SECOND_US;

#[test]
fn a_hitch_whose_frames_stay_in_the_encoder_does_not_last() {
    for how in [Loop::Collects, Loop::TakesOne] {
        for fps in [15, 20, 30, 60] {
            for hitch_us in [400_000, SECOND_US] {
                for encode_us in [4_000, 15_000] {
                    let what = format!("{how:?}, {fps}, {hitch_us}, {encode_us}");
                    let over_us = HITCH_US + hitch_us;
                    let encoder = Encoder::new(how, encode_us, (HITCH_US, over_us));
                    let (shared, inside) = share_through(encoder, fps, 30);
                    assert!((3..=8).contains(&inside), "{what}: {inside} inside");
                    // A hitch of a second is not told by itself, and what
                    // stays inside after it is not either.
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
            let encoder = Encoder::new(how, 4_000, (HITCH_US, over_us));
            let (shared, inside) = share_through(encoder, fps, 30);
            assert!(inside >= 3, "{how:?}, {fps}: {inside} inside");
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
            let busy_us = (5 * SECOND_US, 35 * SECOND_US);
            let (shared, _) = share_through(Encoder::new(how, 4_000, busy_us), fps, 60);
            let [(began_us, Turn::Began), (ended_us, Turn::Ended)] = shared.turns[..] else {
                panic!("{how:?}, {fps}: {:?}", shared.turns);
            };
            assert!(
                began_us <= busy_us.0 + 7 * SECOND_US,
                "{how:?}, {fps}: {began_us}"
            );
            assert!(ended_us > busy_us.1, "{how:?}, {fps}: {ended_us}");
        }
    }
}

#[test]
fn an_encoder_too_slow_for_its_source_is_told() {
    // The card is free, and an encode takes three frame intervals.
    for how in [Loop::Collects, Loop::TakesOne] {
        for fps in [15, 20, 30, 60] {
            let encoder = Encoder::new(how, 3 * SECOND_US / fps, (0, 0));
            let (shared, _) = share_through(encoder, fps, 30);
            assert_eq!(shared.turned(), [Turn::Began], "{how:?}, {fps}");
        }
    }
}
