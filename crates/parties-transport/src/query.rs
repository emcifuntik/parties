//! Server query 2 on the wire (`docs/architecture/03-protocol-v2.md`
//! section 8): the server's half, a hook on its socket that sees the query
//! datagrams before the QUIC library does, and the client's half,
//! [`query_server`].
//!
//! # The server's half
//!
//! The query arrives on the QUIC port and is no QUIC packet. The library
//! offers no callback for datagrams it cannot parse, but it accepts any
//! socket that implements its socket trait: [`ServerEndpoint::bind_with_queries`]
//! hands it a wrapper around the socket it would have made itself. The
//! wrapper reads from that socket exactly as the library would, looks at
//! the first eight bytes of every datagram it read, and takes out the ones
//! that start with [`REQUEST_MAGIC`]. Everything else stays where the
//! library put it, in its order, with its metadata: the library parses it
//! as it always does. What the check costs is one comparison of eight bytes
//! per datagram, and the compaction of the batch when a query was in it.
//!
//! A query taken out is copied into a [`ServerQuery`] and queued for the
//! server, in a queue of [`QUERY_QUEUE`] entries; a query that finds the
//! queue full is dropped and counted, before anything is allocated for it.
//! The server answers with [`ServerQuery::reply`], which sends one datagram
//! from the same socket and refuses a reply longer than the request: the
//! anti-amplification rule holds here whatever the server writes. Deciding
//! whether to answer at all (the rate limits, the operator's setting) is
//! the server's.
//!
//! On a platform that coalesces received datagrams (GRO on Linux, URO on
//! Windows), one read can hold several datagrams of one sender. A batch
//! made only of queries is taken out whole; a batch that mixes queries and
//! QUIC packets goes to the library whole, its queries offered to the
//! server too. The library drops a query it sees there: a long header with
//! an unknown version under 1200 bytes is dropped (RFC 9000 section
//! 5.2.2), and to a longer one it answers a Version Negotiation packet,
//! which is shorter than what it answers.
//!
//! [`ServerEndpoint::bind_with_queries`]: crate::ServerEndpoint::bind_with_queries
//! [`REQUEST_MAGIC`]: parties_proto::query::REQUEST_MAGIC

use core::fmt;
use core::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use core::pin::Pin;
use core::task::{Context, Poll};
use core::time::Duration;
use std::io::{self, IoSliceMut};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use parties_identity::{KeyHash, PublicKey, Signature};
use parties_proto::query::{
    MAX_REPLY_LEN, QueryInfo, QueryReply, QueryRequest, TOKEN_LEN, is_request,
};
use quinn::udp::{RecvMeta, Transmit};
use quinn::{AsyncUdpSocket, UdpPoller};
use thiserror::Error;
use tokio::sync::mpsc;

/// How many queries wait for the server at most. A query that finds the
/// queue full is dropped without an answer and counted in
/// [`QueryStats::queue_full`].
pub const QUERY_QUEUE: usize = 64;

/// The longest datagram taken as a query. A client sends 512 bytes; a
/// datagram with the magic that is longer than this is dropped and
/// counted in [`QueryStats::oversized`], so that what a queued query holds
/// is bounded.
pub const MAX_QUERY_DATAGRAM: usize = 2048;

/// How many reads of the socket one poll of the library may do while every
/// datagram read is a query. Then the poll yields and is woken again at
/// once, so that a flood of queries cannot keep the library's task to
/// itself.
pub const MAX_QUERY_ONLY_READS: usize = 16;

/// What the hook on a server's socket counted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct QueryStats {
    /// Datagrams taken as queries and queued for the server.
    pub queued: u64,
    /// Queries dropped because [`QUERY_QUEUE`] queries were waiting.
    pub queue_full: u64,
    /// Datagrams with the magic longer than [`MAX_QUERY_DATAGRAM`].
    pub oversized: u64,
    /// Replies sent.
    pub replied: u64,
    /// Replies the socket did not take, or that were longer than their
    /// request.
    pub reply_failed: u64,
}

#[derive(Debug, Default)]
struct Counters {
    queued: AtomicU64,
    queue_full: AtomicU64,
    oversized: AtomicU64,
    replied: AtomicU64,
    reply_failed: AtomicU64,
}

impl Counters {
    fn add(counter: &AtomicU64) {
        counter.fetch_add(1, Ordering::Relaxed);
    }

    fn snapshot(&self) -> QueryStats {
        QueryStats {
            queued: self.queued.load(Ordering::Relaxed),
            queue_full: self.queue_full.load(Ordering::Relaxed),
            oversized: self.oversized.load(Ordering::Relaxed),
            replied: self.replied.load(Ordering::Relaxed),
            reply_failed: self.reply_failed.load(Ordering::Relaxed),
        }
    }
}

