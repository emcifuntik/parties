//! Server query 2 (`docs/architecture/03-protocol-v2.md` section 8): one
//! UDP datagram to the server's port, answered by one datagram, with no
//! QUIC connection and no encryption. A server browser needs nothing else.
//!
//! The request, all of it:
//!
//! ```text
//! offset  length
//!      0       8  magic  C0 'P' 'A' 'R' 'T' 'Y' 'Q' '2'
//!      8       4  token, chosen by the client
//!     12     500  padding, zero; a receiver ignores it
//! ```
//!
//! The reply, integers little-endian:
//!
//! ```text
//! offset  length
//!      0       4  marker 'P' 'Q' 'R' '2'
//!      4       4  token, as received
//!      8      32  the server's public key (Ed25519)
//!     40       1  flags: bit 0 FULL, bit 1 REQUIRES_JOIN_CREDENTIAL
//!     41       1  protocol major version
//!     42       2  lowest protocol minor version the server serves
//!     44       2  highest protocol minor version the server speaks
//!     46       4  user count: sessions signed in        (0 without FULL)
//!     50       4  capacity: sessions admitted, 0 for no limit (0 without FULL)
//!     54       2  n, the length of the name in bytes, at most 256
//!     56       n  name, UTF-8
//!   56+n     ...  fields of a later minor version; ignored, but signed
//!    end      64  Ed25519 signature
//! ```
//!
//! The signature is made with the server identity key over
//! [`SIGNATURE_LABEL`], a zero byte, the token and the fields: everything
//! between the marker and the signature. [`QueryInfo::signed_bytes`] and
//! [`QueryReply::signed_bytes`] give exactly those bytes; this crate does
//! not sign or verify. The reply names the key it is signed with, so that a
//! client which knows the key only by the hash a join code carries can
//! check both: that the key has that hash, and that the signature holds
//! under it. A client that has pinned the server's key checks that the
//! reply names that key and that the signature holds. Either way a third
//! party cannot make up lobby information for a server the client knows by
//! its key or by its hash.
//!
//! Rules:
//!
//! - **Size.** A request shorter than [`MIN_REQUEST_LEN`] is not answered,
//!   and a reply is at most [`MAX_REPLY_LEN`] bytes, which is less: the
//!   server never sends more than it was sent.
//! - **Not QUIC.** The first byte of the magic has the form of a QUIC long
//!   header and the next four are no QUIC version, so the socket wrapper
//!   can tell a query from a packet of a connection by [`is_request`].
//! - **Privacy.** The operator's setting decides what a reply says:
//!   [`QueryInfo::restricted_to`].
//!
//! # Example
//!
//! ```
//! use parties_proto::query::{QueryFlags, QueryInfo, QueryReply, QueryRequest};
//!
//! let request = QueryRequest { token: *b"\x01\x02\x03\x04" };
//! let datagram = request.encode();
//!
//! // The server: read the request, fill in the reply, sign it.
//! let received = QueryRequest::decode(&datagram)?;
//! let info = QueryInfo {
//!     server_key: [9; 32],
//!     flags: QueryFlags::FULL,
//!     protocol_major: 2,
//!     protocol_minor_min: 0,
//!     protocol_minor_max: 0,
//!     users: 12,
//!     capacity: 100,
//!     name: "Friday Night".to_owned(),
//! };
//! let to_sign = info.signed_bytes(received.token)?;
//! # let sign = |_: &[u8]| [7; 64];
//! let signature: [u8; 64] = sign(&to_sign);
//! let reply = info.encode_reply(received.token, &signature)?;
//! assert!(reply.len() <= datagram.len());
//!
//! // The client: decode, check the token, verify the signature over the
//! // same bytes.
//! let decoded = QueryReply::decode(&reply)?;
//! assert_eq!(decoded.token, request.token);
//! assert_eq!(decoded.info, info);
//! assert_eq!(decoded.signed_bytes(), to_sign);
//! # Ok::<(), parties_proto::query::QueryError>(())
//! ```

use thiserror::Error;

use crate::media::flags_type;
use crate::v2::QueryVisibility;

/// The eight bytes a request starts with.
pub const REQUEST_MAGIC: [u8; 8] = [0xC0, b'P', b'A', b'R', b'T', b'Y', b'Q', b'2'];

