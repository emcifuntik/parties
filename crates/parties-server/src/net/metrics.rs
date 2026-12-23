//! The metrics of the network part, in the text format of Prometheus
//! (`docs/architecture/06-server-design.md` section 9,
//! `docs/architecture/11-quality-and-release.md`).
//!
//! [`super::Server::metrics_text`] renders them; the executable serves the
//! text on a listener of its own, off unless configured and bound to
//! loopback by default. What they hold, on purpose: counts and sizes only.
//! No member's name, no address, no key, no text of a message, no label
//! a client chooses: every label value is a name fixed in this crate (a
//! request kind, a reason).
//!
//! | Metric | Kind | What it counts |
//! |---|---|---|
//! | `parties_connections` | gauge | QUIC connections open, authenticated or not |
//! | `parties_unauthenticated_connections` | gauge | Connections that have not authenticated |
//! | `parties_sessions` | gauge | Sessions signed in |
//! | `parties_admission_total{decision}` | counter | Connection attempts: `accepted`, `retried`, and `refused_<reason>` |
//! | `parties_handshakes_total{result}` | counter | Accepted attempts that became a session, failed to authenticate, or were abandoned |
//! | `parties_newcomers_refused_total` | counter | Newcomers the join policy would have admitted, from an address that had made its members of the day |
//! | `parties_requests_total{kind,status}` | counter | Requests answered by the world, by kind and status class (`ok`, `refused`, `rate_limited`, `error`) |
//! | `parties_requests_rate_limited_total` | counter | Requests refused by the connection for their rate class |
//! | `parties_audio_forwarded_total` | counter | Audio datagrams forwarded, per recipient |
//! | `parties_audio_dropped_total{reason}` | counter | Audio datagrams dropped: `unrouted`, `rate`, `malformed` |
//! | `parties_video_forwarded_total` | counter | Video frames forwarded, per viewer |
//! | `parties_video_rejected_total` | counter | Frame streams refused or dropped on the way in |
//! | `parties_video_limited_total{limit}` | counter | Frames refused for a role limit: `bitrate`, `frame_rate`, `height`, `announced` |
//! | `parties_video_refusal_events_total` | counter | `FramesRefused` events handed to the world for a publisher: at most one per track and second |
//! | `parties_transfers` | gauge | Transfer streams open |
//! | `parties_transfers_total{result}` | counter | Transfer streams `started` and `refused` |
//! | `parties_outbox_overflows_total` | counter | Sessions closed because their outbox overflowed |
//! | `parties_world_queue` | gauge | Commands waiting for the world, of `parties_world_queue_capacity` |
//! | `parties_world_command_seconds_{sum,count,max}` | summary | Time the world took per command; the max since the start |
//! | `parties_database_errors_total` | counter | Calls of the world whose database write failed |
//! | `parties_queries_total{result}` | counter | Server queries: `answered`, `malformed`, `off`, `rate_limited`, `send_failed`, and `dropped` by the transport's queue |
//! | `parties_ingress_bytes_total`, `parties_egress_bytes_total` | counter | Bytes in and out, as the statistics page counts them |

use core::fmt::Write as _;
use core::time::Duration;
use std::sync::atomic::{AtomicU64, Ordering};

use parties_proto::request::RequestKind;
use parties_proto::v2;
use parties_transport::QueryStats;

use super::Shared;
use super::admission::RefuseReason;
use super::video::LimitReason;

/// The status classes a request is counted in.
const STATUS_CLASSES: [&str; 4] = ["ok", "refused", "rate_limited", "error"];

/// How many request kinds are counted: every kind of the catalogue, and
/// one for a frame without a body.
fn kinds() -> usize {
    RequestKind::ALL.len() + 1
}

/// Requests by kind and status class: one counter per pair, made at the
/// start, never more.
#[derive(Debug)]
pub struct RequestCounters {
    counts: Box<[AtomicU64]>,
}

