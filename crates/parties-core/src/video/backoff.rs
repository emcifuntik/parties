//! What a share does about frames the server refused for a limit of the
//! member's roles, as pure logic: what the refusal was for ([`classify`]),
//! and how far the share's ceiling comes down and when it goes back up
//! ([`LimitBackoff`]). Nothing here knows a connection or a clock.
//!
//! # What the server does
//!
//! The server holds the frames of a track to the limits of its owner's
//! roles and to what the track announced (`parties-server`,
//! `net/police.rs`): the bitrate over two seconds and the frame rate over
//! one, each with a quarter of tolerance, the height, and the announced
//! codec and size. A frame over one of them has its stream stopped with
//! `LIMIT_EXCEEDED`, the same code for all four, and every delta frame
//! after it is refused until a keyframe passes. The publisher is told with
//! a `FramesRefused` event as well, which names the check that failed.
//!
//! A share clamps itself to the limits before it sends anything
//! ([`apply_limits`](super::share::apply_limits)), so a refusal means that
//! the clamp did not hold: an encoder that overshoots its target, frames
//! that reached the server in a burst, or limits that changed a moment
//! ago.
//!
//! # What the refusal was for
//!
//! Two things say it ([`Evidence`]). What the share sent itself: the bits
//! of the two seconds before the refusal, the frames of the second before
//! it, and, when it saw a stream stopped, the height and the format of
//! that frame. And what the server said in `FramesRefused`
//! ([`ServerReason`]), when the event came in time; an older server sends none,
//! and the stop code is one for every check.
//!
//! | The server said | The share's own numbers | [`Cause`] | What comes down |
//! |---|---|---|---|
//! | Height, or announced format | Any | [`Cause::Size`] | Nothing: the encoder is being replaced already, and its first frame is a keyframe |
//! | Frame rate | Bits within the limit | [`Cause::FrameRate`] | The frame rate |
//! | Frame rate | More bits than the roles allow | [`Cause::Both`] | Both |
//! | Bitrate | Frames within the limit | [`Cause::Bitrate`] | The bitrate |
//! | Bitrate | More frames than the roles allow | [`Cause::Both`] | Both |
//! | Nothing, or a reason this version does not know | The stopped frame is higher than the roles allow now, or not of the format that is announced now | [`Cause::Size`] | Nothing |
//! | The same | More frames, not more bits | [`Cause::FrameRate`] | The frame rate |
//! | The same | More frames and more bits | [`Cause::Both`] | Both |
//! | The same | More bits, or neither | [`Cause::Bitrate`] | The bitrate |
//!
//! A refusal for the size is rare: every picture, in memory or on the GPU,
//! is scaled under the height before its format is announced, and a change
//! of the height makes a new encoder. What is left is a moment after the
//! limits fell, and a picture on the GPU of a source without a scaler,
//! whose announcement the server refuses at once (the share ends then,
//! `SessionTask::video_announced`).
//!
//! The server's word decides where the share's own numbers cannot: the
//! server measures frames as they arrive, and the share measures them as
//! they leave. Frames that were queued behind a stall arrive in a burst
//! that the share's numbers do not show; the server calls that the frame
//! rate, and without its word the share can only lower the bitrate, which
//! makes every such case less likely. The share's numbers add what the
//! server's one reason leaves out: the reason is that of the first frame
//! refused, and a share that was over both is over the other still.
//!
//! # The rule
//!
//! The pipeline answers a run of refused frames with one hold and one
//! keyframe (`parties_video::refusal`); each such episode is one step
//! here.
//!
//! - **Down.** An episode lowers the ceiling it is about to
//!   [`LIMIT_BACKOFF`] of what it was (seven tenths: a share that was just
//!   over the server's tolerance of five quarters lands at seven eighths
//!   of the limit), never below the floor: [`VIDEO_MIN_BITRATE`], the
//!   lowest bitrate a pipeline encodes at, and [`LIMIT_FLOOR_FPS`] frames
//!   a second, or the clamp where that is lower.
//! - **At the floor.** An episode that can lower nothing (its ceiling is
//!   at the floor, or its cause is the size) is a strike. After
//!   [`LIMIT_FLOOR_STRIKES`] strikes in a row the share cannot get under
//!   the limit and is to end ([`Step::End`]). An episode that lowered
//!   something, and a quiet [`LIMIT_RECOVERY`], forget the strikes.
//! - **Up.** After [`LIMIT_RECOVERY`] without an episode each lowered
//!   ceiling rises by an eighth of its clamp ([`LIMIT_RECOVERY_STEPS`]),
//!   at most to the clamp. An episode that follows such a rise doubles the
//!   wait before the next one, up to [`LIMIT_RECOVERY_MAX`]: a share whose
//!   encoder always overshoots settles under the limit and probes ever
//!   more rarely. Once the share is back at its clamp and stays there for
//!   one more wait, the wait is [`LIMIT_RECOVERY`] again.
//! - **Never above the clamp.** The ceiling is kept as an absolute number
//!   and read through [`LimitBackoff::ceiling`], which bounds it by the
//!   clamp of the moment: limits that fall take the ceiling with them, and
//!   limits that rise leave it where the refusals put it, to recover step
//!   by step. (A ceiling that is at or above its clamp when a rise is due
//!   is forgotten: the share is at its clamp then.)

