//! The impairment relay on real sockets (`ImpairedRelay`,
//! `tests/net_impairment.h`).
//!
//! ```text
//! client <-> front socket | relay thread | back socket <-> server
//! ```
//!
//! A client connects to the relay's front address instead of the server's.
//! The relay forwards every UDP datagram to the server and back through a
//! [`LinkModel`] per direction. It learns the client's address from the
//! first datagram that reaches the front socket, so it serves one client.
//!
//! The relay runs on a thread of its own, with non-blocking sockets and the
//! operating system's high-resolution sleep, and never on an async runtime:
//! see [`crate::clock`] for why.

use core::net::{Ipv4Addr, SocketAddr};
use core::time::Duration;
use std::io;
use std::net::UdpSocket;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;

use socket2::{Domain, Protocol, Socket, Type};

use super::link::{DirectionStats, LinkImpairment, LinkModel};
use crate::clock::now_us;

/// The size of the relay's socket buffers, in bytes: 8 MiB, as in
/// `net_impairment.h`. The relay itself must never be the bottleneck.
pub const SOCKET_BUFFER_BYTES: usize = 8 * 1024 * 1024;

/// How long the relay thread sleeps when it has nothing to do. The
/// operating system rounds it up to about half a millisecond, which is the
/// polling interval of `net_impairment.h`.
pub const POLL_INTERVAL: Duration = Duration::from_micros(250);

/// The largest UDP datagram the relay carries.
const MAX_DATAGRAM: usize = 65_536;

/// How many datagrams the relay takes from one socket before it looks at
/// the other and at the clock again.
const MAX_BATCH: usize = 256;

/// The two directions of a relay.
#[derive(Debug)]
struct Links {
    /// Client to server.
    up: LinkModel,
    /// Server to client.
    down: LinkModel,
}

/// A UDP relay on the loopback interface that impairs both directions of
/// one client's path to a server. Dropping it stops the relay.
#[derive(Debug)]
pub struct ImpairedRelay {
    front: SocketAddr,
    links: Arc<Mutex<Links>>,
    running: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

/// A non-blocking UDP socket on the loopback interface, with a port the
/// system picks and large buffers.
fn loopback_socket() -> io::Result<UdpSocket> {
    let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    // Best effort: a system that refuses large buffers still relays.
    let _ = socket.set_recv_buffer_size(SOCKET_BUFFER_BYTES);
    let _ = socket.set_send_buffer_size(SOCKET_BUFFER_BYTES);
    socket.bind(&SocketAddr::from((Ipv4Addr::LOCALHOST, 0)).into())?;
    socket.set_nonblocking(true)?;
    Ok(socket.into())
}

impl ImpairedRelay {
    /// Starts a relay in front of `server`. Both directions pass packets
    /// untouched until an impairment is set. The uplink draws its random
    /// numbers from `seed * 2 + 1` and the downlink from `seed * 2 + 2`, as
    /// in `net_impairment.h`.
    ///
    /// # Errors
    ///
    /// The error of the operating system when a socket or the thread
    /// cannot be created.
    pub fn start(server: SocketAddr, seed: u64) -> io::Result<Self> {
        let front_socket = loopback_socket()?;
        let back_socket = loopback_socket()?;
        let front = front_socket.local_addr()?;
        let links = Arc::new(Mutex::new(Links {
            up: LinkModel::new(seed.wrapping_mul(2).wrapping_add(1)),
            down: LinkModel::new(seed.wrapping_mul(2).wrapping_add(2)),
        }));
        let running = Arc::new(AtomicBool::new(true));
        let thread = {
            let links = Arc::clone(&links);
            let running = Arc::clone(&running);
            std::thread::Builder::new()
                .name("testkit-relay".to_owned())
                .spawn(move || run(&front_socket, &back_socket, server, &links, &running))?
        };
        Ok(Self {
            front,
            links,
            running,
            thread: Some(thread),
        })
    }

    /// The address a client connects to instead of the server's.
    #[must_use]
    pub const fn front_addr(&self) -> SocketAddr {
        self.front
    }

    fn links(&self) -> std::sync::MutexGuard<'_, Links> {
        self.links.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Sets what happens to packets from the client to the server.
    pub fn set_uplink(&self, link: LinkImpairment) {
        self.links().up.set(link);
    }

    /// Sets what happens to packets from the server to the client.
    pub fn set_downlink(&self, link: LinkImpairment) {
        self.links().down.set(link);
    }

    /// Sets both directions.
    pub fn set_both(&self, link: LinkImpairment) {
        let mut links = self.links();
        links.up.set(link);
        links.down.set(link);
    }

    /// Stops impairing both directions.
    pub fn clear(&self) {
        self.set_both(LinkImpairment::NONE);
    }

    /// What the client-to-server direction did so far.
    #[must_use]
    pub fn uplink_stats(&self) -> DirectionStats {
        self.links().up.stats()
    }

    /// What the server-to-client direction did so far.
    #[must_use]
    pub fn downlink_stats(&self) -> DirectionStats {
        self.links().down.stats()
    }
}

impl Drop for ImpairedRelay {
    fn drop(&mut self) {
        self.running.store(false, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// The relay thread: reads both sockets, moves both directions forward,
/// sleeps when there was nothing to do.
fn run(
    front: &UdpSocket,
    back: &UdpSocket,
    server: SocketAddr,
    links: &Mutex<Links>,
    running: &AtomicBool,
) {
    let mut client: Option<SocketAddr> = None;
    let mut buffer = vec![0u8; MAX_DATAGRAM];
    while running.load(Ordering::Relaxed) {
        let mut busy = false;
        {
            let now = now_us();
            let mut links = links.lock().unwrap_or_else(PoisonError::into_inner);
            for _ in 0..MAX_BATCH {
                // An error is "nothing to read", or a connection reset that
                // Windows reports for an earlier send to a closed port:
                // neither ends the relay.
                let Ok((len, from)) = front.recv_from(&mut buffer) else {
                    break;
                };
                client = Some(from);
                if let Some(packet) = buffer.get(..len) {
                    links.up.ingest(packet, now);
                }
                busy = true;
            }
            for _ in 0..MAX_BATCH {
                let Ok((len, _)) = back.recv_from(&mut buffer) else {
                    break;
                };
                if client.is_some()
                    && let Some(packet) = buffer.get(..len)
                {
                    links.down.ingest(packet, now);
                }
                busy = true;
            }
            links.up.pump(now, |packet| {
                let _ = back.send_to(packet, server);
                busy = true;
            });
            if let Some(client) = client {
                links.down.pump(now, |packet| {
                    let _ = front.send_to(packet, client);
                    busy = true;
                });
            }
        }
        if !busy {
            std::thread::sleep(POLL_INTERVAL);
        }
    }
}
