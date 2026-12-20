//! Frame pacing: which captured frames go on toward the encoder.
//!
//! The pipeline owns the pacing, not the source: a screen is captured at
//! the display's refresh rate, a camera at the rate of its format, and the
//! pipeline thins that down to the frame rate of the share. This is the
//! phase accumulator of the C++ capture callback (`App::start_share`'s
//! frame-rate limiter, `client/src/windows/app.cpp`): the deadline advances
//! by one interval per admitted frame, so jitter in the delivery does not
//! bleed the rate below the target, and a stall longer than one interval
//! re-anchors the deadline instead of bursting to catch up.
//!
//! Two differences, on purpose.
//!
//! A frame that arrives up to a quarter of an interval before its deadline
//! is admitted ([`FramePacer::tolerance_us`]). The C++ compares to the
//! deadline exactly, which drops every other frame when the source runs at
//! the target rate and its deliveries jitter by a little (a 60 Hz display
//! shared at 60 fps, a synthetic source woken by a timer). The long-run
//! rate is still bounded by the target, because the deadline advances by a
//! full interval per admitted frame.
//!
//! A frame that arrives earlier than that is not thrown away: it is
//! **held** ([`FramePacer::offer`]), a newer one takes its place, and when
//! the deadline comes and nothing newer has, it goes on then
//! ([`FramePacer::take_held`]): the newest picture at the deadline, not
//! the first one after it. The C++ dropped the early frame, so the last
//! picture of a movement was sent only if the source stood still for a
//! while after it, and of two pictures that came close together the older
//! went out and the newer waited for the next change. What this does to
//! the patterns a screen delivers in is in the tests below: the rate of a
//! share is the same either way (the phase accumulator already makes up
//! for a late frame), what changes is which picture viewers are left with
//! and when.

use crate::limits::{MAX_FPS, MIN_FPS};

/// The interval of `fps` frames per second, in microseconds. The rate is
/// clamped to [`MIN_FPS`]..=[`MAX_FPS`].
#[must_use]
pub const fn frame_interval_us(fps: u32) -> i64 {
    let fps = if fps < MIN_FPS {
        MIN_FPS
    } else if fps > MAX_FPS {
        MAX_FPS
    } else {
        fps
    };
    1_000_000 / fps as i64
}

/// How many frames per frame interval a source that can be told a
/// shortest time between two frames is asked to allow: four. See
/// [`source_min_interval_us`].
pub const SOURCE_FRAMES_PER_INTERVAL: i64 = 4;

/// The shortest time between two frames to ask a source for, for a share
/// of `fps` frames per second, in microseconds: a quarter of the frame
/// interval (Windows Graphics Capture's `MinUpdateInterval`).
///
/// It is **not** the frame interval, which is what the C++ asked for and
/// what cost the frames of the owner's report (46 to 48 frames per second
/// of a share set to 60). A screen is composed on the ticks of its display,
/// and the system delivers a frame at the first tick that is at least this
/// long after the frame before. Asked for 16.666 ms on a 144 Hz display
/// (a tick every 6.944 ms), two ticks are 13.9 ms, too early, so every
/// third tick delivers: 20.8 ms, 48 frames per second, whatever the share
/// asks for. On a 60 Hz display the request equals the tick, and whether a
/// tick is "at least" that long after the one before is decided by the
/// jitter of the composition: some pass, some wait for the next.
///
/// A quarter of the interval is shorter than a tick of every display up to
/// four times the share's rate, where every tick delivers; on a faster
/// display the source delivers at most four times the share's rate. Either
/// way the source delivers at least the share's rate from any display that
/// refreshes at least that fast, and the [`FramePacer`] thins it. What the
/// source delivers and what the pacer takes are both counted
/// ([`SendStats`](crate::SendStats)).
#[must_use]
pub const fn source_min_interval_us(fps: u32) -> i64 {
    frame_interval_us(fps) / SOURCE_FRAMES_PER_INTERVAL
}

