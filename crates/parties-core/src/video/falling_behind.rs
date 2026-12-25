//! Whether the computer of the one who shares keeps up with the share, as
//! pure logic: [`LagWatch`] is given the time and the statistics of the
//! send pipeline ([`SendStats`]) and says when the share falls behind and
//! when it is over ([`KeepingUp`]).
//!
//! # Why
//!
//! A game that takes the whole graphics card leaves nothing for the
//! capture, the scaler and the encoder of a share. The viewers see the
//! stream lag, for ten seconds or a minute at a time, and the one who
//! plays sees nothing of it: the game runs well.
//!
//! # A second that was behind
//!
//! The statistics are judged a second at a time, by what was counted in
//! it. The second was behind when
//!
//! - at least [`SUPERSEDED_PERCENT`] of the frames the pacer let through
//!   were replaced before the encoder took them
//!   ([`SendDrop::Superseded`]): the healthy share loses next to none;
//! - the frames took longer than [`HANDOVER_LIMIT_US`] on average from
//!   their capture to the transport. What a frame inside the encoder
//!   waits for the next one of the source is not in that time
//!   ([`parties_video::handover`]). At under 20 frames a second the
//!   limit is two frame intervals instead: the pacer may hold a frame for
//!   one of them, which is no lag; or
//! - frames went into the encoder and none came out. (An encoder that
//!   holds some back may show one such second when its source begins to
//!   move, which is far from [`BEHIND_SECONDS`].)
//!
//! It was not, whatever the numbers say, when
//!
//! | What else explains it | How it shows |
//! |---|---|
//! | The share is a camera | It costs a graphics card next to nothing, and its own slowness is its light |
//! | The connection | Admission held a frame back, a frame was not delivered, or the send controller is below its ceiling |
//! | The server | It refused frames, or the share holds after a refusal |
//! | A new encoder | [`SETTLE_US`] after every encoder that is made, the first of the share included |
//! | No encoder | There is none: the share says so itself |
//! | The source | It gave under [`MOVING_FPS`] frames a second, or under half the rate asked for where that is less: a window that stands still has nothing to be late |
//! | The computer slept | Nobody asked for [`ASLEEP_US`]; [`SETTLE_US`] from then on, in which frames from before come out |
//!
//! Frames the encoder gives all at once after a hitch do not make
//! admission hold back the next ones over a link of about one and a half
//! times the bitrate or more. Over a slower one they may, and a share on a
//! card that is busy in bursts is then not always told.
//!
//! # When the share falls behind, and when that is over
//!
//! It falls behind when [`BEHIND_SECONDS`] of the last
//! [`WINDOW_SECONDS`] were behind, so that a hitch of a second or two is
//! not told; and at once after a stall, one frame of over
//! [`HANDOVER_STALL_US`](parties_video::limits::HANDOVER_STALL_US), which
//! is as long for viewers as such a run. It is over after
//! [`GOOD_SECONDS`] in a row that were not behind.
//!
//! # Statistics that come late, or not at all
//!
//! The thread that encodes also publishes the statistics, so an encoder
//! whose call does not return leaves the last ones standing. That is told
//! by their time, which stops. (Media Foundation's call returns without a
//! frame after a frame interval: the statistics go on, and say that
//! nothing came out.) Statistics that come late are of all the seconds since the
//! ones before, and count as that many. While none come nothing is
//! judged and nothing is forgiven; when none came for [`SILENT_US`]
//! after a second in which the source moved and nothing else held the
//! share, the share has fallen behind: an encoder that says nothing for
//! that long is stuck, and the user is not to wait for it to come back
//! before they hear of it. (Nothing says so when what takes that long is
//! the making of a new encoder. It is the same to viewers.)
//!
//! # How often it is told
//!
//! [`KeepingUp::behind`] follows the state. [`KeepingUp::notices`] counts
//! the times the user is to be told, at most once in
//! [`NOTICE_INTERVAL_US`]: such a lag comes and goes for as long as the
//! game runs.

use parties_video::{HandoverStats, SendDrop, SendStats};

use super::ShareKind;

const SECOND_US: i64 = 1_000_000;

/// This many percent of a second's frames superseded make it behind.
const SUPERSEDED_PERCENT: u64 = 20;

/// A mean time from capture to transport over this makes a second behind.
const HANDOVER_LIMIT_US: i64 = 100_000;

/// A source that gives fewer frames a second than this is not judged.
const MOVING_FPS: u64 = 10;

/// What follows a new encoder, or a sleep of the computer, and is not
/// judged. Making an encoder takes up to a second on a busy machine, and
/// its first frames are the largest; after a sleep there may be frames
/// under way that were captured before it.
const SETTLE_US: i64 = 3 * SECOND_US;

/// How many of the last seconds are looked at.
const WINDOW_SECONDS: u32 = 8;

