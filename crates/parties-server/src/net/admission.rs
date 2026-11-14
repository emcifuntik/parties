//! Admission before any per-connection state exists
//! (`docs/rust-rewrite/06-server-design.md` section 3,
//! `docs/rust-rewrite/04-connection-security.md` section 6.1).
//!
//! [`AddressTable`] is a pure value: time is an argument, in microseconds
//! of a monotonic clock. It counts, per source address (per /64 for IPv6),
//! the connections that have not authenticated and all connections, the
//! failed authentications with their exponential delay, and the wrong join
//! credentials with their lockout. The accept loop asks it about every
//! attempt; the connection tasks tell it how each one ended.
//!
//! | Question | Answer |
//! |---|---|
//! | Address banned by the world | [`Attempt::Ignore`]: no reply at all |
//! | Inside the delay after a failed authentication | [`Attempt::Refuse`] |
//! | Global or per-address cap reached | [`Attempt::Refuse`] |
//! | Not validated, and under load or always-retry | [`Attempt::Retry`] |
//! | Otherwise | [`Attempt::Accept`], counted until [`AddressTable::handshake_ended`] |
//!
//! Join credentials are a separate count. A wrong one (a login of a new
//! identity that carried a credential and was told `JOIN_REQUIRED`) is
//! counted per address and for everyone; over either limit within the
//! window, join credentials are locked out: the world is asked without the
//! credential, so a member still gets in and a newcomer does not, whatever
//! they present. Each lockout is reported once, for the audit log.

use core::net::IpAddr;
use std::collections::HashMap;

use super::limits::NetLimits;

/// What to do with a connection attempt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Attempt {
    /// Accept it: the deadline to authenticate starts.
    Accept,
    /// Ask the client to prove its address first (QUIC Retry).
    Retry,
    /// Refuse it: the client learns at once.
    Refuse(RefuseReason),
    /// Drop it without an answer: the address is banned.
    Ignore,
}

/// Why an attempt was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RefuseReason {
    /// The address failed to authenticate recently.
    Backoff,
    /// Too many connections are authenticating across the server.
    GlobalUnauthenticated,
    /// Too many connections from this address are authenticating.
    AddressUnauthenticated,
    /// Too many connections from this address.
    AddressConnections,
    /// The table is full of addresses with live connections.
    TableFull,
}

/// A lockout of join credentials that has just begun: for the audit log.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Lockout {
    /// What is locked out: an address range as text, or `all`.
    pub source: String,
    /// The wrong credentials that were counted.
    pub failures: u32,
    /// When the lockout ends, in microseconds of the table's clock.
    pub until_us: i64,
}

/// The key of an address: IPv4 as it is, IPv6 by its /64, an IPv4 address
/// mapped into IPv6 as IPv4.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AddressKey {
    /// An IPv4 address.
    V4([u8; 4]),
    /// The first 64 bits of an IPv6 address.
    V6([u8; 8]),
}

impl AddressKey {
    /// The key of an address.
    #[must_use]
    pub fn of(address: IpAddr) -> Self {
        match address {
            IpAddr::V4(v4) => Self::V4(v4.octets()),
            IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
                Some(v4) => Self::V4(v4.octets()),
                None => {
                    let octets = v6.octets();
                    let mut prefix = [0; 8];
                    prefix.copy_from_slice(&octets[..8]);
                    Self::V6(prefix)
                }
            },
        }
    }

    /// The address range as text, for the audit log.
    #[must_use]
    pub fn describe(&self) -> String {
        match self {
            Self::V4(octets) => IpAddr::from(*octets).to_string(),
            Self::V6(prefix) => {
                let mut octets = [0; 16];
                octets[..8].copy_from_slice(prefix);
                format!("{}/64", IpAddr::from(octets))
            }
        }
    }
}

/// A count of events within a window that starts at the first of them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Window {
    started_us: i64,
    count: u32,
}

impl Window {
    /// Counts one event at `now_us` and returns the count in the window.
    fn hit(&mut self, now_us: i64, window_us: i64) -> u32 {
        if self.count == 0 || now_us.saturating_sub(self.started_us) >= window_us {
            self.started_us = now_us;
            self.count = 0;
        }
        self.count = self.count.saturating_add(1);
        self.count
    }
}

#[derive(Clone, Debug, Default)]
struct Entry {
    unauthenticated: u32,
    connections: u32,
    auth_failures: u32,
    backoff_until_us: Option<i64>,
    join_failures: Window,
    locked_until_us: Option<i64>,
    last_seen_us: i64,
}

impl Entry {
    /// Whether forgetting this entry loses nothing that is still in force.
    fn idle(&self, now_us: i64) -> bool {
        self.connections == 0
            && self.unauthenticated == 0
            && self.backoff_until_us.is_none_or(|until| until <= now_us)
            && self.locked_until_us.is_none_or(|until| until <= now_us)
    }
}