/// What the pacer says to a frame the source gave ([`FramePacer::offer`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Paced {
    /// It goes on toward the encoder now.
    Send,
    /// It came before its time. The caller keeps it: it goes on at the
    /// deadline ([`FramePacer::take_held`]) unless a newer frame comes
    /// first, which takes its place.
    Hold,
}

/// The pacing of one share. Pure: time is an argument.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FramePacer {
    interval_us: i64,
    /// The deadline of the next frame. `None`: the next frame is admitted.
    next_us: Option<i64>,
    /// The caller keeps a frame that came before its time.
    holding: bool,
    /// How often a stall re-anchored the deadline.
    stalls: u64,
}

impl FramePacer {
    /// A pacer for `fps` frames per second (clamped to
    /// [`MIN_FPS`]..=[`MAX_FPS`]) that admits the first frame.
    #[must_use]
    pub const fn new(fps: u32) -> Self {
        Self {
            interval_us: frame_interval_us(fps),
            next_us: None,
            holding: false,
            stalls: 0,
        }
    }

    /// Changes the frame rate. The deadline already set stays; the next
    /// admitted frame sets the following one at the new interval.
    pub const fn set_fps(&mut self, fps: u32) {
        self.interval_us = frame_interval_us(fps);
    }

    /// The interval between two admitted frames, in microseconds.
    #[must_use]
    pub const fn interval_us(&self) -> i64 {
        self.interval_us
    }

    /// How early a frame may arrive and still be admitted, in microseconds:
    /// a quarter of the interval.
    #[must_use]
    pub const fn tolerance_us(&self) -> i64 {
        self.interval_us / 4
    }

    /// How often the deadline was re-anchored since the start: a frame
    /// came more than two intervals after the deadline before it, and the
    /// frames of that hole are not made up for.
    #[must_use]
    pub const fn stalls(&self) -> u64 {
        self.stalls
    }

    /// Whether the frame captured at `now_us` goes on. `false`: the frame
    /// is dropped and the deadline does not move. A caller that can keep
    /// the refused frame uses [`offer`](Self::offer) instead.
    #[must_use = "a frame the pacer refuses must be dropped"]
    pub fn admit(&mut self, now_us: i64) -> bool {
        let Some(next_us) = self.next_us else {
            self.next_us = Some(now_us.saturating_add(self.interval_us));
            self.holding = false;
            return true;
        };
        if now_us.saturating_add(self.tolerance_us()) < next_us {
            return false;
        }
        let mut next = next_us.saturating_add(self.interval_us);
        // A stall left the deadline more than one interval in the past:
        // re-anchor instead of admitting a burst.
        if next < now_us.saturating_sub(self.interval_us) {
            next = now_us.saturating_add(self.interval_us);
            self.stalls = self.stalls.saturating_add(1);
        }
        self.next_us = Some(next);
        self.holding = false;
        true
    }

    /// What becomes of the frame captured at `now_us`: it goes on now, or
    /// the caller holds it for the deadline. It takes the place of a frame
    /// held before it either way: the caller drops that one.
    #[must_use = "a frame the pacer holds must be kept, and one before it dropped"]
    pub fn offer(&mut self, now_us: i64) -> Paced {
        if self.admit(now_us) {
            Paced::Send
        } else {
            self.holding = true;
            Paced::Hold
        }
    }

    /// How long from `now_us` until the held frame is due, in
    /// microseconds; 0 when it is due. `None`: no frame is held. The
    /// caller waits for its source no longer than this.
    #[must_use]
    pub const fn held_due_in_us(&self, now_us: i64) -> Option<i64> {
        match (self.holding, self.next_us) {
            (true, Some(next_us)) => {
                let wait = next_us.saturating_sub(now_us);
                Some(if wait < 0 { 0 } else { wait })
            }
            _ => None,
        }
    }

