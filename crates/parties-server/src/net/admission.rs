//! Admission before any per-connection state exists
//! (`docs/architecture/06-server-design.md` section 3,
//! `docs/architecture/04-connection-security.md` section 6.1).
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
//! | Inside the delay after a failed authentication | [`Attempt::Refuse`] |
//! | Per-address cap reached | [`Attempt::Refuse`] |
//! | Global cap reached, and nobody has to make room | [`Attempt::Refuse`] |
//! | Not validated, and under load or always-retry | [`Attempt::Retry`] |
//! | Not validated, and another such attempt of the address is pending | [`Attempt::Retry`] |
//! | Otherwise | [`Attempt::Accept`], counted until [`AddressTable::handshake_ended`] |
//!
//! Whoever sends a packet writes its source address, so an attempt that is
//! not validated says nothing about the address it names. One such attempt
//! per address is let through, which saves an ordinary sign-in the round
//! trip of a Retry; the next one is asked to prove its address. Only
//! validated attempts count towards the caps of an address, and a handshake
//! that ends in a session proves the address too. So nobody can use up the
//! places of an address that is not theirs, and all that a flood of forged
//! packets does to its owner is that Retry.
//!
//! At the global cap a validated attempt takes the place of a connection
//! that has had [`UNAUTHENTICATED_GRACE`] and did not authenticate: one of
//! the address that holds the most such places, and of those the oldest.
//! Whoever opens connections and says nothing would keep every member out
//! until the deadline otherwise, again and again. An attempt that is not
//! validated displaces nobody; it is asked to prove its address.
//!
//! Nothing here is a ban: a ban names a member, by key, and the world
//! refuses it after the handshake (`World::admit`). The delay after failed
//! authentications is a defence against guessing; a login refused for a
//! ban counts as one, so the next attempts from its address wait out the
//! delay, which doubles up to its maximum.
//!
//! Join credentials are a separate count. A wrong one (a login of a new
//! identity that carried a credential and was told `JOIN_REQUIRED`) is
//! counted per address; a wrong password is also counted for everyone.
//! Over the limit of an address within the window, join credentials from
//! that address are locked out; over the limit of everyone, passwords from
//! everyone are. Locked out, the world is asked without the credential, so
//! a member still gets in and a newcomer does not, whatever they present.
//! Each lockout is reported once, for the audit log.
//!
//! New identities are the third count: how many members the join policy
//! alone made from an address within a day
//! ([`NetLimits::max_new_identities_per_address`]). An identity is free to
//! make, so without it one computer could fill a server that is open to
//! everybody, or whose password it knows. A join code is somebody's word
//! for the newcomer, and is not counted.
//!
//! Why the lockout of everyone holds passwords only ([`CredentialKind`]):
//! it exists against a guess spread over many addresses, which only a
//! secret of low entropy invites. The secret of a join code has 50 bits:
//! a guess spread over any number of addresses gets nowhere within the
//! per-address limits, and locking everyone out for it
//! would hand whoever rotates addresses a way to stop every honest
//! newcomer from joining. A password is what such a guess is after, and a
//! lockout that let some passwords through would answer whether they are
//! right; so for passwords the lockout of everyone stays, and a server
//! that fears being kept from growing that way uses join codes.

use core::net::IpAddr;
use std::collections::{BTreeMap, HashMap};

use tokio::sync::oneshot;

use super::limits::{NEW_IDENTITY_WINDOW, NetLimits, UNAUTHENTICATED_GRACE};

/// What to do with a connection attempt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Attempt {
    /// Accept it: the deadline to authenticate starts.
    Accept,
    /// Ask the client to prove its address first (QUIC Retry).
    Retry,
    /// Refuse it: the client learns at once.
    Refuse(RefuseReason),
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

/// How many reasons [`RefuseReason`] has.
pub const REFUSE_REASONS: usize = 5;

impl RefuseReason {
    /// Every reason, in the order of [`RefuseReason::index`].
    pub const ALL: [Self; REFUSE_REASONS] = [
        Self::Backoff,
        Self::GlobalUnauthenticated,
        Self::AddressUnauthenticated,
        Self::AddressConnections,
        Self::TableFull,
    ];

