//! The text form of a join code: what it holds, how long it is, what a
//! reader forgives and what it refuses. The codes the tests take apart are
//! put together here from the description of the format, bit by bit, with
//! the check, the hash and base64url written a second time: the crate is
//! checked against its documentation, not against itself.

mod common;

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use common::key;
use parties_identity::join::JOIN_CODE_ALPHABET;
use parties_identity::join::code::{
    CODE_ALPHABET, CODE_CHECK_LEN, CODE_VERSION, MAX_CODE_BYTES, MAX_CODE_LEN, MAX_CODE_TEXT_LEN,
    MIN_CODE_LEN, NAME_ALPHABET,
};
use parties_identity::join::key_hash::{KEY_HASH_LABEL, KEY_HASH_LEN, KEY_HASH_TEXT_LEN};
use parties_identity::{
    CodeError, Host, JoinCode, JoinLink, KeyError, KeyHash, LengthError, LinkError, PublicKey,
    ReadError,
};
use sha2::{Digest, Sha256};

fn server() -> PublicKey {
    key(7).public_key()
}

fn secret() -> JoinCode {
    JoinCode::parse("7KQ2M-9X01T").expect("a secret")
}

fn link(host: &str, port: u16, secret: Option<JoinCode>) -> JoinLink {
    let host = Host::parse(host).unwrap_or_else(|error| panic!("{host}: {error}"));
    JoinLink::new(host, port, secret, server()).expect("a port above zero")
}

/// A name of `len` characters, in labels of at most 63.
fn name_of(len: usize) -> String {
    let mut name = String::new();
    while name.len() < len {
        if !name.is_empty() {
            name.push('.');
        }
        let label = (len - name.len()).min(63);
        // A name does not end in a dot: a label that would leave room for
        // the dot alone is one shorter.
        let label = if len - name.len() - label == 1 {
            label - 1
        } else {
            label
        };
        name.push_str(&"a".repeat(label));
    }
    assert_eq!(name.len(), len);
    name
}

/// One code of each kind of host, with a secret.
fn examples() -> Vec<JoinLink> {
    vec![
        link("192.0.2.7", 7800, Some(secret())),
        link("[2001:db8::7]", 7800, Some(secret())),
        link("voice.example.org", 7800, Some(secret())),
    ]
}

/// The examples, a code without a secret, and the longest code there is.
fn many() -> Vec<JoinLink> {
    let mut links = examples();
    links.push(link("192.0.2.7", 7800, None));
    links.push(link("night-owls.example", 7801, None));
    links.push(link(&name_of(253), 65_535, Some(secret())));
    links
}

// ---------------------------------------------------------------------------
// The format, written a second time
// ---------------------------------------------------------------------------

/// The hash of a key, as the documents define it.
fn hash_by_hand(key: &PublicKey) -> [u8; 16] {
    let mut input = b"parties-join-key-hash-v1".to_vec();
    input.push(0);
    input.extend_from_slice(key.as_bytes());
    let digest = Sha256::digest(&input);
    digest[..16].try_into().expect("16 bytes")
}

/// A code under construction: its bits, most significant first.
#[derive(Clone, Default)]
struct Bits(Vec<bool>);

impl Bits {
    fn put(&mut self, value: u64, bits: u32) -> &mut Self {
        for bit in (0..bits).rev() {
            self.0.push((value >> bit) & 1 == 1);
        }
        self
    }

    fn bytes(&mut self, bytes: &[u8]) -> &mut Self {
        for byte in bytes {
            self.put(u64::from(*byte), 8);
        }
        self
    }

    /// The bytes: eight bits each, the last filled up with `padding`.
    fn packed(&self, padding: bool) -> Vec<u8> {
        self.0
            .chunks(8)
            .map(|chunk| {
                let mut byte = 0;
                for place in 0..8 {
                    byte = (byte << 1) | u8::from(*chunk.get(place).unwrap_or(&padding));
                }
                byte
            })
            .collect()
    }
}

/// The CRC-24 of OpenPGP (RFC 4880 section 6.1), as that document writes
/// it.
fn crc24(bytes: &[u8]) -> u32 {
    let mut crc: u32 = 0x00B7_04CE;
    for byte in bytes {
        crc ^= u32::from(*byte) << 16;
        for _ in 0..8 {
            crc <<= 1;
            if crc & 0x0100_0000 != 0 {
                crc ^= 0x0186_4CFB;
            }
        }
    }
    crc & 0x00FF_FFFF
}