    /// Whether the held frame goes on at `now_us`: the deadline has come
    /// and nothing newer did. `true` once per held frame; the deadline
    /// advances as for an admitted frame.
    #[must_use = "a held frame that is due must be sent"]
    pub fn take_held(&mut self, now_us: i64) -> bool {
        match (self.holding, self.next_us) {
            (true, Some(next_us)) if now_us >= next_us => self.admit(now_us),
            _ => false,
        }
    }

    /// The held frame is gone without going on (it was too small, the
    /// share stops).
    pub const fn drop_held(&mut self) {
        self.holding = false;
    }

    /// Forgets the deadline and a held frame: the next frame is admitted.
    pub const fn reset(&mut self) {
        self.next_us = None;
        self.holding = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Admitted frames of a source delivering every `period_us` with a
    /// jitter pattern, over `duration_us`.
    fn run(fps: u32, period_us: i64, jitter: &[i64], duration_us: i64) -> u32 {
        let mut pacer = FramePacer::new(fps);
        let mut admitted = 0;
        let mut k = 0_usize;
        loop {
            let t = k as i64 * period_us + jitter[k % jitter.len()];
            if t >= duration_us {
                return admitted;
            }
            if pacer.admit(t) {
                admitted += 1;
            }
            k += 1;
        }
    }

    /// The times a display composing every `tick_us` delivers a changed
    /// picture at, to a source that asked for at least `min_interval_us`
    /// between two frames: the first tick that long after the frame
    /// before, where `changed(tick)` says whether the picture changed.
    fn deliveries(
        tick_us: i64,
        min_interval_us: i64,
        duration_us: i64,
        changed: impl Fn(i64) -> bool,
    ) -> Vec<i64> {
        let mut delivered: Vec<i64> = Vec::new();
        let mut pending = false;
        for tick in 0..duration_us / tick_us {
            pending |= changed(tick);
            let now = tick * tick_us;
            let due = delivered
                .last()
                .is_none_or(|last| now - last >= min_interval_us);
            if pending && due {
                delivered.push(now);
                pending = false;
            }
        }
        delivered
    }

    /// Frames per second the pacer of `fps` lets through of `delivered`.
    fn paced(fps: u32, delivered: &[i64], duration_us: i64) -> f64 {
        let mut pacer = FramePacer::new(fps);
        let admitted = delivered.iter().filter(|&&at| pacer.admit(at)).count();
        admitted as f64 * 1e6 / duration_us as f64
    }

    /// The tick of a display, in microseconds.
    const fn tick_us(hertz: i64) -> i64 {
        1_000_000 / hertz
    }

    const TEN_SECONDS: i64 = 10_000_000;

    /// One frame that went on toward the encoder.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    struct Out {
        /// When it went on.
        at_us: i64,
        /// Which delivery it was, counted from 0.
        delivery: usize,
        /// When that delivery came.
        delivered_us: i64,
    }

    /// The capture loop of the send pipeline on scripted deliveries
    /// (`send::capture_loop` without its threads and its source): each
    /// delivery is offered to the pacer; a held one goes on at the
    /// deadline unless a newer delivery comes first.
    fn capture(fps: u32, deliveries: &[i64]) -> Vec<Out> {
        let mut pacer = FramePacer::new(fps);
        let mut out = Vec::new();
        let mut held: Option<usize> = None;
        for (delivery, &at) in deliveries.iter().enumerate() {
            // The wait for this delivery ends at the deadline of the held
            // frame when that comes first.
            if let Some(waiting) = held
                && let Some(due_in) = pacer.held_due_in_us(deliveries[waiting])
            {
                let due = deliveries[waiting] + due_in;
                if due < at && pacer.take_held(due) {
                    out.push(Out {
                        at_us: due,
                        delivery: waiting,
                        delivered_us: deliveries[waiting],
                    });
                }
            }
            // A newer delivery takes the place of a held one either way.
            match pacer.offer(at) {
                Paced::Send => {
                    out.push(Out {
                        at_us: at,
                        delivery,
                        delivered_us: at,
                    });
                    held = None;
                }
                Paced::Hold => held = Some(delivery),
            }
        }
        // The source stands still from here on.
        if let Some(waiting) = held
            && let Some(due_in) = pacer.held_due_in_us(deliveries[waiting])
        {
            let due = deliveries[waiting] + due_in;
            assert!(pacer.take_held(due));
            out.push(Out {
                at_us: due,
                delivery: waiting,
                delivered_us: deliveries[waiting],
            });
        }
        out
    }

