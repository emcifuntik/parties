//! Delivery-rate samples, after draft-cheng-iccrg-delivery-rate-estimation
//! (the estimator of BBR in Linux and in the BBR drafts).
//!
//! When a packet is sent, the sampler notes how much had been delivered by
//! then and when; when the packet is acknowledged, the bytes delivered since,
//! over the longer of the send interval and the acknowledgement interval, are
//! a sample of the rate the path delivered. A sample is marked
//! *application-limited* when the packet was sent while the sender had
//! nothing more to send: such a sample says what the application offered, a
//! floor of what the path can carry, not its capacity.
//!
//! What differs from the draft, because of the interface the QUIC library
//! offers (`quinn::congestion::Controller`):
//!
//! - The library reports a send per transmission (one or more datagrams at
//!   one instant) and an acknowledgement per packet with the instant it was
//!   sent; nothing per packet travels from one to the other. So the sampler
//!   keeps a record per transmission, found again by its send instant. The
//!   records are bounded ([`MAX_SEND_RECORDS`]); an acknowledgement whose
//!   record was dropped gives no sample.
//! - The library says whether the sender had nothing more to send only when
//!   acknowledgements arrive. The application-limited mark is set then, and
//!   lasts until everything in flight at that moment has been delivered, as
//!   in the draft.

use std::collections::VecDeque;

/// How many transmissions the sampler remembers. A transmission is one or
/// more datagrams sent at one instant, so 1,024 records cover at least
/// 1,024 packets in flight: over a megabyte, far above the window this
/// crate's controller keeps for the traffic it is made for. When it is
/// full the oldest record is dropped, and the acknowledgement of that
/// transmission gives no sample.
pub(crate) const MAX_SEND_RECORDS: usize = 1024;

/// How long after the newest acknowledged transmission an older record is
/// kept for an acknowledgement that comes late (reordering): one second,
/// in microseconds. A packet that is not acknowledged by then was lost; a
/// late acknowledgement of it gives no sample.
pub(crate) const RECORD_REORDER_ALLOWANCE_US: u64 = 1_000_000;

/// What was known when a transmission left.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SendRecord {
    /// When it was sent, in microseconds.
    sent_us: u64,
    /// The bytes delivered by then.
    delivered: u64,
    /// When the last of those was delivered, in microseconds.
    delivered_us: u64,
    /// When the packet most recently acknowledged by then had been sent.
    first_sent_us: u64,
    /// Whether the sender was limited by the application.
    app_limited: bool,
}

/// One delivery-rate sample.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct RateSample {
    /// Bytes per second.
    pub(crate) rate: u64,
    /// Whether the transmission it ends with was sent while the sender was
    /// limited by the application.
    pub(crate) app_limited: bool,
}

/// The acknowledged transmission that a batch of acknowledgements ends with:
/// the one sent last.
#[derive(Clone, Copy, Debug)]
struct Candidate {
    record: SendRecord,
}

/// See the [module documentation](self).
#[derive(Clone, Debug)]
pub(crate) struct DeliveryRateSampler {
    /// Bytes delivered (acknowledged) so far.
    delivered: u64,
    /// When the last of them was delivered.
    delivered_us: u64,
    /// When the most recently acknowledged packet had been sent.
    first_sent_us: u64,
    /// The application-limited mark: the delivered count after which the
    /// mark ends, or 0 when there is none.
    app_limited_until: u64,
    /// Records of transmissions in send order, at most
    /// [`MAX_SEND_RECORDS`].
    records: VecDeque<SendRecord>,
    /// The transmission the current batch of acknowledgements ends with.
    candidate: Option<Candidate>,
}

impl DeliveryRateSampler {
    pub(crate) fn new() -> Self {
        Self {
            delivered: 0,
            delivered_us: 0,
            first_sent_us: 0,
            app_limited_until: 0,
            records: VecDeque::with_capacity(64),
            candidate: None,
        }
    }

    /// Bytes delivered so far.
    pub(crate) const fn delivered(&self) -> u64 {
        self.delivered
    }

    /// How many records are kept.
    #[cfg(test)]
    pub(crate) fn records(&self) -> usize {
        self.records.len()
    }

    /// Whether transmissions are marked application-limited now.
    #[cfg(test)]
    pub(crate) const fn is_app_limited(&self) -> bool {
        self.app_limited_until != 0
    }

    /// A transmission left at `now_us` while `in_flight` bytes were
    /// unacknowledged before it.
    pub(crate) fn on_sent(&mut self, now_us: u64, in_flight: u64) {
        if in_flight == 0 {
            // Nothing in flight: the intervals start now (the draft's
            // restart after idle).
            self.first_sent_us = now_us;
            self.delivered_us = now_us;
        }
        if let Some(last) = self.records.back()
            && last.sent_us >= now_us
        {
            // Several transmissions at one instant are one record: the
            // library reports their acknowledgements by that instant.
            return;
        }
        if self.records.len() >= MAX_SEND_RECORDS {
            self.records.pop_front();
        }
        self.records.push_back(SendRecord {
            sent_us: now_us,
            delivered: self.delivered,
            delivered_us: self.delivered_us,
            first_sent_us: self.first_sent_us,
            app_limited: self.app_limited_until != 0,
        });
    }