/// Unpadded base64url, by the table of RFC 4648 section 5. `spare` is what
/// the unused bits of the last character are set to.
fn base64url(bytes: &[u8], spare: u8) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut text = String::new();
    for group in bytes.chunks(3) {
        let first = group[0];
        let second = group.get(1).copied();
        let third = group.get(2).copied();
        text.push(char::from(TABLE[usize::from(first >> 2)]));
        match (second, third) {
            (None, _) => {
                text.push(char::from(
                    TABLE[usize::from(((first & 0x03) << 4) | spare)],
                ));
            }
            (Some(second), None) => {
                text.push(char::from(
                    TABLE[usize::from(((first & 0x03) << 4) | (second >> 4))],
                ));
                text.push(char::from(
                    TABLE[usize::from(((second & 0x0F) << 2) | (spare & 0x03))],
                ));
            }
            (Some(second), Some(third)) => {
                text.push(char::from(
                    TABLE[usize::from(((first & 0x03) << 4) | (second >> 4))],
                ));
                text.push(char::from(
                    TABLE[usize::from(((second & 0x0F) << 2) | (third >> 6))],
                ));
                text.push(char::from(TABLE[usize::from(third & 0x3F)]));
            }
        }
    }
    text
}

/// The bytes with their three check bytes, as text.
fn checked(mut bytes: Vec<u8>) -> String {
    let check = crc24(&bytes);
    bytes.extend_from_slice(&check.to_be_bytes()[1..]);
    base64url(&bytes, 0)
}

fn text_of(bits: &Bits) -> String {
    checked(bits.packed(false))
}

/// The start of a code: version, kind of host, and whether it has a secret.
fn start(kind: u64, has_secret: bool) -> Bits {
    let mut bits = Bits::default();
    bits.put(2, 5).put(kind, 2).put(u64::from(has_secret), 1);
    bits
}

/// The ten symbols of the secret `7KQ2M-9X01T`, as values.
fn put_secret(bits: &mut Bits) {
    for character in "7KQ2M9X01T".bytes() {
        let value = JOIN_CODE_ALPHABET
            .iter()
            .position(|symbol| *symbol == character)
            .expect("a symbol");
        bits.put(value as u64, 5);
    }
}

fn put_name(bits: &mut Bits, name: &str) {
    bits.put(name.len() as u64, 8);
    for character in name.bytes() {
        let value = NAME_ALPHABET
            .iter()
            .position(|known| *known == character)
            .expect("a character of a name");
        bits.put(value as u64, 6);
    }
}

/// An IPv4 code put together by hand.
fn v4_by_hand(octets: [u8; 4], port: u16) -> Bits {
    let mut bits = start(0, true);
    bits.bytes(&octets).put(u64::from(port), 16);
    put_secret(&mut bits);
    bits.bytes(&hash_by_hand(&server()));
    bits
}

/// A code with a name put together by hand.
fn name_by_hand(name: &str, port: u16) -> Bits {
    let mut bits = start(2, true);
    put_name(&mut bits, name);
    bits.put(u64::from(port), 16);
    put_secret(&mut bits);
    bits.bytes(&hash_by_hand(&server()));
    bits
}

fn refused(text: &str) -> CodeError {
    JoinLink::parse_code(text).expect_err(text)
}

// ---------------------------------------------------------------------------
// The hash of the server's key
// ---------------------------------------------------------------------------

#[test]
fn the_key_hash_is_the_labelled_sha_256_cut_to_128_bits() {
    assert_eq!(KEY_HASH_LABEL, b"parties-join-key-hash-v1");
    assert_eq!(KEY_HASH_LEN, 16);
    for seed in [1, 7, 200] {
        let key = key(seed).public_key();
        let hash = KeyHash::of(&key);
        assert_eq!(hash.as_bytes(), &hash_by_hand(&key));
        assert!(hash.matches(&key));
        assert_eq!(KeyHash::from_bytes(*hash.as_bytes()), hash);
        // It is not the start of the fingerprint: the two formats share
        // nothing but the key.
        assert_ne!(hash.as_bytes(), &key.fingerprint().as_bytes()[..16]);
    }
    // Another key has another hash, and is not the key a hash names.
    let hash = KeyHash::of(&server());
    assert_ne!(hash, KeyHash::of(&key(8).public_key()));
    assert!(!hash.matches(&key(8).public_key()));
    // The value for the key of the examples, to the bit. A change here
    // is a change of the format: codes that people hold stop working.
    assert_eq!(
        common::to_hex(hash.as_bytes()),
        "c0729b5c13fe02631464aa746a61ec9c"
    );
}