    /// The capture loop of before (the C++ rule): the first frame at or
    /// after the deadline goes on, an earlier one is dropped, and the
    /// newest one goes after all when the source then gave nothing for
    /// `MAX_SOURCE_WAIT`.
    fn capture_first_wins(fps: u32, deliveries: &[i64]) -> Vec<Out> {
        let wait = i64::try_from(crate::limits::MAX_SOURCE_WAIT.as_micros()).unwrap();
        let mut pacer = FramePacer::new(fps);
        let mut out = Vec::new();
        for (delivery, &at) in deliveries.iter().enumerate() {
            if pacer.admit(at) {
                out.push(Out {
                    at_us: at,
                    delivery,
                    delivered_us: at,
                });
            } else if deliveries
                .get(delivery + 1)
                .is_none_or(|next| next - at > wait)
            {
                out.push(Out {
                    at_us: at + wait,
                    delivery,
                    delivered_us: at,
                });
            }
        }
        out
    }

    /// Frames per second of `out` over `duration_us`.
    fn rate(out: &[Out], duration_us: i64) -> f64 {
        out.len() as f64 * 1e6 / duration_us as f64
    }

    /// The longest a frame waited between its delivery and going on.
    fn longest_wait(out: &[Out]) -> i64 {
        out.iter()
            .map(|sent| sent.at_us - sent.delivered_us)
            .max()
            .unwrap_or(0)
    }

    /// The gaps between two frames that went on: the shortest and the
    /// longest.
    fn gaps(out: &[Out]) -> (i64, i64) {
        let gaps = out.windows(2).map(|pair| pair[1].at_us - pair[0].at_us);
        (gaps.clone().min().unwrap_or(0), gaps.max().unwrap_or(0))
    }

    /// Deliveries on the ticks of a display of `hertz` while the picture
    /// moves: for `moving_us` of every `moving_us + still_us`.
    fn part_time(hertz: i64, moving_us: i64, still_us: i64) -> Vec<i64> {
        let mut delivered = Vec::new();
        let mut start = 0;
        while start < TEN_SECONDS {
            let mut at = start;
            while at < (start + moving_us).min(TEN_SECONDS) {
                delivered.push(at);
                at += tick_us(hertz);
            }
            start += moving_us + still_us;
        }
        delivered
    }

    #[test]
    fn a_held_frame_goes_on_at_the_deadline_unless_a_newer_one_comes() {
        let mut pacer = FramePacer::new(60);
        assert_eq!(pacer.offer(0), Paced::Send);
        assert_eq!(pacer.held_due_in_us(1_000), None);
        // Too early: held, and due at the deadline.
        assert_eq!(pacer.offer(2_000), Paced::Hold);
        assert_eq!(pacer.held_due_in_us(2_000), Some(14_666));
        assert!(!pacer.take_held(10_000), "not before the deadline");
        assert!(pacer.take_held(16_666));
        assert!(!pacer.take_held(16_700), "once");
        assert_eq!(pacer.held_due_in_us(16_700), None);
        // A newer frame within the tolerance of the deadline goes at once
        // in place of the held one.
        assert_eq!(pacer.offer(20_000), Paced::Hold);
        assert_eq!(pacer.offer(30_000), Paced::Send);
        assert_eq!(pacer.held_due_in_us(30_000), None);
        // A held frame that is gone is not due.
        assert_eq!(pacer.offer(31_000), Paced::Hold);
        pacer.drop_held();
        assert_eq!(pacer.held_due_in_us(31_000), None);
        assert!(!pacer.take_held(60_000));
        // A deadline that has passed is due now.
        assert_eq!(pacer.offer(61_000), Paced::Send);
        assert_eq!(pacer.offer(62_000), Paced::Hold);
        assert_eq!(pacer.held_due_in_us(90_000), Some(0));
        pacer.reset();
        assert_eq!(pacer.held_due_in_us(90_000), None);
        assert_eq!(pacer.offer(90_000), Paced::Send);
    }

