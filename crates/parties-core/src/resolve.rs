//! From the address of a party to the sockets that are tried: a name is
//! resolved to a short, ordered list, and the connect and the server query
//! try its addresses one after the other with a stagger, the way RFC 8305
//! ("Happy Eyeballs") tries the addresses of a name.
//!
//! A name may resolve to addresses of both families, and the first the
//! system gives need not be one the server listens on or the route carries
//! (`localhost` is `::1` first on Windows; an AAAA record in front of an A
//! record for a server reachable over IPv4 only is common). So every
//! address of the list is tried, not only the first:
//!
//! - **The list** keeps the order the system gave, with the families
//!   interleaved: the first address stays first, the first address of the
//!   other family is second, and so on (RFC 8305 section 4, with a "first
//!   address family count" of one). Duplicates go, an IPv4 address written
//!   as IPv6 (`::ffff:a.b.c.d`) is the IPv4 address, and an address that
//!   names no single host (the unspecified address, a multicast or a
//!   broadcast address) is never on it. At most
//!   [`MAX_ADDRESSES_PER_NAME`] addresses are. An address the user typed
//!   is a list of one and is not looked up.
//! - **The attempts** ([`staggered`]) start in the order of the list: the
//!   first at once, each next one when the one before it failed or
//!   [`ADDRESS_STAGGER`](crate::limits::ADDRESS_STAGGER) after it started, whichever comes first. The first
//!   attempt that succeeds wins and the others are dropped, which ends
//!   them. Each attempt keeps its own deadline, so a list of addresses that
//!   all stay silent fails in the time of one silent address plus the
//!   staggers.

use core::future::Future;
use core::net::SocketAddr;
use core::pin::Pin;
use core::task::{Context, Poll};
use core::time::Duration;
use std::net::ToSocketAddrs;
use std::sync::Arc;

use parties_identity::Host;
use parties_store::PartyAddress;
use tokio::runtime::Handle;
use tokio::time::Instant;

use crate::limits::MAX_ADDRESSES_PER_NAME;

/// How many addresses of what a resolver returns are looked at, before
/// the bad ones are dropped and the list is cut to
/// [`MAX_ADDRESSES_PER_NAME`]: a resolver that returns thousands costs no
/// more than this.
const MAX_SCANNED_ADDRESSES: usize = 64;

/// The function behind a [`Resolver`].
type Lookup = dyn Fn(&str, u16) -> Vec<SocketAddr> + Send + Sync;

/// How the engine turns the name of a host into addresses
/// ([`EngineConfig::resolver`](crate::EngineConfig::resolver)): the
/// operating system's resolver, or one a test gives.
///
/// The function gets the name and the port and returns the addresses in
/// the order it prefers them. It is called on the blocking pool, never on a
/// thread that runs tasks, and may take its time: the caller stops waiting
/// after its own deadline. What it returns is never trusted: an address
/// that names no single host is dropped, duplicates go, the families are
/// interleaved from the first address on, and at most
/// [`MAX_ADDRESSES_PER_NAME`] addresses are tried. An address of a party
/// that is already an IP address is never handed to it.
#[derive(Clone)]
pub struct Resolver(Arc<Lookup>);

impl Resolver {
    /// The resolver of the operating system (`getaddrinfo` and its kin).
    #[must_use]
    pub fn system() -> Self {
        Self::new(system_lookup)
    }

    /// A resolver of the caller's: tests give one that answers a name with
    /// the addresses the test chose.
    #[must_use]
    pub fn new(lookup: impl Fn(&str, u16) -> Vec<SocketAddr> + Send + Sync + 'static) -> Self {
        Self(Arc::new(lookup))
    }

    fn lookup(&self, name: &str, port: u16) -> Vec<SocketAddr> {
        (self.0)(name, port)
    }
}

impl Default for Resolver {
    fn default() -> Self {
        Self::system()
    }
}

impl core::fmt::Debug for Resolver {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Resolver").finish_non_exhaustive()
    }
}

/// Asks the system for the addresses of a name. It blocks for as long as
/// the system takes.
fn system_lookup(name: &str, port: u16) -> Vec<SocketAddr> {
    (name, port)
        .to_socket_addrs()
        .map(|found| found.take(MAX_SCANNED_ADDRESSES).collect())
        .unwrap_or_default()
}

