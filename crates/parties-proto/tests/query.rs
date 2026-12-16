//! Server query 2 (section 8): the bytes of the request and of the reply,
//! the bytes the server signs, and what a hostile datagram gets.

mod common;

use common::hex;
use parties_proto::query::{
    self, MAX_NAME_LEN, MAX_REPLY_LEN, MIN_REQUEST_LEN, QueryError, QueryFlags, QueryInfo,
    QueryReply, QueryRequest, REPLY_MARKER, REQUEST_MAGIC, SIGNATURE_LABEL, SIGNATURE_LEN,
    TOKEN_LEN,
};
use parties_proto::v2::QueryVisibility;
use parties_proto::version;

const TOKEN: [u8; 4] = [0xDE, 0xAD, 0xBE, 0xEF];

/// A stand-in for an Ed25519 signature: this crate does not sign.
fn signature(seed: u8) -> [u8; SIGNATURE_LEN] {
    core::array::from_fn(|index| seed.wrapping_add(u8::try_from(index).expect("below 64")))
}

/// The key a reply names, as it would be the server's public key.
const KEY: [u8; 32] = [0x5A; 32];

fn info() -> QueryInfo {
    QueryInfo {
        server_key: KEY,
        flags: QueryFlags::FULL | QueryFlags::REQUIRES_JOIN_CREDENTIAL,
        protocol_major: 2,
        protocol_minor_min: 0,
        protocol_minor_max: 1,
        users: 12,
        capacity: 500,
        name: "Friday Night".to_owned(),
    }
}

#[test]
fn the_constants_are_pinned() {
    assert_eq!(
        REQUEST_MAGIC,
        [0xC0, 0x50, 0x41, 0x52, 0x54, 0x59, 0x51, 0x32]
    );
    assert_eq!(&REQUEST_MAGIC[1..], b"PARTYQ2");
    assert_eq!(&REPLY_MARKER, b"PQR2");
    assert_eq!(TOKEN_LEN, 4);
    assert_eq!(MIN_REQUEST_LEN, 512);
    assert_eq!(SIGNATURE_LEN, 64);
    assert_eq!(SIGNATURE_LABEL, b"parties-server-query-v2");
    assert_eq!(MAX_NAME_LEN, 256);
    assert_eq!(MAX_REPLY_LEN, 4 + 4 + 32 + 16 + 256 + 64);
    // A reply is never longer than the request it answers.
    const { assert!(MAX_REPLY_LEN <= MIN_REQUEST_LEN) };
    // The first byte has the long-header form of QUIC, and the four bytes
    // after it are not a QUIC version a server speaks: "PART".
    assert_eq!(REQUEST_MAGIC[0] & 0x80, 0x80);
    assert_eq!(&REQUEST_MAGIC[1..5], b"PART");
    // The query differs from the one of protocol 1.x in its last byte.
    assert_ne!(
        REQUEST_MAGIC,
        [0xC0, b'P', b'A', b'R', b'T', b'Y', b'Q', b'1']
    );
}

#[test]
fn request_golden_bytes() {
    let datagram = QueryRequest { token: TOKEN }.encode();
    assert_eq!(datagram.len(), 512);
    assert_eq!(&datagram[..12], hex("c0 50 41 52 54 59 51 32 de ad be ef"));
    assert!(datagram[12..].iter().all(|byte| *byte == 0), "zero padding");

    assert!(query::is_request(&datagram));
    assert_eq!(
        QueryRequest::decode(&datagram),
        Ok(QueryRequest { token: TOKEN })
    );
    // The padding is not looked at, and a longer request is a request.
    let mut noisy = datagram.to_vec();
    noisy[12..].fill(0xFF);
    noisy.extend_from_slice(&[1; 700]);
    assert_eq!(
        QueryRequest::decode(&noisy),
        Ok(QueryRequest { token: TOKEN })
    );
}

#[test]
fn a_short_request_is_not_answered() {
    // The rule that keeps the server from amplifying: a reply is never
    // longer than what it answers, so a short request gets none.
    let datagram = QueryRequest { token: TOKEN }.encode();
    for len in [8, 11, 12, 100, 511] {
        assert!(query::is_request(&datagram[..len]));
        assert_eq!(
            QueryRequest::decode(&datagram[..len]),
            Err(QueryError::RequestTooShort { len })
        );
    }
    assert!(QueryRequest::decode(&datagram[..512]).is_ok());
}

