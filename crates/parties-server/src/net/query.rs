//! Server query 2: the answer to a connectionless query
//! (`docs/rust-rewrite/03-protocol-v2.md` section 8).
//!
//! The transport takes the query datagrams off the server's socket before
//! the QUIC library sees them (`parties_transport::query`) and queues them,
//! at most `parties_transport::query::QUERY_QUEUE`; one task per listening
//! socket ([`serve`]) takes them from there, asks [`QueryResponder`]
//! whether and what to answer, and sends the reply from the same socket.
//! The facts a reply carries (the name, the user count, the capacity,
//! whether joining needs a credential, the operator's setting) come from a
//! snapshot the world's task publishes when they change: a query never
//! reaches the world.
//!
//! Anti-amplification: a request shorter than
//! [`MIN_REQUEST_LEN`](parties_proto::query::MIN_REQUEST_LEN) is not
//! answered and a reply is never longer than the request
//! (`parties_proto::query` guarantees it, and the transport refuses to send
//! a longer one); each source (per address, per /64 for IPv6) has a token
//! bucket of [`QUERY_RATE_PER_SOURCE`], and all sources together one of
//! [`QUERY_RATE_GLOBAL`], so the server cannot be used to flood a third
//! party whatever addresses the requests claim. A request that is refused
//! costs a comparison, a length check and at most two bucket lookups; only
//! an answered one costs a signature.

use core::net::IpAddr;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use parties_identity::SigningKey;
use parties_media::TokenBucket;
use parties_proto::query::{QueryInfo, QueryRequest, is_request};
use parties_proto::v2::QueryVisibility;
use parties_transport::QueryInbox;

use super::Shared;
use super::admission::AddressKey;

/// Replies a second to one source, and the burst.
pub const QUERY_RATE_PER_SOURCE: (f64, f64) = (2.0, 4.0);

/// Replies a second to all sources together, and the burst.
pub const QUERY_RATE_GLOBAL: (f64, f64) = (200.0, 400.0);

/// Sources whose bucket is remembered. When it is full, the table is
/// cleared: a source then gets a full bucket again, which the global bucket
/// still bounds.
pub const QUERY_SOURCES: usize = 4096;

/// Why a query was not answered.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum QueryRefusal {
    /// The datagram does not start with the magic, or is shorter than a
    /// request that is answered.
    Malformed,
    /// The operator switched the query off.
    Off,
    /// The source is over its rate.
    SourceRate,
    /// All sources together are over the global rate.
    GlobalRate,
    /// The reply could not be made (a name that does not fit).
    Unencodable,
}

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

    /// How many sources have a bucket.
    #[must_use]
    pub fn sources(&self) -> usize {
        self.sources.len()
    }

    /// The reply to `datagram` from `source`, or why it is not answered:
    /// not a query, too short, switched off by the operator
    /// (`visibility`), over a rate, or a name that does not fit.
    ///
    /// # Errors
    ///
    /// A [`QueryRefusal`].
    pub fn respond(
        &mut self,
        datagram: &[u8],
        source: IpAddr,
        info: &QueryInfo,
        visibility: QueryVisibility,
        key: &SigningKey,
        now_us: i64,
    ) -> Result<Vec<u8>, QueryRefusal> {
        if !is_request(datagram) {
            return Err(QueryRefusal::Malformed);
        }
        let request = QueryRequest::decode(datagram).map_err(|_| QueryRefusal::Malformed)?;
        let info = info
            .clone()
            .restricted_to(visibility)
            .ok_or(QueryRefusal::Off)?;
        let address = AddressKey::of(source);
        if !self.sources.contains_key(&address) && self.sources.len() >= QUERY_SOURCES {
            self.sources.clear();
        }
        let (rate, burst) = QUERY_RATE_PER_SOURCE;
        let bucket = self
            .sources
            .entry(address)
            .or_insert_with(|| TokenBucket::new(rate, burst));
        if !bucket.try_take(now_us) {
            return Err(QueryRefusal::SourceRate);
        }
        if !self.global.try_take(now_us) {
            return Err(QueryRefusal::GlobalRate);
        }
        let signed = info
            .signed_bytes(request.token)
            .map_err(|_| QueryRefusal::Unencodable)?;
        let signature = key.sign(&signed).to_bytes();
        let reply = info
            .encode_reply(request.token, &signature)
            .map_err(|_| QueryRefusal::Unencodable)?;
        if reply.len() > datagram.len() {
            return Err(QueryRefusal::Unencodable);
        }
        Ok(reply)
    }
}

