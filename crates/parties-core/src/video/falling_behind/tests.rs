//! The watch against made-up pipelines: each second of a share is written
//! as what the pipeline counted in it.

use parties_encdec::{Backend, Codec, EncoderInfo};
use parties_video::limits::{HANDOVER_STALL_US, STATS_INTERVAL_US};

use super::*;

mod held;
mod hitch;
mod link;

/// How often the session asks ([`VIDEO_TICK`](crate::limits::VIDEO_TICK)).
const TICK_US: i64 = 100_000;

/// What a pipeline does in a second.
#[derive(Clone, Copy)]
struct Second {
    /// Frames the pacer lets through.
    paced: u64,
    /// Of those, frames replaced before the encoder took them.
    superseded: u64,
    /// The time of each of the others from its capture to the transport.
    handover_us: i64,
}

/// The sender of the log on a machine that has room: 60 frames, a few
/// milliseconds each.
const HEALTHY: Second = Second {
    paced: 60,
    superseded: 0,
    handover_us: 5_000,
};

/// A burst of the log: 12 of 60 frames come out.
const BURST: Second = Second {
    paced: 60,
    superseded: 48,
    handover_us: 85_000,
};

/// A share, its watch and what the watch said.
struct Shared {
    kind: ShareKind,
    now_us: i64,
    stats: SendStats,
    watch: LagWatch,
    turns: Vec<(i64, Turn)>,
}

impl Shared {
    /// A share of a screen at 60 frames a second whose encoder was just
    /// made.
    fn starts(kind: ShareKind) -> Self {
        let mut stats = SendStats {
            at_us: 1,
            target_fps: 60,
            target_bitrate_bps: 20_000_000,
            encoders_created: 1,
            encoder: Some(EncoderInfo {
                backend: Backend::Nvenc,
                codec: Codec::Av1,
                width: 1920,
                height: 1080,
            }),
            ..SendStats::default()
        };
        stats.controller.bitrate_bps = stats.target_bitrate_bps;
        let mut shared = Self {
            kind,
            now_us: 1,
            stats,
            watch: LagWatch::new(),
            turns: Vec::new(),
        };
        shared.ask();
        shared
    }

    /// A share of a screen that has run well for a while.
    fn running() -> Self {
        let mut shared = Self::starts(ShareKind::Screen);
        shared.seconds(30, HEALTHY);
        assert!(shared.turns.is_empty(), "{:?}", shared.turns);
        shared
    }

    fn ask(&mut self) {
        if let Some(turn) = self.watch.observe(self.now_us, self.kind, &self.stats) {
            self.turns.push((self.now_us, turn));
        }
    }

    fn count(&mut self, second: Second) {
        let sent = second.paced - second.superseded;
        self.stats.frames_paced += second.paced;
        self.stats
            .drops
            .add_n(SendDrop::Superseded, second.superseded);
        self.stats.frames_submitted += sent;
        self.stats.handover.frames += sent;
        self.stats.handover.total_us += second.handover_us * i64::try_from(sent).unwrap();
    }

    /// The pipeline publishes what it counted, four times a second, and
    /// the session asks ten times.
    fn seconds(&mut self, count: u32, second: Second) {
        let quarter = |part: u64, all: u64| all * (part + 1) / 4 - all * part / 4;
        for _ in 0..count {
            for part in 0..4 {
                let until = self.now_us + STATS_INTERVAL_US;
                while self.now_us + TICK_US < until {
                    self.now_us += TICK_US;
                    self.ask();
                }
                self.now_us = until;
                self.count(Second {
                    paced: quarter(part, second.paced),
                    superseded: quarter(part, second.superseded),
                    ..second
                });
                self.stats.at_us = self.now_us;
                self.ask();
            }
        }
    }

    /// The encoder is given `paced` frames a second and gives none, and the
    /// pipeline goes on publishing.
    fn nothing_out(&mut self, seconds: u32, paced: u64) {
        for _ in 0..seconds * 4 {
            self.silence_us(STATS_INTERVAL_US);
            self.stats.frames_paced += paced / 4;
            self.stats.frames_submitted += paced / 4;
            self.stats.at_us = self.now_us;
            self.ask();
        }
    }

    /// The session asks for `seconds`, and the pipeline publishes nothing.
    fn silence(&mut self, seconds: i64) {
        self.silence_us(seconds * SECOND_US);
    }

    fn silence_us(&mut self, length_us: i64) {
        let until = self.now_us + length_us;
        while self.now_us < until {
            self.now_us = until.min(self.now_us + TICK_US);
            self.ask();
        }
    }