    /// The position of the reason in [`RefuseReason::ALL`].
    #[must_use]
    pub const fn index(self) -> usize {
        match self {
            Self::Backoff => 0,
            Self::GlobalUnauthenticated => 1,
            Self::AddressUnauthenticated => 2,
            Self::AddressConnections => 3,
            Self::TableFull => 4,
        }
    }

    /// The reason as a metric label.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Backoff => "backoff",
            Self::GlobalUnauthenticated => "global_unauthenticated",
            Self::AddressUnauthenticated => "address_unauthenticated",
            Self::AddressConnections => "address_connections",
            Self::TableFull => "table_full",
        }
    }
}

/// What kind of join credential a login carried, as far as lockouts care.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CredentialKind {
    /// A join code: too many bits to guess.
    HighEntropy,
    /// The proof of a join password: as strong as the password.
    Password,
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
    /// The count in the window at `now_us`.
    const fn count(&self, now_us: i64, window_us: i64) -> u32 {
        if now_us.saturating_sub(self.started_us) >= window_us {
            0
        } else {
            self.count
        }
    }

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

/// How the handshake of an accepted attempt ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HandshakeEnd {
    /// The session was admitted.
    Session,
    /// The login was refused for what the peer is or presented, or did not
    /// verify: this starts or lengthens the delay of the address.
    Failed,
    /// Neither: a deadline, a client that went away, a full server.
    Abandoned,
}

/// The place of an accepted attempt among those that have not
/// authenticated. It is given back with [`AddressTable::place_ended`].
#[derive(Debug)]
pub struct Place {
    number: u64,
    address: IpAddr,
    validated: bool,
    taken: oneshot::Receiver<core::convert::Infallible>,
}

impl Place {
    /// Waits until the place was given to somebody else.
    pub async fn taken(&mut self) {
        // Nothing is ever sent: the table drops its half.
        let _ = (&mut self.taken).await;
    }
}

/// What the table knows of a [`Place`].
#[derive(Debug)]
struct Held {
    key: AddressKey,
    validated: bool,
    since_us: i64,
    /// Dropped with this, which [`Place::taken`] notices.
    _place: oneshot::Sender<core::convert::Infallible>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Entry {
    /// Attempts that were not validated and have not authenticated: none or
    /// one.
    unvalidated: u32,
    /// Validated connections that have not authenticated.
    unauthenticated: u32,
    /// Connections whose address is proven, authenticated or not.
    connections: u32,
    auth_failures: u32,
    backoff_until_us: Option<i64>,
    join_failures: Window,
    locked_until_us: Option<i64>,
    new_identities: Window,
    last_seen_us: i64,
}

impl Entry {
    /// Whether forgetting this entry loses nothing that is still in force.
    fn idle(&self, now_us: i64) -> bool {
        self.connections == 0
            && self.unauthenticated == 0
            && self.unvalidated == 0
            && self.backoff_until_us.is_none_or(|until| until <= now_us)
            && self.locked_until_us.is_none_or(|until| until <= now_us)
    }

    /// Whether this entry says nothing at all: no connection, and nothing
    /// that was ever held against the address or counted for it.
    fn blank(&self) -> bool {
        *self
            == Self {
                last_seen_us: self.last_seen_us,
                ..Self::default()
            }
    }
}

/// The admission counters of a server. See the [module documentation](self).
#[derive(Debug)]
pub struct AddressTable {
    limits: NetLimits,
    entries: HashMap<AddressKey, Entry>,
    unauthenticated: u32,
    /// The places by number, so the oldest first. At most
    /// `max_unauthenticated`.
    places: BTreeMap<u64, Held>,
    next_place: u64,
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
            places: BTreeMap::new(),
            next_place: 0,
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