/// Makes the list that is tried of what a resolver returned: addresses
/// that name one host, each once, the families interleaved from the first
/// one on, at most [`MAX_ADDRESSES_PER_NAME`].
pub(crate) fn ordered(found: impl IntoIterator<Item = SocketAddr>) -> Vec<SocketAddr> {
    // The family of the first good address, and the other one, each in the
    // order the system gave.
    let mut first: Vec<SocketAddr> = Vec::new();
    let mut other: Vec<SocketAddr> = Vec::new();
    let mut first_is_v6: Option<bool> = None;
    for mut address in found.into_iter().take(MAX_SCANNED_ADDRESSES) {
        address.set_ip(address.ip().to_canonical());
        // A name may resolve to anything. Whatever is tried goes to one
        // host: never to the unspecified address, a multicast or a
        // broadcast address, where one datagram could make many machines
        // answer. Port 0 is nobody's.
        if address.port() == 0 || Host::from_ip(address.ip()).is_err() {
            continue;
        }
        if first.contains(&address) || other.contains(&address) {
            continue;
        }
        let family = *first_is_v6.get_or_insert(address.is_ipv6());
        let list = if address.is_ipv6() == family {
            &mut first
        } else {
            &mut other
        };
        if list.len() < MAX_ADDRESSES_PER_NAME {
            list.push(address);
        }
    }
    let mut list = Vec::with_capacity(MAX_ADDRESSES_PER_NAME);
    let (mut first, mut other) = (first.into_iter(), other.into_iter());
    while list.len() < MAX_ADDRESSES_PER_NAME {
        let (a, b) = (first.next(), other.next());
        if a.is_none() && b.is_none() {
            break;
        }
        list.extend(a);
        list.extend(b);
    }
    list.truncate(MAX_ADDRESSES_PER_NAME);
    list
}

/// The addresses to try for `address`, in order: the one address of a
/// literal, without asking anybody; for a name, what `resolver` returns,
/// [`ordered`]. Empty when the name does not resolve within `timeout`, or
/// to nothing that names one host.
///
/// The name is looked up on the blocking pool of `runtime`. The system
/// cannot be told to stop resolving a name, so `hold` is kept until the
/// system has answered, also after the caller gave up on it: a query's
/// place among those under way, which bounds how many names are being
/// resolved.
pub(crate) async fn addresses<H: Send + 'static>(
    runtime: &Handle,
    resolver: &Resolver,
    address: &PartyAddress,
    timeout: Duration,
    hold: H,
) -> Vec<SocketAddr> {
    let port = address.port();
    if let Some(ip) = address.host().ip() {
        return ordered([SocketAddr::new(ip, port)]);
    }
    let Some(name) = address.host().name().map(str::to_owned) else {
        return Vec::new();
    };
    let resolver = resolver.clone();
    let looking = runtime.spawn_blocking(move || {
        let _hold = hold;
        resolver.lookup(&name, port)
    });
    match tokio::time::timeout(timeout, looking).await {
        Ok(Ok(found)) => ordered(found),
        // Too slow, or the lookup panicked: nothing.
        Ok(Err(_)) | Err(_) => Vec::new(),
    }
}

/// Runs `attempt` for the addresses of `servers` with a stagger: the first
/// at once, the next when the one before failed or `stagger` after the last
/// start, whichever comes first. The first success is returned, and the
/// attempts still under way are dropped, which ends them. When every
/// attempt failed, their errors come back in the order of `servers`.
///
/// Attempts are polled here, in this task, not spawned: dropping the
/// future ends every attempt at once.
pub(crate) async fn staggered<T, E, Fut>(
    servers: &[SocketAddr],
    stagger: Duration,
    mut attempt: impl FnMut(SocketAddr) -> Fut,
) -> Result<T, Vec<E>>
where
    Fut: Future<Output = Result<T, E>>,
{
    let mut running: Vec<(usize, Pin<Box<Fut>>)> = Vec::with_capacity(servers.len());
    let mut failed: Vec<(usize, E)> = Vec::with_capacity(servers.len());
    let mut next = 0;
    let mut next_start = Instant::now();
    loop {
        let now = Instant::now();
        if let Some(&server) = servers.get(next)
            && (running.is_empty() || now >= next_start)
        {
            running.push((next, Box::pin(attempt(server))));
            next += 1;
            next_start = now + stagger;
            continue;
        }
        if running.is_empty() {
            break;
        }
        let more = next < servers.len();
        tokio::select! {
            biased;
            (index, result) = core::future::poll_fn(|cx| first_ready(&mut running, cx)) => {
                match result {
                    Ok(won) => return Ok(won),
                    Err(error) => {
                        failed.push((index, error));
                        // A failure starts the next address at once.
                        next_start = Instant::now();
                    }
                }
            }
            () = tokio::time::sleep_until(next_start), if more => {}
        }
    }
    failed.sort_by_key(|(index, _)| *index);
    Err(failed.into_iter().map(|(_, error)| error).collect())
}