#[test]
fn a_key_hash_has_one_text_form() {
    let hash = KeyHash::of(&server());
    let text = hash.to_string();
    assert_eq!(text, "wHKbXBP-AmMUZKp0amHsnA");
    assert_eq!(text.len(), KEY_HASH_TEXT_LEN);
    assert_eq!(text, base64url(hash.as_bytes(), 0));
    assert_eq!(text.parse::<KeyHash>(), Ok(hash));
    assert_eq!(format!("{hash:?}"), format!("KeyHash({text})"));

    let length = |found| {
        Err(KeyError::Length(LengthError {
            expected: 22,
            found,
        }))
    };
    assert_eq!("".parse::<KeyHash>(), length(0));
    assert_eq!(text[..21].parse::<KeyHash>(), length(21));
    assert_eq!(format!("{text}=").parse::<KeyHash>(), length(23));
    assert_eq!(format!("{text}==").parse::<KeyHash>(), length(24));
    // The whole key is not its hash.
    assert_eq!(server().to_string().parse::<KeyHash>(), length(43));
    // Unused bits that are not zero, the other alphabet, white space.
    let spare = base64url(hash.as_bytes(), 1);
    assert_eq!(spare.len(), 22);
    assert_eq!(spare.parse::<KeyHash>(), Err(KeyError::Encoding));
    for wrong in ['+', '/', ' ', '='] {
        let mut text = text.clone();
        text.replace_range(3..4, &wrong.to_string());
        assert_eq!(text.parse::<KeyHash>(), Err(KeyError::Encoding), "{wrong}");
    }
}

// ---------------------------------------------------------------------------
// What a code holds
// ---------------------------------------------------------------------------

#[test]
fn a_code_is_the_bits_the_documentation_names() {
    assert_eq!(CODE_VERSION, 2);
    assert_eq!(CODE_CHECK_LEN, 3);
    assert_eq!(
        CODE_ALPHABET,
        b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_"
    );

    let by_hand = v4_by_hand([192, 0, 2, 7], 7800);
    let from_crate = link("192.0.2.7", 7800, Some(secret()));
    assert_eq!(from_crate.to_code().as_str(), text_of(&by_hand));
    // The code holds the hash of the key and nothing else of it.
    assert_eq!(from_crate.key_hash().as_bytes(), &hash_by_hand(&server()));
    assert!(from_crate.key_hash().matches(&server()));

    let mut v6 = start(1, true);
    v6.bytes(&"2001:db8::7".parse::<Ipv6Addr>().expect("v6").octets())
        .put(7800, 16);
    put_secret(&mut v6);
    v6.bytes(&hash_by_hand(&server()));
    assert_eq!(
        link("[2001:db8::7]", 7800, Some(secret()))
            .to_code()
            .as_str(),
        text_of(&v6)
    );

    assert_eq!(
        link("voice.example.org", 7800, Some(secret()))
            .to_code()
            .as_str(),
        text_of(&name_by_hand("voice.example.org", 7800))
    );

    // Without a secret: the flag is 0 and the fifty bits are not there.
    let mut bare = start(0, false);
    bare.bytes(&[192, 0, 2, 7])
        .put(7800, 16)
        .bytes(&hash_by_hand(&server()));
    assert_eq!(
        link("192.0.2.7", 7800, None).to_code().as_str(),
        text_of(&bare)
    );
}

/// The examples of the documents, to the character. A change here is a
/// change of the format: codes that people hold stop working.
#[test]
fn the_examples_of_the_documents_are_what_the_crate_writes() {
    let written: Vec<String> = examples()
        .iter()
        .map(|link| link.to_code().as_str().to_owned())
        .collect();
    assert_eq!(
        written,
        [
            "EcAAAgceeDzuKiegDrAcptcE_4CYxRkqnRqYeycAuyr-",
            "EyABDbgAAAAAAAAAAAAAAAceeDzuKiegDrAcptcE_4CYxRkqnRqYeycAvx7U",
            "FRFU4gISURcAw8sSU5EYeeDzuKiegDrAcptcE_4CYxRkqnRqYeycbGZC",
        ]
    );
    assert_eq!(
        link("192.0.2.7", 7800, None).to_code().as_str(),
        "EMAAAgceeMBym1wT_gJjFGSqdGph7Jybzm8"
    );
    assert_eq!(
        examples()[2].to_uri().as_str(),
        "parties://voice.example.org:7800/j/7KQ2M-9X01T#h=wHKbXBP-AmMUZKp0amHsnA"
    );
}