    /// Decides on a connection attempt. `validated` is whether the client
    /// answered a Retry. An accepted attempt is counted until
    /// [`AddressTable::handshake_ended`]; one that holds a [`Place`] ends
    /// with [`AddressTable::place_ended`] instead.
    pub fn attempt(&mut self, address: IpAddr, validated: bool, now_us: i64) -> Attempt {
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
        if self.unauthenticated >= self.limits.max_unauthenticated
            && validated
            && !self.make_room(now_us)
        {
            return Attempt::Refuse(RefuseReason::GlobalUnauthenticated);
        }
        let under_load = self.unauthenticated >= self.limits.max_unauthenticated / 2;
        let pending = self
            .entries
            .get(&key)
            .is_some_and(|entry| entry.unvalidated > 0);
        if !validated && (self.limits.always_retry || under_load || pending) {
            return Attempt::Retry;
        }
        let Some(entry) = self.entry(key, now_us) else {
            return Attempt::Refuse(RefuseReason::TableFull);
        };
        if validated {
            entry.unauthenticated += 1;
            entry.connections += 1;
        } else {
            entry.unvalidated += 1;
        }
        self.unauthenticated += 1;
        Attempt::Accept
    }

    /// The place of an attempt that [`AddressTable::attempt`] has just
    /// accepted.
    pub fn place(&mut self, address: IpAddr, validated: bool, now_us: i64) -> Place {
        let (sender, taken) = oneshot::channel();
        let number = self.next_place;
        self.next_place += 1;
        self.places.insert(
            number,
            Held {
                key: AddressKey::of(address),
                validated,
                since_us: now_us,
                _place: sender,
            },
        );
        Place {
            number,
            address,
            validated,
            taken,
        }
    }

    /// Takes one place from whoever has had time to authenticate and did
    /// not. `false` when nobody has.
    fn make_room(&mut self, now_us: i64) -> bool {
        let grace = micros(UNAUTHENTICATED_GRACE);
        let mut held: HashMap<AddressKey, u32> = HashMap::new();
        for place in self.places.values() {
            *held.entry(place.key).or_default() += 1;
        }
        let longest = self
            .places
            .iter()
            .filter(|(_, place)| now_us.saturating_sub(place.since_us) >= grace)
            // The first of the greatest, so the oldest of an address.
            .max_by_key(|(number, place)| (held.get(&place.key), core::cmp::Reverse(**number)))
            .map(|(number, _)| *number);
        let Some(place) = longest.and_then(|number| self.places.remove(&number)) else {
            return false;
        };
        self.release(place.key, place.validated, now_us);
        self.forget_blank(place.key);
        true
    }