#[test]
fn other_datagrams_are_not_queries() {
    for datagram in [
        &b""[..],
        &hex("c0")[..],
        // The query of protocol 1.x.
        &[&hex("c0 50 41 52 54 59 51 31")[..], &[0; 504]].concat(),
        // A QUIC version 1 Initial packet starts like this.
        &[&hex("c0 00 00 00 01 08")[..], &[0; 600]].concat(),
        // A reply is not a request.
        b"PQR2",
    ] {
        assert!(!query::is_request(datagram));
        assert_eq!(QueryRequest::decode(datagram), Err(QueryError::NotAQuery));
    }
}

#[test]
fn reply_golden_bytes() {
    let info = info();
    let signature = signature(0x40);
    let reply = info.encode_reply(TOKEN, &signature).expect("a short name");

    let fields = [
        // The server's key.
        &KEY[..],
        // flags 3: FULL and REQUIRES_JOIN_CREDENTIAL; major 2; minors 0
        // and 1; 12 users; capacity 500; a name of 12 bytes.
        &hex("03 02 0000 0100 0c000000 f4010000 0c00")[..],
        b"Friday Night",
    ]
    .concat();
    let golden = [&b"PQR2"[..], &TOKEN, &fields, &signature].concat();
    assert_eq!(reply, golden);
    assert_eq!(reply.len(), 8 + 32 + 16 + 12 + 64);
    assert!(reply.len() <= MIN_REQUEST_LEN);

    // What the server signs: the label, a zero byte, the token, the
    // fields. Not the marker, and not the signature.
    let signed = info.signed_bytes(TOKEN).expect("a short name");
    let expected = [&b"parties-server-query-v2"[..], &[0], &TOKEN, &fields].concat();
    assert_eq!(signed, expected);
    assert_eq!(signed.len(), 23 + 1 + 4 + 32 + 28);

    // The client reads the same values back and verifies over the same
    // bytes.
    let decoded = QueryReply::decode(&reply).expect("well-formed");
    assert_eq!(decoded.token, TOKEN);
    assert_eq!(decoded.info, info);
    assert_eq!(decoded.signature, signature);
    assert_eq!(decoded.signed_bytes(), signed);
    assert!(decoded.info.flags.contains(QueryFlags::FULL));
}

#[test]
fn the_signed_bytes_depend_on_every_field_and_on_the_token() {
    let base = info();
    let signed = base.signed_bytes(TOKEN).expect("fits");
    let changes: [fn(&mut QueryInfo); 8] = [
        |info| info.server_key[31] ^= 1,
        |info| info.flags = QueryFlags::FULL,
        |info| info.protocol_major = 3,
        |info| info.protocol_minor_min = 1,
        |info| info.protocol_minor_max = 2,
        |info| info.users = 13,
        |info| info.capacity = 501,
        |info| info.name.push('!'),
    ];
    for change in changes {
        let mut changed = base.clone();
        change(&mut changed);
        assert_ne!(changed.signed_bytes(TOKEN).expect("fits"), signed);
    }
    // A reply to another request has other signed bytes: a recorded reply
    // does not answer a new token.
    assert_ne!(
        base.signed_bytes([0xDE, 0xAD, 0xBE, 0xEE]).expect("fits"),
        signed
    );
}

#[test]
fn the_operators_setting_decides_what_a_reply_says() {
    let full = QueryInfo {
        flags: QueryFlags::REQUIRES_JOIN_CREDENTIAL,
        ..info()
    };
    // Off: no reply at all.
    assert_eq!(full.clone().restricted_to(QueryVisibility::Off), None);
    assert_eq!(
        full.clone().restricted_to(QueryVisibility::Unspecified),
        None
    );

    // Basic: the name and the versions. The counts and the flags are zero
    // and say nothing.
    let basic = full
        .clone()
        .restricted_to(QueryVisibility::Basic)
        .expect("a reply");
    assert_eq!(
        basic,
        QueryInfo {
            flags: QueryFlags::EMPTY,
            users: 0,
            capacity: 0,
            ..full.clone()
        }
    );
    assert_eq!(basic.name, "Friday Night");

    // Full: everything, marked as such.
    let shown = full
        .clone()
        .restricted_to(QueryVisibility::Full)
        .expect("a reply");
    assert_eq!(
        shown.flags,
        QueryFlags::FULL | QueryFlags::REQUIRES_JOIN_CREDENTIAL
    );
    assert_eq!((shown.users, shown.capacity), (12, 500));
}

