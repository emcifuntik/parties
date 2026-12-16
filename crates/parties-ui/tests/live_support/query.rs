//! A scripted peer for the server query: a UDP socket on the loopback
//! interface that a test reads queries from and answers as it likes.
//!
//! The real server answers a query the way a server does
//! ([`super::real::RealServer`]). This one answers the way a test tells
//! it: late, twice, from another socket, with a name no server would
//! have, or not at all.

use core::net::SocketAddr;
use core::time::Duration;
use std::sync::Arc;

use parties_identity::{Host, PublicKey, SigningKey};
use parties_proto::query::{QueryFlags, QueryInfo, QueryRequest, TOKEN_LEN};
use parties_store::PartyAddress;
use tokio::net::UdpSocket;

use super::{key, soon};

/// A socket that is asked, and the key it signs its answers with.
pub struct QueryPeer {
    socket: Arc<UdpSocket>,
    pub address: SocketAddr,
    pub key: SigningKey,
}

/// One query as it arrived.
pub struct Asked {
    /// The token the answer has to repeat.
    pub token: [u8; TOKEN_LEN],
    /// Where the query came from.
    pub from: SocketAddr,
    /// The whole datagram.
    pub datagram: Vec<u8>,
}

/// What a server that shows everything says: `users` signed in, room for
/// 32, no join credential needed. The key it names is the one that signs
/// it ([`signed_reply`]).
pub fn info(name: &str, users: u32) -> QueryInfo {
    QueryInfo {
        server_key: [0; 32],
        flags: QueryFlags::FULL,
        protocol_major: 2,
        protocol_minor_min: 0,
        protocol_minor_max: 0,
        users,
        capacity: 32,
        name: name.to_owned(),
    }
}

impl QueryPeer {
    /// A peer on a loopback port the system picks, with the key of
    /// `seed`.
    pub async fn bind(seed: u8) -> Self {
        Self::bind_at(SocketAddr::from(([127, 0, 0, 1], 0)), seed).await
    }

    /// A peer at `at`, with the key of `seed`.
    pub async fn bind_at(at: SocketAddr, seed: u8) -> Self {
        let socket = UdpSocket::bind(at).await.expect("a loopback socket");
        let address = socket.local_addr().expect("the bound address");
        Self {
            socket: Arc::new(socket),
            address,
            key: key(seed),
        }
    }

    /// The key a client pins for this peer.
    pub fn public_key(&self) -> PublicKey {
        self.key.public_key()
    }

    /// Where the peer is reached, as the client database writes it.
    pub fn party_address(&self) -> PartyAddress {
        let host = Host::from_ip(self.address.ip()).expect("a loopback address");
        PartyAddress::new(host, self.address.port()).expect("a port")
    }

    /// The next query, however long the test's step allows it to take.
    pub async fn asked(&self) -> Asked {
        soon(self.next()).await
    }

    /// The next query, if one arrives within `wait`.
    pub async fn asked_within(&self, wait: Duration) -> Option<Asked> {
        tokio::time::timeout(wait, self.next()).await.ok()
    }

    /// Takes the queries that have arrived and that the test did not look
    /// at, and those that are on their way.
    pub async fn drain(&self) {
        while self
            .asked_within(Duration::from_millis(150))
            .await
            .is_some()
        {}
    }

    async fn next(&self) -> Asked {
        let mut buffer = [0_u8; 4096];
        loop {
            // A reply that found its socket closed comes back as an error
            // of this socket on some systems: that is not a query.
            let Ok((len, from)) = self.socket.recv_from(&mut buffer).await else {
                continue;
            };
            let datagram = buffer[..len].to_vec();
            let Ok(request) = QueryRequest::decode(&datagram) else {
                continue;
            };
            return Asked {
                token: request.token,
                from,
                datagram,
            };
        }
    }

    /// A reply to the query with `token` that says `info`, signed with
    /// the peer's key.
    pub fn reply(&self, token: [u8; TOKEN_LEN], info: &QueryInfo) -> Vec<u8> {
        signed_reply(&self.key, token, info)
    }

    /// Sends a datagram from the peer's socket.
    pub async fn send(&self, datagram: &[u8], to: SocketAddr) {
        // A client that has closed its socket is not there to take it.
        let _ = self.socket.send_to(datagram, to).await;
    }

    /// Answers `asked` with `info`.
    pub async fn answer(&self, asked: &Asked, info: &QueryInfo) {
        self.send(&self.reply(asked.token, info), asked.from).await;
    }
}

/// A reply signed with `key`, which names that key as the server's.
pub fn signed_reply(key: &SigningKey, token: [u8; TOKEN_LEN], info: &QueryInfo) -> Vec<u8> {
    let info = QueryInfo {
        server_key: *key.public_key().as_bytes(),
        ..info.clone()
    };
    let signed = info.signed_bytes(token).expect("the name fits");
    info.encode_reply(token, &key.sign(&signed).to_bytes())
        .expect("the name fits")
}
