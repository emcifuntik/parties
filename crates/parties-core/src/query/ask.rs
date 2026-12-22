//! One query: the name resolved, a datagram sent to each of its addresses
//! in turn, the answer taken as far as it can be trusted.

use core::net::SocketAddr;
use std::borrow::Cow;
use std::sync::Arc;

use parties_proto::query::{QueryFlags, TOKEN_LEN};
use parties_proto::version::PROTOCOL_MAJOR;
use parties_store::PartyAddress;
use parties_transport::{QueryAnswer, QueryKey, ServerQueryError, query_server};
use tokio::runtime::Handle;
use tokio::sync::OwnedSemaphorePermit;
use tokio::time::Instant;

use super::service::QueryService;
use super::{QueryFailure, QueryPolicy, ServerAnswer, ServerDetails};
use crate::limits::QUERY_NAME_CHARS;
use crate::resolve::{self, Resolver};

/// Resolves the address of a server to the addresses a query goes to, in
/// order ([`resolve::addresses`]). A name is looked up with `resolver` on
/// the blocking pool, never on the thread that asks. Empty for a name that
/// does not resolve within `policy.resolve_timeout`, and for an address
/// that names no single host.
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
    resolver: &Resolver,
) -> Vec<SocketAddr> {
    resolve::addresses(
        runtime,
        resolver,
        address,
        policy.resolve_timeout,
        Arc::clone(place),
    )
    .await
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

/// Why one address of a query gave no answer that counts.
#[derive(Debug)]
enum Unanswered {
    /// It was not asked: its turn came after the deadline, or there was
    /// no randomness for a token.
    NotAsked,
    /// The transport's reason.
    Query(ServerQueryError),
}

/// Asks the server at `address` once. With a `key` (a pin, or the hash of a
/// join code), only an answer signed by that key counts.
///
/// The addresses of a name are asked in turn with a stagger, as a connect
/// tries them ([`resolve::staggered`]): the first at once, each next one
/// when the one before had no answer that counts or
/// [`QueryPolicy::stagger`]
/// ([`ADDRESS_STAGGER`](crate::limits::ADDRESS_STAGGER) by default) after
/// it was asked, all within the one deadline of the query
/// ([`QueryPolicy::timeout`]). Each address gets one datagram with a token
/// of its own, so a query sends at most
/// [`MAX_ADDRESSES_PER_NAME`](crate::limits::MAX_ADDRESSES_PER_NAME)
/// datagrams, and an address whose turn comes after the deadline is not
/// asked. The first answer that counts wins: with `key`, one that key
/// signed, from whichever address; without, the first with its token from
/// the address it was asked at. The sockets of the others close then.
///
/// `place` is the query's place among the queries under way, one for all
/// of its addresses; it is given back when the query has ended and the
/// system resolves nothing for it any more. Must run on the engine's
/// runtime: the query opens sockets.
pub(crate) async fn ask(
    runtime: &Handle,
    policy: &QueryPolicy,
    resolver: &Resolver,
    address: &PartyAddress,
    key: QueryKey<'_>,
    place: OwnedSemaphorePermit,
    counters: &QueryService,
) -> Result<ServerAnswer, QueryFailure> {
    let place = Arc::new(place);
    let servers = resolve(runtime, address, policy, &place, resolver).await;
    let deadline = Instant::now() + policy.timeout;
    let asked = resolve::staggered(&servers, policy.stagger, |server| async move {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(Unanswered::NotAsked);
        }
        // The token ties the answer to this datagram: nobody who does not
        // see the request can guess it. Without randomness nothing is
        // asked.
        let mut token = [0_u8; TOKEN_LEN];
        getrandom::fill(&mut token).map_err(|_| Unanswered::NotAsked)?;
        counters.count_sent();
        // The transport pads the request to the protocol's 512 bytes,
        // passes over datagrams above `QUERY_REPLY_BYTES`, takes answers
        // only from the address asked (the socket is connected to it) and
        // only with the token, and closes the socket when it returns or is
        // dropped.
        query_server(server, token, key, left)
            .await
            .map_err(Unanswered::Query)
    })
    .await;
    match asked {
        Ok(answer) => Ok(answer_of(answer)),
        // Answers came that the key did not sign, and none it did.
        Err(failures)
            if failures.iter().any(|failure| {
                matches!(failure, Unanswered::Query(ServerQueryError::BadSignature))
            }) =>
        {
            Err(QueryFailure::WrongKey)
        }
        // Nothing answered, the name did not resolve, or nothing that
        // answered had the token.
        Err(_) => Err(QueryFailure::NoAnswer),
    }
}