/// The four bytes a reply starts with.
pub const REPLY_MARKER: [u8; 4] = *b"PQR2";

/// The length of the token, in bytes.
pub const TOKEN_LEN: usize = 4;

/// The shortest request a server answers, and the length of the request a
/// client sends.
pub const MIN_REQUEST_LEN: usize = 512;

/// The length of the Ed25519 signature that ends a reply.
pub const SIGNATURE_LEN: usize = 64;

/// The label the signed bytes start with. It keeps a signature of a query
/// reply from being taken for any other signature of the server identity
/// key.
pub const SIGNATURE_LABEL: &[u8] = b"parties-server-query-v2";

/// The longest server name a reply carries, in bytes: 64 characters of four
/// bytes each.
pub const MAX_NAME_LEN: usize = 256;

/// The length of the server's public key in a reply.
pub const SERVER_KEY_LEN: usize = 32;

/// The length of the fields of a reply before the name.
const FIXED_FIELDS_LEN: usize = SERVER_KEY_LEN + 16;

/// The offset of the fields in a reply: after the marker and the token.
const FIELDS_AT: usize = REPLY_MARKER.len() + TOKEN_LEN;

/// The longest reply this version sends.
pub const MAX_REPLY_LEN: usize = FIELDS_AT + FIXED_FIELDS_LEN + MAX_NAME_LEN + SIGNATURE_LEN;

// A reply is never longer than the request it answers.
const _: () = assert!(MAX_REPLY_LEN <= MIN_REQUEST_LEN);

/// Why a datagram is not a query or a reply, or cannot be made into one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum QueryError {
    /// The datagram does not start with the magic of a request or the
    /// marker of a reply.
    #[error("the datagram is not a server query")]
    NotAQuery,
    /// A request is shorter than [`MIN_REQUEST_LEN`]. It is not answered,
    /// so that a reply is never longer than what it answers.
    #[error("a query of {len} bytes is shorter than 512 and is not answered")]
    RequestTooShort {
        /// The length of the datagram.
        len: usize,
    },
    /// A reply ends inside its fields or has no room for the signature.
    #[error("the reply is cut short")]
    Truncated,
    /// The name is longer than [`MAX_NAME_LEN`] bytes.
    #[error("a server name of {len} bytes is longer than 256")]
    NameTooLong {
        /// The length of the name in bytes.
        len: usize,
    },
    /// The name is not UTF-8.
    #[error("the server name is not UTF-8")]
    NameNotUtf8,
}

/// Whether a datagram that arrived on the server's port is a query and not
/// a packet of a QUIC connection: it starts with [`REQUEST_MAGIC`].
#[must_use]
pub fn is_request(datagram: &[u8]) -> bool {
    datagram.starts_with(&REQUEST_MAGIC)
}

/// A query: the token the reply has to echo.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct QueryRequest {
    /// Chosen by the client, at random. It ties a reply to this request.
    pub token: [u8; TOKEN_LEN],
}

impl QueryRequest {
    /// The datagram a client sends: magic, token, and zeros up to
    /// [`MIN_REQUEST_LEN`].
    #[must_use]
    pub fn encode(&self) -> [u8; MIN_REQUEST_LEN] {
        let mut datagram = [0; MIN_REQUEST_LEN];
        datagram[..REQUEST_MAGIC.len()].copy_from_slice(&REQUEST_MAGIC);
        datagram[REQUEST_MAGIC.len()..REQUEST_MAGIC.len() + TOKEN_LEN].copy_from_slice(&self.token);
        datagram
    }

    /// Reads a request. The padding is not looked at.
    ///
    /// # Errors
    ///
    /// [`QueryError::NotAQuery`] for a datagram that is something else, and
    /// [`QueryError::RequestTooShort`] for a query the server does not
    /// answer.
    pub fn decode(datagram: &[u8]) -> Result<Self, QueryError> {
        let rest = datagram
            .strip_prefix(&REQUEST_MAGIC)
            .ok_or(QueryError::NotAQuery)?;
        if datagram.len() < MIN_REQUEST_LEN {
            return Err(QueryError::RequestTooShort {
                len: datagram.len(),
            });
        }
        let (token, _padding) =
            rest.split_first_chunk::<TOKEN_LEN>()
                .ok_or(QueryError::RequestTooShort {
                    len: datagram.len(),
                })?;
        Ok(Self { token: *token })
    }
}