/// Why a reply was not sent.
#[derive(Debug, Error)]
pub enum QueryReplyError {
    /// The reply is longer than the request it answers: it would make the
    /// server an amplifier.
    #[error("a reply of {reply} bytes is longer than its request of {request}")]
    LongerThanRequest {
        /// The length of the reply.
        reply: usize,
        /// The length of the request.
        request: usize,
    },
    /// The socket did not take the datagram, for example because its send
    /// buffer is full. Nothing is retried: a query is best effort.
    #[error("the reply could not be sent: {0}")]
    Io(#[from] io::Error),
}

/// One query datagram that arrived on a server's socket.
pub struct ServerQuery {
    datagram: Box<[u8]>,
    source: SocketAddr,
    local_ip: Option<IpAddr>,
    socket: Arc<dyn AsyncUdpSocket>,
    counters: Arc<Counters>,
}

impl fmt::Debug for ServerQuery {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ServerQuery")
            .field("len", &self.datagram.len())
            .field("source", &self.source)
            .finish_non_exhaustive()
    }
}

impl ServerQuery {
    /// The datagram as it arrived, magic included.
    #[must_use]
    pub fn datagram(&self) -> &[u8] {
        &self.datagram
    }

    /// The address the datagram claims to come from. Nothing proves it:
    /// UDP source addresses can be forged.
    #[must_use]
    pub const fn source(&self) -> SocketAddr {
        self.source
    }

    /// Sends `reply` to the source of the query, from the address the
    /// query arrived at, on the server's socket.
    ///
    /// # Errors
    ///
    /// [`QueryReplyError::LongerThanRequest`] when `reply` is longer than
    /// the query (nothing is sent); [`QueryReplyError::Io`] when the socket
    /// did not take it.
    pub fn reply(&self, reply: &[u8]) -> Result<(), QueryReplyError> {
        if reply.len() > self.datagram.len() {
            Counters::add(&self.counters.reply_failed);
            return Err(QueryReplyError::LongerThanRequest {
                reply: reply.len(),
                request: self.datagram.len(),
            });
        }
        let transmit = Transmit {
            destination: self.source,
            ecn: None,
            contents: reply,
            segment_size: None,
            src_ip: self.local_ip,
        };
        match self.socket.try_send(&transmit) {
            Ok(()) => {
                Counters::add(&self.counters.replied);
                Ok(())
            }
            Err(error) => {
                Counters::add(&self.counters.reply_failed);
                Err(QueryReplyError::Io(error))
            }
        }
    }
}

/// The queries of one server endpoint, in the order they arrived. Dropping
/// it stops the queueing: queries are then dropped on arrival.
#[derive(Debug)]
pub struct QueryInbox {
    queries: mpsc::Receiver<ServerQuery>,
    counters: Arc<Counters>,
}

impl QueryInbox {
    /// The next query; `None` once the endpoint is gone.
    pub async fn recv(&mut self) -> Option<ServerQuery> {
        self.queries.recv().await
    }

    /// What the hook counted so far.
    #[must_use]
    pub fn stats(&self) -> QueryStats {
        self.counters.snapshot()
    }

    /// A handle that reads the same counts, for whoever does not hold the
    /// inbox.
    #[must_use]
    pub fn stats_handle(&self) -> QueryStatsHandle {
        QueryStatsHandle(Arc::clone(&self.counters))
    }
}

/// Reads the counts of one endpoint's query hook ([`QueryInbox::stats`]).
#[derive(Clone, Debug)]
pub struct QueryStatsHandle(Arc<Counters>);

impl QueryStatsHandle {
    /// What the hook counted so far.
    #[must_use]
    pub fn stats(&self) -> QueryStats {
        self.0.snapshot()
    }
}

/// The socket a server endpoint reads through: the library's own socket,
/// with the queries taken out.
#[derive(Debug)]
pub(crate) struct QuerySocket {
    inner: Arc<dyn AsyncUdpSocket>,
    queries: mpsc::Sender<ServerQuery>,
    counters: Arc<Counters>,
}

impl QuerySocket {
    /// Wraps `inner`; the queries go to the returned inbox.
    pub(crate) fn wrap(inner: Arc<dyn AsyncUdpSocket>) -> (Arc<Self>, QueryInbox) {
        let (sender, receiver) = mpsc::channel(QUERY_QUEUE);
        let counters = Arc::new(Counters::default());
        (
            Arc::new(Self {
                inner,
                queries: sender,
                counters: Arc::clone(&counters),
            }),
            QueryInbox {
                queries: receiver,
                counters,
            },
        )
    }

