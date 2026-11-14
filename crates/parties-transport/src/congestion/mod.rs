//! Congestion control: which controller a connection runs, and
//! [`CongestionControl::Media`], the controller this crate brings for live
//! video and voice (`docs/rust-rewrite/06-server-design.md` section 6.3,
//! decision D-02 in `docs/rust-rewrite/12-decisions.md`).
//!
//! The controllers of the QUIC library are offered for comparison and as a
//! fallback. The media controller is a model of the path in the BBR family,
//! written as pure logic over time and events (`model`), with the
//! delivery-rate sampler (`sampler`) and the windowed filters (`filter`) it
//! is built from; its design, and where it departs from the published ones,
//! is documented on the model. A thin adapter (`adapter`) feeds it the
//! library's events.
//!
//! Every controller is wrapped so that the connection's statistics can say
//! how much was acknowledged, which the library does not count
//! ([`crate::ConnectionStats`]).

mod adapter;
mod filter;
mod model;
mod sampler;

use std::any::Any;
use std::sync::Arc;
use std::time::Instant;

use quinn::congestion::{
    BbrConfig, Controller, ControllerFactory, ControllerMetrics, CubicConfig, NewRenoConfig,
};

use self::adapter::MediaController;

/// The congestion controller of a connection. Each end chooses its own: a
/// controller governs what its end sends.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum CongestionControl {
    /// CUBIC (RFC 9438), the QUIC library's default. It takes every loss
    /// for congestion. The default, until the media controller passes
    /// every scenario of the test kit (decision D-02).
    #[default]
    Cubic,
    /// NewReno (RFC 9002). It takes every loss for congestion.
    NewReno,
    /// The QUIC library's BBR version 1, which the library marks as
    /// experimental. On a flow that is limited by the application it never
    /// leaves start-up and its window grows without bound.
    LibraryBbr,
    /// This crate's controller for live media: a BBR-family model that
    /// tracks the bottleneck bandwidth and the round-trip time from mostly
    /// application-limited samples, keeps its window near two
    /// bandwidth-delay products, ignores random loss and reordering, and
    /// follows a path whose rate collapses. See [`crate::TransportProfile::media`].
    Media,
}

impl CongestionControl {
    /// Every controller there is.
    pub const ALL: [Self; 4] = [Self::Cubic, Self::NewReno, Self::LibraryBbr, Self::Media];

    /// A short name, for reports and configuration files.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Cubic => "cubic",
            Self::NewReno => "newreno",
            Self::LibraryBbr => "bbr",
            Self::Media => "media",
        }
    }

    /// The controller with the short name `name`.
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|control| control.name() == name)
    }
}

/// The factory of the controller the configuration chose.
pub(crate) fn factory(control: CongestionControl) -> Arc<dyn ControllerFactory + Send + Sync> {
    Arc::new(Factory { control })
}

/// Builds a [`Counted`] controller of the chosen kind for every path.
#[derive(Debug)]
struct Factory {
    control: CongestionControl,
}

impl ControllerFactory for Factory {
    fn build(self: Arc<Self>, now: Instant, current_mtu: u16) -> Box<dyn Controller> {
        let inner = match self.control {
            CongestionControl::Cubic => {
                Inner::Library(Arc::new(CubicConfig::default()).build(now, current_mtu))
            }
            CongestionControl::NewReno => {
                Inner::Library(Arc::new(NewRenoConfig::default()).build(now, current_mtu))
            }
            CongestionControl::LibraryBbr => {
                Inner::Library(Arc::new(BbrConfig::default()).build(now, current_mtu))
            }
            CongestionControl::Media => {
                Inner::Media(Box::new(MediaController::new(now, current_mtu)))
            }
        };
        Box::new(Counted {
            control: self.control,
            inner,
            acked_packets: 0,
            acked_bytes: 0,
        })
    }
}

/// The controller behind a [`Counted`] one.
enum Inner {
    Library(Box<dyn Controller>),
    Media(Box<MediaController>),
}