flags_type! {
    /// The `flags` byte of a reply.
    QueryFlags {
        /// Bit 0: the operator shows everything. The user count, the
        /// capacity and [`QueryFlags::REQUIRES_JOIN_CREDENTIAL`] mean what
        /// they say; without this flag they are zero and say nothing.
        FULL = 0;
        /// Bit 1: a new identity needs a join credential to become a
        /// member: a password or a join code.
        REQUIRES_JOIN_CREDENTIAL = 1;
    }
}

/// What a reply says about the server: its fields.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct QueryInfo {
    /// The public key of the server: the key the reply is signed with.
    /// Nothing vouches for it by itself: a client holds it against a pin or
    /// against the hash of a join code before it believes the reply.
    pub server_key: [u8; SERVER_KEY_LEN],
    /// The flags.
    pub flags: QueryFlags,
    /// The major version of the protocol the server speaks: the one its
    /// ALPN token names.
    pub protocol_major: u8,
    /// The lowest minor version of a client the server serves.
    pub protocol_minor_min: u16,
    /// The highest minor version the server speaks.
    pub protocol_minor_max: u16,
    /// How many sessions are signed in. 0 without [`QueryFlags::FULL`].
    pub users: u32,
    /// How many sessions the server admits; 0 for no limit, and without
    /// [`QueryFlags::FULL`].
    pub capacity: u32,
    /// The display name of the server, at most [`MAX_NAME_LEN`] bytes.
    pub name: String,
}

impl QueryInfo {
    /// What the operator's setting lets a reply say: nothing at all for
    /// `OFF` (and for a value this version does not know), the name and the
    /// versions for `BASIC`, everything for `FULL`.
    #[must_use]
    pub fn restricted_to(self, visibility: QueryVisibility) -> Option<Self> {
        match visibility {
            QueryVisibility::Unspecified | QueryVisibility::Off => None,
            QueryVisibility::Basic => Some(Self {
                flags: QueryFlags::EMPTY,
                users: 0,
                capacity: 0,
                ..self
            }),
            QueryVisibility::Full => Some(Self {
                flags: self.flags | QueryFlags::FULL,
                ..self
            }),
        }
    }

    /// The length of the fields on the wire.
    fn fields_len(&self) -> usize {
        FIXED_FIELDS_LEN + self.name.len()
    }

    /// Appends the fields to `dst`.
    fn encode_fields(&self, dst: &mut Vec<u8>) -> Result<(), QueryError> {
        let name_len = u16::try_from(self.name.len())
            .ok()
            .filter(|len| usize::from(*len) <= MAX_NAME_LEN)
            .ok_or(QueryError::NameTooLong {
                len: self.name.len(),
            })?;
        dst.extend_from_slice(&self.server_key);
        dst.push(self.flags.bits());
        dst.push(self.protocol_major);
        dst.extend_from_slice(&self.protocol_minor_min.to_le_bytes());
        dst.extend_from_slice(&self.protocol_minor_max.to_le_bytes());
        dst.extend_from_slice(&self.users.to_le_bytes());
        dst.extend_from_slice(&self.capacity.to_le_bytes());
        dst.extend_from_slice(&name_len.to_le_bytes());
        dst.extend_from_slice(self.name.as_bytes());
        Ok(())
    }

    /// The bytes the server signs for a reply to the request with `token`:
    /// [`SIGNATURE_LABEL`], a zero byte, the token, the fields.
    ///
    /// # Errors
    ///
    /// [`QueryError::NameTooLong`].
    pub fn signed_bytes(&self, token: [u8; TOKEN_LEN]) -> Result<Vec<u8>, QueryError> {
        let mut signed =
            Vec::with_capacity(SIGNATURE_LABEL.len() + 1 + TOKEN_LEN + self.fields_len());
        signed.extend_from_slice(SIGNATURE_LABEL);
        signed.push(0);
        signed.extend_from_slice(&token);
        self.encode_fields(&mut signed)?;
        Ok(signed)
    }