use parties_media::VIDEO_MIN_BITRATE;
use parties_perm::{LimitKind, RoleLimits};
use parties_proto::v2::FrameRefusalReason;

use super::AppliedSettings;
use crate::limits::{
    LIMIT_BACKOFF, LIMIT_FLOOR_FPS, LIMIT_FLOOR_STRIKES, LIMIT_RECOVERY, LIMIT_RECOVERY_MAX,
    LIMIT_RECOVERY_STEPS,
};

/// What the server said a frame was refused for (`FrameRefusalReason` of
/// the `FramesRefused` event).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ServerReason {
    /// Over the bitrate.
    Bitrate,
    /// Over the frame rate.
    FrameRate,
    /// Higher than allowed.
    Height,
    /// Not what the track announced.
    Announced,
    /// A reason this version does not know.
    Unknown,
}

impl ServerReason {
    /// The reason of the wire's number.
    pub(crate) fn from_wire(reason: i32) -> Self {
        match FrameRefusalReason::try_from(reason) {
            Ok(FrameRefusalReason::Bitrate) => Self::Bitrate,
            Ok(FrameRefusalReason::FrameRate) => Self::FrameRate,
            Ok(FrameRefusalReason::Height) => Self::Height,
            Ok(FrameRefusalReason::Announced) => Self::Announced,
            Ok(FrameRefusalReason::Unspecified) | Err(_) => Self::Unknown,
        }
    }
}

/// A frame the share saw refused: its stream was stopped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct StoppedFrame {
    /// Its height, in pixels.
    pub height: u32,
    /// Whether it was of the format that is announced now.
    pub announced: bool,
}

/// What is known of a refusal: what the share measured itself, and what
/// the server said.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Evidence {
    /// The bits a second that left for the server over the two seconds
    /// before the refusal, stream headers included.
    pub bitrate_bps: u64,
    /// The frames that left in the second before it.
    pub fps: u32,
    /// The frame whose stream the share saw stopped, if it saw one.
    pub stopped: Option<StoppedFrame>,
    /// What the server said, if its event came in time.
    pub reason: Option<ServerReason>,
}

/// What a refusal was for, as far as the client can tell. See the module
/// documentation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Cause {
    /// The bitrate, or nothing the client can see.
    Bitrate,
    /// The frame rate.
    FrameRate,
    /// The bitrate and the frame rate.
    Both,
    /// The height, or a format that is not the announced one.
    Size,
}

impl Cause {
    const fn lowers_bitrate(self) -> bool {
        matches!(self, Self::Bitrate | Self::Both)
    }

    const fn lowers_fps(self) -> bool {
        matches!(self, Self::FrameRate | Self::Both)
    }

    /// The limit a share that cannot get under it ends for.
    const fn limit(self) -> LimitKind {
        match self {
            Self::Bitrate | Self::Both => LimitKind::MaxVideoBitrate,
            Self::FrameRate => LimitKind::MaxVideoFps,
            Self::Size => LimitKind::MaxVideoHeight,
        }
    }
}