impl Inner {
    fn get(&self) -> &dyn Controller {
        match self {
            Self::Library(controller) => controller.as_ref(),
            Self::Media(controller) => controller.as_ref(),
        }
    }

    fn get_mut(&mut self) -> &mut dyn Controller {
        match self {
            Self::Library(controller) => controller.as_mut(),
            Self::Media(controller) => controller.as_mut(),
        }
    }
}

/// A controller that counts what was acknowledged and hands every event on.
struct Counted {
    control: CongestionControl,
    inner: Inner,
    acked_packets: u64,
    acked_bytes: u64,
}

impl Controller for Counted {
    fn on_sent(&mut self, now: Instant, bytes: u64, last_packet_number: u64) {
        self.inner.get_mut().on_sent(now, bytes, last_packet_number);
    }

    fn on_ack(
        &mut self,
        now: Instant,
        sent: Instant,
        bytes: u64,
        app_limited: bool,
        rtt: &quinn_proto::RttEstimator,
    ) {
        self.acked_packets = self.acked_packets.saturating_add(1);
        self.acked_bytes = self.acked_bytes.saturating_add(bytes);
        self.inner
            .get_mut()
            .on_ack(now, sent, bytes, app_limited, rtt);
    }

    fn on_end_acks(
        &mut self,
        now: Instant,
        in_flight: u64,
        app_limited: bool,
        largest_packet_num_acked: Option<u64>,
    ) {
        self.inner
            .get_mut()
            .on_end_acks(now, in_flight, app_limited, largest_packet_num_acked);
    }

    fn on_congestion_event(
        &mut self,
        now: Instant,
        sent: Instant,
        is_persistent_congestion: bool,
        lost_bytes: u64,
    ) {
        self.inner
            .get_mut()
            .on_congestion_event(now, sent, is_persistent_congestion, lost_bytes);
    }

    fn on_mtu_update(&mut self, new_mtu: u16) {
        self.inner.get_mut().on_mtu_update(new_mtu);
    }

    fn window(&self) -> u64 {
        self.inner.get().window()
    }

    fn metrics(&self) -> ControllerMetrics {
        self.inner.get().metrics()
    }

    fn clone_box(&self) -> Box<dyn Controller> {
        let inner = match &self.inner {
            Inner::Library(controller) => Inner::Library(controller.clone_box()),
            Inner::Media(controller) => Inner::Media(controller.clone()),
        };
        Box::new(Self {
            control: self.control,
            inner,
            acked_packets: self.acked_packets,
            acked_bytes: self.acked_bytes,
        })
    }

    fn initial_window(&self) -> u64 {
        self.inner.get().initial_window()
    }

    fn into_any(self: Box<Self>) -> Box<dyn Any> {
        self
    }
}

/// What the controller of a connection knows, beyond the library's own
/// statistics.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct ControllerSnapshot {
    pub(crate) control: Option<CongestionControl>,
    pub(crate) acked_packets: u64,
    pub(crate) acked_bytes: u64,
    pub(crate) bandwidth: Option<u64>,
    pub(crate) queue_guard_cuts: u64,
    pub(crate) probe_rtt_entries: u64,
}

/// Reads a copy of a connection's controller (`quinn::Connection::
/// congestion_state`). A controller this crate did not build gives an
/// empty snapshot.
pub(crate) fn snapshot(controller: Box<dyn Controller>) -> ControllerSnapshot {
    let Ok(counted) = controller.into_any().downcast::<Counted>() else {
        return ControllerSnapshot::default();
    };
    let (bandwidth, queue_guard_cuts, probe_rtt_entries) = match &counted.inner {
        Inner::Media(media) => (
            media.bandwidth(),
            media.queue_guard_cuts(),
            media.probe_rtt_entries(),
        ),
        Inner::Library(_) => (None, 0, 0),
    };
    ControllerSnapshot {
        control: Some(counted.control),
        acked_packets: counted.acked_packets,
        acked_bytes: counted.acked_bytes,
        bandwidth,
        queue_guard_cuts,
        probe_rtt_entries,
    }
}
