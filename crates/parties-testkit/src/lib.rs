//! The test kit of Parties 2.0, and the transport spike.
//!
//! Two things live here
//! (`docs/rust-rewrite/10-migration-plan.md`, Phase 0):
//!
//! - **The test kit** the later crates use: a network that misbehaves on
//!   purpose and scriptable peers, so that a server or a client can be
//!   tested against loss, delay, jitter, a saturated link and an outage on
//!   the loopback interface.
//! - **The transport spike**: the impairment scenarios the C++ line was
//!   tuned against (`tests/voice_congestion_test.cpp`,
//!   `tests/video_network_test.cpp`), run against the QUIC stack 2.0
//!   proposes, with the thresholds of the C++ tests. It is the evidence
//!   decision D-02 waits for (`docs/rust-rewrite/12-decisions.md`), and it
//!   answers the questions of `docs/rust-rewrite/06-server-design.md`
//!   section 6.3.
//!
//! | Module | What it holds |
//! |---|---|
//! | [`ahead`] | A test that measures time, run in a process the scheduler prefers to a build |
//! | [`relay`] | The impairment relay (`tests/net_impairment.h`): [`LinkModel`], one direction as a state machine; [`ImpairedRelay`], two of them on UDP sockets |
//! | [`clock`] | The kit's monotonic clock, and a sleep that does not depend on the runtime's timer |
//! | [`runtime`] | [`PeerRuntime`]: a thread and an async runtime per peer; how fine its timers are |
//! | [`stack`] | The connection a peer talks through: `parties-transport`, or the same QUIC library configured directly so that the congestion controller can be chosen and the statistics read |
//! | [`dgram`] | [`DatagramOut`]: the 1.3 datagram gate on a transport that does not say when a datagram leaves its queue |
//! | [`frames`] | One video frame as one stream, from the write to "all acknowledged" |
//! | [`sfu`] | [`ForwardingCore`]: what a forwarding server decides about video, without a transport |
//! | [`server`] | [`ForwardingServer`]: a minimal forwarding server for tests |
//! | [`peer`] | [`Publisher`] and [`Viewer`]: scriptable peers on the logic of `parties-media` |
//! | [`metrics`] | What a viewer saw and heard, as the numbers of the C++ tests |
//! | [`scenario`] | The scenarios of the two C++ tests with their thresholds |
//!
//! # Shape
//!
//! Decisions are separated from I/O. [`LinkModel`], [`ForwardingCore`],
//! [`dgram::QueueShadow`], [`sfu::PathSampler`] and everything in
//! [`metrics`] take time and events as arguments and are tested without a
//! socket. The I/O shells around them ([`ImpairedRelay`],
//! [`ForwardingServer`], the peers) read the clock and move bytes.
//!
//! Everything a peer sends is parsed by the decoders of `parties-proto`;
//! nothing here panics on it. Every queue has a named bound.
//!
//! # Timing
//!
//! The scenarios measure milliseconds, on one machine, in one process. Two
//! things keep the harness out of the measurement:
//!
//! - Each peer runs on a thread and a runtime of its own
//!   ([`PeerRuntime`]), as separate processes would.
//! - Nothing in the kit waits on the async runtime's timer, which on
//!   Windows fires 15.6 ms late by default: see [`clock`]. The QUIC library
//!   does keep its timers there; [`runtime::Timers`] says how fine they
//!   are, and the scenarios report it.
//!
//! The scenario tests are `#[ignore]`d: they take minutes and must not run
//! next to each other. See `tests/video_network.rs` for how to run them.
//!
//! # Example
//!
//! A link that loses a tenth of its packets and delays the rest, without a
//! socket:
//!
//! ```
//! use parties_testkit::relay::{LinkImpairment, LinkModel};
//!
//! let mut link = LinkModel::new(7);
//! link.set(LinkImpairment::impair(0.10, 30, 0, 0.0));
//! for packet in 0..1000_i64 {
//!     link.ingest(&[0; 1200], packet * 1000);
//! }
//! // Nothing leaves before its 30 ms are over.
//! let mut delivered = 0;
//! link.pump(29_000, |_| delivered += 1);
//! assert_eq!(delivered, 0);
//! link.pump(2_000_000, |_| delivered += 1);
//! let stats = link.stats();
//! assert_eq!(stats.forwarded + stats.random_drops, 1000);
//! assert!((50..150).contains(&stats.random_drops), "{stats:?}");
//! ```

#![warn(missing_docs)]

pub mod ahead;
pub mod clock;
pub mod dgram;
pub mod frames;
pub mod metrics;
pub mod peer;
pub mod relay;
pub mod runtime;
pub mod scenario;
pub mod server;
pub mod sfu;
pub mod stack;

pub use dgram::{DatagramOut, DatagramPolicy};
pub use peer::{Publisher, Viewer};
pub use relay::{ImpairedRelay, LinkImpairment, LinkModel};
pub use runtime::PeerRuntime;
pub use scenario::KitConfig;
pub use server::ForwardingServer;
pub use sfu::ForwardingCore;
pub use stack::{CongestionControl, StackConfig, StackKind};
