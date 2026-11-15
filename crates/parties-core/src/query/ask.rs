//! One query: the name resolved, the datagram sent, the answer taken as
//! far as it can be trusted.

use core::net::SocketAddr;
use std::borrow::Cow;
use std::net::ToSocketAddrs;
use std::sync::Arc;

use parties_identity::{Host, PublicKey};
use parties_proto::query::{QueryFlags, TOKEN_LEN};
use parties_proto::version::PROTOCOL_MAJOR;
use parties_store::PartyAddress;
use parties_transport::{QueryAnswer, ServerQueryError, query_server};
use tokio::runtime::Handle;
use tokio::sync::OwnedSemaphorePermit;

use super::service::QueryService;
use super::{QueryFailure, QueryPolicy, ServerAnswer, ServerDetails};
use crate::limits::QUERY_NAME_CHARS;

/// Asks the system for the address of a name: of several the first, as a
/// connect takes it. It blocks for as long as the system takes.
fn system_lookup(name: &str, port: u16) -> Option<SocketAddr> {
    (name, port)
        .to_socket_addrs()
        .ok()
        .and_then(|mut found| found.next())
}

/// Resolves the address of a server to the one address a query goes to.
/// A name is looked up with `lookup` on the blocking pool, never on the
/// thread that asks. `None` for a name that does not resolve within
/// `policy.resolve_timeout`, and for an address that does not name one
/// host.
///
/// `place` is the query's place among those under way. The system cannot
/// be told to stop resolving a name, so the lookup keeps the place until
/// the system has answered, also after the query gave up on it: the number
/// of names being resolved is bounded with the queries.
async fn resolve(
    runtime: &Handle,
    address: &PartyAddress,
    policy: &QueryPolicy,
    place: &Arc<OwnedSemaphorePermit>,
    lookup: impl FnOnce(&str, u16) -> Option<SocketAddr> + Send + 'static,
) -> Option<SocketAddr> {
    let port = address.port();
    let found = match address.host().ip() {
        Some(ip) => SocketAddr::new(ip, port),
        None => {
            let name = address.host().name()?.to_owned();
            let place = Arc::clone(place);
            let looking = runtime.spawn_blocking(move || {
                let _place = place;
                lookup(&name, port)
            });
            tokio::time::timeout(policy.resolve_timeout, looking)
                .await
                .ok()?
                .ok()??
        }
    };
    // A name may resolve to anything. A query goes to one host: never to
    // the unspecified address, a multicast or a broadcast address, where
    // one datagram could make many machines answer.
    Host::from_ip(found.ip()).ok()?;
    Some(found)
}

/// The name of an answer, when it is a server name by the rules of the
/// protocol; empty otherwise. The name is a server's text: whatever it
/// is, it is only ever shown.
fn clean_name(name: &str) -> String {
    match parties_proto::text::server_name(name) {
        Ok(name) if name.chars().count() <= QUERY_NAME_CHARS => Cow::into_owned(name),
        _ => String::new(),
    }
}

/// What the engine hands out of an answer of the transport.
pub(crate) fn answer_of(answer: QueryAnswer) -> ServerAnswer {
    let QueryAnswer {
        info,
        round_trip,
        verified,
    } = answer;
    // Without the flag the counts and the join requirement are zero and
    // say nothing.
    let details = info
        .flags
        .contains(QueryFlags::FULL)
        .then(|| ServerDetails {
            users: info.users,
            capacity: info.capacity,
            needs_join_credential: info.flags.contains(QueryFlags::REQUIRES_JOIN_CREDENTIAL),
        });
    ServerAnswer {
        name: clean_name(&info.name),
        details,
        round_trip,
        verified,
        compatible: u32::from(info.protocol_major) == PROTOCOL_MAJOR,
    }
}