#[cfg(test)]
mod tests {
    use core::net::{IpAddr, Ipv4Addr, Ipv6Addr};
    use core::time::Duration;
    use std::sync::atomic::{AtomicBool, Ordering};

    use parties_identity::Host;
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
        let found = resolve(
            &runtime,
            &literal,
            &quick(),
            &place,
            &Resolver::new(move |_, _| {
                seen.store(true, Ordering::Release);
                Vec::new()
            }),
        )
        .await;
        assert_eq!(found, [SocketAddr::from(([192, 0, 2, 7], 7801))]);
        assert!(!asked.load(Ordering::Acquire), "an address needs no lookup");

        // A name: the lookup gets the name and the port, on another thread
        // than the one that asks, and every address it gives is asked.
        let asking = std::thread::current().id();
        let found = resolve(
            &runtime,
            &named("party.example.org"),
            &quick(),
            &place,
            &Resolver::new(move |name, port| {
                assert_ne!(std::thread::current().id(), asking);
                assert_eq!((name, port), ("party.example.org", 7800));
                vec![
                    SocketAddr::from(([0x2001, 0xdb8, 0, 0, 0, 0, 0, 9], port)),
                    SocketAddr::from(([192, 0, 2, 9], port)),
                ]
            }),
        )
        .await;
        assert_eq!(
            found,
            [
                SocketAddr::from(([0x2001, 0xdb8, 0, 0, 0, 0, 0, 9], 7800)),
                SocketAddr::from(([192, 0, 2, 9], 7800))
            ]
        );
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
            &Resolver::new(|_, _| Vec::new()),
        )
        .await;
        assert!(found.is_empty());
    }

    // Not on a paused clock: the lookup runs on the blocking pool, and
    // a paused clock does not move while a blocking task runs.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_slow_lookup_is_given_up_in_time_and_keeps_its_place_until_it_ends() {
        let runtime = Handle::current();
        let (places, place) = a_place();
        // The lookup of the system answers when the test lets it, not
        // after a time a busy machine may stretch: it is still under way
        // for as long as the test says.
        let (answer, gate) = std::sync::mpsc::channel::<()>();
        let gate = std::sync::Mutex::new(gate);
        let started = tokio::time::Instant::now();
        let found = resolve(
            &runtime,
            &named("slow.example.org"),
            &quick(),
            &place,
            &Resolver::new(move |_, port| {
                let _ = gate
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .recv();
                vec![SocketAddr::from(([192, 0, 2, 9], port))]
            }),
        )
        .await;
        // Given up while the lookup could not have answered yet (it waits
        // for the test), and not before its time: a timer never fires
        // early. The bound above is a generous one for a busy machine.
        assert!(found.is_empty(), "the answer came after the query gave up");
        let waited = started.elapsed();
        assert!(
            waited >= Duration::from_millis(100) && waited < Duration::from_secs(10),
            "given up after {waited:?}"
        );
        // The query is over, and the system still resolves: the place is
        // not free for another query yet.
        drop(place);
        assert_eq!(places.available_permits(), 0);
        // The lookup ends: then the place is free.
        answer.send(()).expect("the lookup waits");
        let freed = tokio::time::timeout(Duration::from_secs(20), places.acquire())
            .await
            .expect("the lookup ends");
        assert!(freed.is_ok());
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
                &Resolver::new(move |_, port| vec![SocketAddr::new(many, port)]),
            )
            .await;
            assert!(found.is_empty(), "{many}");
        }
    }

    fn info(name: &str, flags: QueryFlags) -> QueryInfo {
        QueryInfo {
            server_key: [7; 32],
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