#[test]
fn the_lengths_are_the_ones_the_documents_state() {
    // Host, characters with a secret (and bytes), characters without.
    let v4 = "192.0.2.7".to_owned();
    let v6 = "[2001:db8::7]".to_owned();
    let cases = [
        (v4, 44, 33, 35, 26),
        (v6, 60, 45, 51, 38),
        (name_of(1), 40, 30, 32, 24),
        ("night.example.o".to_owned(), 55, 41, 47, 35),
        ("voice.example.org".to_owned(), 56, 42, 48, 36),
        (name_of(63), 103, 77, 95, 71),
        (name_of(253), 292, 219, 284, 213),
    ];
    for (host, with, with_bytes, without, without_bytes) in cases {
        for (secret, characters, bytes) in [
            (Some(secret()), with, with_bytes),
            (None, without, without_bytes),
        ] {
            let link = link(&host, 7800, secret);
            assert_eq!(link.code_len(), characters, "{host}");
            assert_eq!(link.to_code().len(), characters, "{host}");
            // What base64url makes of that many bytes.
            assert_eq!((bytes * 8_usize).div_ceil(6), characters, "{host}");
            assert_eq!(JoinLink::parse_code(&link.to_code()), Ok(link), "{host}");
        }
    }
    assert_eq!("night.example.o".len(), 15);
    assert_eq!(MIN_CODE_LEN, 32);
    assert_eq!(MAX_CODE_LEN, 292);
    assert_eq!(MAX_CODE_BYTES, 219);
    const { assert!(MAX_CODE_LEN <= MAX_CODE_TEXT_LEN) };

    // A name of `n` characters with a secret: `ceil((210 + 6n) / 8) + 3`
    // bytes, at every length a name can have.
    for len in 1..=253_usize {
        let link = link(&name_of(len), 7800, Some(secret()));
        let bytes = (210 + 6 * len).div_ceil(8) + 3;
        assert_eq!(link.to_code().len(), (bytes * 8).div_ceil(6), "{len}");
        assert_eq!(JoinLink::parse_code(&link.to_code()), Ok(link), "{len}");
    }
}

#[test]
fn a_code_is_written_in_one_piece_and_starts_with_its_version() {
    for link in many() {
        let code = link.to_code();
        assert!(code.bytes().all(|byte| CODE_ALPHABET.contains(&byte)));
        assert!(!code.contains('='), "no padding is written");
        // Five bits of version and the first bit of the kind of host.
        let first = if link.host().name().is_some() {
            'F'
        } else {
            'E'
        };
        assert!(code.starts_with(first), "{}", code.as_str());
        // It is base64url of whole bytes: never one character over.
        assert_ne!(code.len() % 4, 1);
    }
}

// ---------------------------------------------------------------------------
// Round trips
// ---------------------------------------------------------------------------

#[test]
fn every_kind_of_host_comes_back() {
    let mut hosts: Vec<String> = [
        "192.0.2.7",
        "10.0.0.1",
        "127.0.0.1",
        "1.2.3.4",
        "[::1]",
        "[2001:db8::7]",
        "[fe80::1]",
        "[::ffff:192.0.2.1]",
        "localhost",
        "voice.example.org",
        "a",
        "xn--bcher-kva.example",
        "a-b.c0.d9",
        "Voice.Example.ORG",
    ]
    .map(str::to_owned)
    .to_vec();
    hosts.extend([1, 15, 63, 253].map(name_of));
    for host in hosts {
        for secret in [Some(secret()), None] {
            let link = link(&host, 7800, secret);
            let code = link.to_code();
            let read =
                JoinLink::parse_code(&code).unwrap_or_else(|error| panic!("{host}: {error}"));
            assert_eq!(read, link, "{host}");
            assert_eq!(read.to_code(), code, "{host}");
            assert_eq!(read.key_hash(), &KeyHash::of(&server()));
        }
    }
}

#[test]
fn every_port_comes_back() {
    let host = Host::from_ip(IpAddr::V4(Ipv4Addr::new(192, 0, 2, 7))).expect("a host");
    for port in 1..=u16::MAX {
        let link = JoinLink::new(host.clone(), port, None, server()).expect("a port");
        let read = JoinLink::parse_code(&link.to_code()).expect("a code");
        assert_eq!(read.port(), port);
        assert_eq!(read, link);
    }
    // Port 0 is no port, in a code put together by hand too.
    let zero = v4_by_hand([192, 0, 2, 7], 0);
    assert_eq!(refused(&text_of(&zero)), CodeError::Port);
}

#[test]
fn the_link_is_another_spelling_of_the_same_thing() {
    for link in many() {
        let from_code = JoinLink::read(&link.to_code()).expect("a code");
        let from_link = JoinLink::read(&link.to_uri()).expect("a link");
        assert_eq!(from_code, from_link);
        assert_eq!(from_code, link);
        // And each makes the other.
        assert_eq!(from_link.to_code(), link.to_code());
        assert_eq!(from_code.to_uri(), link.to_uri());
        // The link names the key as the code does: by its hash.
        assert!(link.to_uri().ends_with(&format!("#h={}", link.key_hash())));
    }
    // A link written by hand with the whole key is the same code.
    let by_hand = format!(
        "parties://voice.example.org:7800/j/7KQ2M-9X01T#k={}",
        server()
    );
    assert_eq!(JoinLink::read(&by_hand), Ok(examples()[2].clone()));
}

