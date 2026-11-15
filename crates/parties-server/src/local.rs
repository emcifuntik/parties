//! Local access: the token behind `partiesctl --local`
//! (`docs/rust-rewrite/07-server-management.md` section 7).
//!
//! An operator who can read the server's data directory manages the server
//! without an identity that is a member with rights. The server makes a
//! token at every start, the executable writes it to a file only the
//! server's account can read ([`LOCAL_TOKEN_FILE`]), and a login that
//! presents it from a loopback address is admitted as a local session.
//!
//! | Rule | Where it is kept |
//! |---|---|
//! | 32 random bytes of the operating system, new at every start | [`LocalToken::generate`]; the server never stores a token, so one of an earlier run matches nothing |
//! | Accepted from a loopback address only | [`LocalAccess::check`] |
//! | Compared in constant time | [`LocalAccess::check`]: two hashes, with `subtle` |
//! | A wrong token counts as a wrong join credential | [`local_login`]: the lockout of the address ([`AddressTable::join_failed`]). A connection that uses up its three attempts on wrong tokens is a failed authentication, as with a wrong join code: it is closed with `AUTH_FAILED` and its address is delayed |
//! | One answer for every refusal | [`local_login`] says [`LocalLogin::Refused`] whatever was wrong; the caller answers `JOIN_REQUIRED` |
//! | Never printed or logged | [`LocalToken`] and [`LocalAccess`] print nothing in `Debug`, and nothing here logs |
//!
//! What a local session may do is decided by the world
//! ([`crate::World::admit_local`]).
//!
//! # On the wire
//!
//! The token travels as the join credential `local_token` of
//! `Authenticate` (`docs/rust-rewrite/03-protocol-v2.md` section 4):
//! [`presented`] reads it. A login that presents one, of whatever length
//! and from whatever address, is decided by [`local_login`] and by nothing
//! else: it gets a local session or a refusal, and is never looked at as
//! the ordinary login of its key. A token in any other field is not a local
//! token: in `owner_claim_token` it is a wrong claim token.

use core::fmt;
use core::net::{IpAddr, SocketAddr};

use parties_identity::{PublicKey, Zeroizing};
use parties_proto::v2;
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use thiserror::Error;

use crate::model::canonical_ip;
use crate::net::admission::{AddressTable, CredentialKind, Lockout};

/// The length of a local token, in bytes: the one the wire schema states.
pub use parties_proto::limits::LOCAL_TOKEN_LEN;

/// The name of the file in the data directory that holds the local token
/// of the running server, with the address and the key to reach it by.
pub const LOCAL_TOKEN_FILE: &str = "local-token.txt";

/// The name of the line of [`LOCAL_TOKEN_FILE`] that holds the loopback
/// address the server listens on.
pub const FILE_ADDRESS: &str = "address";
/// The name of the line that holds the server's identity key.
pub const FILE_SERVER_KEY: &str = "server_key";
/// The name of the line that holds the token, as 64 hexadecimal digits.
pub const FILE_TOKEN: &str = "token";

/// The domain label of the form a token is compared in.
const HASH_LABEL: &[u8] = b"parties-local-token-v1";

/// The operating system gave no random bytes for a local token.
#[derive(Clone, Copy, Debug, Error, PartialEq, Eq)]
#[error("the operating system gave no random bytes for the local token")]
pub struct NoRandomness;

/// The local token of one run of the server. Wiped when dropped; `Debug`
/// prints nothing of it; there is one of it, not copies.
pub struct LocalToken(Zeroizing<[u8; LOCAL_TOKEN_LEN]>);

impl LocalToken {
    /// A new token: 32 bytes from the operating system's generator.
    ///
    /// # Errors
    ///
    /// [`NoRandomness`].
    pub fn generate() -> Result<Self, NoRandomness> {
        let mut bytes = Zeroizing::new([0_u8; LOCAL_TOKEN_LEN]);
        getrandom::fill(bytes.as_mut_slice()).map_err(|_| NoRandomness)?;
        Ok(Self(bytes))
    }

