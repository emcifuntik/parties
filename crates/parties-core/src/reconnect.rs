//! When a session comes back by itself
//! (`docs/rust-rewrite/08-client-design.md` section 2, "Reconnect";
//! `docs/rust-rewrite/03-protocol-v2.md` section 10).
//!
//! This is the policy of the 1.x client (`AppCore::on_disconnect_cleanup`,
//! `reconnect_backoff_ms`), keyed off close codes instead of error strings:
//!
//! - **Whether.** A connection that ends is classified as a [`Verdict`]:
//!   come back, come back after a delay, or stay away for a
//!   [`DisconnectReason`]. [`verdict_of_loss`] reads the close code of the
//!   protocol; a connection that simply went silent comes back.
//! - **Backoff.** The first attempt comes [`ReconnectPolicy::first_delay`]
//!   after the loss. Every failed attempt doubles the wait, up to
//!   [`ReconnectPolicy::max_delay`]: 1 s, 2 s, 4 s, 8 s, then 15 s for as
//!   long as it takes. The client never gives up on a server it cannot
//!   reach.
//! - **Flap guard.** A session that was signed in for less than
//!   [`ReconnectPolicy::flap_window`] when it was lost counts as a flap.
//!   After [`ReconnectPolicy::max_flaps`] flaps in a row the session stays
//!   away ([`DisconnectReason::Flapping`]): two devices that keep replacing
//!   each other's session must not do so forever. A session that lasts
//!   longer clears the count.
//!
//! [`Reconnect`] is the state machine. It does no I/O and reads no clock:
//! time is an argument, a `Duration` on a monotonic clock whose origin the
//! caller chooses. What a session restores once it is back (the voice
//! channel, mute and deafen) is [`VoiceIntent`](crate::VoiceIntent), kept by
//! the session.

use core::time::Duration;

use parties_proto::codes::{ClientReaction, CloseCode};
use parties_transport::{ClientHandshakeError, ConnectError, ConnectionLost, Refusal};

use crate::state::DisconnectReason;

/// The numbers of the reconnect policy. The defaults are those of the 1.x
/// client.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReconnectPolicy {
    /// How long after an unexpected loss the first attempt starts.
    pub first_delay: Duration,
    /// The unit of the backoff: after the `n`th failed attempt in a row
    /// the next one waits `backoff_base * 2^n`.
    pub backoff_base: Duration,
    /// The longest wait between two attempts.
    pub max_delay: Duration,
    /// A session lost sooner than this after it signed in is a flap.
    pub flap_window: Duration,
    /// How many flaps in a row end the reconnecting.
    pub max_flaps: u32,
    /// The shortest wait after the server closed the connection with
    /// `RATE_LIMITED` ("retry after delay"), and between attempts while it
    /// keeps doing so.
    pub rate_limited_delay: Duration,
}

impl ReconnectPolicy {
    /// The policy of the 1.x client.
    pub const DEFAULT: Self = Self {
        first_delay: Duration::from_millis(500),
        backoff_base: Duration::from_millis(500),
        max_delay: Duration::from_secs(15),
        flap_window: Duration::from_secs(5),
        max_flaps: 4,
        rate_limited_delay: Duration::from_secs(10),
    };

    /// The largest exponent of the backoff. Beyond it the wait is
    /// [`ReconnectPolicy::max_delay`] anyway with the default numbers, and
    /// the shift cannot overflow with any.
    const MAX_SHIFT: u32 = 5;

    /// How long to wait after `failures` failed attempts in a row.
    #[must_use]
    pub fn backoff(&self, failures: u32) -> Duration {
        let factor = 1u32 << failures.min(Self::MAX_SHIFT);
        self.backoff_base.saturating_mul(factor).min(self.max_delay)
    }
}

impl Default for ReconnectPolicy {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// What the end of a connection, or a failed attempt, means for coming
/// back.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Come back, with backoff.
    Retry,
    /// Come back, but not before [`ReconnectPolicy::rate_limited_delay`].
    RetryAfterDelay,
    /// Stay away.
    Stop(DisconnectReason),
}

/// What the session does next.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    /// Wait, then try to connect.
    Wait {
        /// When the attempt starts, on the caller's clock.
        until: Duration,
        /// Which attempt it is, counted from 1 since the connection was
        /// lost.
        attempt: u32,
    },
    /// Stay disconnected.
    Stop(DisconnectReason),
}

/// Where the machine stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// Signed in.
    Online {
        /// When the session signed in.
        since: Duration,
    },
    /// Waiting for the next attempt.
    Waiting {
        /// When it starts.
        until: Duration,
    },
    /// An attempt is under way.
    Attempting,
    /// Staying away until the user asks.
    Stopped,
}