// ---------------------------------------------------------------------------
// Reading
// ---------------------------------------------------------------------------

#[test]
fn reading_ignores_white_space_anywhere_and_padding_at_the_end() {
    for link in many() {
        let code = link.to_code();
        let broken_at = |every: usize, with: &str| -> String {
            code.as_bytes()
                .chunks(every)
                .map(|chunk| core::str::from_utf8(chunk).expect("ASCII"))
                .collect::<Vec<_>>()
                .join(with)
        };
        let variants = [
            format!("  {}\r\n", code.as_str()),
            // A chat program wrapped the long word.
            broken_at(20, "\n"),
            broken_at(32, "\r\n"),
            broken_at(7, " "),
            broken_at(1, " "),
            broken_at(1, "\n\t"),
            broken_at(5, "\u{a0}"),
            // A base64 tool padded the end.
            format!("{}=", code.as_str()),
            format!("{}==", code.as_str()),
            format!("{} = =\n", broken_at(10, "\n")),
        ];
        for variant in variants {
            assert_eq!(
                JoinLink::parse_code(&variant),
                Ok(link.clone()),
                "{variant}"
            );
            assert_eq!(JoinLink::read(&variant), Ok(link.clone()), "{variant}");
        }
    }
}

#[test]
fn reading_forgives_nothing_else() {
    for link in examples() {
        let code = link.to_code();
        // Case is part of a character.
        for other_case in [code.to_ascii_lowercase(), code.to_ascii_uppercase()] {
            assert_ne!(other_case, code.as_str());
            assert!(JoinLink::parse_code(&other_case).is_err(), "{other_case}");
        }
        // Padding: at the end only, and no more than two.
        let end = code.len();
        assert_eq!(
            refused(&format!("{}===", code.as_str())),
            CodeError::Character { position: end + 3 }
        );
        assert_eq!(
            refused(&format!("{}={}", &code[..10], &code[10..])),
            CodeError::Character { position: 12 }
        );
        assert_eq!(
            refused(&format!("{}=A", code.as_str())),
            CodeError::Character { position: end + 2 }
        );
        assert_eq!(
            refused(&format!("={}", code.as_str())),
            CodeError::Character { position: 1 }
        );
        // The other base64 alphabet, and what the Base32 form let pass.
        for (wrong, with) in [("+", "-"), ("/", "_")] {
            if code.contains(with) {
                assert!(matches!(
                    refused(&code.replace(with, wrong)),
                    CodeError::Character { .. }
                ));
            }
        }
        assert_eq!(
            refused(&format!("{}.{}", &code[..4], &code[4..])),
            CodeError::Character { position: 5 }
        );
    }
}

/// Every text that differs from a code in one character is refused. Codes
/// of each kind and the longest code there is are gone through at every
/// place and with every other character.
#[test]
fn every_single_wrong_character_is_refused() {
    for link in many() {
        let code = link.to_code();
        let mut characters = code.as_bytes().to_vec();
        for place in 0..characters.len() {
            let right = characters[place];
            for wrong in CODE_ALPHABET.iter().filter(|other| **other != right) {
                characters[place] = *wrong;
                let text = core::str::from_utf8(&characters).expect("ASCII");
                let error = JoinLink::parse_code(text).expect_err("one wrong character");
                let expected: &[CodeError] = match place {
                    // The version, or the first bit of the kind of host.
                    0 => &[
                        CodeError::Version,
                        CodeError::Check,
                        CodeError::TooShort,
                        CodeError::TooLong,
                    ],
                    // The bits that say how long the code is: a code that
                    // says it has another length than it has.
                    1 | 2 => &[CodeError::Check, CodeError::TooShort, CodeError::TooLong],
                    _ => &[CodeError::Check],
                };
                assert!(expected.contains(&error), "place {place}: {error}");
            }
            // Padding in the place of a character is no character.
            characters[place] = b'=';
            let text = core::str::from_utf8(&characters).expect("ASCII");
            assert!(JoinLink::parse_code(text).is_err(), "place {place}");
            characters[place] = right;
        }
    }
}

/// Two neighbours that changed places: refused, or the same code (two equal
/// characters).
#[test]
fn every_swap_of_two_neighbours_is_refused_or_changes_nothing() {
    for link in many() {
        let code = link.to_code();
        let mut characters = code.as_bytes().to_vec();
        for place in 0..characters.len() - 1 {
            let same = characters[place] == characters[place + 1];
            characters.swap(place, place + 1);
            let text = core::str::from_utf8(&characters).expect("ASCII");
            match JoinLink::parse_code(text) {
                Ok(read) => {
                    assert!(same, "place {place}: another text was read");
                    assert_eq!(read, link, "place {place}");
                }
                Err(error) => {
                    assert!(!same, "place {place}");
                    assert!(
                        matches!(
                            error,
                            CodeError::Check
                                | CodeError::Version
                                | CodeError::TooShort
                                | CodeError::TooLong
                        ),
                        "place {place}: {error}"
                    );
                }
            }
            characters.swap(place, place + 1);
        }
    }
}