impl Default for RequestCounters {
    fn default() -> Self {
        Self {
            counts: (0..kinds() * STATUS_CLASSES.len())
                .map(|_| AtomicU64::new(0))
                .collect(),
        }
    }
}

/// The status class of a response.
fn status_class(status: Option<&v2::Status>) -> usize {
    let Some(status) = status else {
        return 0;
    };
    match v2::StatusCode::try_from(status.code) {
        Ok(v2::StatusCode::RateLimited) => 2,
        Ok(v2::StatusCode::Internal) | Err(_) => 3,
        Ok(_) => 1,
    }
}

impl RequestCounters {
    /// Counts one answered request.
    pub fn record(&self, kind: Option<RequestKind>, status: Option<&v2::Status>) {
        let kind = kind
            .and_then(|kind| RequestKind::ALL.iter().position(|known| *known == kind))
            .unwrap_or(RequestKind::ALL.len());
        let index = kind * STATUS_CLASSES.len() + status_class(status);
        if let Some(counter) = self.counts.get(index) {
            counter.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// The count of one kind and status class.
    #[must_use]
    pub fn get(&self, kind: RequestKind, class: &str) -> u64 {
        let Some(kind) = RequestKind::ALL.iter().position(|known| *known == kind) else {
            return 0;
        };
        let Some(class) = STATUS_CLASSES.iter().position(|known| *known == class) else {
            return 0;
        };
        self.counts
            .get(kind * STATUS_CLASSES.len() + class)
            .map_or(0, |counter| counter.load(Ordering::Relaxed))
    }
}

/// How long the world takes per command.
#[derive(Debug, Default)]
pub struct WorldTiming {
    count: AtomicU64,
    sum_us: AtomicU64,
    max_us: AtomicU64,
}

impl WorldTiming {
    /// Counts one command that took `elapsed`.
    pub fn record(&self, elapsed: Duration) {
        let us = u64::try_from(elapsed.as_micros()).unwrap_or(u64::MAX);
        self.count.fetch_add(1, Ordering::Relaxed);
        self.sum_us.fetch_add(us, Ordering::Relaxed);
        self.max_us.fetch_max(us, Ordering::Relaxed);
    }
}

/// The values that are read when the text is made.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Gauges {
    /// QUIC connections open.
    pub connections: usize,
    /// Connections that have not authenticated.
    pub unauthenticated: u32,
    /// Sessions signed in.
    pub sessions: u32,
    /// Transfer streams open.
    pub transfers: usize,
    /// Commands waiting for the world.
    pub world_queue: usize,
    /// The bound of that queue.
    pub world_queue_capacity: usize,
}

struct Text(String);

impl Text {
    fn header(&mut self, name: &str, kind: &str, help: &str) {
        let _ = writeln!(self.0, "# HELP {name} {help}");
        let _ = writeln!(self.0, "# TYPE {name} {kind}");
    }

    fn value(&mut self, name: &str, labels: &[(&str, &str)], value: impl core::fmt::Display) {
        self.0.push_str(name);
        if !labels.is_empty() {
            self.0.push('{');
            for (index, (key, label)) in labels.iter().enumerate() {
                if index > 0 {
                    self.0.push(',');
                }
                // Label values are names fixed in this crate: nothing to
                // escape.
                let _ = write!(self.0, "{key}=\"{label}\"");
            }
            self.0.push('}');
        }
        let _ = writeln!(self.0, " {value}");
    }

    fn single(&mut self, name: &str, kind: &str, help: &str, value: impl core::fmt::Display) {
        self.header(name, kind, help);
        self.value(name, &[], value);
    }
}

fn load(counter: &AtomicU64) -> u64 {
    counter.load(Ordering::Relaxed)
}

#[expect(
    clippy::cast_precision_loss,
    reason = "seconds of a sum of microseconds; the metric is a float"
)]
fn seconds(us: u64) -> f64 {
    us as f64 / 1_000_000.0
}