/// The reconnect state machine of one session.
#[derive(Clone, Debug)]
pub struct Reconnect {
    policy: ReconnectPolicy,
    phase: Phase,
    /// Failed attempts since the connection was lost.
    failures: u32,
    /// Sessions in a row that were lost within the flap window.
    flaps: u32,
}

impl Reconnect {
    /// The machine of a session that signed in at `now`.
    #[must_use]
    pub const fn new(policy: ReconnectPolicy, now: Duration) -> Self {
        Self {
            policy,
            phase: Phase::Online { since: now },
            failures: 0,
            flaps: 0,
        }
    }

    /// Where the machine stands.
    #[must_use]
    pub const fn phase(&self) -> Phase {
        self.phase
    }

    /// Failed attempts since the connection was lost.
    #[must_use]
    pub const fn failures(&self) -> u32 {
        self.failures
    }

    /// Sessions in a row that were lost within the flap window.
    #[must_use]
    pub const fn flaps(&self) -> u32 {
        self.flaps
    }

    /// The session signed in. The count of flaps stays: only a session
    /// that lasts clears it.
    pub const fn signed_in(&mut self, now: Duration) {
        self.phase = Phase::Online { since: now };
        self.failures = 0;
    }

    /// The connection of a signed-in session ended.
    pub fn lost(&mut self, now: Duration, verdict: Verdict) -> Step {
        let delay = match verdict {
            Verdict::Stop(reason) => return self.stop(reason),
            Verdict::Retry => self.policy.first_delay,
            Verdict::RetryAfterDelay => self.policy.rate_limited_delay,
        };
        // The guard counts only losses the session would come back from:
        // being kicked five times is not flapping.
        if let Phase::Online { since } = self.phase {
            if now.saturating_sub(since) < self.policy.flap_window {
                self.flaps += 1;
                if self.flaps >= self.policy.max_flaps {
                    return self.stop(DisconnectReason::Flapping);
                }
            } else {
                self.flaps = 0;
            }
        }
        self.failures = 0;
        self.wait(now, delay)
    }

    /// The attempt that was waited for starts.
    pub const fn attempt_started(&mut self) {
        self.phase = Phase::Attempting;
    }

    /// An attempt failed before the session was signed in.
    pub fn attempt_failed(&mut self, now: Duration, verdict: Verdict) -> Step {
        let floor = match verdict {
            Verdict::Stop(reason) => return self.stop(reason),
            Verdict::Retry => Duration::ZERO,
            Verdict::RetryAfterDelay => self.policy.rate_limited_delay,
        };
        self.failures = self.failures.saturating_add(1);
        let delay = self.policy.backoff(self.failures).max(floor);
        self.wait(now, delay)
    }

    /// The user asks to connect again: the next attempt starts now, and
    /// what was counted before is forgotten.
    pub fn retry_now(&mut self, now: Duration) -> Step {
        self.failures = 0;
        self.flaps = 0;
        self.wait(now, Duration::ZERO)
    }

    fn wait(&mut self, now: Duration, delay: Duration) -> Step {
        let until = now.saturating_add(delay);
        self.phase = Phase::Waiting { until };
        Step::Wait {
            until,
            attempt: self.failures.saturating_add(1),
        }
    }

    fn stop(&mut self, reason: DisconnectReason) -> Step {
        self.phase = Phase::Stopped;
        self.failures = 0;
        self.flaps = 0;
        Step::Stop(reason)
    }
}

/// What a close code of the server means
/// (`docs/rust-rewrite/03-protocol-v2.md` section 10, "Client reaction").
#[must_use]
pub fn verdict_of_close(code: CloseCode) -> Verdict {
    match code.client_reaction() {
        ClientReaction::RetryWithBackoff => Verdict::Retry,
        ClientReaction::RetryAfterDelay => Verdict::RetryAfterDelay,
        // `PROTOCOL_VIOLATION` from a server says that this client is at
        // fault: report, do not try again.
        ClientReaction::None
        | ClientReaction::Report
        | ClientReaction::ShowReason
        | ClientReaction::StayDisconnected => Verdict::Stop(DisconnectReason::Closed(code)),
    }
}

