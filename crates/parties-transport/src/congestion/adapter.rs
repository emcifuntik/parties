//! The media model behind the QUIC library's controller interface: the
//! library's instants become microseconds since the controller was built,
//! and each event is handed to [`Model`] as it is.

use std::any::Any;
use std::time::Instant;

use quinn::congestion::{Controller, ControllerMetrics};

use super::model::Model;

/// The initial window (RFC 9002 section 7.2): ten datagrams, at most
/// 14,720 bytes and at least two datagrams.
fn initial_window(mtu: u64) -> u64 {
    (10 * mtu).min(14_720.max(2 * mtu))
}

/// See the [module documentation](self).
#[derive(Clone, Debug)]
pub(super) struct MediaController {
    /// The instant time is counted from.
    base: Instant,
    model: Model,
}

impl MediaController {
    pub(super) fn new(now: Instant, current_mtu: u16) -> Self {
        let mtu = u64::from(current_mtu);
        Self {
            base: now,
            model: Model::new(initial_window(mtu), mtu),
        }
    }

    /// Microseconds since the controller was built.
    fn micros(&self, at: Instant) -> u64 {
        u64::try_from(at.saturating_duration_since(self.base).as_micros()).unwrap_or(u64::MAX)
    }

    pub(super) fn bandwidth(&self) -> Option<u64> {
        self.model.bandwidth()
    }

    pub(super) const fn queue_guard_cuts(&self) -> u64 {
        self.model.queue_guard_cuts()
    }

    pub(super) const fn probe_rtt_entries(&self) -> u64 {
        self.model.probe_rtt_entries()
    }
}

impl Controller for MediaController {
    fn on_sent(&mut self, now: Instant, bytes: u64, last_packet_number: u64) {
        let now = self.micros(now);
        self.model.on_sent(now, bytes, last_packet_number);
    }

    fn on_ack(
        &mut self,
        now: Instant,
        sent: Instant,
        bytes: u64,
        _app_limited: bool,
        _rtt: &quinn_proto::RttEstimator,
    ) {
        let (now, sent) = (self.micros(now), self.micros(sent));
        self.model.on_ack(now, sent, bytes);
    }

    fn on_end_acks(
        &mut self,
        now: Instant,
        in_flight: u64,
        app_limited: bool,
        largest_packet_num_acked: Option<u64>,
    ) {
        let now = self.micros(now);
        self.model
            .on_end_acks(now, in_flight, app_limited, largest_packet_num_acked);
    }

    fn on_congestion_event(
        &mut self,
        _now: Instant,
        _sent: Instant,
        is_persistent_congestion: bool,
        lost_bytes: u64,
    ) {
        self.model.on_loss(is_persistent_congestion, lost_bytes);
    }

    fn on_mtu_update(&mut self, new_mtu: u16) {
        self.model.on_mtu(u64::from(new_mtu));
    }

    fn window(&self) -> u64 {
        // The library asks without a time; the stall probe needs one.
        self.model.window_at(self.micros(Instant::now()))
    }

    fn metrics(&self) -> ControllerMetrics {
        let mut metrics = ControllerMetrics::default();
        metrics.congestion_window = self.window();
        metrics.pacing_rate = self.model.bandwidth().map(|bw| bw.saturating_mul(8));
        metrics
    }

    fn clone_box(&self) -> Box<dyn Controller> {
        Box::new(self.clone())
    }

    fn initial_window(&self) -> u64 {
        self.model.initial_window()
    }

    fn into_any(self: Box<Self>) -> Box<dyn Any> {
        self
    }
}