    #[test]
    fn a_stall_is_counted() {
        let mut pacer = FramePacer::new(60);
        assert!(pacer.admit(0));
        assert!(pacer.admit(16_666));
        assert_eq!(pacer.stalls(), 0);
        // One interval late is made up for; more than two is a stall.
        assert!(pacer.admit(50_000));
        assert_eq!(pacer.stalls(), 0);
        assert!(pacer.admit(150_000));
        assert_eq!(pacer.stalls(), 1);
    }

    #[test]
    fn of_two_pictures_close_together_the_newer_goes_out() {
        // Two deliveries 2 ms apart every 23 ms: 87 a second, which is
        // what the owner's share logged as "fps_source" beside 43 paced.
        let mut delivered = Vec::new();
        let mut at = 0;
        while at < TEN_SECONDS {
            delivered.push(at);
            delivered.push(at + 2_000);
            at += 23_000;
        }
        let pairs = delivered.len() / 2;
        let newer = |out: &[Out]| out.iter().filter(|sent| sent.delivery % 2 == 1).count();

        // The pacer is not what halves such a source: the deadline lags
        // behind the pairs, and the second of a pair is admitted against
        // it. 60 go out by either rule.
        let before = capture_first_wins(60, &delivered);
        let now = capture(60, &delivered);
        assert!((59.5..=60.5).contains(&rate(&before, TEN_SECONDS)));
        assert!((59.5..=60.5).contains(&rate(&now, TEN_SECONDS)));
        // What differs is which picture: the newer of every pair goes out
        // now, where it was the older of most.
        assert_eq!(newer(&now), pairs, "the newer picture of every pair");
        assert!(newer(&before) < pairs / 2, "{}", newer(&before));
        // And none waits longer than an interval and the tolerance.
        assert!(
            longest_wait(&now) <= 16_666 + 4_166,
            "{}",
            longest_wait(&now)
        );
    }

    #[test]
    fn deliveries_that_repeat_a_picture_cost_no_pictures() {
        // 2.2 deliveries for every picture of the content (one 2 ms after
        // it, and every fifth time one more): a pointer over a video, an
        // overlay. A share of 60 sends every picture of content that
        // changes up to 60 times a second.
        for (content_fps, expected) in [(43_i64, 43.0), (60, 60.0), (120, 60.0)] {
            let period = 1_000_000 / content_fps;
            let apart = 2_000.min(period / 3);
            let mut delivered = Vec::new();
            let mut picture = Vec::new();
            let mut index = 0_i64;
            while index * period < TEN_SECONDS {
                let repeats = if index % 5 == 0 { 3 } else { 2 };
                for repeat in 0..repeats {
                    delivered.push(index * period + repeat * apart);
                    picture.push(index);
                }
                index += 1;
            }
            let per_picture = delivered.len() as f64 / index as f64;
            assert!((2.19..=2.21).contains(&per_picture), "{per_picture}");
            for out in [capture(60, &delivered), capture_first_wins(60, &delivered)] {
                let mut distinct: Vec<i64> =
                    out.iter().map(|sent| picture[sent.delivery]).collect();
                distinct.dedup();
                let pictures = distinct.len() as f64 / 10.0;
                assert!(
                    (expected - 0.5..=expected + 0.5).contains(&pictures),
                    "{content_fps} pictures a second: {pictures} go out"
                );
                assert!(rate(&out, TEN_SECONDS) <= 60.5);
            }
        }
    }