/// What a refusal was for: the server's word and the share's own numbers
/// against the limits of the member's roles as they are now. See the
/// module documentation.
pub(crate) fn classify(evidence: &Evidence, limits: &RoleLimits) -> Cause {
    // The limit is in kbit/s.
    let bitrate_limit = u64::from(limits.max_video_bitrate).saturating_mul(1000);
    let bits_over = evidence.bitrate_bps > bitrate_limit;
    let frames_over = evidence.fps > limits.max_video_fps;
    match evidence.reason {
        Some(ServerReason::Height | ServerReason::Announced) => Cause::Size,
        Some(ServerReason::FrameRate) if bits_over => Cause::Both,
        Some(ServerReason::FrameRate) => Cause::FrameRate,
        Some(ServerReason::Bitrate) if frames_over => Cause::Both,
        Some(ServerReason::Bitrate) => Cause::Bitrate,
        Some(ServerReason::Unknown) | None => {
            let size = evidence
                .stopped
                .is_some_and(|frame| frame.height > limits.max_video_height || !frame.announced);
            match (size, bits_over, frames_over) {
                (true, _, _) => Cause::Size,
                (false, true, true) => Cause::Both,
                (false, false, true) => Cause::FrameRate,
                (false, true, false) | (false, false, false) => Cause::Bitrate,
            }
        }
    }
}

/// What an episode of refusals did to a share.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Step {
    /// A ceiling came down: the pipeline is to be told.
    Lowered,
    /// Nothing could come down: a strike.
    Struck,
    /// The share cannot get under the limit: it is to end.
    End(LimitKind),
}

/// The ceilings of one share below its clamp, and when they go back up.
/// See the module documentation. Time is an argument, in microseconds on
/// any monotonic clock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct LimitBackoff {
    /// The bitrate the share is held to, in bits a second. `None`: its
    /// clamp.
    bitrate_bps: Option<u32>,
    /// The frame rate the share is held to. `None`: its clamp.
    fps: Option<u32>,
    /// Episodes in a row that lowered nothing.
    strikes: u32,
    /// How many episodes there were.
    episodes: u32,
    /// When the last episode or the last rise was. `None`: never.
    quiet_since_us: Option<i64>,
    /// How long it has to stay quiet before a ceiling rises, in
    /// microseconds.
    wait_us: i64,
    /// A ceiling rose since the last episode.
    rose: bool,
}

impl Default for LimitBackoff {
    fn default() -> Self {
        Self::new()
    }
}

const fn micros(duration: core::time::Duration) -> i64 {
    let micros = duration.as_micros();
    if micros > i64::MAX as u128 {
        i64::MAX
    } else {
        micros as i64
    }
}

/// `value` after one step down, not below `floor`.
fn lowered(value: u32, floor: u32) -> u32 {
    let (numerator, denominator) = LIMIT_BACKOFF;
    let next = u64::from(value) * u64::from(numerator) / u64::from(denominator.max(1));
    u32::try_from(next).unwrap_or(value).max(floor).min(value)
}

/// `value` after one step up, not above `clamp`. `None` once it is back
/// at the clamp.
fn raised(value: u32, clamp: u32) -> Option<u32> {
    let step = (clamp / LIMIT_RECOVERY_STEPS.max(1)).max(1);
    let next = value.saturating_add(step);
    (next < clamp).then_some(next)
}

impl LimitBackoff {
    /// A share that is not held back.
    pub(crate) const fn new() -> Self {
        Self {
            bitrate_bps: None,
            fps: None,
            strikes: 0,
            episodes: 0,
            quiet_since_us: None,
            wait_us: micros(LIMIT_RECOVERY),
            rose: false,
        }
    }

    /// The bitrate and the frame rate the share runs with: its ceilings,
    /// never above the clamp `applied`.
    pub(crate) fn ceiling(&self, applied: &AppliedSettings) -> (u32, u32) {
        (
            self.bitrate_bps
                .map_or(applied.bitrate_bps, |held| held.min(applied.bitrate_bps)),
            self.fps.map_or(applied.fps, |held| held.min(applied.fps)),
        )
    }