/// Polls the attempts under way, earlier addresses first, and takes the
/// first that has ended out of the list.
fn first_ready<Fut: Future>(
    running: &mut Vec<(usize, Pin<Box<Fut>>)>,
    cx: &mut Context<'_>,
) -> Poll<(usize, Fut::Output)> {
    for slot in 0..running.len() {
        let Some((index, attempt)) = running.get_mut(slot) else {
            break;
        };
        if let Poll::Ready(output) = attempt.as_mut().poll(cx) {
            let index = *index;
            running.remove(slot);
            return Poll::Ready((index, output));
        }
    }
    Poll::Pending
}

#[cfg(test)]
mod tests {
    use core::net::{IpAddr, Ipv4Addr, Ipv6Addr};
    use std::sync::Mutex;

    use super::*;
    use crate::limits::ADDRESS_STAGGER;

    fn v4(last: u8, port: u16) -> SocketAddr {
        SocketAddr::from(([192, 0, 2, last], port))
    }

    fn v6(last: u16, port: u16) -> SocketAddr {
        SocketAddr::from(([0x2001, 0xdb8, 0, 0, 0, 0, 0, last], port))
    }

    #[test]
    fn the_families_are_interleaved_from_the_first_address_on() {
        // The system's order: two of IPv6 first, then two of IPv4.
        assert_eq!(
            ordered([v6(1, 7800), v6(2, 7800), v4(1, 7800), v4(2, 7800)]),
            [v6(1, 7800), v4(1, 7800), v6(2, 7800), v4(2, 7800)]
        );
        // IPv4 first: IPv4 stays first.
        assert_eq!(
            ordered([v4(1, 7800), v6(1, 7800), v6(2, 7800)]),
            [v4(1, 7800), v6(1, 7800), v6(2, 7800)]
        );
        // One family only: the order of the system.
        assert_eq!(
            ordered([v4(3, 7800), v4(1, 7800), v4(2, 7800)]),
            [v4(3, 7800), v4(1, 7800), v4(2, 7800)]
        );
        // `localhost` on Windows.
        let loopback6 = SocketAddr::from((Ipv6Addr::LOCALHOST, 7800));
        let loopback4 = SocketAddr::from((Ipv4Addr::LOCALHOST, 7800));
        assert_eq!(ordered([loopback6, loopback4]), [loopback6, loopback4]);
        assert!(ordered([]).is_empty());
    }

    #[test]
    fn duplicates_go_and_a_mapped_address_is_its_ipv4_address() {
        let mapped = SocketAddr::new(
            IpAddr::V6(Ipv4Addr::new(192, 0, 2, 1).to_ipv6_mapped()),
            7800,
        );
        assert_eq!(
            ordered([v4(1, 7800), mapped, v4(1, 7800), v6(1, 7800), v6(1, 7800)]),
            [v4(1, 7800), v6(1, 7800)]
        );
        assert_eq!(ordered([mapped]), [v4(1, 7800)]);
    }

    #[test]
    fn an_address_that_names_no_single_host_is_never_on_the_list() {
        let many = [
            IpAddr::V4(Ipv4Addr::BROADCAST),
            IpAddr::V4(Ipv4Addr::UNSPECIFIED),
            IpAddr::V4(Ipv4Addr::new(224, 0, 0, 1)),
            IpAddr::V6(Ipv6Addr::UNSPECIFIED),
            IpAddr::V6(Ipv6Addr::new(0xff02, 0, 0, 0, 0, 0, 0, 1)),
            // A multicast address written as IPv6.
            IpAddr::V6(Ipv4Addr::new(224, 0, 0, 1).to_ipv6_mapped()),
        ];
        let mut found: Vec<SocketAddr> = many.iter().map(|&ip| SocketAddr::new(ip, 7800)).collect();
        // And a good address on port 0.
        found.push(v4(9, 0));
        assert!(ordered(found.clone()).is_empty(), "{found:?}");
        // The good one among them is kept, and only it.
        found.insert(3, v4(1, 7800));
        assert_eq!(ordered(found), [v4(1, 7800)]);
    }

    #[test]
    fn the_list_is_bounded_whatever_the_resolver_returns() {
        let found: Vec<SocketAddr> = (1..=200_u16)
            .map(|n| {
                if n % 2 == 0 {
                    v6(n, 7800)
                } else {
                    v4(u8::try_from(n % 250).unwrap_or(1), 7800)
                }
            })
            .collect();
        let list = ordered(found);
        assert_eq!(list.len(), MAX_ADDRESSES_PER_NAME);
        assert_eq!(list, [v4(1, 7800), v6(2, 7800), v4(3, 7800), v6(4, 7800)]);
        // One family with many: the first ones of it.
        let list = ordered((1..=50).map(|n| v4(n, 7800)));
        assert_eq!(list, [v4(1, 7800), v4(2, 7800), v4(3, 7800), v4(4, 7800)]);
    }