    #[test]
    fn a_window_that_moves_part_of_the_time_is_as_fast_as_it_moves() {
        // What reproduces the owner's log (95.7 delivered, 42.0 paced;
        // 2.2 to 2.3 deliveries per paced frame in every row): a picture
        // that changes on every tick of a display for seven tenths of
        // each second and stands still for the rest. A game capped at
        // 138 frames on a 144 Hz display does that when it stutters or
        // waits; so does a page that is scrolled.
        let delivered = part_time(138, 700_000, 300_000);
        let from_source = delivered.len() as f64 / 10.0;
        assert!((96.0..=98.0).contains(&from_source), "{from_source}");
        for out in [capture(60, &delivered), capture_first_wins(60, &delivered)] {
            let paced = rate(&out, TEN_SECONDS);
            assert!((42.0..=44.0).contains(&paced), "{paced}");
            let ratio = from_source / paced;
            assert!((2.2..=2.35).contains(&ratio), "{ratio}");
            // Over the seven seconds it moved, the share ran at its rate:
            // nothing more could be sent.
            let while_moving = out.len() as f64 / 7.0;
            assert!((60.0..=62.0).contains(&while_moving), "{while_moving}");
        }
        // The last picture before it stands still goes on within a frame
        // interval, where it waited for the capture thread's 100 ms.
        assert!(longest_wait(&capture(60, &delivered)) <= 16_666);
        assert_eq!(longest_wait(&capture_first_wins(60, &delivered)), 100_000);
    }

    #[test]
    fn bursts_with_holes_between_them_keep_the_rate_of_the_share() {
        // Six pictures on the ticks of a 144 Hz display, then nothing for
        // 40 ms: 80 deliveries a second with no picture in two intervals
        // of every four and a half. This is what the old rule lost frames to: it
        // dropped the last picture of a burst for coming early and then
        // had nothing to send in the hole. Held, that picture fills it.
        let delivered = part_time(144, 35_000, 40_000);
        let from_source = delivered.len() as f64 / 10.0;
        assert!((79.0..=81.0).contains(&from_source), "{from_source}");
        let before = rate(&capture_first_wins(60, &delivered), TEN_SECONDS);
        assert!((46.0..=48.0).contains(&before), "{before}");
        let now = capture(60, &delivered);
        assert!((59.5..=60.5).contains(&rate(&now, TEN_SECONDS)));
        // Every frame that goes on is a delivery of its own.
        assert!(
            now.windows(2)
                .all(|pair| pair[0].delivery < pair[1].delivery)
        );
    }

    #[test]
    fn a_source_between_one_and_two_times_the_rate_gives_the_rate() {
        // 84 deliveries a second, evenly and with a jitter of up to 5 ms:
        // 60 go on, so an even source of that rate is not what 43 came of.
        let even: Vec<i64> = (0..TEN_SECONDS / 11_900).map(|k| k * 11_900).collect();
        let jitter = [0_i64, 4_000, -3_000, 5_000, -5_000, 2_000, -1_000];
        let mut uneven: Vec<i64> = even
            .iter()
            .enumerate()
            .map(|(k, at)| (at + jitter[k % jitter.len()]).max(0))
            .collect();
        uneven.sort_unstable();
        for delivered in [even, uneven] {
            for out in [capture(60, &delivered), capture_first_wins(60, &delivered)] {
                let paced = rate(&out, TEN_SECONDS);
                assert!((59.5..=60.5).contains(&paced), "{paced}");
            }
        }
    }

