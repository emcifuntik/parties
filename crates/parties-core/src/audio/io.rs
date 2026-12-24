//! The network's ends of the queues to and from the audio worker, and where
//! the microphone goes.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use parties_audio::ring::{AudioPacket, QueueConsumer, QueueProducer};
use parties_audio::worker::{IncomingPacket, Outlet};
use tokio::sync::Notify;

use super::service::lock;
use crate::engine::SessionId;

/// Who hears the microphone: a session, and the track its server gave.
pub(super) type Destination = (SessionId, Option<u32>);

/// The network's ends of the worker's packet queues, and what goes with
/// them.
pub(crate) struct Io {
    /// Received packets, to the worker. `None` until the worker exists.
    pub(super) incoming: Mutex<Option<QueueProducer<IncomingPacket>>>,
    /// Encoded packets, from the worker.
    pub(super) outgoing: Mutex<Option<QueueConsumer<AudioPacket>>>,
    /// Told by the worker after a step that queued packets.
    pub(super) ready: Arc<Notify>,
    /// Whether there is a [`Destination`], for the session that drains the
    /// queue.
    may_send: AtomicBool,
    destination: Mutex<Option<Destination>>,
    /// Another number for every change of the destination: what the worker
    /// heard for one is never sent to the next.
    pub(super) outlet: Arc<Outlet>,
    /// Counts the changes of the members' volumes and mutes.
    pub(super) users_generation: AtomicU64,
    /// Encoded packets taken off the queue while nobody could send them.
    pub(super) unsent: AtomicU64,
}

impl Io {
    pub(super) fn new() -> Self {
        Self {
            incoming: Mutex::new(None),
            outgoing: Mutex::new(None),
            ready: Arc::new(Notify::new()),
            may_send: AtomicBool::new(false),
            destination: Mutex::new(None),
            outlet: Arc::default(),
            users_generation: AtomicU64::new(0),
            unsent: AtomicU64::new(0),
        }
    }

    /// Whether the microphone may be sent.
    pub(super) fn may_send(&self) -> bool {
        self.may_send.load(Ordering::Acquire)
    }

    /// Says who hears the microphone from now on; `None` for nobody.
    pub(super) fn send_to(&self, destination: Option<Destination>) {
        let mut current = lock(&self.destination);
        if *current != destination {
            *current = destination;
            // Before anything may be sent: whoever sees that it may sees the
            // new number as well.
            self.outlet.change();
        }
        self.may_send
            .store(destination.is_some(), Ordering::Release);
    }

    /// A number that changes whenever a member's volume or mute does.
    pub(super) fn users_generation(&self) -> u64 {
        self.users_generation.load(Ordering::Relaxed)
    }

    /// Replaces the queue ends: a worker was made.
    pub(super) fn install(
        &self,
        incoming: Option<QueueProducer<IncomingPacket>>,
        outgoing: Option<QueueConsumer<AudioPacket>>,
    ) {
        *lock(&self.incoming) = incoming;
        *lock(&self.outgoing) = outgoing;
    }

    /// Takes every encoded packet off the queue and drops it: there is
    /// nobody to send it, and it must not leave later as stale audio.
    pub(super) fn discard_outgoing(&self) {
        if let Some(outgoing) = lock(&self.outgoing).as_mut() {
            let mut dropped = 0;
            while outgoing.pop().is_some() {
                dropped += 1;
            }
            if dropped > 0 {
                self.unsent.fetch_add(dropped, Ordering::Relaxed);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_other_listener_is_another_outlet_and_the_same_one_is_not() {
        let io = Io::new();
        let mut numbers = vec![io.outlet.number()];
        for destination in [
            Some((SessionId(1), None)),
            Some((SessionId(1), Some(7))),
            Some((SessionId(1), Some(8))),
            Some((SessionId(2), Some(8))),
            None,
            Some((SessionId(2), Some(8))),
        ] {
            io.send_to(destination);
            assert_eq!(io.may_send(), destination.is_some());
            let number = io.outlet.number();
            assert!(!numbers.contains(&number), "{destination:?}");
            io.send_to(destination);
            assert_eq!(io.outlet.number(), number);
            numbers.push(number);
        }
    }
}