    /// Queues one query datagram, unless the queue is full.
    fn offer(&self, datagram: &[u8], meta: &RecvMeta) {
        if datagram.len() > MAX_QUERY_DATAGRAM {
            Counters::add(&self.counters.oversized);
            return;
        }
        // The permit first: a query that is dropped costs no allocation.
        match self.queries.try_reserve() {
            Ok(permit) => {
                Counters::add(&self.counters.queued);
                permit.send(ServerQuery {
                    datagram: datagram.into(),
                    source: meta.addr,
                    local_ip: meta.dst_ip,
                    socket: Arc::clone(&self.inner),
                    counters: Arc::clone(&self.counters),
                });
            }
            Err(mpsc::error::TrySendError::Full(())) => {
                Counters::add(&self.counters.queue_full);
            }
            // Nobody listens for queries: they are dropped.
            Err(mpsc::error::TrySendError::Closed(())) => {}
        }
    }

    /// Takes the queries out of the first `count` entries of a batch the
    /// inner socket read, and returns how many entries are left for the
    /// library, moved to the front in their order.
    fn filter(&self, bufs: &mut [IoSliceMut<'_>], meta: &mut [RecvMeta], count: usize) -> usize {
        let count = count.min(bufs.len()).min(meta.len());
        let mut kept = 0;
        for index in 0..count {
            let entry = meta[index];
            let len = entry.len.min(bufs[index].len());
            let take = {
                let data = &bufs[index][..len];
                if !is_request(data) {
                    // A coalesced batch can hold queries after a packet;
                    // they are offered and the batch stays whole.
                    if entry.stride > 0 && entry.stride < len {
                        for segment in data.chunks(entry.stride).skip(1) {
                            if is_request(segment) {
                                self.offer(segment, &entry);
                            }
                        }
                    }
                    false
                } else if entry.stride == 0 || entry.stride >= len {
                    self.offer(data, &entry);
                    true
                } else {
                    let mut all = true;
                    for segment in data.chunks(entry.stride) {
                        if is_request(segment) {
                            self.offer(segment, &entry);
                        } else {
                            all = false;
                        }
                    }
                    all
                }
            };
            if take {
                continue;
            }
            if kept != index {
                bufs.swap(kept, index);
                meta[kept] = entry;
            }
            kept += 1;
        }
        kept
    }
}

impl AsyncUdpSocket for QuerySocket {
    fn create_io_poller(self: Arc<Self>) -> Pin<Box<dyn UdpPoller>> {
        Arc::clone(&self.inner).create_io_poller()
    }

    fn try_send(&self, transmit: &Transmit<'_>) -> io::Result<()> {
        self.inner.try_send(transmit)
    }