#[test]
fn the_name_is_bounded() {
    // 64 characters of four bytes: the longest name a server can have.
    let longest = QueryInfo {
        name: "\u{1F389}".repeat(64),
        ..info()
    };
    let reply = longest
        .encode_reply(TOKEN, &signature(1))
        .expect("at the limit");
    assert_eq!(reply.len(), MAX_REPLY_LEN);
    assert_eq!(QueryReply::decode(&reply).expect("decodes").info, longest);

    let too_long = QueryInfo {
        name: "x".repeat(257),
        ..info()
    };
    assert_eq!(
        too_long.encode_reply(TOKEN, &signature(1)),
        Err(QueryError::NameTooLong { len: 257 })
    );
    assert_eq!(
        too_long.signed_bytes(TOKEN),
        Err(QueryError::NameTooLong { len: 257 })
    );

    // A hidden name is an empty name.
    let hidden = QueryInfo {
        name: String::new(),
        ..info()
    };
    let reply = hidden.encode_reply(TOKEN, &signature(1)).expect("fits");
    assert_eq!(reply.len(), 8 + 32 + 16 + 64);
    assert_eq!(QueryReply::decode(&reply).expect("decodes").info, hidden);
}

#[test]
fn fields_of_a_later_version_are_skipped_and_stay_signed() {
    let info = info();
    let signature = signature(9);
    let reply = info.encode_reply(TOKEN, &signature).expect("fits");
    // A later minor version appends a field behind the name.
    let split = reply.len() - SIGNATURE_LEN;
    let extended = [&reply[..split], &hex("aa bb cc")[..], &signature].concat();

    let decoded = QueryReply::decode(&extended).expect("still a reply");
    assert_eq!(decoded.info, info);
    assert_eq!(decoded.signature, signature);
    // The unknown field is under the signature: the bytes to verify are
    // the ones the newer server signed, not the ones this version knows.
    let known = info.signed_bytes(TOKEN).expect("fits");
    assert_eq!(
        decoded.signed_bytes(),
        [&known[..], &hex("aa bb cc")].concat()
    );

    // Reserved flag bits are ignored.
    let mut flagged = reply.clone();
    flagged[40] |= 0xF0;
    assert_eq!(QueryReply::decode(&flagged).expect("decodes").info, info);
}

#[test]
fn a_malformed_reply_is_an_error() {
    let reply = info().encode_reply(TOKEN, &signature(3)).expect("fits");
    assert_eq!(QueryReply::decode(b""), Err(QueryError::NotAQuery));
    assert_eq!(QueryReply::decode(b"PQR1"), Err(QueryError::NotAQuery));
    assert_eq!(
        QueryReply::decode(&QueryRequest { token: TOKEN }.encode()),
        Err(QueryError::NotAQuery)
    );
    // Every reply cut short is refused: the last 64 bytes would be taken
    // for the signature, and the name would not be all there.
    for len in 4..reply.len() {
        assert_eq!(
            QueryReply::decode(&reply[..len]),
            Err(QueryError::Truncated),
            "{len} bytes"
        );
    }

    // A name length that points past the fields.
    let mut long_name = reply.clone();
    long_name[54] = 0xFF;
    assert_eq!(QueryReply::decode(&long_name), Err(QueryError::Truncated));
    long_name[55] = 0x01;
    assert_eq!(
        QueryReply::decode(&long_name),
        Err(QueryError::NameTooLong { len: 511 })
    );

    // A name that is not UTF-8.
    let mut bad_name = reply;
    bad_name[56] = 0xFF;
    assert_eq!(QueryReply::decode(&bad_name), Err(QueryError::NameNotUtf8));
}

#[test]
fn the_reply_names_the_versions_of_this_crate() {
    // What a 2.0 server puts into its reply.
    let info = QueryInfo {
        server_key: KEY,
        flags: QueryFlags::EMPTY,
        protocol_major: u8::try_from(version::PROTOCOL_MAJOR).expect("one byte"),
        protocol_minor_min: 0,
        protocol_minor_max: u16::try_from(version::PROTOCOL_MINOR).expect("two bytes"),
        users: 0,
        capacity: 0,
        name: String::new(),
    };
    let reply = info.encode_reply(TOKEN, &signature(0)).expect("fits");
    assert_eq!(&reply[8..40], KEY);
    assert_eq!(&reply[40..46], hex("00 02 0000 0000"));
}