/// What the end of an established connection means.
///
/// A close with a code follows the code. A code this version does not know
/// could mean anything, so the session stays away. Everything else is the
/// network or a server that went away without a word: the session comes
/// back, and the flap guard bounds a server that keeps dropping it.
#[must_use]
pub fn verdict_of_loss(lost: &ConnectionLost) -> Verdict {
    match lost {
        ConnectionLost::ClosedByPeer(code) => verdict_of_close(*code),
        ConnectionLost::ClosedByPeerUnknown(code) => {
            Verdict::Stop(DisconnectReason::UnknownClose(*code))
        }
        ConnectionLost::ClosedLocally => Verdict::Stop(DisconnectReason::Local),
        ConnectionLost::VersionMismatch => Verdict::Stop(DisconnectReason::Incompatible),
        ConnectionLost::TimedOut | ConnectionLost::Reset | ConnectionLost::Transport { .. } => {
            Verdict::Retry
        }
    }
}

/// What a refused sign-in means while reconnecting. A member that is
/// refused has lost something a retry does not bring back, except where the
/// server only has no room right now.
#[must_use]
pub const fn verdict_of_refusal(refusal: Refusal) -> Verdict {
    match refusal {
        // The server is full, or the session that was lost still counts
        // against the member's limit until the server notices it is gone.
        Refusal::ServerFull | Refusal::SessionLimit => Verdict::Retry,
        Refusal::BadSignature
        | Refusal::JoinRequired
        | Refusal::PendingApproval
        | Refusal::Banned { .. }
        | Refusal::IdentityLevelTooLow
        | Refusal::UnsupportedVersion
        | Refusal::Unknown(_) => Verdict::Stop(DisconnectReason::Refused(refusal)),
    }
}

/// What a failure to reach the server means while reconnecting.
#[must_use]
pub fn verdict_of_connect_error(error: &ConnectError) -> Verdict {
    match error {
        ConnectError::PinMismatch { presented } => Verdict::Stop(DisconnectReason::KeyChanged {
            presented: presented.fingerprint(),
        }),
        // A certificate without a usable key is a server at fault; another
        // major version is one a retry does not change.
        ConnectError::Certificate(_) => Verdict::Stop(DisconnectReason::ServerFault),
        ConnectError::ProtocolMismatch => Verdict::Stop(DisconnectReason::Incompatible),
        ConnectError::Refused | ConnectError::Timeout | ConnectError::Invalid(_) => Verdict::Retry,
        ConnectError::Connection(lost) => verdict_of_loss(lost),
    }
}