/// This many of them behind, and the share falls behind.
const BEHIND_SECONDS: u32 = 5;

/// This many seconds in a row that were not behind end it.
const GOOD_SECONDS: u32 = 10;

/// Without statistics for this long the encoder is stuck: as long as the
/// seconds behind that a share falls behind after.
const SILENT_US: i64 = BEHIND_SECONDS as i64 * SECOND_US;

/// Whoever is asked every tenth of a second and was not for this long was
/// asleep, and so was the pipeline.
const ASLEEP_US: i64 = 5 * SECOND_US;

/// The user is told of a share at most this often.
const NOTICE_INTERVAL_US: i64 = 10 * 60 * SECOND_US;

/// Whether the user's computer keeps up with a share
/// ([`Share::keeping_up`](super::Share::keeping_up)).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct KeepingUp {
    /// The share has fallen behind: something else on the computer leaves
    /// too little for its capture and its encoder, and viewers see it lag.
    /// The connection is not the reason, and neither is the server.
    pub behind: bool,
    /// How often the user is to be told so since the share started: a
    /// caller says it once each time this rises. At most once in ten
    /// minutes, however often the share falls behind.
    pub notices: u32,
}

impl KeepingUp {
    /// Whether the user is to be told of it now: `before` is what the
    /// caller last saw of the same share, or `None` for one it has not
    /// seen.
    #[must_use]
    pub fn is_news_since(&self, before: Option<&Self>) -> bool {
        self.notices > before.map_or(0, |before| before.notices)
    }
}

/// What changed with the last statistics.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Turn {
    /// The share fell behind.
    Began,
    /// It keeps up again.
    Ended,
}

/// The counts of a pipeline at one moment.
#[derive(Clone, Copy, Debug)]
struct Counts {
    at_us: i64,
    paced: u64,
    superseded: u64,
    /// Frames the encoder was given.
    submitted: u64,
    /// Frames lost to the connection, to the server or to the want of an
    /// encoder.
    held_back: u64,
    encoders: u64,
    handover: HandoverStats,
}

impl Counts {
    fn of(stats: &SendStats) -> Self {
        let held_back = [
            SendDrop::Admission,
            SendDrop::SendFailed,
            SendDrop::Refused,
            SendDrop::LimitHold,
            SendDrop::NoEncoder,
        ];
        Self {
            at_us: stats.at_us,
            paced: stats.frames_paced,
            superseded: stats.drops.get(SendDrop::Superseded),
            submitted: stats.frames_submitted,
            held_back: held_back
                .into_iter()
                .fold(0, |sum, reason| sum + stats.drops.get(reason)),
            encoders: stats.encoders_created,
            handover: stats.handover,
        }
    }
}

/// Watches one share. See the module documentation.
#[derive(Clone, Copy, Debug)]
pub(crate) struct LagWatch {
    /// When it was last asked.
    asked_us: Option<i64>,
    /// The counts the second that runs began with.
    since: Option<Counts>,
    /// The time of the newest statistics.
    newest_us: i64,
    /// For how long there were no newer ones.
    silent_us: i64,
    /// Seconds that began before this are not judged.
    settled_us: i64,
    /// Something else explains what the second that runs will show.
    excused: bool,
    /// The last second said something of the computer: its source moved
    /// and nothing excused it.
    telling: bool,
    /// The last [`WINDOW_SECONDS`], the newest in the lowest bit: set for
    /// one that was behind.
    seconds: u32,
    /// How many in a row were not.
    good_seconds: u32,
    told_us: Option<i64>,
    state: KeepingUp,
}

impl LagWatch {
    pub(crate) const fn new() -> Self {
        Self {
            asked_us: None,
            since: None,
            newest_us: 0,
            silent_us: 0,
            settled_us: 0,
            excused: false,
            telling: false,
            seconds: 0,
            good_seconds: 0,
            told_us: None,
            state: KeepingUp {
                behind: false,
                notices: 0,
            },
        }
    }

    pub(crate) const fn state(&self) -> KeepingUp {
        self.state
    }

