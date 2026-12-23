//! Ports for servers that tests start.
//!
//! A port the system chooses and gets back may be anybody's a moment later:
//! of another test, or of any connection on the machine. A server that
//! starts on it then fails, and what asks "is it healthy" may be answered by
//! the server of somebody else. So the ports here are not from the range the
//! system hands out, and this process has them to itself among the test
//! processes: it holds the lock of a block of them until it ends.

use std::fs::File;
use std::sync::Mutex;

/// Below the ports Linux (32768) and Windows (49152) hand out.
const FIRST: u16 = 20_000;
/// How many ports a test process gets.
const BLOCK: u16 = 100;
const BLOCKS: u16 = 120;

struct Claim {
    /// Locked for as long as the process lives.
    _lock: File,
    next: u16,
    end: u16,
}

static CLAIM: Mutex<Option<Claim>> = Mutex::new(None);

/// The first block no other test process has.
fn claim() -> Claim {
    let dir = std::env::temp_dir().join("parties-test-ports");
    std::fs::create_dir_all(&dir).expect("a directory for the locks");
    for block in 0..BLOCKS {
        let file = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(dir.join(block.to_string()));
        if let Ok(file) = file
            && file.try_lock().is_ok()
        {
            let next = FIRST + block * BLOCK;
            return Claim {
                _lock: file,
                next,
                end: next + BLOCK,
            };
        }
    }
    panic!("all blocks of ports are taken");
}

/// The next port of this process that `usable` accepts: another program, or
/// Windows itself, may have some of them.
fn next(usable: impl Fn(u16) -> bool) -> u16 {
    let mut guard = CLAIM.lock().expect("not poisoned");
    let claim = guard.get_or_insert_with(claim);
    loop {
        let port = claim.next;
        assert!(port < claim.end, "this process has used all its ports");
        claim.next += 1;
        if usable(port) {
            return port;
        }
    }
}

/// A UDP port on loopback that nothing listens on.
pub fn free_udp_port() -> u16 {
    next(|port| std::net::UdpSocket::bind(("127.0.0.1", port)).is_ok())
}

/// A TCP port on loopback that nothing listens on.
// Not every test of a server also needs its metrics.
#[allow(dead_code)]
pub fn free_tcp_port() -> u16 {
    next(|port| std::net::TcpListener::bind(("127.0.0.1", port)).is_ok())
}