/// What a failed handshake means while reconnecting.
#[must_use]
pub fn verdict_of_handshake_error(error: &ClientHandshakeError) -> Verdict {
    match error {
        ClientHandshakeError::Timeout => Verdict::Retry,
        ClientHandshakeError::Connection(lost) => verdict_of_loss(lost),
        ClientHandshakeError::Refused(refusal) => verdict_of_refusal(*refusal),
        ClientHandshakeError::Violation(_)
        | ClientHandshakeError::ServerKeyMismatch
        | ClientHandshakeError::ServerProofInvalid => Verdict::Stop(DisconnectReason::ServerFault),
        // Defects on this end: trying again changes nothing.
        ClientHandshakeError::MessageTooLong(_) | ClientHandshakeError::Exporter(_) => {
            Verdict::Stop(DisconnectReason::Internal)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn secs(secs: u64) -> Duration {
        Duration::from_secs(secs)
    }

    const fn millis(millis: u64) -> Duration {
        Duration::from_millis(millis)
    }

    /// A session that signed in at 0 and has been up for a minute.
    fn settled() -> (Reconnect, Duration) {
        (Reconnect::new(ReconnectPolicy::DEFAULT, secs(0)), secs(60))
    }

    #[test]
    fn the_backoff_is_the_one_of_the_old_client() {
        let policy = ReconnectPolicy::DEFAULT;
        let waits: Vec<_> = (0..8).map(|failures| policy.backoff(failures)).collect();
        assert_eq!(
            waits,
            [
                millis(500),
                secs(1),
                secs(2),
                secs(4),
                secs(8),
                secs(15),
                secs(15),
                secs(15),
            ]
        );
        assert_eq!(policy.backoff(u32::MAX), secs(15));
    }

    #[test]
    fn a_loss_starts_the_first_attempt_after_half_a_second() {
        let (mut machine, now) = settled();
        assert_eq!(
            machine.lost(now, Verdict::Retry),
            Step::Wait {
                until: now + millis(500),
                attempt: 1
            }
        );
        assert_eq!(
            machine.phase(),
            Phase::Waiting {
                until: now + millis(500)
            }
        );
    }

    #[test]
    fn failed_attempts_back_off_and_never_give_up() {
        let (mut machine, mut now) = settled();
        machine.lost(now, Verdict::Retry);
        let mut waits = Vec::new();
        for attempt in 2..=40 {
            machine.attempt_started();
            assert_eq!(machine.phase(), Phase::Attempting);
            now += secs(1);
            let Step::Wait {
                until,
                attempt: next,
            } = machine.attempt_failed(now, Verdict::Retry)
            else {
                panic!("an unreachable server is tried again");
            };
            assert_eq!(next, attempt);
            waits.push(until - now);
        }
        assert_eq!(waits[..5], [secs(1), secs(2), secs(4), secs(8), secs(15)]);
        assert!(waits[5..].iter().all(|wait| *wait == secs(15)));
    }

    #[test]
    fn signing_in_forgets_the_failures() {
        let (mut machine, now) = settled();
        machine.lost(now, Verdict::Retry);
        machine.attempt_started();
        machine.attempt_failed(now + secs(1), Verdict::Retry);
        machine.attempt_started();
        machine.signed_in(now + secs(3));
        assert_eq!(machine.failures(), 0);
        assert_eq!(
            machine.phase(),
            Phase::Online {
                since: now + secs(3)
            }
        );
        // The next loss starts over at half a second.
        assert_eq!(
            machine.lost(now + secs(100), Verdict::Retry),
            Step::Wait {
                until: now + secs(100) + millis(500),
                attempt: 1
            }
        );
    }

    #[test]
    fn a_stop_verdict_stops_at_once() {
        let (mut machine, now) = settled();
        let reason = DisconnectReason::Closed(CloseCode::Kicked);
        assert_eq!(
            machine.lost(now, Verdict::Stop(reason.clone())),
            Step::Stop(reason)
        );
        assert_eq!(machine.phase(), Phase::Stopped);

        let (mut machine, now) = settled();
        machine.lost(now, Verdict::Retry);
        machine.attempt_started();
        let reason = DisconnectReason::Refused(Refusal::Banned { expires_at_ms: 0 });
        assert_eq!(
            machine.attempt_failed(now, Verdict::Stop(reason.clone())),
            Step::Stop(reason)
        );
    }

    #[test]
    fn four_short_sessions_in_a_row_are_flapping() {
        let mut machine = Reconnect::new(ReconnectPolicy::DEFAULT, secs(0));
        let mut now = secs(0);
        // Three sessions that last two seconds each: the session comes
        // back every time.
        for flap in 1..=3 {
            now += secs(2);
            assert!(matches!(
                machine.lost(now, Verdict::Retry),
                Step::Wait { attempt: 1, .. }
            ));
            assert_eq!(machine.flaps(), flap);
            machine.attempt_started();
            now += secs(1);
            machine.signed_in(now);
        }
        // The fourth ends it.
        now += secs(2);
        assert_eq!(
            machine.lost(now, Verdict::Retry),
            Step::Stop(DisconnectReason::Flapping)
        );
        assert_eq!(machine.phase(), Phase::Stopped);
        assert_eq!(machine.flaps(), 0);
    }

    #[test]
    fn a_session_that_lasts_clears_the_flaps() {
        let mut machine = Reconnect::new(ReconnectPolicy::DEFAULT, secs(0));
        let mut now = secs(0);
        for _ in 0..3 {
            now += secs(2);
            machine.lost(now, Verdict::Retry);
            machine.attempt_started();
            machine.signed_in(now);
        }
        assert_eq!(machine.flaps(), 3);
        // Exactly the window is not a flap.
        now += secs(5);
        assert!(matches!(
            machine.lost(now, Verdict::Retry),
            Step::Wait { .. }
        ));
        assert_eq!(machine.flaps(), 0);
    }

    #[test]
    fn being_removed_is_not_a_flap() {
        let mut machine = Reconnect::new(ReconnectPolicy::DEFAULT, secs(0));
        let reason = DisconnectReason::Closed(CloseCode::SessionReplaced);
        assert_eq!(
            machine.lost(secs(1), Verdict::Stop(reason.clone())),
            Step::Stop(reason)
        );
        assert_eq!(machine.flaps(), 0);
    }

    #[test]
    fn rate_limited_waits_at_least_the_delay() {
        let (mut machine, now) = settled();
        assert_eq!(
            machine.lost(now, Verdict::RetryAfterDelay),
            Step::Wait {
                until: now + secs(10),
                attempt: 1
            }
        );
        machine.attempt_started();
        // The first backoff alone would be one second.
        assert_eq!(
            machine.attempt_failed(now + secs(10), Verdict::RetryAfterDelay),
            Step::Wait {
                until: now + secs(20),
                attempt: 2
            }
        );
        // Once the backoff is longer than the delay, the backoff counts.
        for _ in 0..5 {
            machine.attempt_started();
            machine.attempt_failed(now + secs(30), Verdict::RetryAfterDelay);
        }
        machine.attempt_started();
        assert_eq!(
            machine.attempt_failed(now + secs(40), Verdict::RetryAfterDelay),
            Step::Wait {
                until: now + secs(55),
                attempt: 8
            }
        );
    }

    #[test]
    fn the_user_can_ask_to_connect_again() {
        let (mut machine, now) = settled();
        machine.lost(
            now,
            Verdict::Stop(DisconnectReason::Closed(CloseCode::Kicked)),
        );
        assert_eq!(
            machine.retry_now(now + secs(9)),
            Step::Wait {
                until: now + secs(9),
                attempt: 1
            }
        );
        // A manual attempt that fails goes on with the backoff.
        machine.attempt_started();
        assert_eq!(
            machine.attempt_failed(now + secs(10), Verdict::Retry),
            Step::Wait {
                until: now + secs(11),
                attempt: 2
            }
        );
    }

    #[test]
    fn every_close_code_has_the_reaction_of_the_protocol() {
        for code in CloseCode::ALL {
            let verdict = verdict_of_close(code);
            let expected = match code {
                CloseCode::AuthTimeout | CloseCode::ServerShutdown | CloseCode::SlowConsumer => {
                    Verdict::Retry
                }
                CloseCode::RateLimited => Verdict::RetryAfterDelay,
                CloseCode::Normal
                | CloseCode::ProtocolViolation
                | CloseCode::AuthFailed
                | CloseCode::Kicked
                | CloseCode::Banned
                | CloseCode::SessionReplaced => Verdict::Stop(DisconnectReason::Closed(code)),
            };
            assert_eq!(verdict, expected, "{}", code.name());
            assert_eq!(
                verdict_of_loss(&ConnectionLost::ClosedByPeer(code)),
                expected
            );
        }
    }

    #[test]
    fn a_silent_end_comes_back_and_an_unknown_code_does_not() {
        assert_eq!(verdict_of_loss(&ConnectionLost::TimedOut), Verdict::Retry);
        assert_eq!(verdict_of_loss(&ConnectionLost::Reset), Verdict::Retry);
        assert_eq!(
            verdict_of_loss(&ConnectionLost::Transport {
                code: 0xa,
                reason: String::new(),
                by_peer: true
            }),
            Verdict::Retry
        );
        assert_eq!(
            verdict_of_loss(&ConnectionLost::ClosedByPeerUnknown(77)),
            Verdict::Stop(DisconnectReason::UnknownClose(77))
        );
        assert_eq!(
            verdict_of_loss(&ConnectionLost::ClosedLocally),
            Verdict::Stop(DisconnectReason::Local)
        );
    }

    #[test]
    fn refusals_stop_unless_the_server_only_has_no_room() {
        assert_eq!(verdict_of_refusal(Refusal::ServerFull), Verdict::Retry);
        assert_eq!(verdict_of_refusal(Refusal::SessionLimit), Verdict::Retry);
        for refusal in [
            Refusal::BadSignature,
            Refusal::JoinRequired,
            Refusal::PendingApproval,
            Refusal::Banned { expires_at_ms: 5 },
            Refusal::IdentityLevelTooLow,
            Refusal::UnsupportedVersion,
            Refusal::Unknown(40),
        ] {
            assert_eq!(
                verdict_of_refusal(refusal),
                Verdict::Stop(DisconnectReason::Refused(refusal))
            );
        }
    }

    #[test]
    fn a_changed_key_ends_the_reconnecting() {
        let presented = parties_identity::SigningKey::from_seed(&[9; 32]).public_key();
        assert_eq!(
            verdict_of_connect_error(&ConnectError::PinMismatch { presented }),
            Verdict::Stop(DisconnectReason::KeyChanged {
                presented: presented.fingerprint()
            })
        );
        assert_eq!(
            verdict_of_connect_error(&ConnectError::ProtocolMismatch),
            Verdict::Stop(DisconnectReason::Incompatible)
        );
        assert_eq!(
            verdict_of_connect_error(&ConnectError::Timeout),
            Verdict::Retry
        );
        assert_eq!(
            verdict_of_connect_error(&ConnectError::Refused),
            Verdict::Retry
        );
        assert_eq!(
            verdict_of_handshake_error(&ClientHandshakeError::Connection(
                ConnectionLost::ClosedByPeer(CloseCode::AuthTimeout)
            )),
            Verdict::Retry
        );
        assert_eq!(
            verdict_of_handshake_error(&ClientHandshakeError::ServerProofInvalid),
            Verdict::Stop(DisconnectReason::ServerFault)
        );
    }
}