    #[test]
    fn the_system_resolver_reads_a_literal_without_asking_anybody() {
        // A literal is resolved by the system without asking anybody.
        assert_eq!(
            system_lookup("192.0.2.1", 7800),
            [SocketAddr::from(([192, 0, 2, 1], 7800))]
        );
    }

    /// What one fake attempt does: fail or succeed after a while.
    #[derive(Clone, Copy, Debug)]
    enum Fate {
        Win(u64),
        Fail(u64),
        Hang,
    }

    /// Runs [`staggered`] over fake attempts and says when each started,
    /// in milliseconds from the start.
    async fn race(fates: &[Fate]) -> (Result<usize, Vec<usize>>, Vec<u64>, u64) {
        let servers: Vec<SocketAddr> = (0..fates.len())
            .map(|n| v4(u8::try_from(n + 1).expect("few"), 7800))
            .collect();
        let started = Instant::now();
        let starts = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&starts);
        let result = staggered(&servers, ADDRESS_STAGGER, |server| {
            let index = servers
                .iter()
                .position(|known| *known == server)
                .expect("a server of the list");
            let fate = fates[index];
            let at = u64::try_from(started.elapsed().as_millis()).expect("short");
            seen.lock().expect("the starts").push(at);
            async move {
                match fate {
                    Fate::Win(after) => {
                        tokio::time::sleep(Duration::from_millis(after)).await;
                        Ok(index)
                    }
                    Fate::Fail(after) => {
                        tokio::time::sleep(Duration::from_millis(after)).await;
                        Err(index)
                    }
                    Fate::Hang => core::future::pending().await,
                }
            }
        })
        .await;
        let took = u64::try_from(started.elapsed().as_millis()).expect("short");
        let starts = starts.lock().expect("the starts").clone();
        (result, starts, took)
    }

    #[tokio::test(start_paused = true)]
    async fn an_address_that_is_silent_lets_the_next_one_try_after_the_stagger() {
        // The first address never answers; the second connects in 30 ms.
        let (result, starts, took) = race(&[Fate::Hang, Fate::Win(30)]).await;
        assert_eq!(result, Ok(1));
        assert_eq!(starts, [0, 250]);
        assert_eq!(took, 280);
    }

    #[tokio::test(start_paused = true)]
    async fn an_address_that_fails_lets_the_next_one_try_at_once() {
        // Refused after 10 ms (another key, nothing listening).
        let (result, starts, took) = race(&[Fate::Fail(10), Fate::Win(30)]).await;
        assert_eq!(result, Ok(1));
        assert_eq!(starts, [0, 10]);
        assert_eq!(took, 40);
    }

    #[tokio::test(start_paused = true)]
    async fn the_first_success_wins_and_ends_the_others() {
        // The first address is slow but answers before the second: it
        // wins, and the third is never tried.
        let (result, starts, took) = race(&[Fate::Win(400), Fate::Win(300), Fate::Win(10)]).await;
        assert_eq!(result, Ok(0));
        assert_eq!(starts, [0, 250]);
        assert_eq!(took, 400);
    }

    #[tokio::test(start_paused = true)]
    async fn silent_addresses_fail_in_the_time_of_one_plus_the_staggers() {
        // Each attempt gives up after its own 1 s.
        let (result, starts, took) =
            race(&[Fate::Fail(1000), Fate::Fail(1000), Fate::Fail(1000)]).await;
        assert_eq!(result, Err(vec![0, 1, 2]), "in the order of the list");
        assert_eq!(starts, [0, 250, 500]);
        assert_eq!(took, 1500);
        // One address: its own time.
        let (_, _, took) = race(&[Fate::Fail(1000)]).await;
        assert_eq!(took, 1000);
        // Nothing to try: nothing waits.
        let (result, starts, took) = race(&[]).await;
        assert_eq!(result, Err(Vec::new()));
        assert!(starts.is_empty());
        assert_eq!(took, 0);
    }

    #[tokio::test(start_paused = true)]
    async fn errors_come_back_in_the_order_of_the_list() {
        // The second fails first.
        let (result, starts, _) = race(&[Fate::Fail(600), Fate::Fail(5), Fate::Fail(1)]).await;
        assert_eq!(result, Err(vec![0, 1, 2]));
        assert_eq!(starts, [0, 250, 255]);
    }
}