    /// The clamp with the ceilings in place of its bitrate and frame
    /// rate: what the pipeline is told.
    pub(crate) fn applied(&self, applied: &AppliedSettings) -> AppliedSettings {
        let (bitrate_bps, fps) = self.ceiling(applied);
        AppliedSettings {
            fps,
            bitrate_bps,
            ..*applied
        }
    }

    /// How many episodes of refusals the share had.
    pub(crate) const fn episodes(&self) -> u32 {
        self.episodes
    }

    /// An episode of refusals for `cause` began at `now_us`, while the
    /// clamp is `applied`.
    pub(crate) fn on_refusal(
        &mut self,
        cause: Cause,
        applied: &AppliedSettings,
        now_us: i64,
    ) -> Step {
        self.episodes = self.episodes.saturating_add(1);
        if core::mem::take(&mut self.rose) {
            // The rise was too much: the next one waits twice as long.
            self.wait_us = self
                .wait_us
                .saturating_mul(2)
                .min(micros(LIMIT_RECOVERY_MAX));
        }
        self.quiet_since_us = Some(now_us);
        let (bitrate, fps) = self.ceiling(applied);
        let mut changed = false;
        if cause.lowers_bitrate() {
            let next = lowered(bitrate, VIDEO_MIN_BITRATE.min(applied.bitrate_bps));
            if next < bitrate {
                self.bitrate_bps = Some(next);
                changed = true;
            }
        }
        if cause.lowers_fps() {
            let next = lowered(fps, LIMIT_FLOOR_FPS.min(applied.fps));
            if next < fps {
                self.fps = Some(next);
                changed = true;
            }
        }
        if changed {
            self.strikes = 0;
            return Step::Lowered;
        }
        self.strikes = self.strikes.saturating_add(1);
        if self.strikes >= LIMIT_FLOOR_STRIKES {
            Step::End(cause.limit())
        } else {
            Step::Struck
        }
    }