    /// The encoder gives a frame it held since `since_us`: the statistics
    /// come at last, of all the frames that were replaced meanwhile.
    fn frame_after_a_stall(&mut self, since_us: i64) {
        let took_us = self.now_us - since_us;
        self.count(Second {
            paced: u64::try_from(took_us * 60 / SECOND_US).unwrap(),
            superseded: u64::try_from(took_us * 60 / SECOND_US - 1).unwrap(),
            handover_us: took_us,
        });
        self.stats.handover.stalls += u64::from(took_us > HANDOVER_STALL_US);
        self.stats.at_us = self.now_us;
        self.ask();
    }

    fn turned(&self) -> Vec<Turn> {
        self.turns.iter().map(|(_, turn)| *turn).collect()
    }
}

#[test]
fn a_healthy_share_keeps_up() {
    let mut shared = Shared::running();
    // A frame replaced now and then, and a source that gives half of what
    // was asked for, are no lag.
    shared.seconds(
        20,
        Second {
            superseded: 11,
            ..HEALTHY
        },
    );
    shared.seconds(
        20,
        Second {
            paced: 30,
            handover_us: 99_000,
            ..HEALTHY
        },
    );
    assert!(shared.turns.is_empty(), "{:?}", shared.turns);
    assert_eq!(shared.watch.state(), KeepingUp::default());
}

#[test]
fn bursts_of_a_busy_graphics_card_are_a_share_that_falls_behind() {
    let mut shared = Shared::running();
    let began = shared.now_us;
    shared.seconds(20, BURST);
    assert_eq!(shared.turned(), [Turn::Began]);
    assert_eq!(
        shared.turns[0].0 - began,
        5 * SECOND_US,
        "after five seconds of it"
    );
    let over = shared.now_us;
    shared.seconds(9, HEALTHY);
    assert!(shared.watch.state().behind, "nine good seconds are not ten");
    shared.seconds(1, HEALTHY);
    assert_eq!(shared.turned(), [Turn::Began, Turn::Ended]);
    assert_eq!(shared.turns[1].0 - over, 10 * SECOND_US);
    assert_eq!(
        shared.watch.state(),
        KeepingUp {
            behind: false,
            notices: 1
        }
    );
}

#[test]
fn a_fifth_of_the_frames_or_a_tenth_of_a_second_is_the_line() {
    let behind = |second: Second| {
        let mut shared = Shared::running();
        shared.seconds(8, second);
        shared.watch.state().behind
    };
    let superseded = |superseded| Second {
        superseded,
        ..HEALTHY
    };
    assert!(!behind(superseded(11)));
    assert!(behind(superseded(12)));
    let late = |handover_us| Second {
        handover_us,
        ..HEALTHY
    };
    assert!(!behind(late(100_000)));
    assert!(
        behind(late(101_000)),
        "an encoder that holds its frames loses none"
    );
}

#[test]
fn five_of_eight_seconds_are_needed() {
    let mut shared = Shared::running();
    // Two bad seconds of every four are no more than four of eight.
    for _ in 0..10 {
        shared.seconds(2, BURST);
        shared.seconds(2, HEALTHY);
    }
    assert!(shared.turns.is_empty(), "{:?}", shared.turns);
    // Two of every three are five of eight.
    for _ in 0..3 {
        shared.seconds(2, BURST);
        shared.seconds(1, HEALTHY);
    }
    assert_eq!(shared.turned(), [Turn::Began]);
}

#[test]
fn a_slow_connection_is_not_the_computer() {
    // Admission holds frames back.
    let mut shared = Shared::running();
    for _ in 0..20 {
        shared.stats.drops.add(SendDrop::Admission);
        shared.seconds(1, BURST);
    }
    // The controller keeps the encoder under its ceiling.
    shared.stats.controller.bitrate_bps /= 2;
    shared.seconds(20, BURST);
    // Frames do not arrive.
    shared.stats.controller.bitrate_bps = shared.stats.target_bitrate_bps;
    for _ in 0..20 {
        shared.stats.drops.add(SendDrop::SendFailed);
        shared.seconds(1, BURST);
    }
    assert!(shared.turns.is_empty(), "{:?}", shared.turns);
    // The same numbers without any of it are.
    shared.seconds(5, BURST);
    assert_eq!(shared.turned(), [Turn::Began]);
}