/// The text of every metric.
pub(crate) fn render(shared: &Shared, gauges: &Gauges, queries: &QueryStats) -> String {
    let counters = &shared.counters;
    let mut text = Text(String::with_capacity(16 * 1024));
    text.single(
        "parties_connections",
        "gauge",
        "QUIC connections open, authenticated or not.",
        gauges.connections,
    );
    text.single(
        "parties_unauthenticated_connections",
        "gauge",
        "Connections that have not authenticated.",
        gauges.unauthenticated,
    );
    text.single(
        "parties_sessions",
        "gauge",
        "Sessions signed in.",
        gauges.sessions,
    );

    text.header(
        "parties_admission_total",
        "counter",
        "Connection attempts by the decision made before any state existed.",
    );
    for (decision, counter) in [
        ("accepted", &counters.admission_accepted),
        ("retried", &counters.admission_retried),
    ] {
        text.value(
            "parties_admission_total",
            &[("decision", decision)],
            load(counter),
        );
    }
    for reason in RefuseReason::ALL {
        let label = format!("refused_{}", reason.name());
        text.value(
            "parties_admission_total",
            &[("decision", &label)],
            load(&counters.admission_refused[reason.index()]),
        );
    }

    text.header(
        "parties_handshakes_total",
        "counter",
        "Accepted connection attempts by how their handshake ended.",
    );
    for (result, counter) in [
        ("admitted", &counters.sessions_admitted),
        ("auth_failed", &counters.auth_failed),
        ("abandoned", &counters.handshakes_abandoned),
    ] {
        text.value(
            "parties_handshakes_total",
            &[("result", result)],
            load(counter),
        );
    }

    text.header(
        "parties_newcomers_refused_total",
        "counter",
        "Newcomers refused because their address had made its members of the day.",
    );
    text.value(
        "parties_newcomers_refused_total",
        &[],
        load(&counters.newcomers_refused),
    );
    text.header(
        "parties_local_logins_total",
        "counter",
        "Logins that presented a local token, by how they were answered.",
    );
    for (result, counter) in [
        ("admitted", &counters.local_admitted),
        ("refused", &counters.local_refused),
    ] {
        text.value(
            "parties_local_logins_total",
            &[("result", result)],
            load(counter),
        );
    }

    text.header(
        "parties_requests_total",
        "counter",
        "Requests answered by the world, by kind and status class.",
    );
    for kind in RequestKind::ALL {
        for class in STATUS_CLASSES {
            let count = shared.requests.get(*kind, class);
            if count > 0 {
                text.value(
                    "parties_requests_total",
                    &[("kind", kind.name()), ("status", class)],
                    count,
                );
            }
        }
    }
    text.single(
        "parties_requests_rate_limited_total",
        "counter",
        "Requests refused by the connection for their rate class.",
        load(&counters.rate_limited),
    );

    text.single(
        "parties_audio_forwarded_total",
        "counter",
        "Audio datagrams forwarded, per recipient.",
        load(&counters.audio_forwarded),
    );
    text.header(
        "parties_audio_dropped_total",
        "counter",
        "Audio datagrams dropped on the way in, by reason.",
    );
    for (reason, counter) in [
        ("unrouted", &counters.audio_dropped_unrouted),
        ("rate", &counters.audio_dropped_rate),
        ("malformed", &counters.audio_dropped_malformed),
    ] {
        text.value(
            "parties_audio_dropped_total",
            &[("reason", reason)],
            load(counter),
        );
    }
    text.single(
        "parties_video_forwarded_total",
        "counter",
        "Video frames forwarded, per viewer.",
        load(&counters.video_forwarded),
    );
    text.single(
        "parties_video_rejected_total",
        "counter",
        "Video frame streams refused or dropped on the way in.",
        load(&counters.video_rejected),
    );
    text.header(
        "parties_video_limited_total",
        "counter",
        "Video frames refused for a role limit, by limit.",
    );
    for reason in LimitReason::ALL {
        text.value(
            "parties_video_limited_total",
            &[("limit", reason.name())],
            load(&counters.video_limited[reason.index()]),
        );
    }
    text.single(
        "parties_video_refusal_events_total",
        "counter",
        "FramesRefused events handed to the world for a publisher.",
        load(&counters.video_refusal_events),
    );

    text.single(
        "parties_transfers",
        "gauge",
        "Transfer streams open.",
        gauges.transfers,
    );
    text.header(
        "parties_transfers_total",
        "counter",
        "Transfer streams started and refused.",
    );
    text.value(
        "parties_transfers_total",
        &[("result", "started")],
        load(&counters.transfers_started),
    );
    text.value(
        "parties_transfers_total",
        &[("result", "refused")],
        load(&counters.transfers_refused),
    );
    text.single(
        "parties_outbox_overflows_total",
        "counter",
        "Sessions closed because their outbox overflowed.",
        load(&counters.outbox_overflows),
    );

    text.single(
        "parties_world_queue",
        "gauge",
        "Commands waiting for the world.",
        gauges.world_queue,
    );
    text.single(
        "parties_world_queue_capacity",
        "gauge",
        "The bound of the world's queue.",
        gauges.world_queue_capacity,
    );
    let timing = &shared.world_timing;
    text.header(
        "parties_world_command_seconds",
        "summary",
        "Time the world took per command.",
    );
    text.value(
        "parties_world_command_seconds_sum",
        &[],
        seconds(load(&timing.sum_us)),
    );
    text.value(
        "parties_world_command_seconds_count",
        &[],
        load(&timing.count),
    );
    text.single(
        "parties_world_command_seconds_max",
        "gauge",
        "The longest a command took since the start.",
        seconds(load(&timing.max_us)),
    );
    text.single(
        "parties_database_errors_total",
        "counter",
        "Calls of the world whose database write failed.",
        load(&counters.storage_errors),
    );

    text.header(
        "parties_queries_total",
        "counter",
        "Server queries by what became of them.",
    );
    for (result, count) in [
        ("answered", load(&counters.query_answered)),
        ("malformed", load(&counters.query_malformed)),
        ("off", load(&counters.query_off)),
        ("rate_limited", load(&counters.query_rate_limited)),
        ("send_failed", load(&counters.query_send_failed)),
        ("dropped", queries.queue_full + queries.oversized),
    ] {
        text.value("parties_queries_total", &[("result", result)], count);
    }

    text.single(
        "parties_ingress_bytes_total",
        "counter",
        "Bytes read from clients: frames, datagrams, video and files.",
        load(&shared.traffic.ingress),
    );
    text.single(
        "parties_egress_bytes_total",
        "counter",
        "Bytes the transport sent, sampled once a second.",
        load(&shared.traffic.egress),
    );
    text.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_are_counted_by_kind_and_status_class() {
        let counters = RequestCounters::default();
        counters.record(Some(RequestKind::SendMessage), None);
        counters.record(
            Some(RequestKind::SendMessage),
            Some(&v2::Status {
                code: v2::StatusCode::RateLimited.into(),
                ..v2::Status::default()
            }),
        );
        counters.record(
            Some(RequestKind::CreateChannel),
            Some(&v2::Status {
                code: v2::StatusCode::PermissionDenied.into(),
                ..v2::Status::default()
            }),
        );
        counters.record(None, None);
        assert_eq!(counters.get(RequestKind::SendMessage, "ok"), 1);
        assert_eq!(counters.get(RequestKind::SendMessage, "rate_limited"), 1);
        assert_eq!(counters.get(RequestKind::CreateChannel, "refused"), 1);
        assert_eq!(counters.get(RequestKind::CreateChannel, "nonsense"), 0);
    }

    #[test]
    fn the_timing_keeps_sum_count_and_max() {
        let timing = WorldTiming::default();
        timing.record(Duration::from_micros(10));
        timing.record(Duration::from_micros(30));
        assert_eq!(load(&timing.count), 2);
        assert_eq!(load(&timing.sum_us), 40);
        assert_eq!(load(&timing.max_us), 30);
    }
}