    fn poll_recv(
        &self,
        cx: &mut Context<'_>,
        bufs: &mut [IoSliceMut<'_>],
        meta: &mut [RecvMeta],
    ) -> Poll<io::Result<usize>> {
        for _ in 0..MAX_QUERY_ONLY_READS {
            match self.inner.poll_recv(cx, bufs, meta) {
                Poll::Ready(Ok(count)) => {
                    let kept = self.filter(bufs, meta, count);
                    if kept > 0 {
                        return Poll::Ready(Ok(kept));
                    }
                }
                other => return other,
            }
        }
        // Only queries for a while: let the runtime run something else,
        // then come back.
        cx.waker().wake_by_ref();
        Poll::Pending
    }

    fn local_addr(&self) -> io::Result<SocketAddr> {
        self.inner.local_addr()
    }

    fn max_transmit_segments(&self) -> usize {
        self.inner.max_transmit_segments()
    }

    fn max_receive_segments(&self) -> usize {
        self.inner.max_receive_segments()
    }

    fn may_fragment(&self) -> bool {
        self.inner.may_fragment()
    }
}

/// What the client knows of the key of the server it asks, and so what a
/// reply has to be signed with to count.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QueryKey<'a> {
    /// Nothing: a reply counts whoever signed it, and is unverified.
    Unknown,
    /// The key pinned for the server: a reply counts when it names this key
    /// and the signature holds under it.
    Pinned(&'a PublicKey),
    /// The hash of the key, as a join code names it: a reply counts when
    /// the key it names has this hash and the signature holds under that
    /// key.
    Hash(&'a KeyHash),
}

/// What a server answered to [`query_server`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QueryAnswer {
    /// What the reply says.
    pub info: QueryInfo,
    /// From the request to the reply.
    pub round_trip: Duration,
    /// Whether the reply was signed by the key the caller knew, whole or by
    /// its hash. With [`QueryKey::Unknown`] it is not: anyone on the path
    /// could have written the reply, key and signature included.
    pub verified: bool,
}

/// Why [`query_server`] has no answer.
#[derive(Debug, Error)]
pub enum ServerQueryError {
    /// No reply within the time given. A server whose operator switched
    /// the query off, one that rate-limits this source, and a server that
    /// is not there look the same.
    #[error("the server did not answer the query in time")]
    Timeout,
    /// Replies with the token arrived, but none was signed by the key the
    /// caller knew, whole or by its hash: someone else answered for the
    /// server.
    #[error("a reply arrived that the expected key did not sign")]
    BadSignature,
    /// The operating system reported that nothing listens at the address.
    #[error("nothing listens at the server's address")]
    Unreachable,
    /// The socket could not be used.
    #[error("the query could not be sent: {0}")]
    Io(#[from] io::Error),
}

/// Sends one query to `server` and waits at most `timeout` for its reply.
///
/// `token` ties the reply to this request: choose it at random. A reply
/// names the key it is signed with; one whose signature does not hold
/// under that key is skipped. With `key` other than [`QueryKey::Unknown`]
/// a reply counts only when the key it names is the pinned one, or has the
/// hash, and replies of another key are skipped. The request is padded to
/// the protocol's 512 bytes. Every datagram that is not a reply with the
/// token is ignored; the wait ends at `timeout` whatever arrives.
///
/// # Errors
///
/// A [`ServerQueryError`].
pub async fn query_server(
    server: SocketAddr,
    token: [u8; TOKEN_LEN],
    key: QueryKey<'_>,
    timeout: Duration,
) -> Result<QueryAnswer, ServerQueryError> {
    let local = if server.is_ipv4() {
        SocketAddr::from((Ipv4Addr::UNSPECIFIED, 0))
    } else {
        SocketAddr::from((Ipv6Addr::UNSPECIFIED, 0))
    };
    let socket = crate::socket::plain(local)?;
    socket.set_nonblocking(true)?;
    let socket = tokio::net::UdpSocket::from_std(socket)?;
    socket.connect(server).await?;
    let started = tokio::time::Instant::now();
    let deadline = started + timeout;
    let request = QueryRequest { token }.encode();
    socket.send(&request).await?;
    // Room for any datagram: Windows does not cut one that is too long for
    // the buffer but fails the call, and a stranger's long datagram must
    // not end the query.
    let mut buffer = vec![0_u8; usize::from(u16::MAX)];
    let mut forged = false;
    loop {
        let received = match tokio::time::timeout_at(deadline, socket.recv(&mut buffer)).await {
            Err(_) => {
                return Err(if forged {
                    ServerQueryError::BadSignature
                } else {
                    ServerQueryError::Timeout
                });
            }
            Ok(Err(error)) if error.kind() == io::ErrorKind::ConnectionReset => {
                return Err(ServerQueryError::Unreachable);
            }
            Ok(Err(error)) => return Err(ServerQueryError::Io(error)),
            Ok(Ok(received)) => received,
        };
        // Twice the longest reply leaves room for the fields of a later
        // version; what is longer is no reply.
        let Some(datagram) = buffer
            .get(..received)
            .filter(|datagram| datagram.len() <= 2 * MAX_REPLY_LEN)
        else {
            continue;
        };
        let Ok(reply) = QueryReply::decode(datagram) else {
            continue;
        };
        if reply.token != token {
            continue;
        }
        // The signature holds under the key the reply names, or the reply
        // says nothing.
        let signer = PublicKey::from_bytes(&reply.info.server_key).ok();
        let signature = Signature::from_bytes(reply.signature);
        let Some(signer) =
            signer.filter(|signer| signer.verify(&reply.signed_bytes(), &signature).is_ok())
        else {
            forged |= key != QueryKey::Unknown;
            continue;
        };
        let verified = match key {
            QueryKey::Unknown => false,
            QueryKey::Pinned(pinned) => *pinned == signer,
            QueryKey::Hash(hash) => hash.matches(&signer),
        };
        if key != QueryKey::Unknown && !verified {
            forged = true;
            continue;
        }
        return Ok(QueryAnswer {
            info: reply.info,
            round_trip: started.elapsed(),
            verified,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use parties_proto::query::{MIN_REQUEST_LEN, REQUEST_MAGIC};

    #[derive(Debug)]
    struct NoSocket;

    impl AsyncUdpSocket for NoSocket {
        fn create_io_poller(self: Arc<Self>) -> Pin<Box<dyn UdpPoller>> {
            unreachable!("not polled in these tests")
        }
        fn try_send(&self, _: &Transmit<'_>) -> io::Result<()> {
            Ok(())
        }
        fn poll_recv(
            &self,
            _: &mut Context<'_>,
            _: &mut [IoSliceMut<'_>],
            _: &mut [RecvMeta],
        ) -> Poll<io::Result<usize>> {
            Poll::Pending
        }
        fn local_addr(&self) -> io::Result<SocketAddr> {
            Ok(SocketAddr::from(([127, 0, 0, 1], 1)))
        }
    }

    fn meta(len: usize, stride: usize) -> RecvMeta {
        RecvMeta {
            addr: SocketAddr::from(([192, 0, 2, 1], 4000)),
            len,
            stride,
            ecn: None,
            dst_ip: None,
        }
    }

    fn query() -> Vec<u8> {
        QueryRequest { token: [1; 4] }.encode().to_vec()
    }

    #[test]
    fn queries_are_taken_out_and_packets_keep_their_order() {
        let (socket, mut inbox) = QuerySocket::wrap(Arc::new(NoSocket));
        let mut storage = [
            vec![0x40; 1200],
            query(),
            vec![0x41; 1200],
            query(),
            vec![0x42; 100],
        ];
        let lens: Vec<usize> = storage.iter().map(Vec::len).collect();
        let mut metas: Vec<RecvMeta> = lens.iter().map(|&len| meta(len, len)).collect();
        let mut bufs: Vec<IoSliceMut<'_>> = storage
            .iter_mut()
            .map(|buffer| IoSliceMut::new(buffer))
            .collect();
        let kept = socket.filter(&mut bufs, &mut metas, 5);
        assert_eq!(kept, 3);
        assert_eq!(bufs[0][0], 0x40);
        assert_eq!(bufs[1][0], 0x41);
        assert_eq!(bufs[2][0], 0x42);
        assert_eq!(metas[2].len, 100);
        assert_eq!(inbox.stats().queued, 2);
        let first = inbox.queries.try_recv().expect("queued");
        assert!(first.datagram().starts_with(&REQUEST_MAGIC));
        assert_eq!(first.source(), SocketAddr::from(([192, 0, 2, 1], 4000)));
    }

    #[test]
    fn a_coalesced_batch_of_queries_goes_whole_and_a_mixed_one_stays() {
        let (socket, inbox) = QuerySocket::wrap(Arc::new(NoSocket));
        let mut only = [query(), query(), query()].concat();
        let mut mixed = [vec![0x40; MIN_REQUEST_LEN], query()].concat();
        let mut metas = vec![
            meta(only.len(), MIN_REQUEST_LEN),
            meta(mixed.len(), MIN_REQUEST_LEN),
        ];
        let mut bufs = vec![IoSliceMut::new(&mut only), IoSliceMut::new(&mut mixed)];
        let kept = socket.filter(&mut bufs, &mut metas, 2);
        assert_eq!(kept, 1);
        assert_eq!(bufs[0][0], 0x40);
        assert_eq!(inbox.stats().queued, 4);
    }

    #[test]
    fn the_queue_is_bounded_and_long_datagrams_are_dropped() {
        let (socket, inbox) = QuerySocket::wrap(Arc::new(NoSocket));
        let entry = meta(MIN_REQUEST_LEN, MIN_REQUEST_LEN);
        for _ in 0..QUERY_QUEUE + 10 {
            socket.offer(&query(), &entry);
        }
        let mut long = query();
        long.resize(MAX_QUERY_DATAGRAM + 1, 0);
        socket.offer(&long, &entry);
        let stats = inbox.stats();
        assert_eq!(stats.queued, QUERY_QUEUE as u64);
        assert_eq!(stats.queue_full, 10);
        assert_eq!(stats.oversized, 1);
    }

    #[test]
    fn a_reply_longer_than_its_request_is_not_sent() {
        let (socket, mut inbox) = QuerySocket::wrap(Arc::new(NoSocket));
        socket.offer(&query(), &meta(MIN_REQUEST_LEN, MIN_REQUEST_LEN));
        let query = inbox.queries.try_recv().expect("queued");
        assert!(matches!(
            query.reply(&[0; MIN_REQUEST_LEN + 1]),
            Err(QueryReplyError::LongerThanRequest { .. })
        ));
        assert!(query.reply(&[0; 100]).is_ok());
        let stats = inbox.stats();
        assert_eq!((stats.replied, stats.reply_failed), (1, 1));
    }
}