#[test]
fn a_controller_below_its_ceiling_for_part_of_a_second_excuses_it() {
    let mut shared = Shared::running();
    let ceiling = shared.stats.target_bitrate_bps;
    for _ in 0..20 {
        shared.stats.controller.bitrate_bps = ceiling / 2;
        shared.silence(1);
        shared.stats.at_us = shared.now_us;
        shared.ask();
        shared.stats.controller.bitrate_bps = ceiling;
        shared.seconds(1, BURST);
    }
    assert!(shared.turns.is_empty(), "{:?}", shared.turns);
}

#[test]
fn a_refusal_of_the_server_is_not_the_computer() {
    let mut shared = Shared::running();
    for _ in 0..10 {
        shared.stats.drops.add(SendDrop::Refused);
        shared.seconds(1, BURST);
        shared.stats.drops.add_n(SendDrop::LimitHold, 40);
        shared.seconds(1, BURST);
    }
    shared.stats.holding = true;
    shared.seconds(10, BURST);
    assert!(shared.turns.is_empty(), "{:?}", shared.turns);
}

#[test]
fn a_window_that_stands_still_is_never_behind() {
    let mut shared = Shared::running();
    let few = |paced| Second {
        paced,
        superseded: paced / 2,
        handover_us: 400_000,
    };
    shared.seconds(20, few(0));
    shared.seconds(20, few(1));
    shared.seconds(20, few(9));
    // One picture sent again that the encoder took long for.
    let since = shared.now_us;
    shared.silence(8);
    shared.stats.handover.frames += 1;
    shared.stats.handover.stalls += 1;
    shared.stats.handover.total_us += shared.now_us - since;
    shared.stats.frames_paced += 1;
    shared.stats.at_us = shared.now_us;
    shared.ask();
    shared.seconds(10, few(0));
    assert!(shared.turns.is_empty(), "{:?}", shared.turns);
    // Ten frames a second are enough to go by.
    shared.seconds(8, few(10));
    assert_eq!(shared.turned(), [Turn::Began]);
}

#[test]
fn a_share_of_few_frames_is_judged_by_its_own_rate() {
    // At five frames a second the pacer holds one for up to 200 ms.
    let mut shared = Shared::running();
    shared.stats.target_fps = 5;
    let slow = |handover_us| Second {
        paced: 5,
        superseded: 0,
        handover_us,
    };
    shared.seconds(20, slow(200_000));
    assert!(shared.turns.is_empty(), "{:?}", shared.turns);
    shared.seconds(8, slow(450_000));
    assert_eq!(shared.turned(), [Turn::Began]);
}

#[test]
fn a_camera_is_never_behind() {
    let mut shared = Shared::starts(ShareKind::Camera);
    shared.seconds(30, BURST);
    shared.silence(20);
    assert!(shared.turns.is_empty(), "{:?}", shared.turns);
}

#[test]
fn the_first_seconds_and_a_new_encoder_are_not_judged() {
    let mut shared = Shared::starts(ShareKind::Screen);
    shared.seconds(3, BURST);
    shared.seconds(4, BURST);
    assert!(shared.turns.is_empty(), "{:?}", shared.turns);
    shared.seconds(1, BURST);
    assert_eq!(shared.turned(), [Turn::Began], "eight seconds in");

    // An encoder made anew every few seconds: nothing in between counts.
    let mut shared = Shared::running();
    for _ in 0..10 {
        shared.stats.encoders_created += 1;
        shared.seconds(4, BURST);
    }
    assert!(shared.turns.is_empty(), "{:?}", shared.turns);
    // Without an encoder there is nothing to be slow.
    shared.stats.encoder = None;
    shared.seconds(20, BURST);
    assert!(shared.turns.is_empty(), "{:?}", shared.turns);
}

#[test]
fn one_long_stall_is_told_when_its_frame_comes_out() {
    let mut shared = Shared::running();
    let since = shared.now_us;
    shared.silence(3);
    assert!(shared.turns.is_empty(), "nobody knows yet");
    shared.frame_after_a_stall(since);
    assert_eq!(shared.turned(), [Turn::Began]);
    shared.seconds(9, HEALTHY);
    assert_eq!(shared.turned(), [Turn::Began]);
    shared.seconds(1, HEALTHY);
    assert_eq!(shared.turned(), [Turn::Began, Turn::Ended]);

    // Two seconds are a hitch.
    let mut shared = Shared::running();
    let since = shared.now_us;
    shared.silence(2);
    shared.frame_after_a_stall(since);
    shared.seconds(10, HEALTHY);
    assert!(shared.turns.is_empty(), "{:?}", shared.turns);

    // The capture stood still with the rest, so there are few frames to
    // go by: the second before says that the source moved.
    let mut shared = Shared::running();
    let since = shared.now_us;
    shared.silence(4);
    shared.stats.frames_paced += 2;
    shared.stats.handover.frames += 1;
    shared.stats.handover.total_us += shared.now_us - since;
    shared.stats.handover.stalls += 1;
    shared.stats.at_us = shared.now_us;
    shared.ask();
    assert_eq!(shared.turned(), [Turn::Began]);
}