    #[test]
    fn a_faster_display_is_sampled_evenly() {
        // 144 Hz shared at 60: the newest picture at each deadline. The
        // old rule sent the first picture after each deadline, two or
        // three ticks apart in turn; now the frames are an interval apart,
        // give or take the tolerance, and each is the newest there was.
        let delivered = deliveries(
            tick_us(144),
            source_min_interval_us(60),
            TEN_SECONDS,
            |_| true,
        );
        let before = capture_first_wins(60, &delivered);
        // (Its last frame is the one sent again after 100 ms.)
        let before = gaps(&before[..before.len() - 1]);
        assert_eq!(before, (2 * tick_us(144), 3 * tick_us(144)));
        let out = capture(60, &delivered);
        assert!((59.5..=60.5).contains(&rate(&out, TEN_SECONDS)));
        let (shortest, longest) = gaps(&out);
        assert!(shortest >= 16_666 - 4_166, "{shortest}");
        assert!(longest <= 16_666 + 4_166, "{longest}");
        // No picture is older than one tick of the display when it goes.
        assert!(
            longest_wait(&out) <= tick_us(144) + 300,
            "{}",
            longest_wait(&out)
        );
        for sent in &out {
            let newest = delivered.partition_point(|at| *at <= sent.at_us) - 1;
            assert_eq!(
                sent.delivery, newest,
                "the newest picture at {}",
                sent.at_us
            );
        }
    }

    #[test]
    fn a_video_of_60_frames_on_a_144_hz_display_is_sent_as_it_comes() {
        let changed = |tick: i64| matches!(tick % 12, 0 | 2 | 5 | 7 | 10);
        let delivered = deliveries(
            tick_us(144),
            source_min_interval_us(60),
            TEN_SECONDS,
            changed,
        );
        let out = capture(60, &delivered);
        assert_eq!(out.len(), delivered.len(), "every frame of the video");
        assert_eq!(longest_wait(&out), 0, "none waits");
    }

    #[test]
    fn a_minimum_interval_of_a_whole_frame_costs_a_fifth_of_the_frames() {
        // What the capture asked for before: the frame interval itself. On
        // a 144 Hz display every third tick delivers, 48 frames a second,
        // which is what the owner's share of 60 showed.
        let delivered = deliveries(tick_us(144), frame_interval_us(60), TEN_SECONDS, |_| true);
        let rate = delivered.len() as f64 / 10.0;
        assert!((47.5..=48.5).contains(&rate), "{rate}");
        let rate = paced(60, &delivered, TEN_SECONDS);
        assert!((47.5..=48.5).contains(&rate), "{rate}");
        // And on 165 Hz, 55.
        let delivered = deliveries(tick_us(165), frame_interval_us(60), TEN_SECONDS, |_| true);
        let rate = delivered.len() as f64 / 10.0;
        assert!((54.5..=55.5).contains(&rate), "{rate}");
    }

    #[test]
    fn a_share_reaches_its_rate_on_every_display_at_least_as_fast() {
        for fps in [30_u32, 60, 120] {
            for hertz in [60_i64, 75, 120, 144, 165, 240, 360] {
                if hertz < i64::from(fps) {
                    continue;
                }
                let delivered = deliveries(
                    tick_us(hertz),
                    source_min_interval_us(fps),
                    TEN_SECONDS,
                    |_| true,
                );
                // The source delivers at least the share's rate, and at
                // most four times it.
                let from_source = delivered.len() as f64 / 10.0;
                assert!(
                    from_source >= f64::from(fps) - 0.5
                        && from_source <= f64::from(fps) * SOURCE_FRAMES_PER_INTERVAL as f64 + 0.5,
                    "{fps} fps on {hertz} Hz: the source delivers {from_source}"
                );
                let rate = paced(fps, &delivered, TEN_SECONDS);
                // A display at the share's own rate is a hair slower than
                // the pacer's interval (integer microseconds).
                assert!(
                    rate >= f64::from(fps) * 0.99 && rate <= f64::from(fps) + 0.2,
                    "{fps} fps on {hertz} Hz: {rate} frames a second go on"
                );
            }
        }
    }