/// A character left out or put in after the third: refused for certain,
/// because the first sixteen bits say how long the code is. White space in
/// the place of a character is a character left out.
#[test]
fn a_code_that_lost_or_gained_a_character_is_refused() {
    for link in many() {
        let code = link.to_code();
        for place in 3..code.len() {
            let mut dropped = code.as_str().to_owned();
            dropped.remove(place);
            assert_eq!(refused(&dropped), CodeError::TooShort, "place {place}");
            let mut blanked = code.as_str().to_owned();
            blanked.replace_range(place..=place, " ");
            assert_eq!(refused(&blanked), CodeError::TooShort, "place {place}");
        }
        for place in 3..=code.len() {
            for extra in CODE_ALPHABET {
                let mut longer = code.as_str().to_owned();
                longer.insert(place, char::from(*extra));
                assert_eq!(refused(&longer), CodeError::TooLong, "place {place}");
            }
        }
        // Among the first three the length the code names may change with
        // them. Nothing is promised there but what the check makes
        // probable; for these codes no other code comes out of it.
        for place in 0..3 {
            let mut dropped = code.as_str().to_owned();
            dropped.remove(place);
            let mut doubled = code.as_str().to_owned();
            doubled.insert(place, char::from(code.as_bytes()[place]));
            for text in [dropped, doubled] {
                if let Ok(read) = JoinLink::parse_code(&text) {
                    assert_eq!(read, link, "place {place}");
                }
            }
        }
    }
}

#[test]
fn what_is_no_code_is_refused_in_words() {
    assert_eq!(refused(""), CodeError::TooShort);
    assert_eq!(refused(" \n "), CodeError::TooShort);
    // The ten symbols of a secret alone are not a join code any more.
    assert_eq!(refused("7KQ2M-9X01T"), CodeError::TooShort);
    assert_eq!(refused("7KQ2M9X01T"), CodeError::TooShort);
    let code = examples()[0].to_code();
    assert_eq!(refused(&code[..MIN_CODE_LEN - 1]), CodeError::TooShort);
    // Long enough to be one, and cut: it says itself that it is longer.
    assert_eq!(refused(&code[..code.len() - 1]), CodeError::TooShort);
    assert_eq!(refused(&code[..MIN_CODE_LEN]), CodeError::TooShort);

    // Characters that are none of a code, with their place among the
    // characters that are not white space.
    assert_eq!(
        refused(&format!("E!{}", &code[2..])),
        CodeError::Character { position: 2 }
    );
    assert_eq!(
        refused(&format!("{} \n !", &code[..10])),
        CodeError::Character { position: 11 }
    );
    assert_eq!(
        refused(&format!("{}\u{e9}", code.as_str())),
        CodeError::Character {
            position: code.len() + 1
        }
    );

    // Too long: more characters than a code has, than this code says it
    // has, or more text than is read.
    assert_eq!(refused(&"E".repeat(MAX_CODE_LEN + 1)), CodeError::TooLong);
    assert_eq!(refused(&format!("{}A", code.as_str())), CodeError::TooLong);
    assert_eq!(
        refused(&" ".repeat(MAX_CODE_TEXT_LEN + 1)),
        CodeError::TooLong
    );
    assert_eq!(
        refused(&format!(
            "{}{}",
            code.as_str(),
            " ".repeat(MAX_CODE_TEXT_LEN)
        )),
        CodeError::TooLong
    );

    // The messages say nothing of the code.
    for error in [
        CodeError::TooLong,
        CodeError::TooShort,
        CodeError::Character { position: 3 },
        CodeError::Version,
        CodeError::EarlierForm,
        CodeError::Check,
        CodeError::Format,
        CodeError::Host,
        CodeError::Port,
    ] {
        let message = error.to_string();
        assert!(!message.is_empty());
        assert!(!message.contains(&code[..8]), "{message}");
    }
}

#[test]
fn another_version_is_told_apart_from_a_typing_mistake() {
    // Codes of versions 1 and 3 in this form, whose check fits: not read,
    // and not called a typing mistake either.
    for version in [0, 1, 3, 31] {
        let mut bits = Bits::default();
        bits.put(version, 5).put(0, 2).put(0, 1);
        bits.bytes(&[192, 0, 2, 7])
            .put(7800, 16)
            .bytes(&hash_by_hand(&server()));
        assert_eq!(refused(&text_of(&bits)), CodeError::Version, "{version}");
    }
    // Version 2 put together the same way is read.
    let mut bits = start(0, false);
    bits.bytes(&[192, 0, 2, 7])
        .put(7800, 16)
        .bytes(&hash_by_hand(&server()));
    assert_eq!(
        JoinLink::parse_code(&text_of(&bits)),
        Ok(link("192.0.2.7", 7800, None))
    );
}