#[test]
fn a_stall_of_the_connection_is_not_told() {
    let mut shared = Shared::running();
    let since = shared.now_us;
    shared.silence(3);
    shared.stats.drops.add(SendDrop::Admission);
    shared.frame_after_a_stall(since);
    shared.seconds(10, HEALTHY);
    assert!(shared.turns.is_empty(), "{:?}", shared.turns);
}

#[test]
fn an_encoder_that_is_stuck_is_told_before_it_comes_back() {
    let mut shared = Shared::running();
    let since = shared.now_us;
    shared.silence(4);
    assert!(shared.turns.is_empty());
    shared.silence(1);
    assert_eq!(shared.turned(), [Turn::Began]);
    // Silence forgives nothing.
    shared.silence(60);
    assert_eq!(shared.turned(), [Turn::Began]);
    shared.frame_after_a_stall(since);
    shared.seconds(9, HEALTHY);
    assert_eq!(shared.turned(), [Turn::Began]);
    shared.seconds(1, HEALTHY);
    assert_eq!(shared.turned(), [Turn::Began, Turn::Ended]);
}

#[test]
fn a_computer_that_slept_was_not_too_busy() {
    let mut shared = Shared::running();
    let since = shared.now_us;
    shared.now_us += 3_600 * SECOND_US;
    shared.ask();
    shared.silence(1);
    // The frame that was under way before, and what came since.
    shared.count(HEALTHY);
    shared.stats.handover.stalls += 1;
    shared.stats.handover.total_us += shared.now_us - since;
    shared.stats.at_us = shared.now_us;
    shared.ask();
    shared.seconds(20, HEALTHY);
    assert!(shared.turns.is_empty(), "{:?}", shared.turns);

    // The other order: healthy statistics first, and then the frame that
    // was held over the sleep.
    let mut shared = Shared::running();
    let since = shared.now_us;
    shared.now_us += 20 * SECOND_US;
    shared.stats.at_us = shared.now_us;
    shared.ask();
    shared.now_us += STATS_INTERVAL_US;
    shared.frame_after_a_stall(since);
    shared.seconds(20, HEALTHY);
    assert!(shared.turns.is_empty(), "{:?}", shared.turns);
    // A computer that is awake is judged again.
    shared.seconds(8, BURST);
    assert_eq!(shared.turned(), [Turn::Began]);
}

#[test]
fn a_share_whose_encoder_gives_nothing_stays_behind() {
    let mut shared = Shared::running();
    shared.seconds(12, BURST);
    assert_eq!(shared.turned(), [Turn::Began]);
    shared.nothing_out(23, 32);
    assert_eq!(
        shared.turned(),
        [Turn::Began],
        "viewers see a frozen picture"
    );
    shared.seconds(10, HEALTHY);
    assert_eq!(shared.turned(), [Turn::Began, Turn::Ended]);
}

#[test]
fn what_excuses_a_second_excuses_one_in_which_nothing_came_out() {
    let mut shared = Shared::running();
    for _ in 0..20 {
        shared.stats.drops.add(SendDrop::Admission);
        shared.nothing_out(1, 32);
    }
    shared.stats.encoders_created += 1;
    shared.nothing_out(3, 32);
    // Too few frames to go by.
    shared.nothing_out(20, 8);
    assert!(shared.turns.is_empty(), "{:?}", shared.turns);
    shared.nothing_out(5, 32);
    assert_eq!(shared.turned(), [Turn::Began]);
}

#[test]
fn a_lag_that_comes_and_goes_is_told_once_in_ten_minutes() {
    let mut shared = Shared::running();
    let first = shared.now_us;
    while shared.now_us - first < 9 * 60 * SECOND_US {
        shared.seconds(15, BURST);
        shared.seconds(30, HEALTHY);
    }
    let turns = shared.turned();
    assert_eq!(turns.len(), 24, "twelve times: {turns:?}");
    assert_eq!(shared.watch.state().notices, 1);

    shared.seconds(120, HEALTHY);
    shared.seconds(15, BURST);
    assert_eq!(
        shared.watch.state(),
        KeepingUp {
            behind: true,
            notices: 2
        }
    );
}
