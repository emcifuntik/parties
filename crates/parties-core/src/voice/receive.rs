//! What the receive path learns from a voice datagram before the mixer
//! sees it: whether its track is over the rate cap, and from its sequence
//! number whether packets were lost or came out of order.
//!
//! Both are per track, plain values, and take what they need as arguments.

use core::time::Duration;

use crate::limits::{MAX_SEQUENCE_GAP, VOICE_RATE_BURST, VOICE_RATE_PER_SECOND};

/// One packet, in the unit the bucket counts in.
const TOKEN: u64 = 1_000_000;

/// The rate cap of one track
/// (`docs/architecture/03-protocol-v2.md` section 6.2: at most 120 audio
/// datagrams per second per track; excess is dropped). A server enforces
/// it; a client does not rely on that.
///
/// A token bucket: [`VOICE_RATE_PER_SECOND`] packets per second, and
/// [`VOICE_RATE_BURST`] at once, which is what a network that delivers a
/// held-back run of packets in one go needs.
#[derive(Clone, Copy, Debug)]
pub(crate) struct RateBucket {
    /// Millionths of a packet.
    tokens: u64,
    /// When the bucket was last filled.
    filled_at: Option<Duration>,
}

impl Default for RateBucket {
    fn default() -> Self {
        Self {
            tokens: u64::from(VOICE_RATE_BURST) * TOKEN,
            filled_at: None,
        }
    }
}

impl RateBucket {
    /// Whether one more packet is within the cap at `now`. Time that goes
    /// backwards fills nothing.
    pub(crate) fn take(&mut self, now: Duration) -> bool {
        if let Some(filled_at) = self.filled_at {
            let elapsed_us =
                u64::try_from(now.saturating_sub(filled_at).as_micros()).unwrap_or(u64::MAX);
            // One second of time is `VOICE_RATE_PER_SECOND` packets, so a
            // microsecond is that many millionths of one.
            let gained = elapsed_us.saturating_mul(u64::from(VOICE_RATE_PER_SECOND));
            self.tokens = self
                .tokens
                .saturating_add(gained)
                .min(u64::from(VOICE_RATE_BURST) * TOKEN);
        }
        if self.filled_at.is_none_or(|filled_at| now > filled_at) {
            self.filled_at = Some(now);
        }
        if self.tokens >= TOKEN {
            self.tokens -= TOKEN;
            true
        } else {
            false
        }
    }
}

/// Where a packet stands among the packets of its track.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Arrival {
    /// The first packet of the track, or the first after its sender
    /// started the sequence over: nothing to compare it with.
    Start,
    /// Newer than every packet before it. `lost` packets between the last
    /// one and this one have not arrived (yet).
    InOrder {
        /// The gap in front of this packet.
        lost: u16,
    },
    /// Older than a packet that has arrived: reordered by the network. It
    /// was counted as lost when the newer one came.
    Late,
    /// The sequence number of the newest packet again.
    Duplicate,
}

/// The newest sequence number of one track.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct SequenceTracker {
    newest: Option<u16>,
}

impl SequenceTracker {
    /// Takes the sequence number of a packet that arrived.
    pub(crate) fn observe(&mut self, seq: u16) -> Arrival {
        let Some(newest) = self.newest else {
            self.newest = Some(seq);
            return Arrival::Start;
        };
        // The distance on the circle of 16-bit numbers, as the jitter
        // buffer reads it.
        let ahead = seq.wrapping_sub(newest) as i16;
        if ahead == 0 {
            return Arrival::Duplicate;
        }
        if ahead.unsigned_abs() > MAX_SEQUENCE_GAP {
            // Not a gap any network makes: the sender started over.
            self.newest = Some(seq);
            return Arrival::Start;
        }
        if ahead > 0 {
            self.newest = Some(seq);
            Arrival::InOrder {
                lost: ahead.unsigned_abs() - 1,
            }
        } else {
            Arrival::Late
        }
    }
}

/// Loss and order of the voice datagrams of a session, summed over its
/// tracks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct SequenceStats {
    /// Packets that have not arrived: the gaps, less what came late.
    pub lost: u64,
    /// Packets that came after a newer one of their track, and duplicates.
    pub late: u64,
}

impl SequenceStats {
    /// Counts one arrival.
    pub(crate) fn count(&mut self, arrival: Arrival) {
        match arrival {
            Arrival::Start => {}
            Arrival::InOrder { lost } => self.lost = self.lost.saturating_add(u64::from(lost)),
            Arrival::Late => {
                self.late = self.late.saturating_add(1);
                // It was in a gap that counted as lost.
                self.lost = self.lost.saturating_sub(1);
            }
            Arrival::Duplicate => self.late = self.late.saturating_add(1),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_track_at_fifty_packets_a_second_is_never_capped() {
        let mut bucket = RateBucket::default();
        for packet in 0..5_000u64 {
            assert!(bucket.take(Duration::from_millis(packet * 20)));
        }
    }

    #[test]
    fn a_burst_is_taken_and_a_flood_is_capped_at_the_rate() {
        let mut bucket = RateBucket::default();
        // 10,000 packets within one second.
        let mut taken = 0u32;
        for packet in 0..10_000u64 {
            if bucket.take(Duration::from_micros(packet * 100)) {
                taken += 1;
            }
        }
        assert!(
            (VOICE_RATE_BURST + VOICE_RATE_PER_SECOND - 2
                ..=VOICE_RATE_BURST + VOICE_RATE_PER_SECOND)
                .contains(&taken),
            "{taken} packets"
        );
        // After a quiet second the burst is there again, and no more.
        let later = Duration::from_secs(60);
        let burst = (0..1_000).filter(|_| bucket.take(later)).count();
        assert_eq!(burst as u32, VOICE_RATE_BURST);
    }

    #[test]
    fn time_that_goes_backwards_fills_nothing() {
        let mut bucket = RateBucket::default();
        let now = Duration::from_secs(5);
        while bucket.take(now) {}
        assert!(!bucket.take(Duration::from_secs(1)));
        assert!(!bucket.take(now));
    }

    #[test]
    fn sequence_numbers_tell_loss_and_order() {
        let mut tracker = SequenceTracker::default();
        let mut stats = SequenceStats::default();
        let mut feed = |seq: u16| {
            let arrival = tracker.observe(seq);
            stats.count(arrival);
            arrival
        };
        assert_eq!(feed(10), Arrival::Start);
        assert_eq!(feed(11), Arrival::InOrder { lost: 0 });
        // 12 and 13 are missing when 14 comes.
        assert_eq!(feed(14), Arrival::InOrder { lost: 2 });
        // 12 was only late.
        assert_eq!(feed(12), Arrival::Late);
        assert_eq!(feed(14), Arrival::Duplicate);
        assert_eq!(feed(15), Arrival::InOrder { lost: 0 });
        assert_eq!(stats, SequenceStats { lost: 1, late: 2 });
    }

    #[test]
    fn the_sequence_wraps_and_a_restart_is_not_loss() {
        let mut tracker = SequenceTracker::default();
        let mut stats = SequenceStats::default();
        for seq in [65_534, 65_535, 0, 1] {
            stats.count(tracker.observe(seq));
        }
        assert_eq!(stats, SequenceStats::default());
        // 3 after 1: one lost, across nothing special.
        stats.count(tracker.observe(3));
        assert_eq!(stats.lost, 1);
        // The sender starts over far away: no gap of thousands.
        assert_eq!(tracker.observe(30_000), Arrival::Start);
        assert_eq!(tracker.observe(30_001), Arrival::InOrder { lost: 0 });
        assert_eq!(tracker.observe(3), Arrival::Start);
    }
}
