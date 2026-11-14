//! Server query 2: the answer to a connectionless query
//! (`docs/rust-rewrite/03-protocol-v2.md` section 8).
//!
//! **Not wired to a socket.** The query arrives on the QUIC port, and the
//! transport owns that socket without a hook for datagrams that are no
//! QUIC packets; until it has one, [`QueryResponder`] is the seam a socket
//! wrapper calls. Everything a reply needs is here: the decision to answer
//! at all, the anti-amplification rules and the signature.
//!
//! Anti-amplification: a request shorter than
//! [`MIN_REQUEST_LEN`](parties_proto::query::MIN_REQUEST_LEN) is not
//! answered and a reply is never longer than the request
//! (`parties_proto::query` guarantees it); each source (per address, per
//! /64 for IPv6) has a token bucket of [`QUERY_RATE_PER_SOURCE`], and all
//! sources together one of [`QUERY_RATE_GLOBAL`], so the server cannot be
//! used to flood a third party whatever addresses the requests claim.

use core::net::IpAddr;
use std::collections::HashMap;

use parties_identity::SigningKey;
use parties_media::TokenBucket;
use parties_proto::query::{QueryInfo, QueryRequest, is_request};
use parties_proto::v2::QueryVisibility;

use super::admission::AddressKey;

/// Replies a second to one source, and the burst.
pub const QUERY_RATE_PER_SOURCE: (f64, f64) = (2.0, 4.0);

/// Replies a second to all sources together, and the burst.
pub const QUERY_RATE_GLOBAL: (f64, f64) = (200.0, 400.0);

/// Sources whose bucket is remembered. When it is full, the table is
/// cleared: a source then gets a full bucket again, which the global bucket
/// still bounds.
pub const QUERY_SOURCES: usize = 4096;

/// Answers server queries. Pure: time is an argument.
#[derive(Debug)]
pub struct QueryResponder {
    global: TokenBucket,
    sources: HashMap<AddressKey, TokenBucket>,
}

impl Default for QueryResponder {
    fn default() -> Self {
        Self::new()
    }
}

impl QueryResponder {
    /// Full buckets.
    #[must_use]
    pub fn new() -> Self {
        let (rate, burst) = QUERY_RATE_GLOBAL;
        Self {
            global: TokenBucket::new(rate, burst),
            sources: HashMap::new(),
        }
    }

    /// The reply to `datagram` from `source`, or `None` when it is not
    /// answered: not a query, too short, over a rate, switched off by the
    /// operator (`visibility`), or a name that does not fit.
    pub fn respond(
        &mut self,
        datagram: &[u8],
        source: IpAddr,
        info: QueryInfo,
        visibility: QueryVisibility,
        key: &SigningKey,
        now_us: i64,
    ) -> Option<Vec<u8>> {
        if !is_request(datagram) {
            return None;
        }
        let request = QueryRequest::decode(datagram).ok()?;
        let info = info.restricted_to(visibility)?;
        if !self.sources.contains_key(&AddressKey::of(source))
            && self.sources.len() >= QUERY_SOURCES
        {
            self.sources.clear();
        }
        let (rate, burst) = QUERY_RATE_PER_SOURCE;
        let bucket = self
            .sources
            .entry(AddressKey::of(source))
            .or_insert_with(|| TokenBucket::new(rate, burst));
        if !bucket.try_take(now_us) || !self.global.try_take(now_us) {
            return None;
        }
        let signed = info.signed_bytes(request.token).ok()?;
        let signature = key.sign(&signed).to_bytes();
        let reply = info.encode_reply(request.token, &signature).ok()?;
        (reply.len() <= datagram.len()).then_some(reply)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use parties_proto::query::{QueryFlags, QueryReply};

    fn info() -> QueryInfo {
        QueryInfo {
            flags: QueryFlags::EMPTY,
            protocol_major: 2,
            protocol_minor_min: 0,
            protocol_minor_max: 0,
            users: 3,
            capacity: 10,
            name: "Friday".to_owned(),
        }
    }

    #[test]
    fn a_query_is_answered_signed_and_never_larger() {
        let key = SigningKey::from_seed(&[5; 32]);
        let mut responder = QueryResponder::new();
        let request = QueryRequest {
            token: [1, 2, 3, 4],
        }
        .encode();
        let source: IpAddr = "192.0.2.1".parse().expect("an address");
        let reply = responder
            .respond(&request, source, info(), QueryVisibility::Full, &key, 0)
            .expect("answered");
        assert!(reply.len() <= request.len());
        let decoded = QueryReply::decode(&reply).expect("a reply");
        assert_eq!(decoded.token, [1, 2, 3, 4]);
        assert_eq!(decoded.info.users, 3);
        // Short requests, other datagrams and OFF get nothing.
        assert!(
            responder
                .respond(
                    &request[..100],
                    source,
                    info(),
                    QueryVisibility::Full,
                    &key,
                    0
                )
                .is_none()
        );
        assert!(
            responder
                .respond(&[0; 600], source, info(), QueryVisibility::Full, &key, 0)
                .is_none()
        );
        assert!(
            responder
                .respond(&request, source, info(), QueryVisibility::Off, &key, 0)
                .is_none()
        );
    }

    #[test]
    fn one_source_is_rate_limited() {
        let key = SigningKey::from_seed(&[5; 32]);
        let mut responder = QueryResponder::new();
        let request = QueryRequest { token: [0; 4] }.encode();
        let source: IpAddr = "192.0.2.1".parse().expect("an address");
        let answered = (0..20)
            .filter(|_| {
                responder
                    .respond(&request, source, info(), QueryVisibility::Basic, &key, 0)
                    .is_some()
            })
            .count();
        assert_eq!(answered, 4);
        let other: IpAddr = "192.0.2.2".parse().expect("an address");
        assert!(
            responder
                .respond(&request, other, info(), QueryVisibility::Basic, &key, 0)
                .is_some()
        );
    }
}