    /// A token with these bytes: what a file held.
    #[must_use]
    pub fn from_bytes(bytes: [u8; LOCAL_TOKEN_LEN]) -> Self {
        Self(Zeroizing::new(bytes))
    }

    /// The bytes of the token.
    #[must_use]
    pub fn expose(&self) -> &[u8; LOCAL_TOKEN_LEN] {
        &self.0
    }
}

impl fmt::Debug for LocalToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("LocalToken(..)")
    }
}

/// The form a token is compared in: SHA-256 over a domain label, a zero
/// byte and the token, as the claim token and the join codes are kept.
fn token_hash(token: &[u8]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(HASH_LABEL);
    hasher.update([0]);
    hasher.update(token);
    hasher.finalize().into()
}

/// Whether a peer's address is a loopback address: `127.0.0.0/8`, `::1`,
/// or the first as an IPv4-mapped IPv6 address (what a dual-stack socket
/// reports).
#[must_use]
pub fn is_loopback(address: IpAddr) -> bool {
    canonical_ip(address).is_loopback()
}

/// What the running server keeps of its local token: enough to recognise
/// it, not the token. It lives in memory only, so a restart forgets it and
/// a token of an earlier run matches nothing.
#[derive(Clone)]
pub struct LocalAccess {
    hash: [u8; 32],
}

impl LocalAccess {
    /// What recognises `token`.
    #[must_use]
    pub fn new(token: &LocalToken) -> Self {
        Self {
            hash: token_hash(token.expose()),
        }
    }

    /// Whether `presented` is the token of this run, has the length of a
    /// token ([`LOCAL_TOKEN_LEN`]), **and** comes from a loopback address.
    /// All three are always worked out, and the comparison is one of two
    /// hashes in constant time, so how long the answer takes says nothing
    /// about what was presented.
    #[must_use]
    pub fn check(&self, presented: &[u8], from: IpAddr) -> bool {
        let same = self.hash.ct_eq(&token_hash(presented));
        let whole = presented.len() == LOCAL_TOKEN_LEN;
        let local = is_loopback(from);
        bool::from(same) & whole & local
    }
}

impl fmt::Debug for LocalAccess {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("LocalAccess(..)")
    }
}

/// The local token a login presents: the bytes of `local_token`, whatever
/// their length. `None` for a login with another join credential or with
/// none.
#[must_use]
pub fn presented(login: &v2::Authenticate) -> Option<&[u8]> {
    match &login.join_credential {
        Some(v2::authenticate::JoinCredential::LocalToken(token)) => Some(token),
        _ => None,
    }
}

/// What a login that presents a local token is answered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LocalLogin {
    /// The token is the one of this run and the login comes from a loopback
    /// address: a local session.
    Accepted,
    /// Refused. There is one answer whatever was wrong (the token, the
    /// address, a lockout, a server that keeps no local token), so that a
    /// caller learns nothing from it.
    Refused {
        /// The lockouts this failure began, for the audit log. Empty when
        /// the address was locked out already: then the token was not
        /// looked at and nothing was counted.
        lockouts: Vec<Lockout>,
    },
}

/// Decides on a login that presents a local token, and counts a failure as
/// a wrong join credential of the address it came from: the same window,
/// the same limit and the same lockout as a wrong join code or claim token
/// (`docs/rust-rewrite/04-connection-security.md` section 6.1). Like them
/// it is counted per address only: 256 random bits cannot be guessed, so a
/// flood of wrong tokens locks out the address that sent it and nobody
/// else.
///
/// `access` is `None` when the server keeps no local token (its file could
/// not be written); every token is wrong then.
pub fn local_login(
    access: Option<&LocalAccess>,
    table: &mut AddressTable,
    presented: &[u8],
    from: IpAddr,
    now_us: i64,
) -> LocalLogin {
    const KIND: CredentialKind = CredentialKind::HighEntropy;
    if table.join_locked(from, KIND, now_us) {
        // Locked out: the credential is not looked at, as with every other
        // join credential.
        return LocalLogin::Refused {
            lockouts: Vec::new(),
        };
    }
    if access.is_some_and(|access| access.check(presented, from)) {
        return LocalLogin::Accepted;
    }
    LocalLogin::Refused {
        lockouts: table.join_failed(from, KIND, now_us),
    }
}

