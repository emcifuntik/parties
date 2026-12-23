//! What a send pipeline does when the server refuses its frames for a
//! limit of the publisher's roles.
//!
//! The server holds every video track to the bitrate, the frame rate and
//! the height its owner's roles allow, and to what the track announced
//! (`docs/architecture/06-server-design.md` section 6.2). A frame over one
//! of them has its stream stopped with `LIMIT_EXCEEDED`, and from then on
//! the server refuses every delta frame of the track until a keyframe
//! passes: the viewers never got the frame the deltas build on.
//!
//! The publisher learns of a refusal in two ways, and both end here: the
//! stop of the frame's stream, when it arrives before the frame is
//! acknowledged whole ([`FrameCompletion::refused`](crate::FrameCompletion::refused)),
//! and the `FramesRefused` event, which always arrives, at most once a
//! second ([`SendHandle::on_refusal_reported`](crate::SendHandle::on_refusal_reported)).
//! Both name a frame by its sequence number, so the same refusal is
//! answered once whichever is heard first.
//!
//! That is not a frame the network lost, and it needs another answer:
//!
//! | | The network lost a frame | The server refused a frame |
//! |---|---|---|
//! | Reported as | [`FrameCompletion::failed`](crate::FrameCompletion::failed) | [`FrameCompletion::refused`](crate::FrameCompletion::refused) |
//! | What the next frame meets | A path that carries it | A track that waits for a keyframe, and a budget that is spent: a frame sent at once is refused too, and a keyframe more surely than a delta frame, because it is larger |
//! | The keyframe | On the next frame | One, after a hold that lets the server's budget refill |
//! | The send controller | The window counts as congested | Nothing: the path is fine |
//!
//! [`RefusalHold`] is that answer, as a pure state machine (time is an
//! argument):
//!
//! ```text
//!           refused                    hold over: force a keyframe          the keyframe left
//!   Clear ───────────▶ Holding ─────────────────────────────▶ Awaiting ───────────────────▶ Probing
//!     ▲                   ▲   frames are skipped before the encoder                             │
//!     │                   └──────── refused again: the hold doubles ────────────────────────────┤
//!     └───────────────────────────── REFUSAL_PROBE_US without a refusal ────────────────────────┘
//! ```
//!
//! - **One refusal, one episode.** After the first refusal the frames that
//!   are still on their way are refused as well (they are delta frames).
//!   They belong to the same episode: they neither restart the hold nor
//!   ask for another keyframe. Neither does a report of frames older than
//!   the keyframe of the episode, however late it comes.
//! - **The hold.** For [`REFUSAL_HOLD_US`] nothing is encoded or sent:
//!   whatever is sent in that time is refused and only spends the budget
//!   further. One second is the window of the server's frame-rate check,
//!   and in it the bitrate check regains more than a second of the role's
//!   bitrate, which a keyframe at the lowered target fits in.
//! - **One keyframe.** The first frame after the hold is a keyframe. It
//!   also answers the viewers' requests of that second
//!   ([`KeyframeRequestGate::note_forced`](crate::keyframe::KeyframeRequestGate::note_forced)).
//! - **Refused again.** A refusal of that keyframe, or of a frame after
//!   it, within [`REFUSAL_PROBE_US`] is a new episode whose hold is twice
//!   as long, up to [`REFUSAL_HOLD_MAX_US`]. After that time without a
//!   refusal the next one starts again at [`REFUSAL_HOLD_US`].
//!
//! Lowering the rate is not decided here: the pipeline's owner knows the
//! limits, counts the episodes ([`SendHandle::refusal_episodes`](crate::SendHandle::refusal_episodes))
//! and lowers the target bitrate or the frame rate while the pipeline
//! holds.

use parties_media::video_seq_distance;
use parties_proto::limits::{VIDEO_BITRATE_WINDOW, VIDEO_FRAME_RATE_WINDOW};

/// How long a pipeline sends nothing after a refusal, in microseconds:
/// one second, the window of the server's frame-rate check
/// ([`VIDEO_FRAME_RATE_WINDOW`]).
pub const REFUSAL_HOLD_US: i64 = VIDEO_FRAME_RATE_WINDOW.as_micros() as i64;

/// The longest hold, in microseconds: the hold doubles with every episode
/// that follows the last one within [`REFUSAL_PROBE_US`], up to four
/// seconds, twice the window of the server's bitrate check.
pub const REFUSAL_HOLD_MAX_US: i64 = 2 * REFUSAL_PROBE_US;

/// How long after the keyframe of an episode a refusal still belongs to
/// the same trouble, in microseconds: two seconds, the window of the
/// server's bitrate check ([`VIDEO_BITRATE_WINDOW`]). A refusal within it
/// makes the next hold longer.
pub const REFUSAL_PROBE_US: i64 = VIDEO_BITRATE_WINDOW.as_micros() as i64;

