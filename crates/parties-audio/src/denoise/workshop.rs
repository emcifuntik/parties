//! Where a network is built and tried: a thread of its own, so that neither
//! the time this takes nor a computer that is too slow is ever heard.

use std::sync::Arc;
use std::time::Instant;

use super::Cleaner;
use super::pace::BUDGET;
use crate::constants::FRAME_SIZE;

/// Blocks a network cleans before it is given out. Half of them have to be
/// within the [`BUDGET`]: other programs may be in the way of some.
const TRIAL_BLOCKS: usize = 50;

/// Makes a network, or `None` when that fails.
pub(super) type Build = Arc<dyn Fn() -> Option<Box<dyn Cleaner>> + Send + Sync>;

/// What became of an order.
pub(super) enum Delivery {
    Network(Box<dyn Cleaner>),
    /// The computer is too slow for it.
    TooSlow,
    Failed,
}

/// A network that is being built.
pub(super) struct Order(rtrb::Consumer<Delivery>);

impl Order {
    /// Starts a thread that takes `old` apart, builds a network and tries it.
    /// `None` when the thread does not start. Allocates.
    pub(super) fn place(build: &Build, old: Option<Box<dyn Cleaner>>) -> Option<Self> {
        let build = Arc::clone(build);
        let (mut to_chain, from_thread) = rtrb::RingBuffer::new(1);
        std::thread::Builder::new()
            .name("parties-noise".into())
            .spawn(move || {
                drop(old);
                // A chain that is gone meanwhile leaves it here to be
                // dropped.
                let _ = to_chain.push(deliver(&build));
            })
            .ok()?;
        Some(Self(from_thread))
    }

    /// What was ordered, once.
    pub(super) fn poll(&mut self) -> Option<Delivery> {
        match self.0.pop() {
            Ok(delivery) => Some(delivery),
            // The thread ended without a word.
            Err(_) if self.0.is_abandoned() && self.0.is_empty() => Some(Delivery::Failed),
            Err(_) => None,
        }
    }

    /// Whether [`poll`](Self::poll) has something to say.
    #[cfg(test)]
    pub(super) fn has_arrived(&self) -> bool {
        !self.0.is_empty() || self.0.is_abandoned()
    }

    /// An order that has just been delivered.
    #[cfg(test)]
    pub(super) fn delivered(delivery: Delivery) -> Self {
        let (mut to_chain, from_thread) = rtrb::RingBuffer::new(1);
        assert!(to_chain.push(delivery).is_ok());
        Self(from_thread)
    }
}

/// The network that was tried has heard the trial: another is given out.
fn deliver(build: &Build) -> Delivery {
    match build().map(keeps_up) {
        Some(Some(true)) => build().map_or(Delivery::Failed, Delivery::Network),
        Some(Some(false)) => Delivery::TooSlow,
        Some(None) | None => Delivery::Failed,
    }
}

/// Whether the network is fast enough here, or `None` when it fails.
fn keeps_up(mut network: Box<dyn Cleaner>) -> Option<bool> {
    let mut within_budget = 0;
    for index in 0..TRIAL_BLOCKS {
        let mut block = core::array::from_fn(|at| {
            let time = (index * FRAME_SIZE + at) as f32;
            0.1 * (time * 0.03).sin()
        });
        let started = Instant::now();
        network.clean(&mut block)?;
        within_budget += usize::from(started.elapsed() <= BUDGET);
    }
    Some(within_budget * 2 >= TRIAL_BLOCKS)
}