    /// The handshake of whoever held `place` ended, or was cut short
    /// because the place was taken.
    pub fn place_ended(&mut self, place: &Place, end: HandshakeEnd, now_us: i64) {
        if self.places.remove(&place.number).is_some() {
            self.handshake_ended(place.address, place.validated, end, now_us);
        } else {
            // It counts no longer; a login decided at the same moment does.
            self.outcome(AddressKey::of(place.address), end, now_us);
        }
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

    /// An accepted attempt finished its handshake. `validated` is what
    /// [`AddressTable::attempt`] was told about it.
    pub fn handshake_ended(
        &mut self,
        address: IpAddr,
        validated: bool,
        end: HandshakeEnd,
        now_us: i64,
    ) {
        let key = AddressKey::of(address);
        self.release(key, validated, now_us);
        self.outcome(key, end, now_us);
    }

    /// One connection of `key` is no longer authenticating.
    fn release(&mut self, key: AddressKey, validated: bool, now_us: i64) {
        self.unauthenticated = self.unauthenticated.saturating_sub(1);
        if let Some(entry) = self.entries.get_mut(&key) {
            if validated {
                entry.unauthenticated = entry.unauthenticated.saturating_sub(1);
                entry.connections = entry.connections.saturating_sub(1);
            } else {
                entry.unvalidated = entry.unvalidated.saturating_sub(1);
            }
            entry.last_seen_us = now_us;
        }
    }

    /// What the end of a handshake says about `key`.
    fn outcome(&mut self, key: AddressKey, end: HandshakeEnd, now_us: i64) {
        let base = micros(self.limits.auth_backoff_base);
        let max = micros(self.limits.auth_backoff_max);
        // Made again if a place that was taken was all it said.
        let Some(entry) = self.entry(key, now_us) else {
            return;
        };
        match end {
            HandshakeEnd::Session => {
                // Whoever finished a handshake receives at the address.
                entry.connections = entry.connections.saturating_add(1);
                entry.auth_failures = 0;
                entry.backoff_until_us = None;
            }
            HandshakeEnd::Failed => {
                entry.auth_failures = entry.auth_failures.saturating_add(1);
                let doublings = entry.auth_failures.saturating_sub(1).min(32);
                let delay = base.saturating_mul(1_i64 << doublings).min(max);
                entry.backoff_until_us = Some(now_us.saturating_add(delay));
            }
            HandshakeEnd::Abandoned => {}
        }
        self.forget_blank(key);
    }

    /// An authenticated connection ended.
    pub fn connection_closed(&mut self, address: IpAddr, now_us: i64) {
        let key = AddressKey::of(address);
        if let Some(entry) = self.entries.get_mut(&key) {
            entry.connections = entry.connections.saturating_sub(1);
            entry.last_seen_us = now_us;
        }
        self.forget_blank(key);
    }

    /// Drops the entry of `key` when it says nothing: forged addresses
    /// leave nothing behind that pushes the entry of a real one out.
    fn forget_blank(&mut self, key: AddressKey) {
        if self.entries.get(&key).is_some_and(Entry::blank) {
            self.entries.remove(&key);
        }
    }

    /// Whether the join policy may make one more member for `address`.
    #[must_use]
    pub fn may_enrol(&self, address: IpAddr, now_us: i64) -> bool {
        let max = self.limits.max_new_identities_per_address;
        max == 0
            || self
                .entries
                .get(&AddressKey::of(address))
                .is_none_or(|entry| {
                    entry
                        .new_identities
                        .count(now_us, micros(NEW_IDENTITY_WINDOW))
                        < max
                })
    }

    /// The join policy made a member for `address`. `true` when this used
    /// up what the address has for the day.
    pub fn enrolled(&mut self, address: IpAddr, now_us: i64) -> bool {
        let max = self.limits.max_new_identities_per_address;
        if max == 0 {
            return false;
        }
        self.entry(AddressKey::of(address), now_us)
            .is_some_and(|entry| {
                entry
                    .new_identities
                    .hit(now_us, micros(NEW_IDENTITY_WINDOW))
                    == max
            })
    }

    /// Whether a join credential of `kind` from `address` is locked out at
    /// `now_us`. The lockout of everyone holds passwords only: see
    /// [`CredentialKind`].
    #[must_use]
    pub fn join_locked(&self, address: IpAddr, kind: CredentialKind, now_us: i64) -> bool {
        (kind == CredentialKind::Password
            && self
                .global_locked_until_us
                .is_some_and(|until| now_us < until))
            || self
                .entries
                .get(&AddressKey::of(address))
                .and_then(|entry| entry.locked_until_us)
                .is_some_and(|until| now_us < until)
    }

    /// A login from `address` carried a join credential of `kind` that
    /// admitted nobody. Returns the lockouts this begins, for the audit
    /// log. Only wrong passwords count toward the lockout of everyone.
    pub fn join_failed(
        &mut self,
        address: IpAddr,
        kind: CredentialKind,
        now_us: i64,
    ) -> Vec<Lockout> {
        let window = micros(self.limits.join_failure_window);
        let lockout = micros(self.limits.join_lockout);
        let until_us = now_us.saturating_add(lockout);
        let mut begun = Vec::new();

        let global = if kind == CredentialKind::Password {
            self.global_join_failures.hit(now_us, window)
        } else {
            0
        };
        if kind == CredentialKind::Password
            && global >= self.limits.max_join_failures_global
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
    fn a_failed_authentication_holds_the_address_by_a_delay_that_doubles() {
        let mut table = table();
        let banned = ip("192.0.2.1");
        let base = micros(table.limits.auth_backoff_base);
        // The world told it `BANNED` (a banned key): a failed
        // authentication.
        assert_eq!(table.attempt(banned, true, 0), Attempt::Accept);
        table.handshake_ended(banned, true, HandshakeEnd::Failed, 0);
        assert_eq!(
            table.attempt(banned, true, base - 1),
            Attempt::Refuse(RefuseReason::Backoff)
        );
        assert_eq!(table.attempt(banned, true, base), Attempt::Accept);
        table.handshake_ended(banned, true, HandshakeEnd::Failed, base);
        // The delay doubles.
        assert_eq!(
            table.attempt(banned, true, base * 3 - 1),
            Attempt::Refuse(RefuseReason::Backoff)
        );
        // A member behind the same address gets in once the delay is over,
        // and that clears it.
        assert_eq!(table.attempt(banned, true, base * 3), Attempt::Accept);
        table.handshake_ended(banned, true, HandshakeEnd::Session, base * 3);
        assert_eq!(table.attempt(banned, true, base * 3 + 1), Attempt::Accept);

        // No more unauthenticated connections than any address may hold.
        let mut table = self::table();
        assert_eq!(table.attempt(banned, true, 0), Attempt::Accept);
        assert_eq!(table.attempt(banned, true, 0), Attempt::Accept);
        assert_eq!(
            table.attempt(banned, true, 0),
            Attempt::Refuse(RefuseReason::AddressUnauthenticated)
        );
    }

    #[test]
    fn a_refusal_for_a_state_of_the_server_delays_nobody() {
        let mut table = table();
        let a = ip("192.0.2.1");
        // "Full", "too many sessions": the handshake ended without a
        // session and without a failed authentication.
        for now in 0..5 {
            assert_eq!(table.attempt(a, true, now), Attempt::Accept);
            table.handshake_ended(a, true, HandshakeEnd::Abandoned, now);
        }
        assert_eq!(table.attempt(a, true, 5), Attempt::Accept);
    }

    #[test]
    fn caps_per_address_and_globally_refuse() {
        let mut table = table();
        let a = ip("192.0.2.1");
        assert_eq!(table.attempt(a, true, 0), Attempt::Accept);
        assert_eq!(table.attempt(a, true, 0), Attempt::Accept);
        assert_eq!(
            table.attempt(a, true, 0),
            Attempt::Refuse(RefuseReason::AddressUnauthenticated)
        );
        // One authenticates: it no longer counts as authenticating, but
        // as a connection.
        table.handshake_ended(a, true, HandshakeEnd::Session, 1);
        assert_eq!(table.attempt(a, true, 2), Attempt::Accept);
        table.handshake_ended(a, true, HandshakeEnd::Session, 3);
        assert_eq!(
            table.attempt(a, true, 4),
            Attempt::Refuse(RefuseReason::AddressConnections)
        );
        // Globally: four authenticating at most.
        assert_eq!(table.attempt(ip("192.0.2.2"), true, 5), Attempt::Accept);
        assert_eq!(table.attempt(ip("192.0.2.2"), true, 5), Attempt::Accept);
        assert_eq!(table.attempt(ip("192.0.2.3"), true, 5), Attempt::Accept);
        assert_eq!(table.unauthenticated(), 4);
        assert_eq!(
            table.attempt(ip("192.0.2.4"), true, 5),
            Attempt::Refuse(RefuseReason::GlobalUnauthenticated)
        );
    }

    /// Whether `place` was given to somebody else.
    fn is_taken(place: &mut Place) -> bool {
        place.taken.try_recv() == Err(oneshot::error::TryRecvError::Closed)
    }

    fn take(table: &mut AddressTable, address: IpAddr, now_us: i64) -> Place {
        assert_eq!(table.attempt(address, true, now_us), Attempt::Accept);
        table.place(address, true, now_us)
    }

    #[test]
    fn who_says_nothing_makes_room_after_the_grace() {
        let grace = micros(UNAUTHENTICATED_GRACE);
        let mut table = table();
        table.limits.address_table_capacity = 10;
        let (lone, many, member) = (ip("192.0.2.1"), ip("192.0.2.2"), ip("192.0.2.4"));
        let mut lone_place = take(&mut table, lone, 0);
        let mut first = take(&mut table, many, 1);
        let mut second = take(&mut table, many, 2);
        let mut third = take(&mut table, ip("192.0.2.3"), 3);
        // Everybody still has time.
        assert_eq!(
            table.attempt(member, true, grace - 1),
            Attempt::Refuse(RefuseReason::GlobalUnauthenticated)
        );
        // An address nobody proved takes nothing.
        assert_eq!(table.attempt(member, false, grace + 9), Attempt::Retry);
        assert!(!is_taken(&mut first));
        // The oldest place of the address with the most of them goes, not
        // the oldest of all.
        let mut place = take(&mut table, member, grace + 9);
        assert!(is_taken(&mut first));
        assert!(!is_taken(&mut second) && !is_taken(&mut lone_place) && !is_taken(&mut third));
        assert_eq!(table.unauthenticated(), 4);
        // Its task ends, which counts nothing twice.
        table.place_ended(&first, HandshakeEnd::Abandoned, grace + 10);
        assert_eq!(table.unauthenticated(), 4);
        // The member signs in.
        table.place_ended(&place, HandshakeEnd::Session, grace + 11);
        assert!(is_taken(&mut place));
        assert_eq!(table.unauthenticated(), 3);
        // With one place each, the oldest of all goes.
        let _next = take(&mut table, member, grace + 12);
        let _after = take(&mut table, ip("192.0.2.5"), grace + 13);
        assert!(is_taken(&mut lone_place));
        assert!(!is_taken(&mut second) && !is_taken(&mut third));
    }

    #[test]
    fn a_login_decided_as_its_place_went_still_counts() {
        let grace = micros(UNAUTHENTICATED_GRACE);
        let mut table = table();
        table.limits.address_table_capacity = 10;
        let (slow, guesser) = (ip("192.0.2.1"), ip("192.0.2.2"));
        let place = take(&mut table, slow, 0);
        let guess = take(&mut table, guesser, 1);
        let _others = [
            take(&mut table, ip("192.0.2.3"), grace),
            take(&mut table, ip("192.0.2.3"), grace),
        ];
        let _taker = take(&mut table, ip("192.0.2.4"), grace);
        table.place_ended(&place, HandshakeEnd::Session, grace);
        assert_eq!(table.entries[&AddressKey::of(slow)].connections, 1);
        table.connection_closed(slow, grace);
        assert_eq!(table.unauthenticated(), 4);

        let _taker = take(&mut table, ip("192.0.2.5"), grace + 1);
        table.place_ended(&guess, HandshakeEnd::Failed, grace + 1);
        assert_eq!(
            table.attempt(guesser, true, grace + 2),
            Attempt::Refuse(RefuseReason::Backoff)
        );
        assert_eq!(table.unauthenticated(), 4);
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
        assert_eq!(table.attempt(ip("192.0.2.1"), false, 0), Attempt::Accept);
        assert_eq!(table.attempt(ip("192.0.2.2"), false, 0), Attempt::Accept);
        // Half the global cap is authenticating: under load.
        assert_eq!(table.attempt(ip("192.0.2.3"), false, 0), Attempt::Retry);
        assert_eq!(table.attempt(ip("192.0.2.3"), true, 0), Attempt::Accept);

        let mut always = AddressTable::new(NetLimits {
            always_retry: true,
            ..NetLimits::default()
        });
        assert_eq!(always.attempt(ip("192.0.2.1"), false, 0), Attempt::Retry);
    }

    #[test]
    fn failed_authentication_delays_the_next_attempt_exponentially() {
        let mut table = AddressTable::new(NetLimits::default());
        let a = ip("198.51.100.7");
        let mut now = 0;
        for expected in [1, 2, 4, 8, 16, 32, 60, 60] {
            assert_eq!(table.attempt(a, true, now), Attempt::Accept);
            table.handshake_ended(a, true, HandshakeEnd::Failed, now);
            assert_eq!(
                table.attempt(a, true, now + expected * S - 1),
                Attempt::Refuse(RefuseReason::Backoff)
            );
            now += expected * S;
        }
        // A success clears the delay.
        assert_eq!(table.attempt(a, true, now), Attempt::Accept);
        table.handshake_ended(a, true, HandshakeEnd::Session, now);
        table.connection_closed(a, now);
        assert_eq!(table.attempt(a, true, now), Attempt::Accept);
        table.handshake_ended(a, true, HandshakeEnd::Abandoned, now);
        // A deadline is no failed authentication.
        assert_eq!(table.attempt(a, true, now), Attempt::Accept);
    }

    const PASSWORD: CredentialKind = CredentialKind::Password;
    const CODE: CredentialKind = CredentialKind::HighEntropy;

    #[test]
    fn wrong_join_credentials_lock_an_address_out_once_and_then_everyone() {
        let mut table = table();
        let a = ip("192.0.2.1");
        assert!(table.join_failed(a, PASSWORD, 0).is_empty());
        assert!(table.join_failed(a, PASSWORD, 1).is_empty());
        let begun = table.join_failed(a, PASSWORD, 2);
        assert_eq!(begun.len(), 1);
        assert_eq!(begun[0].source, "192.0.2.1");
        assert_eq!(begun[0].failures, 3);
        assert!(table.join_locked(a, PASSWORD, 3));
        assert!(table.join_locked(a, CODE, 3));
        assert!(!table.join_locked(ip("192.0.2.2"), PASSWORD, 3));
        // Still locked: no second entry for the same lockout.
        assert!(table.join_failed(a, PASSWORD, 4).is_empty());
        // Five passwords together lock everyone's passwords out.
        let begun = table.join_failed(ip("192.0.2.9"), PASSWORD, 5);
        assert_eq!(begun[0].source, "all");
        assert!(table.join_locked(ip("203.0.113.1"), PASSWORD, 6));
        // A join code from elsewhere is still looked at.
        assert!(!table.join_locked(ip("203.0.113.1"), CODE, 6));
        // It ends.
        let end = 6 + i64::try_from(Duration::from_secs(15 * 60).as_micros()).unwrap_or(0);
        assert!(!table.join_locked(ip("203.0.113.1"), PASSWORD, end));
    }

    #[test]
    fn wrong_codes_from_rotating_addresses_lock_nobody_else_out() {
        let mut table = AddressTable::new(NetLimits {
            max_join_failures_per_address: 3,
            max_join_failures_global: 5,
            ..NetLimits::default()
        });
        for n in 0..500_u32 {
            let address = IpAddr::from(n.wrapping_add(0x0A00_0000).to_be_bytes());
            let begun = table.join_failed(address, CODE, i64::from(n));
            assert!(begun.is_empty(), "no lockout of anyone");
        }
        assert!(!table.join_locked(ip("203.0.113.1"), CODE, 600));
        assert!(!table.join_locked(ip("203.0.113.1"), PASSWORD, 600));
        // The table stays bounded while it counts them.
        assert!(table.len() <= NetLimits::default().address_table_capacity);
    }

    #[test]
    fn a_window_that_passed_starts_the_count_again() {
        let mut table = table();
        let a = ip("192.0.2.1");
        let window = 10 * 60 * S;
        assert!(table.join_failed(a, PASSWORD, 0).is_empty());
        assert!(table.join_failed(a, PASSWORD, 1).is_empty());
        assert!(table.join_failed(a, PASSWORD, window + 2).is_empty());
        assert!(!table.join_locked(a, PASSWORD, window + 3));
    }

    #[test]
    fn the_table_forgets_idle_addresses_and_never_live_ones() {
        let mut table = table();
        for (n, address) in ["192.0.2.1", "192.0.2.2", "192.0.2.3"].iter().enumerate() {
            let now = i64::try_from(n).unwrap_or(0);
            assert_eq!(table.attempt(ip(address), true, now), Attempt::Accept);
        }
        // Full of live entries: refused, and bounded.
        table.handshake_ended(ip("192.0.2.3"), true, HandshakeEnd::Session, 3);
        assert_eq!(
            table.attempt(ip("192.0.2.9"), true, 4),
            Attempt::Refuse(RefuseReason::TableFull)
        );
        assert_eq!(table.len(), 3);
        // The first one leaves: its entry can be forgotten.
        table.handshake_ended(ip("192.0.2.1"), true, HandshakeEnd::Abandoned, 5);
        assert_eq!(table.attempt(ip("192.0.2.9"), true, 6), Attempt::Accept);
        assert_eq!(table.len(), 3);
    }

    /// Packets that name somebody else's address use up nothing of what
    /// that address has.
    #[test]
    fn forged_attempts_do_not_lock_the_owner_of_the_address_out() {
        let mut table = AddressTable::new(NetLimits::default());
        let victim = ip("192.0.2.1");
        assert_eq!(table.attempt(victim, false, 0), Attempt::Accept);
        for now in 1..10_000 {
            assert_eq!(table.attempt(victim, false, now), Attempt::Retry);
        }
        // The owner answers the Retry, and has every place an address has.
        for now in 0..table.limits.max_unauthenticated_per_address {
            let now = 10_000 + i64::from(now);
            assert_eq!(table.attempt(victim, true, now), Attempt::Accept);
        }
        assert_eq!(
            table.attempt(victim, true, 20_000),
            Attempt::Refuse(RefuseReason::AddressUnauthenticated)
        );
        // One round over, the next is let through again.
        table.handshake_ended(victim, false, HandshakeEnd::Abandoned, 20_001);
        table.handshake_ended(victim, true, HandshakeEnd::Session, 20_002);
        assert_eq!(table.attempt(victim, false, 20_003), Attempt::Accept);
        assert_eq!(table.attempt(victim, true, 20_004), Attempt::Accept);
    }

    /// Nobody waits for a Retry who signs in while nothing else is under
    /// way at their address, and a session counts as a connection however
    /// it was let in.
    #[test]
    fn an_ordinary_sign_in_needs_no_retry_and_its_session_counts() {
        let mut table = table();
        let home = ip("192.0.2.1");
        for now in 0..3 {
            assert_eq!(table.attempt(home, false, now), Attempt::Accept);
            table.handshake_ended(home, false, HandshakeEnd::Session, now);
        }
        assert_eq!(
            table.attempt(home, false, 3),
            Attempt::Refuse(RefuseReason::AddressConnections)
        );
        table.connection_closed(home, 4);
        assert_eq!(table.attempt(home, false, 5), Attempt::Accept);
        table.handshake_ended(home, false, HandshakeEnd::Abandoned, 6);
        table.connection_closed(home, 7);
        table.connection_closed(home, 7);
        assert!(table.is_empty(), "nothing is left to remember");
    }

    /// Many forged addresses: the server holds a bounded number of
    /// attempts, and forgets the addresses as the attempts end.
    #[test]
    fn many_forged_addresses_leave_the_table_bounded() {
        let mut table = AddressTable::new(NetLimits::default());
        let guesser = ip("198.51.100.7");
        assert!(table.join_failed(guesser, CODE, 0).is_empty());
        let mut pending = std::collections::VecDeque::new();
        for n in 0..50_000_u32 {
            let now = i64::from(n);
            let address = IpAddr::from(n.wrapping_add(0x0A00_0000).to_be_bytes());
            match table.attempt(address, false, now) {
                Attempt::Accept => pending.push_back(address),
                attempt => assert_eq!(attempt, Attempt::Retry),
            }
            // Under load at half the global cap: what follows is a Retry.
            assert!(table.unauthenticated() <= table.limits.max_unauthenticated / 2);
            assert!(table.len() <= pending.len() + 1);
            if n % 3 == 0
                && let Some(address) = pending.pop_front()
            {
                table.handshake_ended(address, false, HandshakeEnd::Abandoned, now);
            }
        }
        // What was counted against a real address is still there.
        for _ in 2..table.limits.max_join_failures_per_address {
            assert!(table.join_failed(guesser, CODE, 50_000).is_empty());
        }
        assert_eq!(table.join_failed(guesser, CODE, 50_000).len(), 1);
    }

    #[test]
    fn an_address_makes_so_many_members_a_day_and_no_more() {
        let mut table = AddressTable::new(NetLimits {
            max_new_identities_per_address: 3,
            ..NetLimits::default()
        });
        let school = ip("192.0.2.1");
        for now in 0..3 {
            assert!(table.may_enrol(school, now));
            assert_eq!(table.enrolled(school, now), now == 2);
        }
        assert!(!table.may_enrol(school, 3));
        assert!(table.may_enrol(ip("192.0.2.2"), 3));
        let day = micros(NEW_IDENTITY_WINDOW);
        assert!(!table.may_enrol(school, day - 1));
        assert!(table.may_enrol(school, day));

        let mut unlimited = AddressTable::new(NetLimits {
            max_new_identities_per_address: 0,
            ..NetLimits::default()
        });
        for now in 0..1000 {
            assert!(!unlimited.enrolled(school, now));
        }
        assert!(unlimited.may_enrol(school, 1000));
        assert!(unlimited.is_empty());
    }
}