/// The admission counters of a server. See the [module documentation](self).
#[derive(Debug)]
pub struct AddressTable {
    limits: NetLimits,
    entries: HashMap<AddressKey, Entry>,
    unauthenticated: u32,
    global_join_failures: Window,
    global_locked_until_us: Option<i64>,
}

fn micros(duration: core::time::Duration) -> i64 {
    i64::try_from(duration.as_micros()).unwrap_or(i64::MAX)
}

impl AddressTable {
    /// An empty table with these limits.
    #[must_use]
    pub fn new(limits: NetLimits) -> Self {
        Self {
            limits,
            entries: HashMap::new(),
            unauthenticated: 0,
            global_join_failures: Window::default(),
            global_locked_until_us: None,
        }
    }

    /// Connections that have not authenticated, across the server.
    #[must_use]
    pub const fn unauthenticated(&self) -> u32 {
        self.unauthenticated
    }

    /// How many addresses the table remembers.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether the table remembers no address.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Decides on a connection attempt. `banned` is what the world's
    /// address bans say about the address; `validated` whether the client
    /// answered a Retry. An accepted attempt is counted until
    /// [`AddressTable::handshake_ended`].
    pub fn attempt(
        &mut self,
        address: IpAddr,
        validated: bool,
        banned: bool,
        now_us: i64,
    ) -> Attempt {
        if banned {
            return Attempt::Ignore;
        }
        let key = AddressKey::of(address);
        if let Some(entry) = self.entries.get(&key) {
            if entry.backoff_until_us.is_some_and(|until| now_us < until) {
                return Attempt::Refuse(RefuseReason::Backoff);
            }
            if entry.unauthenticated >= self.limits.max_unauthenticated_per_address {
                return Attempt::Refuse(RefuseReason::AddressUnauthenticated);
            }
            if entry.connections >= self.limits.max_connections_per_address {
                return Attempt::Refuse(RefuseReason::AddressConnections);
            }
        }
        if self.unauthenticated >= self.limits.max_unauthenticated {
            return Attempt::Refuse(RefuseReason::GlobalUnauthenticated);
        }
        let under_load = self.unauthenticated >= self.limits.max_unauthenticated / 2;
        if !validated && (self.limits.always_retry || under_load) {
            return Attempt::Retry;
        }
        let Some(entry) = self.entry(key, now_us) else {
            return Attempt::Refuse(RefuseReason::TableFull);
        };
        entry.unauthenticated += 1;
        entry.connections += 1;
        self.unauthenticated += 1;
        Attempt::Accept
    }

    /// The entry of `key`, made if needed. Forgets the idle entry seen
    /// longest ago when the table is full; `None` when none is idle.
    fn entry(&mut self, key: AddressKey, now_us: i64) -> Option<&mut Entry> {
        if !self.entries.contains_key(&key)
            && self.entries.len() >= self.limits.address_table_capacity
        {
            let oldest = self
                .entries
                .iter()
                .filter(|(_, entry)| entry.idle(now_us))
                .min_by_key(|(_, entry)| entry.last_seen_us)
                .map(|(key, _)| *key)?;
            self.entries.remove(&oldest);
        }
        let entry = self.entries.entry(key).or_default();
        entry.last_seen_us = now_us;
        Some(entry)
    }

    /// An accepted attempt finished its handshake: `authenticated` when
    /// the session was admitted, `failed_authentication` when the login
    /// was refused or did not verify (which starts or lengthens the delay
    /// of the address). An attempt that did neither (a deadline, a client
    /// that went away) is just no longer counted as authenticating.
    pub fn handshake_ended(
        &mut self,
        address: IpAddr,
        authenticated: bool,
        failed_authentication: bool,
        now_us: i64,
    ) {
        self.unauthenticated = self.unauthenticated.saturating_sub(1);
        let key = AddressKey::of(address);
        let base = micros(self.limits.auth_backoff_base);
        let max = micros(self.limits.auth_backoff_max);
        let Some(entry) = self.entries.get_mut(&key) else {
            return;
        };
        entry.unauthenticated = entry.unauthenticated.saturating_sub(1);
        entry.last_seen_us = now_us;
        if authenticated {
            entry.auth_failures = 0;
            entry.backoff_until_us = None;
            return;
        }
        entry.connections = entry.connections.saturating_sub(1);
        if failed_authentication {
            entry.auth_failures = entry.auth_failures.saturating_add(1);
            let doublings = entry.auth_failures.saturating_sub(1).min(32);
            let delay = base.saturating_mul(1_i64 << doublings.min(62)).min(max);
            entry.backoff_until_us = Some(now_us.saturating_add(delay));
        }
    }