/// Asks the server at `address` once. With `key`, only an answer that key
/// signed counts.
///
/// `place` is the query's place among the queries under way; it is given
/// back when the query has ended and the system resolves nothing for it
/// any more. Must run on the engine's runtime: the query opens a socket.
pub(crate) async fn ask(
    runtime: &Handle,
    policy: &QueryPolicy,
    address: &PartyAddress,
    key: Option<&PublicKey>,
    place: OwnedSemaphorePermit,
    counters: &QueryService,
) -> Result<ServerAnswer, QueryFailure> {
    let place = Arc::new(place);
    let server = resolve(runtime, address, policy, &place, system_lookup)
        .await
        .ok_or(QueryFailure::NoAnswer)?;
    // The token ties the answer to this query: nobody who does not see the
    // request can guess it. Without randomness nothing is asked.
    let mut token = [0_u8; TOKEN_LEN];
    getrandom::fill(&mut token).map_err(|_| QueryFailure::NoAnswer)?;
    counters.count_sent();
    // The transport pads the request to the protocol's 512 bytes, reads at
    // most `QUERY_REPLY_BYTES` of a datagram, takes answers only from the
    // address asked (the socket is connected to it) and only with the
    // token, and closes the socket when it returns.
    match query_server(server, token, key, policy.timeout).await {
        Ok(answer) => Ok(answer_of(answer)),
        Err(ServerQueryError::BadSignature) => Err(QueryFailure::WrongKey),
        Err(
            ServerQueryError::Timeout | ServerQueryError::Unreachable | ServerQueryError::Io(_),
        ) => Err(QueryFailure::NoAnswer),
    }
}

#[cfg(test)]
mod tests {
    use core::net::{IpAddr, Ipv4Addr, Ipv6Addr};
    use core::time::Duration;
    use std::sync::atomic::{AtomicBool, Ordering};

    use parties_proto::query::QueryInfo;
    use tokio::sync::Semaphore;

    use super::*;

    fn named(name: &str) -> PartyAddress {
        PartyAddress::new(Host::parse(name).expect("a host"), 7800).expect("a port")
    }

    fn quick() -> QueryPolicy {
        QueryPolicy {
            resolve_timeout: Duration::from_millis(100),
            ..QueryPolicy::DEFAULT
        }
    }