    /// Lets the ceilings rise when it has been quiet for long enough.
    /// Returns whether the pipeline is to be told. Called on every tick of
    /// a share that runs.
    pub(crate) fn recover(&mut self, applied: &AppliedSettings, now_us: i64) -> bool {
        let Some(since) = self.quiet_since_us else {
            return false;
        };
        if now_us.saturating_sub(since) < self.wait_us {
            return false;
        }
        self.strikes = 0;
        if self.bitrate_bps.is_none() && self.fps.is_none() {
            // Back at the clamp, and it stayed quiet there.
            self.quiet_since_us = None;
            self.wait_us = micros(LIMIT_RECOVERY);
            self.rose = false;
            return false;
        }
        self.bitrate_bps = self
            .bitrate_bps
            .and_then(|held| raised(held, applied.bitrate_bps));
        self.fps = self.fps.and_then(|held| raised(held, applied.fps));
        self.quiet_since_us = Some(now_us);
        self.rose = true;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECOND: i64 = 1_000_000;

    fn clamp() -> AppliedSettings {
        AppliedSettings {
            fps: 30,
            bitrate_bps: 2_000_000,
            max_height: 1_080,
        }
    }

    fn limits() -> RoleLimits {
        RoleLimits {
            max_video_bitrate: 2_000,
            max_video_fps: 30,
            max_video_height: 1_080,
            ..RoleLimits::EVERYONE_DEFAULT
        }
    }

    fn evidence(bitrate_bps: u64, fps: u32) -> Evidence {
        Evidence {
            bitrate_bps,
            fps,
            stopped: Some(StoppedFrame {
                height: 720,
                announced: true,
            }),
            reason: None,
        }
    }

    #[test]
    fn a_refusal_is_told_apart_by_what_the_client_sent() {
        let limits = limits();
        let cases = [
            // An encoder that overshoots its target.
            (evidence(5_000_000, 30), Cause::Bitrate),
            // More frames than the roles allow, at a fine bitrate.
            (evidence(1_500_000, 45), Cause::FrameRate),
            (evidence(5_000_000, 45), Cause::Both),
            // Nothing the client can see: a burst on the way.
            (evidence(1_900_000, 30), Cause::Bitrate),
            (evidence(2_000_000, 30), Cause::Bitrate),
            (evidence(0, 0), Cause::Bitrate),
        ];
        for (evidence, cause) in cases {
            assert_eq!(classify(&evidence, &limits), cause, "{evidence:?}");
            // A reason this version does not know says nothing.
            let unknown = Evidence {
                reason: Some(ServerReason::Unknown),
                ..evidence
            };
            assert_eq!(classify(&unknown, &limits), cause);
            // No stream was seen stopped: the numbers alone.
            let unseen = Evidence {
                stopped: None,
                ..evidence
            };
            assert_eq!(classify(&unseen, &limits), cause);
        }
        // The size comes before the rates: the encoder is being replaced.
        let high = Evidence {
            stopped: Some(StoppedFrame {
                height: 1_440,
                announced: true,
            }),
            ..evidence(9_000_000, 90)
        };
        assert_eq!(classify(&high, &limits), Cause::Size);
        let stale = Evidence {
            stopped: Some(StoppedFrame {
                height: 720,
                announced: false,
            }),
            ..evidence(9_000_000, 90)
        };
        assert_eq!(classify(&stale, &limits), Cause::Size);
    }

    #[test]
    fn the_servers_word_decides_where_the_clients_numbers_cannot() {
        let limits = limits();
        let told = |told: ServerReason, bitrate_bps: u64, fps: u32| Evidence {
            reason: Some(told),
            stopped: None,
            ..evidence(bitrate_bps, fps)
        };
        let cases = [
            // A burst behind a stall: the share sent what it may, and the
            // server counted too many frames at once.
            (
                told(ServerReason::FrameRate, 1_500_000, 30),
                Cause::FrameRate,
            ),
            (told(ServerReason::FrameRate, 0, 0), Cause::FrameRate),
            // The same with nothing visible, and the bitrate named.
            (told(ServerReason::Bitrate, 1_500_000, 30), Cause::Bitrate),
            // The server names the first check that failed; the share's
            // numbers add the other one.
            (told(ServerReason::FrameRate, 5_000_000, 30), Cause::Both),
            (told(ServerReason::Bitrate, 5_000_000, 45), Cause::Both),
            (told(ServerReason::Bitrate, 1_500_000, 45), Cause::Both),
            // The size, whatever the numbers say.
            (told(ServerReason::Height, 9_000_000, 90), Cause::Size),
            (told(ServerReason::Announced, 0, 0), Cause::Size),
        ];
        for (evidence, cause) in cases {
            assert_eq!(classify(&evidence, &limits), cause, "{evidence:?}");
        }
        // The server's word comes before a frame the share saw stopped:
        // that frame may be a later one of the same run.
        let later = Evidence {
            reason: Some(ServerReason::Bitrate),
            stopped: Some(StoppedFrame {
                height: 1_440,
                announced: false,
            }),
            ..evidence(5_000_000, 30)
        };
        assert_eq!(classify(&later, &limits), Cause::Bitrate);
    }

    #[test]
    fn reasons_come_off_the_wire_by_number() {
        let reasons = [
            (0, ServerReason::Unknown),
            (1, ServerReason::Bitrate),
            (2, ServerReason::FrameRate),
            (3, ServerReason::Height),
            (4, ServerReason::Announced),
            (5, ServerReason::Unknown),
            (-1, ServerReason::Unknown),
            (i32::MAX, ServerReason::Unknown),
        ];
        for (wire, told) in reasons {
            assert_eq!(ServerReason::from_wire(wire), told);
        }
    }

    #[test]
    fn each_episode_lowers_the_bitrate_to_seven_tenths_down_to_the_floor() {
        let clamp = clamp();
        let mut share = LimitBackoff::new();
        assert_eq!(share.ceiling(&clamp), (2_000_000, 30));
        let mut ceilings = Vec::new();
        let mut now = 0;
        loop {
            now += 3 * SECOND;
            match share.on_refusal(Cause::Bitrate, &clamp, now) {
                Step::Lowered => ceilings.push(share.ceiling(&clamp).0),
                Step::Struck => break,
                Step::End(_) => panic!("the first strike does not end the share"),
            }
        }
        assert_eq!(
            ceilings,
            [
                1_400_000, 980_000, 686_000, 480_200, 336_140, 235_298, 200_000
            ]
        );
        // The frame rate was never touched.
        assert_eq!(share.ceiling(&clamp), (VIDEO_MIN_BITRATE, 30));
        assert_eq!(share.episodes(), 8);
        // At the floor: the second strike, and the third ends the share.
        assert_eq!(
            share.on_refusal(Cause::Bitrate, &clamp, now + SECOND),
            Step::Struck
        );
        assert_eq!(
            share.on_refusal(Cause::Bitrate, &clamp, now + 2 * SECOND),
            Step::End(LimitKind::MaxVideoBitrate)
        );
    }

    #[test]
    fn the_frame_rate_comes_down_when_it_is_what_was_over() {
        let clamp = clamp();
        let mut share = LimitBackoff::new();
        let mut rates = Vec::new();
        while share.on_refusal(Cause::FrameRate, &clamp, 0) == Step::Lowered {
            rates.push(share.ceiling(&clamp));
        }
        // The bitrate stays; the frame rate stops at five frames a second.
        assert_eq!(
            rates,
            [
                (2_000_000, 21),
                (2_000_000, 14),
                (2_000_000, 9),
                (2_000_000, 6),
                (2_000_000, 5)
            ]
        );
        assert_eq!(share.on_refusal(Cause::FrameRate, &clamp, 0), Step::Struck);
        assert_eq!(
            share.on_refusal(Cause::FrameRate, &clamp, 0),
            Step::End(LimitKind::MaxVideoFps)
        );

        // Both at once.
        let mut share = LimitBackoff::new();
        assert_eq!(share.on_refusal(Cause::Both, &clamp, 0), Step::Lowered);
        assert_eq!(share.ceiling(&clamp), (1_400_000, 21));
        assert_eq!(
            share.applied(&clamp),
            AppliedSettings {
                fps: 21,
                bitrate_bps: 1_400_000,
                max_height: 1_080,
            }
        );
    }

    #[test]
    fn a_refusal_for_the_size_lowers_nothing_and_is_a_strike() {
        let clamp = clamp();
        let mut share = LimitBackoff::new();
        assert_eq!(share.on_refusal(Cause::Size, &clamp, 0), Step::Struck);
        assert_eq!(share.ceiling(&clamp), (2_000_000, 30));
        // An episode that lowers something forgets the strikes.
        assert_eq!(share.on_refusal(Cause::Size, &clamp, SECOND), Step::Struck);
        assert_eq!(
            share.on_refusal(Cause::Bitrate, &clamp, 2 * SECOND),
            Step::Lowered
        );
        assert_eq!(
            share.on_refusal(Cause::Size, &clamp, 3 * SECOND),
            Step::Struck
        );
        assert_eq!(
            share.on_refusal(Cause::Size, &clamp, 4 * SECOND),
            Step::Struck
        );
        assert_eq!(
            share.on_refusal(Cause::Size, &clamp, 5 * SECOND),
            Step::End(LimitKind::MaxVideoHeight)
        );
    }

    #[test]
    fn a_floor_above_the_clamp_is_the_clamp() {
        // The roles allow less than the floors: nothing can come down.
        let tight = AppliedSettings {
            fps: 3,
            bitrate_bps: VIDEO_MIN_BITRATE,
            max_height: 90,
        };
        let mut share = LimitBackoff::new();
        assert_eq!(share.on_refusal(Cause::Both, &tight, 0), Step::Struck);
        assert_eq!(share.ceiling(&tight), (VIDEO_MIN_BITRATE, 3));
    }

    #[test]
    fn a_quiet_time_raises_the_ceiling_by_an_eighth_of_the_clamp() {
        let clamp = clamp();
        let wait = micros(LIMIT_RECOVERY);
        let mut share = LimitBackoff::new();
        // Nothing to recover from.
        assert!(!share.recover(&clamp, 100 * wait));
        for now in [0, SECOND] {
            assert_eq!(share.on_refusal(Cause::Both, &clamp, now), Step::Lowered);
        }
        assert_eq!(share.ceiling(&clamp), (980_000, 14));
        // Not before the wait is over, counted from the last episode.
        assert!(!share.recover(&clamp, SECOND + wait - 1));
        let mut now = SECOND + wait;
        let mut ceilings = Vec::new();
        while share.recover(&clamp, now) {
            ceilings.push(share.ceiling(&clamp));
            // And not again before the next wait is over.
            assert!(!share.recover(&clamp, now + wait - 1));
            now += wait;
        }
        assert_eq!(
            ceilings,
            [
                (1_230_000, 17),
                (1_480_000, 20),
                (1_730_000, 23),
                (1_980_000, 26),
                (2_000_000, 29),
                (2_000_000, 30)
            ]
        );
        // Back at the clamp and quiet: as new, but for the count.
        assert_eq!(share.episodes(), 2);
        assert_eq!(
            share,
            LimitBackoff {
                episodes: 2,
                ..LimitBackoff::new()
            }
        );
    }

    #[test]
    fn a_refusal_after_a_rise_doubles_the_wait() {
        let clamp = clamp();
        let wait = micros(LIMIT_RECOVERY);
        let mut share = LimitBackoff::new();
        let mut now = 0;
        assert_eq!(share.on_refusal(Cause::Bitrate, &clamp, now), Step::Lowered);
        // The descent itself does not lengthen the wait.
        now += 3 * SECOND;
        assert_eq!(share.on_refusal(Cause::Bitrate, &clamp, now), Step::Lowered);
        let mut waits = Vec::new();
        for _ in 0..7 {
            // How long until the ceiling rises.
            let begun = now;
            while !share.recover(&clamp, now) {
                now += SECOND;
            }
            waits.push((now - begun) / SECOND);
            // The rise was too much: refused again.
            now += 2 * SECOND;
            assert_eq!(share.on_refusal(Cause::Bitrate, &clamp, now), Step::Lowered);
        }
        assert_eq!(waits, [30, 60, 120, 240, 480, 480, 480]);
        assert_eq!(micros(LIMIT_RECOVERY_MAX), 480 * SECOND);
        assert_eq!(wait, 30 * SECOND);
    }

    #[test]
    fn the_ceiling_never_rises_above_the_clamp() {
        let clamp = clamp();
        let mut share = LimitBackoff::new();
        assert_eq!(share.on_refusal(Cause::Both, &clamp, 0), Step::Lowered);
        assert_eq!(share.ceiling(&clamp), (1_400_000, 21));
        // The roles allow less now: the clamp is below the ceiling.
        let lower = AppliedSettings {
            fps: 10,
            bitrate_bps: 600_000,
            max_height: 1_080,
        };
        assert_eq!(share.ceiling(&lower), (600_000, 10));
        // And more again: the ceiling is where the refusal left it.
        let higher = AppliedSettings {
            fps: 60,
            bitrate_bps: 8_000_000,
            max_height: 1_080,
        };
        assert_eq!(share.ceiling(&higher), (1_400_000, 21));
        // Whatever the clamp does while the share recovers, the ceiling
        // stays at or below it.
        let mut now = 0;
        for clamp in [higher, lower, clamp, higher, lower, higher] {
            for _ in 0..20 {
                now += micros(LIMIT_RECOVERY);
                share.recover(&clamp, now);
                let (bitrate, fps) = share.ceiling(&clamp);
                assert!(bitrate <= clamp.bitrate_bps && fps <= clamp.fps);
                assert_eq!(share.applied(&clamp).max_height, clamp.max_height);
            }
        }
        assert_eq!(share.ceiling(&higher), (8_000_000, 60));
    }

    #[test]
    fn a_quiet_time_forgets_the_strikes() {
        let clamp = AppliedSettings {
            bitrate_bps: VIDEO_MIN_BITRATE,
            ..clamp()
        };
        let mut share = LimitBackoff::new();
        let mut now = 0;
        for _ in 0..10 {
            // Two strikes, then quiet for a wait: never a third in a row.
            for _ in 0..2 {
                now += SECOND;
                assert_eq!(share.on_refusal(Cause::Bitrate, &clamp, now), Step::Struck);
            }
            now += micros(LIMIT_RECOVERY);
            assert!(!share.recover(&clamp, now));
        }
    }
}