    /// An authenticated connection ended.
    pub fn connection_closed(&mut self, address: IpAddr, now_us: i64) {
        if let Some(entry) = self.entries.get_mut(&AddressKey::of(address)) {
            entry.connections = entry.connections.saturating_sub(1);
            entry.last_seen_us = now_us;
        }
    }

    /// Whether join credentials from `address` are locked out at `now_us`.
    #[must_use]
    pub fn join_locked(&self, address: IpAddr, now_us: i64) -> bool {
        self.global_locked_until_us
            .is_some_and(|until| now_us < until)
            || self
                .entries
                .get(&AddressKey::of(address))
                .and_then(|entry| entry.locked_until_us)
                .is_some_and(|until| now_us < until)
    }

    /// A login from `address` carried a join credential that admitted
    /// nobody. Returns the lockouts this begins, for the audit log.
    pub fn join_failed(&mut self, address: IpAddr, now_us: i64) -> Vec<Lockout> {
        let window = micros(self.limits.join_failure_window);
        let lockout = micros(self.limits.join_lockout);
        let until_us = now_us.saturating_add(lockout);
        let mut begun = Vec::new();

        let global = self.global_join_failures.hit(now_us, window);
        if global >= self.limits.max_join_failures_global
            && self
                .global_locked_until_us
                .is_none_or(|until| until <= now_us)
        {
            self.global_locked_until_us = Some(until_us);
            begun.push(Lockout {
                source: "all".to_owned(),
                failures: global,
                until_us,
            });
        }

        let key = AddressKey::of(address);
        let max = self.limits.max_join_failures_per_address;
        if let Some(entry) = self.entry(key, now_us) {
            let failures = entry.join_failures.hit(now_us, window);
            if failures >= max && entry.locked_until_us.is_none_or(|until| until <= now_us) {
                entry.locked_until_us = Some(until_us);
                begun.push(Lockout {
                    source: key.describe(),
                    failures,
                    until_us,
                });
            }
        }
        begun
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::time::Duration;

    const S: i64 = 1_000_000;

    fn table() -> AddressTable {
        AddressTable::new(NetLimits {
            max_unauthenticated: 4,
            max_unauthenticated_per_address: 2,
            max_connections_per_address: 3,
            address_table_capacity: 3,
            max_join_failures_per_address: 3,
            max_join_failures_global: 5,
            ..NetLimits::default()
        })
    }

    fn ip(text: &str) -> IpAddr {
        text.parse().expect("an address")
    }

    #[test]
    fn a_banned_address_is_ignored_before_anything_is_counted() {
        let mut table = table();
        assert_eq!(
            table.attempt(ip("192.0.2.1"), true, true, 0),
            Attempt::Ignore
        );
        assert_eq!(table.unauthenticated(), 0);
        assert!(table.is_empty());
    }

    #[test]
    fn caps_per_address_and_globally_refuse() {
        let mut table = table();
        let a = ip("192.0.2.1");
        assert_eq!(table.attempt(a, true, false, 0), Attempt::Accept);
        assert_eq!(table.attempt(a, true, false, 0), Attempt::Accept);
        assert_eq!(
            table.attempt(a, true, false, 0),
            Attempt::Refuse(RefuseReason::AddressUnauthenticated)
        );
        // One authenticates: it no longer counts as authenticating, but
        // as a connection.
        table.handshake_ended(a, true, false, 1);
        assert_eq!(table.attempt(a, true, false, 2), Attempt::Accept);
        table.handshake_ended(a, true, false, 3);
        assert_eq!(
            table.attempt(a, true, false, 4),
            Attempt::Refuse(RefuseReason::AddressConnections)
        );
        // Globally: four authenticating at most.
        assert_eq!(
            table.attempt(ip("192.0.2.2"), true, false, 5),
            Attempt::Accept
        );
        assert_eq!(
            table.attempt(ip("192.0.2.2"), true, false, 5),
            Attempt::Accept
        );
        assert_eq!(
            table.attempt(ip("192.0.2.3"), true, false, 5),
            Attempt::Accept
        );
        assert_eq!(table.unauthenticated(), 4);
        assert_eq!(
            table.attempt(ip("192.0.2.4"), true, false, 5),
            Attempt::Refuse(RefuseReason::GlobalUnauthenticated)
        );
    }

    #[test]
    fn ipv6_is_counted_per_64_and_mapped_ipv4_as_ipv4() {
        assert_eq!(
            AddressKey::of(ip("2001:db8:1:2::1")),
            AddressKey::of(ip("2001:db8:1:2:ffff::9"))
        );
        assert_ne!(
            AddressKey::of(ip("2001:db8:1:2::1")),
            AddressKey::of(ip("2001:db8:1:3::1"))
        );
        assert_eq!(
            AddressKey::of(ip("::ffff:192.0.2.1")),
            AddressKey::of(ip("192.0.2.1"))
        );
        assert_eq!(
            AddressKey::of(ip("2001:db8:1:2::1")).describe(),
            "2001:db8:1:2::/64"
        );
    }

    #[test]
    fn unvalidated_addresses_get_a_retry_under_load() {
        let mut table = table();
        assert_eq!(
            table.attempt(ip("192.0.2.1"), false, false, 0),
            Attempt::Accept
        );
        assert_eq!(
            table.attempt(ip("192.0.2.2"), false, false, 0),
            Attempt::Accept
        );
        // Half the global cap is authenticating: under load.
        assert_eq!(
            table.attempt(ip("192.0.2.3"), false, false, 0),
            Attempt::Retry
        );
        assert_eq!(
            table.attempt(ip("192.0.2.3"), true, false, 0),
            Attempt::Accept
        );

        let mut always = AddressTable::new(NetLimits {
            always_retry: true,
            ..NetLimits::default()
        });
        assert_eq!(
            always.attempt(ip("192.0.2.1"), false, false, 0),
            Attempt::Retry
        );
    }

    #[test]
    fn failed_authentication_delays_the_next_attempt_exponentially() {
        let mut table = AddressTable::new(NetLimits::default());
        let a = ip("198.51.100.7");
        let mut now = 0;
        for expected in [1, 2, 4, 8, 16, 32, 60, 60] {
            assert_eq!(table.attempt(a, true, false, now), Attempt::Accept);
            table.handshake_ended(a, false, true, now);
            assert_eq!(
                table.attempt(a, true, false, now + expected * S - 1),
                Attempt::Refuse(RefuseReason::Backoff)
            );
            now += expected * S;
        }
        // A success clears the delay.
        assert_eq!(table.attempt(a, true, false, now), Attempt::Accept);
        table.handshake_ended(a, true, false, now);
        table.connection_closed(a, now);
        assert_eq!(table.attempt(a, true, false, now), Attempt::Accept);
        table.handshake_ended(a, false, false, now);
        // A deadline is no failed authentication.
        assert_eq!(table.attempt(a, true, false, now), Attempt::Accept);
    }

    #[test]
    fn wrong_join_credentials_lock_an_address_out_once_and_then_everyone() {
        let mut table = table();
        let a = ip("192.0.2.1");
        assert!(table.join_failed(a, 0).is_empty());
        assert!(table.join_failed(a, 1).is_empty());
        let begun = table.join_failed(a, 2);
        assert_eq!(begun.len(), 1);
        assert_eq!(begun[0].source, "192.0.2.1");
        assert_eq!(begun[0].failures, 3);
        assert!(table.join_locked(a, 3));
        assert!(!table.join_locked(ip("192.0.2.2"), 3));
        // Still locked: no second entry for the same lockout.
        assert!(table.join_failed(a, 4).is_empty());
        // Five together lock everyone out.
        let begun = table.join_failed(ip("192.0.2.9"), 5);
        assert_eq!(begun[0].source, "all");
        assert!(table.join_locked(ip("203.0.113.1"), 6));
        // It ends.
        let end = 6 + i64::try_from(Duration::from_secs(15 * 60).as_micros()).unwrap_or(0);
        assert!(!table.join_locked(ip("203.0.113.1"), end));
    }

    #[test]
    fn a_window_that_passed_starts_the_count_again() {
        let mut table = table();
        let a = ip("192.0.2.1");
        let window = 10 * 60 * S;
        assert!(table.join_failed(a, 0).is_empty());
        assert!(table.join_failed(a, 1).is_empty());
        assert!(table.join_failed(a, window + 2).is_empty());
        assert!(!table.join_locked(a, window + 3));
    }

    #[test]
    fn the_table_forgets_idle_addresses_and_never_live_ones() {
        let mut table = table();
        for (n, address) in ["192.0.2.1", "192.0.2.2", "192.0.2.3"].iter().enumerate() {
            let now = i64::try_from(n).unwrap_or(0);
            assert_eq!(
                table.attempt(ip(address), true, false, now),
                Attempt::Accept
            );
        }
        // Full of live entries: refused, and bounded.
        table.handshake_ended(ip("192.0.2.3"), true, false, 3);
        assert_eq!(
            table.attempt(ip("192.0.2.9"), true, false, 4),
            Attempt::Refuse(RefuseReason::TableFull)
        );
        assert_eq!(table.len(), 3);
        // The first one leaves: its entry can be forgotten.
        table.handshake_ended(ip("192.0.2.1"), false, false, 5);
        assert_eq!(
            table.attempt(ip("192.0.2.9"), true, false, 6),
            Attempt::Accept
        );
        assert_eq!(table.len(), 3);
    }
}