/// The codes of the form before this one: Crockford's Base32 in groups of
/// five, with the whole key. They are told for what they are, however they
/// were typed, and not called a typing mistake.
#[test]
fn a_code_of_the_base32_form_is_told_for_what_it_is() {
    let earlier = [
        "17000-0G73S-W3SVH-A4YG0-XEMJK-CCFH9-RMGAQ-VTN0Y-RK5V2-ZK5A7-ETQBX-FKVJ9-11XTK-92H3D-4B0KN-W9XT",
        "1CG02-3DR00-00000-00000-00000-03HWY-1WXRN-2F80E-QA99P-67RMW-A85BX-XAGFC-9JXHF-SJN3Q-DBNYQ-SXS4G-GYX9M-H8HPJ-5GNX8-N0Q",
        "1M8N9-RG229-8HE06-3SC95-748RF-7GF7E-58KT0-3NTJA-DHHY5-72J1A-ZFAM3-V2CQC-BYCN8-XVAXF-NYFE9-447QA-D4A4D-MHC04-22G5",
    ];
    for code in earlier {
        let spellings = [
            code.to_owned(),
            code.to_ascii_lowercase(),
            code.replace('-', ""),
            code.replace('-', " "),
            code.replace('-', "\n"),
            format!("  {code}\r\n"),
            // As that form let people type it.
            code.replacen('1', "l", 1),
            code.replacen('1', "I", 1),
            code.replace('0', "O"),
        ];
        for spelling in spellings {
            assert_eq!(refused(&spelling), CodeError::EarlierForm, "{spelling}");
            assert_eq!(
                JoinLink::read(&spelling),
                Err(ReadError::Code(CodeError::EarlierForm)),
                "{spelling}"
            );
        }
        // Not all of one, or with something that form did not have: it is
        // no code of that form, and is not called one.
        assert_ne!(refused(&code[..70]), CodeError::EarlierForm);
        assert_ne!(refused(&code.replacen('-', "_", 1)), CodeError::EarlierForm);
    }
    // A code of today is not taken for one, whatever it starts with: it
    // is shorter than that form was, or has characters that form had not.
    for link in examples() {
        let code = link.to_code();
        for first in ['1', 'I', 'l', 'L', 'i', '0', 'A'] {
            let text = format!("{first}{}", &code[1..]);
            assert_ne!(refused(&text), CodeError::EarlierForm, "{text}");
        }
    }
}