/// Answers the queries of one listening socket until the socket is gone.
pub(crate) async fn serve(mut inbox: QueryInbox, shared: Arc<Shared>, key: Arc<SigningKey>) {
    while let Some(query) = inbox.recv().await {
        let facts = shared.query_facts();
        let result = shared.query_responder().respond(
            query.datagram(),
            query.source().ip(),
            &facts.0,
            facts.1,
            &key,
            shared.now_us(),
        );
        let counters = &shared.counters;
        match result {
            Ok(reply) => match query.reply(&reply) {
                Ok(()) => counters.query_answered.fetch_add(1, Ordering::Relaxed),
                Err(_) => counters.query_send_failed.fetch_add(1, Ordering::Relaxed),
            },
            Err(QueryRefusal::Malformed) => {
                counters.query_malformed.fetch_add(1, Ordering::Relaxed)
            }
            Err(QueryRefusal::Off) => counters.query_off.fetch_add(1, Ordering::Relaxed),
            Err(QueryRefusal::SourceRate | QueryRefusal::GlobalRate) => {
                counters.query_rate_limited.fetch_add(1, Ordering::Relaxed)
            }
            Err(QueryRefusal::Unencodable) => {
                counters.query_send_failed.fetch_add(1, Ordering::Relaxed)
            }
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use parties_proto::query::{QueryFlags, QueryReply};

    fn info() -> QueryInfo {
        QueryInfo {
            server_key: *SigningKey::from_seed(&[5; 32]).public_key().as_bytes(),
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
            .respond(&request, source, &info(), QueryVisibility::Full, &key, 0)
            .expect("answered");
        assert!(reply.len() <= request.len());
        let decoded = QueryReply::decode(&reply).expect("a reply");
        assert_eq!(decoded.token, [1, 2, 3, 4]);
        assert_eq!(decoded.info.users, 3);
        let signature = parties_identity::Signature::from_bytes(decoded.signature);
        assert!(
            key.public_key()
                .verify(&decoded.signed_bytes(), &signature)
                .is_ok()
        );
        // Short requests, other datagrams and OFF get nothing.
        assert_eq!(
            responder.respond(
                &request[..100],
                source,
                &info(),
                QueryVisibility::Full,
                &key,
                0
            ),
            Err(QueryRefusal::Malformed)
        );
        assert_eq!(
            responder.respond(&[0; 600], source, &info(), QueryVisibility::Full, &key, 0),
            Err(QueryRefusal::Malformed)
        );
        assert_eq!(
            responder.respond(&request, source, &info(), QueryVisibility::Off, &key, 0),
            Err(QueryRefusal::Off)
        );
    }

    #[test]
    fn basic_visibility_hides_the_counts() {
        let key = SigningKey::from_seed(&[5; 32]);
        let mut responder = QueryResponder::new();
        let request = QueryRequest { token: [9; 4] }.encode();
        let source: IpAddr = "192.0.2.1".parse().expect("an address");
        let reply = responder
            .respond(&request, source, &info(), QueryVisibility::Basic, &key, 0)
            .expect("answered");
        let decoded = QueryReply::decode(&reply).expect("a reply");
        assert_eq!((decoded.info.users, decoded.info.capacity), (0, 0));
        assert_eq!(decoded.info.name, "Friday");
    }

    #[test]
    fn one_source_is_rate_limited_and_all_together_too() {
        let key = SigningKey::from_seed(&[5; 32]);
        let mut responder = QueryResponder::new();
        let request = QueryRequest { token: [0; 4] }.encode();
        let source: IpAddr = "192.0.2.1".parse().expect("an address");
        let answered = (0..20)
            .filter(|_| {
                responder
                    .respond(&request, source, &info(), QueryVisibility::Basic, &key, 0)
                    .is_ok()
            })
            .count();
        assert_eq!(answered, 4);
        let other: IpAddr = "192.0.2.2".parse().expect("an address");
        assert!(
            responder
                .respond(&request, other, &info(), QueryVisibility::Basic, &key, 0)
                .is_ok()
        );

        // Spoofed sources: the global burst, and then nothing.
        let mut responder = QueryResponder::new();
        let (_, burst) = QUERY_RATE_GLOBAL;
        let mut answered = 0_u32;
        for n in 0..2000_u32 {
            let source = IpAddr::from(n.wrapping_add(0x0A00_0000).to_be_bytes());
            if responder
                .respond(&request, source, &info(), QueryVisibility::Basic, &key, 0)
                .is_ok()
            {
                answered += 1;
            }
        }
        assert_eq!(f64::from(answered), burst);
        assert!(responder.sources() <= QUERY_SOURCES);
    }
}