    /// The statistics of the share as they stand at `now_us`, whether or
    /// not they are new. Both times are of the pipelines' clock.
    pub(crate) fn observe(
        &mut self,
        now_us: i64,
        kind: ShareKind,
        stats: &SendStats,
    ) -> Option<Turn> {
        // Until the first are published there is nothing to look at.
        if kind != ShareKind::Screen || stats.at_us == 0 {
            return None;
        }
        let waited_us = self
            .asked_us
            .replace(now_us)
            .map_or(0, |asked| now_us.saturating_sub(asked));
        if waited_us >= ASLEEP_US {
            self.excused = true;
            self.settled_us = now_us.saturating_add(SETTLE_US);
        }

        let counts = Counts::of(stats);
        let Some(since) = self.since else {
            self.since = Some(counts);
            self.newest_us = counts.at_us;
            self.settled_us = counts.at_us.saturating_add(SETTLE_US);
            return None;
        };
        if counts.at_us <= self.newest_us {
            return self.silence(now_us, waited_us);
        }
        self.newest_us = counts.at_us;
        self.silent_us = 0;
        if counts.encoders != since.encoders {
            self.settled_us = counts.at_us.saturating_add(SETTLE_US);
        }
        let held_now = held_by_another(stats);
        self.excused |= held_now;
        let elapsed_us = counts.at_us.saturating_sub(since.at_us);
        if elapsed_us < SECOND_US {
            return None;
        }

        let stalled = self.judge(&since, &counts, stats.target_fps);
        self.since = Some(counts);
        self.excused = held_now;
        self.settle(now_us, stalled)
    }

    /// Judges the time from `since` to `counts`. Returns whether a frame
    /// stalled in it.
    fn judge(&mut self, since: &Counts, counts: &Counts, target_fps: u32) -> bool {
        let elapsed_us = counts.at_us.saturating_sub(since.at_us);
        let paced = counts.paced.saturating_sub(since.paced);
        let superseded = counts.superseded.saturating_sub(since.superseded);
        let moving = is_moving(paced, elapsed_us, target_fps);
        let excused = self.excused
            || counts.held_back != since.held_back
            || since.at_us < self.settled_us
            || counts.encoders != since.encoders;

        // A stall may keep the capture waiting too, which then gives few
        // frames: what the second before said of the source stands.
        let stalled =
            !excused && (moving || self.telling) && counts.handover.stalls > since.handover.stalls;
        let nothing_out =
            counts.submitted > since.submitted && counts.handover.frames == since.handover.frames;
        let late = nothing_out
            || superseded.saturating_mul(100) >= paced.saturating_mul(SUPERSEDED_PERCENT)
            || counts.handover.mean_since(&since.handover) > handover_limit_us(target_fps);
        let behind = stalled || (!excused && moving && late);
        self.telling = !excused && moving;

        for _ in 0..whole_seconds(elapsed_us) {
            self.seconds = ((self.seconds << 1) | u32::from(behind)) & ((1 << WINDOW_SECONDS) - 1);
            self.good_seconds = if behind {
                0
            } else {
                self.good_seconds.saturating_add(1)
            };
        }
        stalled
    }

    /// No new statistics came for `waited_us` more.
    fn silence(&mut self, now_us: i64, waited_us: i64) -> Option<Turn> {
        if !self.telling || self.excused {
            return None;
        }
        self.silent_us = self.silent_us.saturating_add(waited_us);
        self.settle(now_us, self.silent_us >= SILENT_US)
    }

    /// What the seconds make of the state. `stuck`: the share has fallen
    /// behind whatever they say.
    fn settle(&mut self, now_us: i64, stuck: bool) -> Option<Turn> {
        if self.state.behind {
            if stuck || self.good_seconds < GOOD_SECONDS {
                return None;
            }
            self.state.behind = false;
            return Some(Turn::Ended);
        }
        if !stuck && self.seconds.count_ones() < BEHIND_SECONDS {
            return None;
        }
        self.state.behind = true;
        self.good_seconds = 0;
        let due = self
            .told_us
            .is_none_or(|told| now_us.saturating_sub(told) >= NOTICE_INTERVAL_US);
        if due {
            self.told_us = Some(now_us);
            self.state.notices = self.state.notices.saturating_add(1);
        }
        Some(Turn::Began)
    }
}

/// Whether the connection, the server or the want of an encoder holds the
/// share at the moment of `stats`.
fn held_by_another(stats: &SendStats) -> bool {
    stats.holding
        || stats.encoder.is_none()
        || stats.controller.bitrate_bps < stats.target_bitrate_bps
}

/// Whether a source gave enough frames to be judged by.
fn is_moving(paced: u64, elapsed_us: i64, target_fps: u32) -> bool {
    let elapsed_us = elapsed_us.unsigned_abs();
    let frames = paced.saturating_mul(SECOND_US.unsigned_abs());
    frames >= elapsed_us.saturating_mul(MOVING_FPS)
        || frames.saturating_mul(2) >= elapsed_us.saturating_mul(u64::from(target_fps.max(1)))
}

/// How long the frames of a share may take on average.
fn handover_limit_us(target_fps: u32) -> i64 {
    HANDOVER_LIMIT_US.max(2 * SECOND_US / i64::from(target_fps.max(1)))
}

/// `elapsed_us` in seconds, at least one and no more than decide anything.
fn whole_seconds(elapsed_us: i64) -> i64 {
    ((elapsed_us + SECOND_US / 2) / SECOND_US).clamp(1, i64::from(GOOD_SECONDS))
}

#[cfg(test)]
mod tests;