    /// `bytes` of a packet sent at `sent_us` were acknowledged at `now_us`.
    pub(crate) fn on_ack(&mut self, now_us: u64, sent_us: u64, bytes: u64) {
        self.delivered = self.delivered.saturating_add(bytes);
        self.delivered_us = now_us;
        if self.app_limited_until != 0 && self.delivered > self.app_limited_until {
            self.app_limited_until = 0;
        }
        let Ok(index) = self
            .records
            .binary_search_by_key(&sent_us, |record| record.sent_us)
        else {
            return;
        };
        let Some(&record) = self.records.get(index) else {
            return;
        };
        let newer = self
            .candidate
            .is_none_or(|candidate| record.sent_us >= candidate.record.sent_us);
        if newer {
            self.candidate = Some(Candidate { record });
            self.first_sent_us = record.sent_us;
        }
    }

    /// Ends a batch of acknowledgements and returns its sample, if it has
    /// one. Samples over an interval shorter than `min_interval_us` (the
    /// smallest round-trip time) are discarded, as the draft says: they
    /// measure how acknowledgements bunched up, not the path.
    pub(crate) fn end_acks(&mut self, min_interval_us: u64) -> Option<RateSample> {
        let candidate = self.candidate.take()?;
        let record = candidate.record;
        // Drop what can no longer be acknowledged usefully: everything sent
        // before this transmission, beyond the reordering allowance.
        let horizon = record.sent_us.saturating_sub(RECORD_REORDER_ALLOWANCE_US);
        while self
            .records
            .front()
            .is_some_and(|front| front.sent_us < horizon)
        {
            self.records.pop_front();
        }

        let delivered = self.delivered.saturating_sub(record.delivered);
        let send_elapsed = record.sent_us.saturating_sub(record.first_sent_us);
        let ack_elapsed = self.delivered_us.saturating_sub(record.delivered_us);
        let interval = send_elapsed.max(ack_elapsed);
        if interval == 0 || interval < min_interval_us || delivered == 0 {
            return None;
        }
        let rate = u64::try_from(u128::from(delivered) * 1_000_000 / u128::from(interval))
            .unwrap_or(u64::MAX);
        Some(RateSample {
            rate,
            app_limited: record.app_limited,
        })
    }

    /// The sender had nothing more to send while `in_flight` bytes were
    /// unacknowledged: transmissions from now on are application-limited
    /// until all of those have been delivered.
    pub(crate) fn mark_app_limited(&mut self, in_flight: u64) {
        self.app_limited_until = self.delivered.saturating_add(in_flight).max(1);
    }
}

#[cfg(test)]
mod tests {
    use super::{DeliveryRateSampler, MAX_SEND_RECORDS};

    #[test]
    fn a_steady_flow_is_sampled_at_its_rate() {
        // 1,200 bytes every millisecond, acknowledged 20 ms later:
        // 1.2 MB/s.
        let mut sampler = DeliveryRateSampler::new();
        let mut last = None;
        for packet in 0..200_u64 {
            let now = packet * 1000;
            // Acknowledgements of packets sent 20 ms ago arrive first.
            if packet >= 20 {
                sampler.on_ack(now, now - 20_000, 1200);
                last = sampler.end_acks(20_000).or(last);
            }
            sampler.on_sent(now, 20 * 1200);
        }
        let sample = last.expect("samples");
        // 21 packets over 20 ms: the packet that ends the interval counts,
        // as in the draft.
        assert!((1_150_000..=1_300_000).contains(&sample.rate), "{sample:?}");
        assert!(!sample.app_limited);
    }

    #[test]
    fn transmissions_after_an_idle_acknowledgement_are_application_limited() {
        let mut sampler = DeliveryRateSampler::new();
        sampler.on_sent(0, 0);
        sampler.on_ack(20_000, 0, 1200);
        assert!(!sampler.end_acks(0).expect("a sample").app_limited);
        sampler.mark_app_limited(0);
        sampler.on_sent(30_000, 0);
        sampler.on_ack(50_000, 30_000, 1200);
        let sample = sampler.end_acks(0).expect("a sample");
        assert!(sample.app_limited);
        // The mark has ended with the delivery.
        assert!(!sampler.is_app_limited());
    }

    #[test]
    fn the_records_are_bounded() {
        let mut sampler = DeliveryRateSampler::new();
        for packet in 0..(MAX_SEND_RECORDS as u64 * 3) {
            sampler.on_sent(packet, packet * 1200);
        }
        assert_eq!(sampler.records(), MAX_SEND_RECORDS);
        // An acknowledgement of a forgotten transmission gives no sample.
        sampler.on_ack(10_000_000, 0, 1200);
        assert!(sampler.end_acks(0).is_none());
    }
}
