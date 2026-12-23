//! The UDP socket under an endpoint, with room for what arrives while the
//! endpoint is busy.
//!
//! The system drops a datagram that finds the receive buffer of its socket
//! full, and to QUIC it is a packet lost on the path: a voice packet is gone
//! for every listener, and the congestion controller slows down. The default
//! buffer is 64 KiB on Windows and 208 KiB on Linux. All members of a server
//! send to one socket, so theirs come in at once: 250 members on loopback,
//! 40 of them speaking, filled 64 KiB often enough to lose 3 % of the voice,
//! at a third of the processor time the server had
//! (`docs/architecture/11-quality-and-release.md` section 9.1).
//!
//! A buffer is memory only while something waits in it, and it cannot grow
//! into a long delay: at 1 Gbit/s, 4 MiB pass in 34 ms.
//!
//! A socket whose port the system chooses is asked for up to
//! [`BIND_TRIES`] times. Windows gives such ports in rising order, and when
//! it comes to the end of the range it can fail one bind with
//! `WSAENOBUFS` (10055) instead of going back to the start; the next bind
//! gets a port. Nothing is exhausted: one socket, bound and closed in a
//! loop, meets it about once in every 15,000 binds.

use core::net::SocketAddr;
use std::io;
use std::net::UdpSocket;

use socket2::{Domain, Protocol, Socket, Type};

/// The buffers of a server's socket, each way.
const SERVER_BUFFER: usize = 4 * 1024 * 1024;

/// The buffers of a client's socket, each way: more than a keyframe of a
/// screen, which can arrive at the speed of a local network.
const CLIENT_BUFFER: usize = 1024 * 1024;

/// How often a bind to a port of the system's choice is tried.
const BIND_TRIES: usize = 3;

/// Runs `bind`, again if it was for any port and failed as if the system
/// had none.
fn bind_with<T>(
    address: SocketAddr,
    mut bind: impl FnMut(SocketAddr) -> io::Result<T>,
) -> io::Result<T> {
    let mut left = if address.port() == 0 { BIND_TRIES } else { 1 };
    loop {
        left -= 1;
        match bind(address) {
            Err(error) if left > 0 && out_of_ports(&error) => {}
            bound => return bound,
        }
    }
}

/// Whether `error` is the one the module's documentation is about.
fn out_of_ports(error: &io::Error) -> bool {
    const WSAENOBUFS: i32 = 10055;
    cfg!(windows) && error.raw_os_error() == Some(WSAENOBUFS)
}

/// A plain socket on `address`.
pub(crate) fn plain(address: SocketAddr) -> io::Result<UdpSocket> {
    bind_with(address, UdpSocket::bind)
}

/// A socket for a server to listen on.
pub(crate) fn server(address: SocketAddr) -> io::Result<UdpSocket> {
    let socket = plain(address)?;
    enlarge(&socket2::SockRef::from(&socket), SERVER_BUFFER);
    Ok(socket)
}

/// A socket to connect from. An IPv6 one reaches IPv4 servers too, where the
/// system allows that.
pub(crate) fn client(address: SocketAddr) -> io::Result<UdpSocket> {
    let socket = Socket::new(
        Domain::for_address(address),
        Type::DGRAM,
        Some(Protocol::UDP),
    )?;
    if address.is_ipv6() {
        // Some systems have no such sockets; IPv6 works without.
        let _ = socket.set_only_v6(false);
    }
    bind_with(address, |address| socket.bind(&address.into()))?;
    enlarge(&socket, CLIENT_BUFFER);
    Ok(socket.into())
}

/// Asks for buffers of `size` bytes. A system that allows less gives what it
/// allows (Linux: `net.core.rmem_max` and `wmem_max`) or refuses and keeps
/// what the socket had; either way the socket works.
fn enlarge(socket: &Socket, size: usize) {
    for size in [size, size / 4] {
        if socket.set_recv_buffer_size(size).is_ok() {
            break;
        }
    }
    for size in [size, size / 4] {
        if socket.set_send_buffer_size(size).is_ok() {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_buffers_are_larger_than_the_default() {
        let any = SocketAddr::from(([127, 0, 0, 1], 0));
        let plain = UdpSocket::bind(any).expect("a socket");
        let plain = socket2::SockRef::from(&plain)
            .recv_buffer_size()
            .expect("its buffer");
        for socket in [server(any), client(any)] {
            let socket = socket.expect("a socket");
            let size = socket2::SockRef::from(&socket)
                .recv_buffer_size()
                .expect("its buffer");
            // Where the system caps it at the default there is no more.
            assert!(size >= plain, "{size} bytes instead of {plain}");
            if cfg!(windows) {
                assert!(size >= CLIENT_BUFFER, "{size} bytes");
            }
        }
    }

    #[test]
    #[cfg(windows)]
    fn a_bind_that_met_the_end_of_the_port_range_is_repeated() {
        let failing = |port: u16, failures: usize, code: i32| {
            let mut calls = 0;
            let bound = bind_with(SocketAddr::from(([127, 0, 0, 1], port)), |_| {
                calls += 1;
                if calls <= failures {
                    Err(io::Error::from_raw_os_error(code))
                } else {
                    Ok(())
                }
            });
            (bound.is_ok(), calls)
        };
        assert_eq!(failing(0, 1, 10055), (true, 2));
        // A system that is out of memory says so in the end.
        assert_eq!(failing(0, usize::MAX, 10055), (false, BIND_TRIES));
        // Another error, and a port that was asked for, are not repeated.
        assert_eq!(failing(0, 1, 10013), (false, 1));
        assert_eq!(failing(7800, 1, 10055), (false, 1));
    }

    /// Goes over the end of the port range of the system: with one bind for
    /// each socket this fails in most runs.
    #[test]
    #[ignore = "takes every port of the system in turn, for some seconds"]
    fn a_socket_is_there_all_around_the_port_range() {
        for _ in 0..40_000 {
            drop(client(SocketAddr::from(([127, 0, 0, 1], 0))).expect("a socket"));
        }
    }

    #[test]
    fn a_client_socket_of_either_family_sends_to_its_own() {
        for address in ["127.0.0.1:0", "[::1]:0"] {
            let address: SocketAddr = address.parse().expect("an address");
            // A system without IPv6 has no such socket.
            let Ok(target) = UdpSocket::bind(address) else {
                continue;
            };
            let socket = client(address).expect("a socket");
            let target_address = target.local_addr().expect("bound");
            socket.send_to(b"hello", target_address).expect("sent");
            let mut buffer = [0; 8];
            let (len, from) = target.recv_from(&mut buffer).expect("received");
            assert_eq!(&buffer[..len], b"hello");
            assert_eq!(from, socket.local_addr().expect("bound"));
        }
    }
}