/// How long the pipeline waits for the keyframe it asked its encoder for
/// before it asks again, in microseconds. An encoder may hold a frame or
/// two, or skip the one it was asked on.
pub const REFUSAL_KEYFRAME_RETRY_US: i64 = 500_000;

/// What to do with the frame that was just captured.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HoldDecision {
    /// Encode and send it as usual.
    Send,
    /// Skip it before the encoder: the pipeline holds after a refusal.
    Hold,
    /// Encode it as a keyframe: the hold is over.
    Keyframe,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    /// No refusal is being answered.
    Clear,
    /// Nothing is sent until then.
    Holding { until_us: i64 },
    /// The encoder was asked for the keyframe at `asked_us`; it has not
    /// left yet.
    Awaiting { asked_us: i64 },
    /// The keyframe with this sequence number left at `since_us`.
    Probing { keyframe_seq: u32, since_us: i64 },
}

/// The answer of one send pipeline to refused frames. See the
/// [module documentation](self).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RefusalHold {
    state: State,
    /// How many episodes followed each other without a quiet time.
    streak: u32,
}

impl Default for RefusalHold {
    fn default() -> Self {
        Self::new()
    }
}

impl RefusalHold {
    /// Nothing was refused yet.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            state: State::Clear,
            streak: 0,
        }
    }

    /// The hold of the episode after `streak` earlier ones.
    const fn hold_us(streak: u32) -> i64 {
        let doubled = if streak >= 8 {
            REFUSAL_HOLD_MAX_US
        } else {
            REFUSAL_HOLD_US.saturating_mul(1 << streak)
        };
        if doubled > REFUSAL_HOLD_MAX_US {
            REFUSAL_HOLD_MAX_US
        } else {
            doubled
        }
    }

    /// Frames were refused; `newest_seq` is the newest of them. Returns
    /// whether a new episode began: the pipeline holds from now on.
    pub fn on_refused(&mut self, newest_seq: u32, now_us: i64) -> bool {
        match self.state {
            State::Clear => {
                self.streak = 0;
            }
            // Frames that were on their way when the hold began, or that an
            // encoder that holds frames put out before its keyframe.
            State::Holding { .. } | State::Awaiting { .. } => return false,
            State::Probing { keyframe_seq, .. } => {
                if video_seq_distance(newest_seq, keyframe_seq) < 0 {
                    // Sent before the keyframe: the old episode.
                    return false;
                }
                self.streak = self.streak.saturating_add(1);
            }
        }
        self.state = State::Holding {
            until_us: now_us.saturating_add(Self::hold_us(self.streak)),
        };
        true
    }

    /// A frame was captured at `now_us`: what to do with it.
    pub fn decide(&mut self, now_us: i64) -> HoldDecision {
        match self.state {
            State::Clear => HoldDecision::Send,
            State::Holding { until_us } => {
                if now_us < until_us {
                    HoldDecision::Hold
                } else {
                    self.state = State::Awaiting { asked_us: now_us };
                    HoldDecision::Keyframe
                }
            }
            State::Awaiting { asked_us } => {
                if now_us.saturating_sub(asked_us) >= REFUSAL_KEYFRAME_RETRY_US {
                    self.state = State::Awaiting { asked_us: now_us };
                    HoldDecision::Keyframe
                } else {
                    HoldDecision::Send
                }
            }
            State::Probing { since_us, .. } => {
                if now_us.saturating_sub(since_us) >= REFUSAL_PROBE_US {
                    self.state = State::Clear;
                    self.streak = 0;
                }
                HoldDecision::Send
            }
        }
    }

    /// A keyframe with this sequence number was handed to the transport.
    /// Returns whether it was the keyframe of an episode.
    pub fn on_keyframe_sent(&mut self, seq: u32, now_us: i64) -> bool {
        if !matches!(self.state, State::Awaiting { .. }) {
            return false;
        }
        self.state = State::Probing {
            keyframe_seq: seq,
            since_us: now_us,
        };
        true
    }

    /// Whether frames are being skipped now.
    #[must_use]
    pub const fn holding(&self) -> bool {
        matches!(self.state, State::Holding { .. })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: i64 = 1_000;

    #[test]
    fn a_burst_of_refusals_is_one_episode_with_one_keyframe() {
        let mut hold = RefusalHold::new();
        assert_eq!(hold.decide(0), HoldDecision::Send);
        // The first refusal starts the hold; the frames that were on their
        // way are refused too and change nothing.
        assert!(hold.on_refused(10, 0));
        assert!(hold.holding());
        for (seq, at) in [(11, 5 * MS), (12, 40 * MS), (13, 900 * MS)] {
            assert!(!hold.on_refused(seq, at));
        }
        // Nothing is sent for a second, however many frames are captured.
        let mut held = 0;
        for at in (0..REFUSAL_HOLD_US).step_by(33_000) {
            assert_eq!(hold.decide(at), HoldDecision::Hold);
            held += 1;
        }
        assert_eq!(held, 31);
        // Then one keyframe, and delta frames after it.
        assert_eq!(hold.decide(REFUSAL_HOLD_US), HoldDecision::Keyframe);
        assert!(!hold.holding());
        assert_eq!(hold.decide(REFUSAL_HOLD_US + MS), HoldDecision::Send);
        assert!(hold.on_keyframe_sent(14, REFUSAL_HOLD_US + 2 * MS));
        // A second keyframe that leaves is none of an episode.
        assert!(!hold.on_keyframe_sent(15, REFUSAL_HOLD_US + 3 * MS));
        for at in (REFUSAL_HOLD_US + 33 * MS..5_000_000).step_by(33_000) {
            assert_eq!(hold.decide(at), HoldDecision::Send);
        }
        assert_eq!(hold, RefusalHold::new());
    }

    #[test]
    fn a_refusal_after_the_keyframe_doubles_the_hold() {
        let mut hold = RefusalHold::new();
        let mut now = 0;
        let mut seq = 100_u32;
        let mut holds = Vec::new();
        for _ in 0..5 {
            assert!(hold.on_refused(seq, now));
            // A frame every 10 ms: how long until the keyframe is asked
            // for.
            let begun = now;
            while hold.decide(now) == HoldDecision::Hold {
                now += 10 * MS;
            }
            holds.push(now - begun);
            seq += 1;
            assert!(hold.on_keyframe_sent(seq, now));
            // A frame from before the keyframe is the old episode.
            assert!(!hold.on_refused(seq - 1, now + MS));
            // The keyframe itself, or what follows it, is a new one.
            now += 100 * MS;
        }
        assert_eq!(
            holds,
            [
                REFUSAL_HOLD_US,
                2 * REFUSAL_HOLD_US,
                REFUSAL_HOLD_MAX_US,
                REFUSAL_HOLD_MAX_US,
                REFUSAL_HOLD_MAX_US
            ]
        );
        // A quiet time later the next episode starts with the short hold.
        assert_eq!(hold.decide(now + REFUSAL_PROBE_US), HoldDecision::Send);
        assert!(hold.on_refused(seq + 50, now + REFUSAL_PROBE_US));
        assert_eq!(
            hold.decide(now + REFUSAL_PROBE_US + REFUSAL_HOLD_US - 1),
            HoldDecision::Hold
        );
        assert_eq!(
            hold.decide(now + REFUSAL_PROBE_US + REFUSAL_HOLD_US),
            HoldDecision::Keyframe
        );
    }

    #[test]
    fn an_encoder_that_does_not_give_the_keyframe_is_asked_again() {
        let mut hold = RefusalHold::new();
        assert!(hold.on_refused(7, 0));
        assert_eq!(hold.decide(REFUSAL_HOLD_US), HoldDecision::Keyframe);
        // The encoder holds the frame, or skipped it: delta frames it puts
        // out meanwhile are refused, which is still the same episode.
        assert_eq!(hold.decide(REFUSAL_HOLD_US + 33 * MS), HoldDecision::Send);
        assert!(!hold.on_refused(8, REFUSAL_HOLD_US + 40 * MS));
        assert_eq!(
            hold.decide(REFUSAL_HOLD_US + REFUSAL_KEYFRAME_RETRY_US),
            HoldDecision::Keyframe
        );
        assert!(hold.on_keyframe_sent(9, REFUSAL_HOLD_US + REFUSAL_KEYFRAME_RETRY_US + MS));
    }

    #[test]
    fn sequence_numbers_wrap() {
        let mut hold = RefusalHold::new();
        assert!(hold.on_refused(u32::MAX - 1, 0));
        assert_eq!(hold.decide(REFUSAL_HOLD_US), HoldDecision::Keyframe);
        assert!(hold.on_keyframe_sent(u32::MAX, REFUSAL_HOLD_US));
        // Older than the keyframe, across the wrap and before it.
        assert!(!hold.on_refused(u32::MAX - 1, REFUSAL_HOLD_US + MS));
        // Newer than it, after the wrap.
        assert!(hold.on_refused(2, REFUSAL_HOLD_US + 2 * MS));
        assert!(hold.holding());
    }

    #[test]
    fn holds_stay_within_their_bound() {
        for streak in 0..64 {
            let hold = RefusalHold::hold_us(streak);
            assert!((REFUSAL_HOLD_US..=REFUSAL_HOLD_MAX_US).contains(&hold));
        }
        assert_eq!(RefusalHold::hold_us(0), REFUSAL_HOLD_US);
        assert_eq!(RefusalHold::hold_us(u32::MAX), REFUSAL_HOLD_MAX_US);
    }
}