/// Codes whose check fits and whose content is wrong: put together by hand,
/// since no typing mistake makes one.
#[test]
fn a_code_with_a_fitting_check_and_wrong_content_is_refused() {
    let hash = hash_by_hand(&server());

    // A kind of host that is not used.
    let mut kind = start(3, false);
    kind.bytes(&[192, 0, 2, 7]).put(7800, 16).bytes(&hash);
    assert_eq!(refused(&text_of(&kind)), CodeError::Format);

    // Padding that is not zero: 234 bits of fields leave six.
    let good = v4_by_hand([192, 0, 2, 7], 7800);
    assert_eq!(good.0.len(), 234);
    assert!(JoinLink::parse_code(&text_of(&good)).is_ok());
    assert_eq!(refused(&checked(good.packed(true))), CodeError::Format);
    let mut one_bit = good.clone();
    one_bit.put(1, 1);
    assert_eq!(refused(&text_of(&one_bit)), CodeError::Format);

    // A whole byte too many, and a byte too few: the code says itself
    // how long it is.
    let mut longer = good.clone();
    longer.put(0, 8);
    assert_eq!(refused(&text_of(&longer)), CodeError::TooLong);
    let mut shorter = good.packed(false);
    shorter.pop();
    assert_eq!(refused(&checked(shorter)), CodeError::TooShort);

    // The unused bits of the last character that are not zero: the bytes
    // are the same, the text is another, and it is refused.
    let bare = link("192.0.2.7", 7800, None);
    let mut bytes = Bits::default();
    bytes.put(2, 5).put(0, 2).put(0, 1);
    bytes.bytes(&[192, 0, 2, 7]).put(7800, 16).bytes(&hash);
    let mut whole = bytes.packed(false);
    let check = crc24(&whole);
    whole.extend_from_slice(&check.to_be_bytes()[1..]);
    assert_eq!(
        whole.len() % 3,
        2,
        "two bits of the last character are spare"
    );
    assert_eq!(base64url(&whole, 0), bare.to_code().as_str());
    for spare in 1..4 {
        assert_eq!(refused(&base64url(&whole, spare)), CodeError::Check);
    }

    // Addresses that are not the address of one host.
    for octets in [[0, 0, 0, 0], [255, 255, 255, 255], [224, 0, 0, 1]] {
        let bits = v4_by_hand(octets, 7800);
        assert_eq!(refused(&text_of(&bits)), CodeError::Host, "{octets:?}");
    }
    let mut unspecified = start(1, false);
    unspecified.bytes(&[0; 16]).put(7800, 16).bytes(&hash);
    assert_eq!(refused(&text_of(&unspecified)), CodeError::Host);

    // Names: a length of 0 or above 253, a character with no meaning, a
    // label a name cannot have, and a name that is an address.
    for len in [0, 254, 255] {
        // With a secret where the code would be too short to be one
        // without, and without where it would be too long with.
        let has_secret = len == 0;
        let mut bits = start(2, has_secret);
        bits.put(len, 8);
        for _ in 0..len {
            bits.put(0, 6);
        }
        bits.put(7800, 16);
        if has_secret {
            put_secret(&mut bits);
        }
        bits.bytes(&hash);
        assert_eq!(refused(&text_of(&bits)), CodeError::Host, "length {len}");
    }
    for value in [38, 63] {
        let mut bits = start(2, false);
        bits.put(1, 8).put(value, 6).put(7800, 16).bytes(&hash);
        assert_eq!(refused(&text_of(&bits)), CodeError::Format, "value {value}");
    }
    for name in ["-a", "a-", "a..b", ".", "a.", "exa.0x7f", "a.123"] {
        let bits = name_by_hand(name, 7800);
        assert_eq!(refused(&text_of(&bits)), CodeError::Host, "{name}");
    }
    assert_eq!(
        refused(&text_of(&name_by_hand("192.0.2.7", 7800))),
        CodeError::Format,
        "an address has the code of an address"
    );
    assert_eq!(
        refused(&text_of(&name_by_hand("0.0.0.0", 7800))),
        CodeError::Host
    );

    // Any sixteen bytes are a hash: there is nothing to refuse in them,
    // and no server has a key with these.
    let mut zero = start(0, false);
    zero.bytes(&[192, 0, 2, 7]).put(7800, 16).bytes(&[0; 16]);
    let read = JoinLink::parse_code(&text_of(&zero)).expect("a code");
    assert_eq!(read.key_hash().as_bytes(), &[0; 16]);
    assert!(!read.key_hash().matches(&server()));
}

#[test]
fn read_takes_either_spelling_and_names_the_one_that_failed() {
    let link = link("voice.example.org", 7800, Some(secret()));
    assert_eq!(
        JoinLink::read(&format!("  {}  ", link.to_uri().as_str())),
        Ok(link.clone())
    );
    assert_eq!(
        JoinLink::read(&format!("\n{}\n", link.to_code().as_str())),
        Ok(link.clone())
    );
    // What starts as a link is read as a link and as nothing else.
    assert_eq!(
        JoinLink::read("parties://voice.example.org:7800/j/7KQ2M-9X01T"),
        Err(ReadError::Link(LinkError::MissingKey))
    );
    assert_eq!(
        JoinLink::read("PARTIES:"),
        Err(ReadError::Link(LinkError::Scheme))
    );
    // Everything else is read as a code.
    assert_eq!(
        JoinLink::read("voice.example.org:7800"),
        Err(ReadError::Code(CodeError::Character { position: 6 }))
    );
    assert_eq!(
        JoinLink::read("https://example.org/"),
        Err(ReadError::Code(CodeError::Character { position: 6 }))
    );
    assert_eq!(
        JoinLink::read(""),
        Err(ReadError::Code(CodeError::TooShort))
    );
    let mut typo = link.to_code().as_str().to_owned();
    typo.replace_range(7..8, if &typo[7..8] == "A" { "B" } else { "A" });
    assert_eq!(
        JoinLink::read(&typo),
        Err(ReadError::Code(CodeError::Check))
    );
}

#[test]
fn a_code_keeps_its_secret_out_of_debug_output() {
    let link = link("voice.example.org", 7800, Some(secret()));
    let code = link.to_code();
    let read = JoinLink::parse_code(&code).expect("a code");
    let printed = format!("{read:?} {read:#?}");
    assert!(printed.contains("JoinCode(..)"));
    assert!(!printed.contains("7KQ2M"));
    assert!(!printed.contains(&code[..10]));
    // The hash is no secret: it is what tells the server from another.
    assert!(printed.contains(&format!("KeyHash({})", link.key_hash())));
}