    /// One place among the queries under way, and the semaphore it is of.
    fn a_place() -> (Arc<Semaphore>, Arc<OwnedSemaphorePermit>) {
        let places = Arc::new(Semaphore::new(1));
        let place = Arc::clone(&places)
            .try_acquire_owned()
            .expect("the place is free");
        (places, Arc::new(place))
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_address_is_not_looked_up_and_a_name_is_on_the_blocking_pool() {
        let runtime = Handle::current();
        let (_places, place) = a_place();
        let asked = Arc::new(AtomicBool::new(false));
        let literal =
            PartyAddress::new(Host::parse("192.0.2.7").expect("a host"), 7801).expect("a port");
        let seen = Arc::clone(&asked);
        let found = resolve(&runtime, &literal, &quick(), &place, move |_, _| {
            seen.store(true, Ordering::Release);
            None
        })
        .await;
        assert_eq!(found, Some(SocketAddr::from(([192, 0, 2, 7], 7801))));
        assert!(!asked.load(Ordering::Acquire), "an address needs no lookup");

        // A name: the lookup gets the name and the port, on another thread
        // than the one that asks.
        let asking = std::thread::current().id();
        let found = resolve(
            &runtime,
            &named("party.example.org"),
            &quick(),
            &place,
            move |name, port| {
                assert_ne!(std::thread::current().id(), asking);
                assert_eq!((name, port), ("party.example.org", 7800));
                Some(SocketAddr::from(([192, 0, 2, 9], port)))
            },
        )
        .await;
        assert_eq!(found, Some(SocketAddr::from(([192, 0, 2, 9], 7800))));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_name_that_does_not_resolve_is_no_address_and_no_error() {
        let runtime = Handle::current();
        let (_places, place) = a_place();
        let found = resolve(
            &runtime,
            &named("nobody.example.org"),
            &quick(),
            &place,
            |_, _| None,
        )
        .await;
        assert_eq!(found, None);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_slow_lookup_is_given_up_in_time_and_keeps_its_place_until_it_ends() {
        let runtime = Handle::current();
        let (places, place) = a_place();
        let started = tokio::time::Instant::now();
        let found = resolve(
            &runtime,
            &named("slow.example.org"),
            &quick(),
            &place,
            |_, port| {
                std::thread::sleep(Duration::from_millis(600));
                Some(SocketAddr::from(([192, 0, 2, 9], port)))
            },
        )
        .await;
        assert_eq!(found, None, "the answer came after the query gave up");
        let waited = started.elapsed();
        assert!(
            waited >= Duration::from_millis(100) && waited < Duration::from_millis(500),
            "given up after {waited:?}"
        );
        // The query is over, and the system still resolves: the place is
        // not free for another query yet.
        drop(place);
        assert_eq!(places.available_permits(), 0);
        let freed = tokio::time::timeout(Duration::from_secs(5), places.acquire())
            .await
            .expect("the lookup ends");
        assert!(freed.is_ok());
        assert!(started.elapsed() >= Duration::from_millis(550));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_name_that_resolves_to_no_single_host_is_not_asked() {
        let runtime = Handle::current();
        let (_places, place) = a_place();
        for many in [
            IpAddr::V4(Ipv4Addr::BROADCAST),
            IpAddr::V4(Ipv4Addr::UNSPECIFIED),
            IpAddr::V4(Ipv4Addr::new(224, 0, 0, 1)),
            IpAddr::V6(Ipv6Addr::UNSPECIFIED),
            IpAddr::V6(Ipv6Addr::new(0xff02, 0, 0, 0, 0, 0, 0, 1)),
        ] {
            let found = resolve(
                &runtime,
                &named("many.example.org"),
                &quick(),
                &place,
                move |_, port| Some(SocketAddr::new(many, port)),
            )
            .await;
            assert_eq!(found, None, "{many}");
        }
    }

    fn info(name: &str, flags: QueryFlags) -> QueryInfo {
        QueryInfo {
            flags,
            protocol_major: 2,
            protocol_minor_min: 0,
            protocol_minor_max: 0,
            users: 12,
            capacity: 100,
            name: name.to_owned(),
        }
    }

    fn answered(info: QueryInfo) -> ServerAnswer {
        answer_of(QueryAnswer {
            info,
            round_trip: Duration::from_millis(30),
            verified: true,
        })
    }

    #[test]
    fn the_counts_are_handed_out_only_when_the_server_says_they_mean_something() {
        let full = answered(info(
            "Friday Night",
            QueryFlags::FULL | QueryFlags::REQUIRES_JOIN_CREDENTIAL,
        ));
        assert_eq!(full.name, "Friday Night");
        assert_eq!(
            full.details,
            Some(ServerDetails {
                users: 12,
                capacity: 100,
                needs_join_credential: true,
            })
        );
        assert!(full.verified && full.compatible);

        // Without `FULL` the numbers say nothing, whatever they are, and
        // neither does the other flag.
        let basic = answered(info("Friday Night", QueryFlags::REQUIRES_JOIN_CREDENTIAL));
        assert_eq!(basic.details, None);

        // Another major version cannot be connected to.
        let mut other = info("Friday Night", QueryFlags::FULL);
        other.protocol_major = 3;
        assert!(!answered(other).compatible);
    }

    #[test]
    fn a_name_that_is_not_a_server_name_is_not_handed_out() {
        // Trimmed and normalised, as a server's name is.
        assert_eq!(clean_name("  Friday Night  "), "Friday Night");
        // Text that would be drawn as something else than it is: a
        // right-to-left override, a zero-width space, a line break, a
        // control character.
        for hostile in [
            "Friday\u{202e}thgiN",
            "Fri\u{200b}day",
            "Friday\nNight",
            "Friday\u{7}",
            "",
            "   ",
        ] {
            assert_eq!(clean_name(hostile), "", "{hostile:?}");
        }
        // Longer than a server's name may be: 64 characters.
        assert_eq!(
            clean_name(&"n".repeat(QUERY_NAME_CHARS)).chars().count(),
            64
        );
        assert_eq!(clean_name(&"n".repeat(QUERY_NAME_CHARS + 1)), "");
        // Markup is text like any other: it is handed out as it is, and
        // whoever shows it shows it as text.
        assert_eq!(clean_name("<b>Friday</b>"), "<b>Friday</b>");
        // The answer of such a server is an answer all the same.
        let hostile = answered(info("Friday\u{202e}thgiN", QueryFlags::FULL));
        assert_eq!(hostile.name, "");
        assert!(hostile.details.is_some());
    }
}