/// The text of [`LOCAL_TOKEN_FILE`]: where `partiesctl --local` finds the
/// running server, the key it must present, and the token. Wiped when
/// dropped.
#[must_use]
pub fn file_text(
    address: SocketAddr,
    server_key: &PublicKey,
    token: &LocalToken,
) -> Zeroizing<String> {
    use core::fmt::Write as _;
    let mut text = Zeroizing::new(String::with_capacity(512));
    text.push_str(
        "# Local access to this Parties server, for `partiesctl --local`.\n\
         # Written at every start of the server and removed when it stops. Whoever can\n\
         # read this file can manage the server: do not copy it and do not share it.\n",
    );
    let _ = writeln!(text, "{FILE_ADDRESS} = {address}");
    let _ = writeln!(text, "{FILE_SERVER_KEY} = {server_key}");
    let _ = write!(text, "{FILE_TOKEN} = ");
    for byte in token.expose() {
        let _ = write!(text, "{byte:02x}");
    }
    text.push('\n');
    text
}

/// The loopback address a client on this host reaches the server by, given
/// the addresses the server listens on: a loopback address it is bound to,
/// or the loopback address of the family of an unspecified one (`0.0.0.0`,
/// `::`). IPv4 comes first. `None` when the server listens on specific
/// addresses of other interfaces only: it cannot be reached over loopback
/// then, and there is no local access.
#[must_use]
pub fn loopback_address(listening: &[SocketAddr]) -> Option<SocketAddr> {
    use core::net::{Ipv4Addr, Ipv6Addr};
    let reach = |address: &SocketAddr| -> Option<SocketAddr> {
        let ip = address.ip();
        if ip.is_loopback() {
            Some(*address)
        } else if ip.is_unspecified() {
            let loopback = match ip {
                IpAddr::V4(_) => IpAddr::V4(Ipv4Addr::LOCALHOST),
                IpAddr::V6(_) => IpAddr::V6(Ipv6Addr::LOCALHOST),
            };
            Some(SocketAddr::new(loopback, address.port()))
        } else {
            None
        }
    };
    let mut reachable: Vec<SocketAddr> = listening.iter().filter_map(reach).collect();
    reachable.sort_by_key(|address| !address.is_ipv4());
    reachable.first().copied()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::limits::NetLimits;

    fn ip(text: &str) -> IpAddr {
        text.parse().expect("an address")
    }

    fn token(byte: u8) -> LocalToken {
        LocalToken::from_bytes([byte; LOCAL_TOKEN_LEN])
    }

    #[test]
    fn a_token_is_32_random_bytes_and_two_are_two() {
        let first = LocalToken::generate().expect("random bytes");
        let second = LocalToken::generate().expect("random bytes");
        assert_eq!(first.expose().len(), 32);
        assert_ne!(first.expose(), second.expose());
        assert_ne!(first.expose(), &[0; 32], "the bytes were filled");
    }

    #[test]
    fn nothing_of_a_token_is_printed() {
        let token = token(0xAB);
        let access = LocalAccess::new(&token);
        let printed = format!("{token:?} {access:?} {:?}", Some(&token));
        assert_eq!(
            printed,
            "LocalToken(..) LocalAccess(..) Some(LocalToken(..))"
        );
        assert!(!printed.to_lowercase().contains("ab"));
    }

    #[test]
    fn the_token_is_accepted_from_loopback_addresses_only() {
        let token = token(7);
        let access = LocalAccess::new(&token);
        for local in ["127.0.0.1", "127.8.9.10", "::1", "::ffff:127.0.0.1"] {
            assert!(access.check(token.expose(), ip(local)), "{local}");
        }
        for remote in [
            "192.0.2.1",
            "10.0.0.1",
            "169.254.1.1",
            "0.0.0.0",
            "::",
            "2001:db8::1",
            "fe80::1",
            "::ffff:192.0.2.1",
            // Not loopback, however it looks.
            "128.0.0.1",
            "::2",
        ] {
            assert!(!access.check(token.expose(), ip(remote)), "{remote}");
        }
    }

    #[test]
    fn anything_but_the_token_is_refused() {
        let token = token(7);
        let access = LocalAccess::new(&token);
        let loopback = ip("127.0.0.1");
        let mut one_bit_off = *token.expose();
        one_bit_off[31] ^= 1;
        let cases: [&[u8]; 6] = [
            b"",
            &[7; 31],
            &[7; 33],
            &[0; 32],
            &one_bit_off,
            // The form the server keeps is not the token.
            &token_hash(token.expose()),
        ];
        for presented in cases {
            assert!(!access.check(presented, loopback));
        }
    }

    #[test]
    fn a_token_of_an_earlier_run_is_refused() {
        // A start makes a new token and keeps nothing of the one before.
        let earlier = LocalToken::generate().expect("random bytes");
        let now = LocalToken::generate().expect("random bytes");
        let access = LocalAccess::new(&now);
        assert!(access.check(now.expose(), ip("::1")));
        assert!(!access.check(earlier.expose(), ip("::1")));
    }

    fn table() -> AddressTable {
        AddressTable::new(NetLimits {
            max_join_failures_per_address: 3,
            ..NetLimits::default()
        })
    }

    fn refused_and_counted(login: &LocalLogin) -> usize {
        match login {
            LocalLogin::Refused { lockouts } => lockouts.len(),
            LocalLogin::Accepted => panic!("refused, not accepted"),
        }
    }

    #[test]
    fn a_wrong_token_is_counted_and_locks_its_address_out() {
        let token = token(7);
        let access = LocalAccess::new(&token);
        let mut table = table();
        let loopback = ip("127.0.0.1");
        let wrong = [8_u8; 32];
        // Two wrong tokens are counted; the third begins the lockout.
        for now in 0..2 {
            let login = local_login(Some(&access), &mut table, &wrong, loopback, now);
            assert_eq!(refused_and_counted(&login), 0);
        }
        let login = local_login(Some(&access), &mut table, &wrong, loopback, 2);
        let LocalLogin::Refused { lockouts } = login else {
            panic!("refused");
        };
        assert_eq!(lockouts.len(), 1, "the lockout is reported once");
        assert_eq!(lockouts[0].source, "127.0.0.1");
        assert_eq!(lockouts[0].failures, 3);
        // Locked out: now even the right token is refused, unseen.
        let login = local_login(Some(&access), &mut table, token.expose(), loopback, 3);
        assert_eq!(
            login,
            LocalLogin::Refused {
                lockouts: Vec::new()
            }
        );
        // The other loopback address was not locked out with it.
        let login = local_login(Some(&access), &mut table, token.expose(), ip("::1"), 4);
        assert_eq!(login, LocalLogin::Accepted);
    }

    #[test]
    fn the_token_from_another_address_is_refused_and_counted_like_a_wrong_one() {
        let token = token(7);
        let access = LocalAccess::new(&token);
        let mut table = table();
        let remote = ip("192.0.2.9");
        let mut answers = Vec::new();
        for now in 0..3 {
            answers.push(local_login(
                Some(&access),
                &mut table,
                token.expose(),
                remote,
                now,
            ));
        }
        // The answer is the one a wrong token gets: nothing tells them
        // apart.
        let mut wrong_table = self::table();
        for (now, answer) in (0..3).zip(&answers) {
            let wrong = local_login(Some(&access), &mut wrong_table, &[9; 32], remote, now);
            assert_eq!(*answer, wrong);
        }
        assert!(table.join_locked(remote, CredentialKind::HighEntropy, 3));
        // And loopback is not locked out by what a remote address did.
        let login = local_login(
            Some(&access),
            &mut table,
            token.expose(),
            ip("127.0.0.1"),
            4,
        );
        assert_eq!(login, LocalLogin::Accepted);
    }

    #[test]
    fn a_server_without_a_local_token_refuses_every_token() {
        let mut table = table();
        let login = local_login(None, &mut table, &[0; 32], ip("127.0.0.1"), 0);
        assert_eq!(refused_and_counted(&login), 0);
        assert_eq!(table.len(), 1, "the failure was counted");
    }

    #[test]
    fn a_local_token_is_what_the_field_of_that_name_holds_and_nothing_else() {
        use v2::authenticate::JoinCredential;
        let login = |credential| v2::Authenticate {
            join_credential: Some(credential),
            ..v2::Authenticate::default()
        };
        let presents = login(JoinCredential::LocalToken(vec![7; 32].into()));
        assert_eq!(presented(&presents), Some(&[7_u8; 32][..]));
        // Of any length: a login that presents something as a local token
        // is decided as one, and a wrong length is a wrong token.
        let short = login(JoinCredential::LocalToken(vec![7; 5].into()));
        assert_eq!(presented(&short), Some(&[7_u8; 5][..]));
        let empty = login(JoinCredential::LocalToken(Vec::new().into()));
        assert_eq!(presented(&empty), Some(&[][..]));
        // The same bytes in another field are not a local token.
        let as_claim = login(JoinCredential::OwnerClaimToken(vec![7; 32].into()));
        assert_eq!(presented(&as_claim), None);
        let as_code = login(JoinCredential::JoinCode("7KQ2M9X01T".to_owned()));
        assert_eq!(presented(&as_code), None);
        assert_eq!(presented(&v2::Authenticate::default()), None);
    }

    #[test]
    fn a_token_of_another_length_is_wrong_whatever_it_hashes_to() {
        let access = LocalAccess::new(&token(7));
        let loopback = ip("127.0.0.1");
        for length in [0, 1, 31, 33, 64] {
            assert!(!access.check(&vec![7; length], loopback), "{length}");
        }
        assert!(access.check(&[7; 32], loopback));
        assert_eq!(LOCAL_TOKEN_LEN, 32);
    }

    #[test]
    fn the_file_names_the_address_the_key_and_the_token() {
        let key = parties_identity::SigningKey::from_seed(&[3; 32]).public_key();
        let token = token(0x5A);
        let address: SocketAddr = "127.0.0.1:7800".parse().expect("an address");
        let text = file_text(address, &key, &token);
        let line = |name: &str| {
            text.lines()
                .find_map(|line| line.strip_prefix(&format!("{name} = ")))
                .map(str::to_owned)
        };
        assert_eq!(line(FILE_ADDRESS).as_deref(), Some("127.0.0.1:7800"));
        assert_eq!(line(FILE_SERVER_KEY), Some(key.to_string()));
        assert_eq!(line(FILE_TOKEN), Some("5a".repeat(32)));
        assert!(text.ends_with('\n'));
    }

    #[test]
    fn the_loopback_address_follows_what_the_server_listens_on() {
        let addresses = |list: &[&str]| -> Vec<SocketAddr> {
            list.iter()
                .map(|text| text.parse().expect("an address"))
                .collect()
        };
        let reach = |list: &[&str]| loopback_address(&addresses(list)).map(|a| a.to_string());
        assert_eq!(reach(&["0.0.0.0:7800"]).as_deref(), Some("127.0.0.1:7800"));
        assert_eq!(reach(&["[::]:7800"]).as_deref(), Some("[::1]:7800"));
        assert_eq!(
            reach(&["[::]:7800", "0.0.0.0:7800"]).as_deref(),
            Some("127.0.0.1:7800"),
            "IPv4 first"
        );
        assert_eq!(
            reach(&["127.0.0.1:4321"]).as_deref(),
            Some("127.0.0.1:4321")
        );
        assert_eq!(reach(&["[::1]:4321"]).as_deref(), Some("[::1]:4321"));
        assert_eq!(
            reach(&["192.0.2.5:7800", "127.0.0.2:7800"]).as_deref(),
            Some("127.0.0.2:7800")
        );
        // Only another interface: no way in over loopback.
        assert_eq!(reach(&["192.0.2.5:7800"]), None);
        assert_eq!(reach(&[]), None);
    }
}