    #[test]
    fn a_video_of_60_frames_on_a_144_hz_display_keeps_its_frames() {
        // The window changes 60 times a second, on the ticks of a 144 Hz
        // display: two, two and three ticks apart (12 ticks for 5 frames).
        let changed = |tick: i64| matches!(tick % 12, 0 | 2 | 5 | 7 | 10);
        let delivered = deliveries(
            tick_us(144),
            source_min_interval_us(60),
            TEN_SECONDS,
            changed,
        );
        let from_source = delivered.len() as f64 / 10.0;
        assert!((59.5..=60.5).contains(&from_source), "{from_source}");
        let rate = paced(60, &delivered, TEN_SECONDS);
        assert!((59.0..=60.2).contains(&rate), "{rate}");
        // With the frame interval asked for, a change two ticks after a
        // delivery waited for the next tick, and the one after it was
        // merged into it.
        let delivered = deliveries(tick_us(144), frame_interval_us(60), TEN_SECONDS, changed);
        let before = delivered.len() as f64 / 10.0;
        assert!(before <= 48.5, "{before}");
    }

    #[test]
    fn the_minimum_interval_is_a_quarter_of_the_frame() {
        assert_eq!(source_min_interval_us(60), 4_166);
        assert_eq!(source_min_interval_us(30), 8_333);
        assert_eq!(source_min_interval_us(120), 2_083);
        // Shorter than a tick of every display up to four times the rate.
        assert!(source_min_interval_us(60) < tick_us(144));
        assert!(source_min_interval_us(60) < tick_us(165));
    }

    #[test]
    fn interval_is_clamped() {
        assert_eq!(frame_interval_us(0), 1_000_000);
        assert_eq!(frame_interval_us(30), 33_333);
        assert_eq!(frame_interval_us(60), 16_666);
        assert_eq!(frame_interval_us(10_000), 1_000_000 / i64::from(MAX_FPS));
    }

    #[test]
    fn a_faster_source_is_thinned_to_the_target() {
        // 144 Hz shared at 30 fps for ten seconds.
        let admitted = run(30, 6_944, &[0], 10_000_000);
        assert!((299..=301).contains(&admitted), "{admitted}");
        // 60 Hz shared at 30 fps: every other frame.
        let admitted = run(30, 16_667, &[0], 10_000_000);
        assert!((299..=301).contains(&admitted), "{admitted}");
    }

    #[test]
    fn a_jittery_source_at_the_target_rate_keeps_its_rate() {
        // 60 Hz shared at 60 fps, deliveries early or late by up to 3 ms:
        // an exact comparison would drop about half of them.
        let admitted = run(60, 16_667, &[0, -3_000, 2_500, -1_000, 3_000], 10_000_000);
        assert!(admitted >= 595, "{admitted}");
        assert!(admitted <= 601, "{admitted}");
    }

    #[test]
    fn the_long_run_rate_never_exceeds_the_target() {
        for fps in [5, 15, 24, 30, 60, 120] {
            let admitted = run(fps, 1_000, &[0, 400, -300], 5_000_000);
            assert!(admitted <= fps * 5 + 1, "{fps}: {admitted}");
            assert!(admitted >= fps * 5 - 1, "{fps}: {admitted}");
        }
    }

    #[test]
    fn a_stall_re_anchors_instead_of_bursting() {
        let mut pacer = FramePacer::new(30);
        assert!(pacer.admit(0));
        assert!(pacer.admit(33_333));
        // A second without frames, then frames every millisecond.
        assert!(pacer.admit(1_100_000));
        let burst = (1..40)
            .filter(|ms| pacer.admit(1_100_000 + ms * 1_000))
            .count();
        assert_eq!(burst, 1, "one frame per interval after the stall");
    }

    #[test]
    fn set_fps_and_reset() {
        let mut pacer = FramePacer::new(30);
        assert!(pacer.admit(0));
        pacer.set_fps(10);
        assert_eq!(pacer.interval_us(), 100_000);
        assert_eq!(pacer.tolerance_us(), 25_000);
        assert!(pacer.admit(33_333), "the deadline already set stays");
        assert!(!pacer.admit(100_000));
        assert!(pacer.admit(133_333));
        pacer.reset();
        assert!(pacer.admit(133_334));
    }
}
