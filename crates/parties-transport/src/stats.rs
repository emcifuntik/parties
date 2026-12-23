//! What a connection knows about its path, as a value of this crate's own
//! ([`ConnectionStats`]).

use core::time::Duration;

use crate::congestion::{self, CongestionControl};

/// A snapshot of a connection's statistics, from the start of the
/// connection. Counts only grow; take two snapshots and subtract for a rate.
///
/// What is counted where: packets and bytes sent count every UDP datagram
/// and packet this end sent, acknowledgements and probes included. Lost
/// packets are those the loss detection declared lost, so with a
/// reordering path they include packets that arrived after all (the QUIC
/// library does not count spurious losses). Acknowledged packets and bytes
/// are those that carried data the peer must acknowledge. Packets and bytes
/// received count every UDP datagram that arrived for this connection.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ConnectionStats {
    /// The smoothed round-trip time.
    pub rtt: Duration,
    /// The smallest round-trip time seen.
    pub min_rtt: Duration,
    /// The congestion window: how many bytes may be in flight.
    pub congestion_window: u64,
    /// The controller, when this crate built it.
    pub congestion_control: Option<CongestionControl>,
    /// The bottleneck bandwidth the controller estimates, in bytes per
    /// second. Only [`CongestionControl::Media`] keeps one.
    pub bandwidth_estimate: Option<u64>,
    /// How often the media controller found a standing queue and cut its
    /// estimate to what the path delivered.
    pub queue_guard_cuts: u64,
    /// How often the media controller lowered its window to about one
    /// bandwidth-delay product to measure the round-trip time (ProbeRTT).
    pub round_trip_probes: u64,
    /// Packets sent.
    pub sent_packets: u64,
    /// Bytes sent, in UDP payloads.
    pub sent_bytes: u64,
    /// UDP datagrams received.
    pub received_datagrams: u64,
    /// Bytes received, in UDP payloads.
    pub received_bytes: u64,
    /// Packets declared lost.
    pub lost_packets: u64,
    /// Bytes of the packets declared lost.
    pub lost_bytes: u64,
    /// Packets acknowledged that the peer had to acknowledge.
    pub acked_packets: u64,
    /// Bytes of those packets.
    pub acked_bytes: u64,
    /// How often the controller was told of congestion: a batch of lost
    /// packets, or an ECN mark.
    pub congestion_events: u64,
    /// The largest datagram the path carries, as discovered.
    pub current_mtu: u16,
}

/// The statistics of a connection of the QUIC library.
pub(crate) fn of(connection: &quinn::Connection) -> ConnectionStats {
    let stats = connection.stats();
    let controller = congestion::snapshot(connection.congestion_state());
    ConnectionStats {
        rtt: stats.path.rtt,
        min_rtt: stats.path.min_rtt,
        congestion_window: stats.path.cwnd,
        congestion_control: controller.control,
        bandwidth_estimate: controller.bandwidth,
        queue_guard_cuts: controller.queue_guard_cuts,
        round_trip_probes: controller.probe_rtt_entries,
        sent_packets: stats.path.sent_packets,
        sent_bytes: stats.udp_tx.bytes,
        received_datagrams: stats.udp_rx.datagrams,
        received_bytes: stats.udp_rx.bytes,
        lost_packets: stats.path.lost_packets,
        lost_bytes: stats.path.lost_bytes,
        acked_packets: controller.acked_packets,
        acked_bytes: controller.acked_bytes,
        congestion_events: stats.path.congestion_events,
        current_mtu: stats.path.current_mtu,
    }
}