    /// The reply datagram: marker, token, fields, and `signature`, which
    /// the caller made over [`QueryInfo::signed_bytes`] for the same token.
    /// It is at most [`MAX_REPLY_LEN`] bytes, less than any request that is
    /// answered.
    ///
    /// # Errors
    ///
    /// [`QueryError::NameTooLong`].
    pub fn encode_reply(
        &self,
        token: [u8; TOKEN_LEN],
        signature: &[u8; SIGNATURE_LEN],
    ) -> Result<Vec<u8>, QueryError> {
        let mut reply = Vec::with_capacity(FIELDS_AT + self.fields_len() + SIGNATURE_LEN);
        reply.extend_from_slice(&REPLY_MARKER);
        reply.extend_from_slice(&token);
        self.encode_fields(&mut reply)?;
        reply.extend_from_slice(signature);
        Ok(reply)
    }
}

/// A reply as a client received it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QueryReply<'a> {
    /// The token the server echoed. A client drops a reply whose token is
    /// not the one it sent.
    pub token: [u8; TOKEN_LEN],
    /// What the reply says.
    pub info: QueryInfo,
    /// The signature. It is not verified here.
    pub signature: [u8; SIGNATURE_LEN],
    /// The token and the fields as they arrived, with fields this version
    /// does not know: the part of the datagram the signature covers.
    covered: &'a [u8],
}

impl<'a> QueryReply<'a> {
    /// Reads a reply. Never panics. Bytes between the name and the
    /// signature are fields of a later version: they are skipped, and they
    /// stay under the signature.
    ///
    /// # Errors
    ///
    /// [`QueryError::NotAQuery`] for a datagram that is something else;
    /// [`QueryError::Truncated`], [`QueryError::NameTooLong`] or
    /// [`QueryError::NameNotUtf8`] for a reply that is malformed.
    pub fn decode(datagram: &'a [u8]) -> Result<Self, QueryError> {
        let rest = datagram
            .strip_prefix(&REPLY_MARKER)
            .ok_or(QueryError::NotAQuery)?;
        let (covered, signature) = rest
            .split_last_chunk::<SIGNATURE_LEN>()
            .ok_or(QueryError::Truncated)?;
        let (token, fields) = covered
            .split_first_chunk::<TOKEN_LEN>()
            .ok_or(QueryError::Truncated)?;
        let (server_key, fields) = fields
            .split_first_chunk::<SERVER_KEY_LEN>()
            .ok_or(QueryError::Truncated)?;
        let (fixed, rest) = fields
            .split_first_chunk::<{ FIXED_FIELDS_LEN - SERVER_KEY_LEN }>()
            .ok_or(QueryError::Truncated)?;
        let [
            flags,
            major,
            min0,
            min1,
            max0,
            max1,
            u0,
            u1,
            u2,
            u3,
            c0,
            c1,
            c2,
            c3,
            n0,
            n1,
        ] = *fixed;
        let name_len = usize::from(u16::from_le_bytes([n0, n1]));
        if name_len > MAX_NAME_LEN {
            return Err(QueryError::NameTooLong { len: name_len });
        }
        let name = rest.get(..name_len).ok_or(QueryError::Truncated)?;
        let name = core::str::from_utf8(name).map_err(|_| QueryError::NameNotUtf8)?;
        Ok(Self {
            token: *token,
            info: QueryInfo {
                server_key: *server_key,
                flags: QueryFlags::from_bits_truncate(flags),
                protocol_major: major,
                protocol_minor_min: u16::from_le_bytes([min0, min1]),
                protocol_minor_max: u16::from_le_bytes([max0, max1]),
                users: u32::from_le_bytes([u0, u1, u2, u3]),
                capacity: u32::from_le_bytes([c0, c1, c2, c3]),
                name: name.to_owned(),
            },
            signature: *signature,
            covered,
        })
    }

    /// The bytes the signature is verified over: [`SIGNATURE_LABEL`], a
    /// zero byte, then the token and the fields exactly as they arrived.
    #[must_use]
    pub fn signed_bytes(&self) -> Vec<u8> {
        let mut signed = Vec::with_capacity(SIGNATURE_LABEL.len() + 1 + self.covered.len());
        signed.extend_from_slice(SIGNATURE_LABEL);
        signed.push(0);
        signed.extend_from_slice(self.covered);
        signed
    }
}
