//! The text form of a join code: what it holds, how long it is, what a
//! reader forgives and what it refuses. The codes the tests take apart are
//! put together here from the description of the format, bit by bit, with
//! a checksum written a second time: the crate is checked against its
//! documentation, not against itself.

mod common;

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use common::key;
use parties_identity::join::JOIN_CODE_ALPHABET;
use parties_identity::join::code::{
    CODE_CHECK_SYMBOLS, CODE_GROUP_LEN, CODE_VERSION, MAX_CODE_SYMBOLS, MAX_CODE_TEXT_LEN,
    MIN_CODE_SYMBOLS, NAME_ALPHABET,
};
use parties_identity::{
    CodeError, Host, JoinCode, JoinLink, KeyError, LinkError, PublicKey, ReadError,
};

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

/// One code of each kind of host, with a secret.
fn examples() -> Vec<JoinLink> {
    vec![
        link("192.0.2.7", 7800, Some(secret())),
        link("[2001:db8::7]", 7800, Some(secret())),
        link("voice.example.org", 7800, Some(secret())),
    ]
}

// ---------------------------------------------------------------------------
// The format, written a second time
// ---------------------------------------------------------------------------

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

    /// The symbols: five bits each, the last filled up with `padding`.
    fn symbols(&self, padding: bool) -> Vec<u8> {
        self.0
            .chunks(5)
            .map(|chunk| {
                let mut symbol = 0;
                for place in 0..5 {
                    symbol = (symbol << 1) | u8::from(*chunk.get(place).unwrap_or(&padding));
                }
                symbol
            })
            .collect()
    }
}

/// The checksum of Bech32 (BIP-173) over symbols of five bits.
fn polymod(symbols: &[u8]) -> u32 {
    const GENERATOR: [u32; 5] = [
        0x3b6a_57b2,
        0x2650_8e6d,
        0x1ea1_19fa,
        0x3d42_33dd,
        0x2a14_62b3,
    ];
    let mut state: u32 = 1;
    for symbol in symbols {
        let top = state >> 25;
        state = ((state & 0x01ff_ffff) << 5) ^ u32::from(*symbol);
        for (bit, generator) in GENERATOR.iter().enumerate() {
            if (top >> bit) & 1 == 1 {
                state ^= generator;
            }
        }
    }
    state
}

/// The symbols with their six check symbols, as text without hyphens.
fn checked(mut symbols: Vec<u8>) -> String {
    let mut padded = symbols.clone();
    padded.extend_from_slice(&[0; 6]);
    let check = polymod(&padded) ^ 0x104A_4331;
    for place in 0..6 {
        symbols.push(((check >> (5 * (5 - place))) & 0x1F) as u8);
    }
    symbols
        .iter()
        .map(|symbol| char::from(JOIN_CODE_ALPHABET[usize::from(*symbol)]))
        .collect()
}

fn text_of(bits: &Bits) -> String {
    checked(bits.symbols(false))
}

/// The start of a code: version, kind of host, and whether it has a secret.
fn start(kind: u64, has_secret: bool) -> Bits {
    let mut bits = Bits::default();
    bits.put(u64::from(CODE_VERSION), 5)
        .put(kind, 2)
        .put(u64::from(has_secret), 1);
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
fn v4_by_hand(octets: [u8; 4], port: u16, key: &[u8; 32]) -> Bits {
    let mut bits = start(0, true);
    bits.bytes(&octets).put(u64::from(port), 16);
    put_secret(&mut bits);
    bits.bytes(key);
    bits
}

/// A code with a name put together by hand.
fn name_by_hand(name: &str, port: u16) -> Bits {
    let mut bits = start(2, true);
    put_name(&mut bits, name);
    bits.put(u64::from(port), 16);
    put_secret(&mut bits);
    bits.bytes(server().as_bytes());
    bits
}

fn refused(text: &str) -> CodeError {
    JoinLink::parse_code(text).expect_err(text)
}

// ---------------------------------------------------------------------------
// What a code holds
// ---------------------------------------------------------------------------

#[test]
fn a_code_is_the_bits_the_documentation_names() {
    let by_hand = v4_by_hand([192, 0, 2, 7], 7800, server().as_bytes());
    let from_crate = link("192.0.2.7", 7800, Some(secret()));
    assert_eq!(from_crate.to_code_compact().as_str(), text_of(&by_hand));

    let mut v6 = start(1, true);
    v6.bytes(&"2001:db8::7".parse::<Ipv6Addr>().expect("v6").octets())
        .put(7800, 16);
    put_secret(&mut v6);
    v6.bytes(server().as_bytes());
    assert_eq!(
        link("[2001:db8::7]", 7800, Some(secret()))
            .to_code_compact()
            .as_str(),
        text_of(&v6)
    );

    assert_eq!(
        link("voice.example.org", 7800, Some(secret()))
            .to_code_compact()
            .as_str(),
        text_of(&name_by_hand("voice.example.org", 7800))
    );

    // Without a secret: the flag is 0 and the fifty bits are not there.
    let mut bare = start(0, false);
    bare.bytes(&[192, 0, 2, 7])
        .put(7800, 16)
        .bytes(server().as_bytes());
    assert_eq!(
        link("192.0.2.7", 7800, None).to_code_compact().as_str(),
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
            "17000-0G73S-W3SVH-A4YG0-XEMJK-CCFH9-RMGAQ-VTN0Y-RK5V2-ZK5A7-ETQBX-FKVJ9-11XTK-92H3D-4B0KN-W9XT",
            "1CG02-3DR00-00000-00000-00000-03HWY-1WXRN-2F80E-QA99P-67RMW-A85BX-XAGFC-9JXHF-SJN3Q-DBNYQ-SXS4G-GYX9M-H8HPJ-5GNX8-N0Q",
            "1M8N9-RG229-8HE06-3SC95-748RF-7GF7E-58KT0-3NTJA-DHHY5-72J1A-ZFAM3-V2CQC-BYCN8-XVAXF-NYFE9-447QA-D4A4D-MHC04-22G5",
        ]
    );
}

#[test]
fn the_lengths_are_the_ones_the_documents_state() {
    let cases = [
        ("192.0.2.7", Some(secret()), 79, 94),
        ("192.0.2.7", None, 69, 82),
        ("[2001:db8::7]", Some(secret()), 98, 117),
        ("[2001:db8::7]", None, 88, 105),
        ("voice.example.org", Some(secret()), 94, 112),
        ("voice.example.org", None, 84, 100),
        ("a", Some(secret()), 75, 89),
        ("a", None, 65, 77),
    ];
    for (host, secret, symbols, written) in cases {
        let link = link(host, 7800, secret);
        assert_eq!(link.code_len(), symbols, "{host}");
        assert_eq!(link.to_code_compact().len(), symbols, "{host}");
        assert_eq!(link.to_code().len(), written, "{host}");
    }
    assert_eq!(MIN_CODE_SYMBOLS, 65);

    // The longest name there is: 253 characters in labels of at most 63.
    let longest = format!("{0}.{0}.{0}.{1}", "a".repeat(63), "b".repeat(253 - 3 * 64));
    assert_eq!(longest.len(), 253);
    let link = link(&longest, 65_535, Some(secret()));
    assert_eq!(link.code_len(), MAX_CODE_SYMBOLS);
    let code = link.to_code();
    assert!(code.len() <= MAX_CODE_TEXT_LEN);
    assert_eq!(JoinLink::parse_code(&code), Ok(link));
}

#[test]
fn a_code_is_written_in_groups_of_five_and_starts_with_its_version() {
    for link in examples() {
        let code = link.to_code();
        let groups: Vec<&str> = code.split('-').collect();
        let (last, full) = groups.split_last().expect("groups");
        assert!(full.iter().all(|group| group.len() == CODE_GROUP_LEN));
        assert!((1..=CODE_GROUP_LEN).contains(&last.len()));
        assert!(code.starts_with('1'), "the version is the first symbol");
        assert!(
            code.bytes()
                .all(|byte| byte == b'-' || JOIN_CODE_ALPHABET.contains(&byte))
        );
        assert_eq!(code.replace('-', ""), link.to_code_compact().as_str());
    }
}

// ---------------------------------------------------------------------------
// Round trips
// ---------------------------------------------------------------------------

#[test]
fn every_kind_of_host_comes_back() {
    let hosts = [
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
    ];
    for host in hosts {
        for secret in [Some(secret()), None] {
            let link = link(host, 7800, secret);
            let code = link.to_code();
            let read =
                JoinLink::parse_code(&code).unwrap_or_else(|error| panic!("{host}: {error}"));
            assert_eq!(read, link, "{host}");
            assert_eq!(read.to_code(), code, "{host}");
            assert_eq!(JoinLink::parse_code(&link.to_code_compact()), Ok(link));
        }
    }
}

#[test]
fn every_port_comes_back() {
    let host = Host::from_ip(IpAddr::V4(Ipv4Addr::new(192, 0, 2, 7))).expect("a host");
    for port in 1..=u16::MAX {
        let link = JoinLink::new(host.clone(), port, None, server()).expect("a port");
        let read = JoinLink::parse_code(&link.to_code_compact()).expect("a code");
        assert_eq!(read.port(), port);
        assert_eq!(read, link);
    }
    // Port 0 is no port, in a code put together by hand too.
    let zero = v4_by_hand([192, 0, 2, 7], 0, server().as_bytes());
    assert_eq!(refused(&text_of(&zero)), CodeError::Port);
}

#[test]
fn the_link_is_another_spelling_of_the_same_thing() {
    for link in examples() {
        let from_code = JoinLink::read(&link.to_code()).expect("a code");
        let from_link = JoinLink::read(&link.to_uri()).expect("a link");
        assert_eq!(from_code, from_link);
        assert_eq!(from_code, link);
        // And each makes the other.
        assert_eq!(from_link.to_code(), link.to_code());
        assert_eq!(from_code.to_uri(), link.to_uri());
    }
    let bare = link("voice.example.org", 7801, None);
    assert_eq!(JoinLink::read(&bare.to_code()), Ok(bare.clone()));
    assert_eq!(JoinLink::read(&bare.to_uri()), Ok(bare));
}

// ---------------------------------------------------------------------------
// Reading
// ---------------------------------------------------------------------------

#[test]
fn reading_forgives_case_separators_and_look_alikes() {
    for link in examples() {
        let code = link.to_code();
        let variants = [
            code.to_ascii_lowercase(),
            code.replace('-', ""),
            code.replace('-', " "),
            code.replace('-', "\n"),
            format!("  {}\r\n", code.as_str()),
            code.replace('0', "O"),
            code.replace('0', "o"),
            code.replace('1', "I"),
            code.replace('1', "l"),
            code.replace('1', "L"),
            // Hyphens wherever a person put them.
            code.replace('-', "")
                .chars()
                .flat_map(|c| [c, '-'])
                .collect(),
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

/// Every text that differs from a code in one symbol is refused. A code of
/// each kind and the longest code there is are gone through at every place
/// and with every other symbol.
#[test]
fn every_single_wrong_symbol_is_refused() {
    let longest = format!("{0}.{0}.{0}.{1}", "a".repeat(63), "b".repeat(253 - 3 * 64));
    let mut links = examples();
    links.push(link(&longest, 65_535, Some(secret())));
    links.push(link("192.0.2.7", 7800, None));
    for link in links {
        let code = link.to_code_compact();
        let mut symbols = code.as_bytes().to_vec();
        for place in 0..symbols.len() {
            let right = symbols[place];
            for wrong in JOIN_CODE_ALPHABET.iter().filter(|symbol| **symbol != right) {
                symbols[place] = *wrong;
                let text = core::str::from_utf8(&symbols).expect("ASCII");
                let error = JoinLink::parse_code(text).expect_err("one wrong symbol");
                let expected = if place == 0 {
                    CodeError::Version
                } else {
                    CodeError::Check
                };
                assert_eq!(error, expected, "place {place}");
            }
            symbols[place] = right;
        }
    }
}

/// Two neighbours that changed places: refused, or the same code (two equal
/// symbols, or a symbol and the hyphen next to it).
#[test]
fn every_swap_of_two_neighbours_is_refused_or_changes_nothing() {
    for link in examples() {
        for code in [link.to_code(), link.to_code_compact()] {
            let mut characters = code.as_bytes().to_vec();
            for place in 0..characters.len() - 1 {
                characters.swap(place, place + 1);
                let text = core::str::from_utf8(&characters).expect("ASCII");
                match JoinLink::parse_code(text) {
                    Ok(read) => assert_eq!(read, link, "place {place}"),
                    Err(error) => assert!(
                        matches!(error, CodeError::Check | CodeError::Version),
                        "place {place}: {error}"
                    ),
                }
                characters.swap(place, place + 1);
            }
        }
    }
}

/// A character left out or typed twice: no other code comes out of it.
#[test]
fn a_dropped_or_doubled_character_never_reads_as_another_code() {
    for link in examples() {
        let code = link.to_code_compact();
        for place in 0..code.len() {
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
    assert_eq!(refused(" - - "), CodeError::TooShort);
    // The ten symbols of a secret alone are not a join code any more.
    assert_eq!(refused("7KQ2M-9X01T"), CodeError::TooShort);
    let code = examples()[0].to_code_compact();
    assert_eq!(refused(&code[..MIN_CODE_SYMBOLS - 1]), CodeError::TooShort);
    assert_eq!(
        refused(&code[..code.len() - 1]),
        CodeError::Check,
        "long enough to be one, and cut"
    );

    // Characters that are no symbols, with their place among the symbols.
    assert_eq!(
        refused(&format!("1U{}", &code[2..])),
        CodeError::Character { position: 2 }
    );
    assert_eq!(
        refused(&format!("{}-!", &code[..10])),
        CodeError::Character { position: 11 }
    );
    assert_eq!(
        refused(&format!("{}\u{e9}", code.as_str())),
        CodeError::Character {
            position: code.len() + 1
        }
    );
    assert_eq!(
        refused(&format!("{}_", &code[..5])),
        CodeError::Character { position: 6 }
    );

    // Too long: more symbols than a code has, or more text than is read.
    assert_eq!(
        refused(&"1".repeat(MAX_CODE_SYMBOLS + 1)),
        CodeError::TooLong
    );
    assert_eq!(
        refused(&" ".repeat(MAX_CODE_TEXT_LEN + 1)),
        CodeError::TooLong
    );
    assert_eq!(
        refused(&format!(
            "{}{}",
            code.as_str(),
            "-".repeat(MAX_CODE_TEXT_LEN)
        )),
        CodeError::TooLong
    );

    // The messages say nothing of the code.
    for error in [
        CodeError::TooLong,
        CodeError::TooShort,
        CodeError::Character { position: 3 },
        CodeError::Version,
        CodeError::Check,
        CodeError::Format,
        CodeError::Host,
        CodeError::Port,
        CodeError::Key(KeyError::WeakKey),
    ] {
        let message = error.to_string();
        assert!(!message.is_empty());
        assert!(!message.contains(&code[..8]), "{message}");
    }
}

#[test]
fn another_version_is_told_apart_from_a_typing_mistake() {
    // A code of version 2 whose check fits: not read, and not called a
    // typing mistake either.
    let mut bits = Bits::default();
    bits.put(2, 5).put(0, 2).put(0, 1);
    bits.bytes(&[192, 0, 2, 7])
        .put(7800, 16)
        .bytes(server().as_bytes());
    assert_eq!(refused(&text_of(&bits)), CodeError::Version);
    assert_eq!(CODE_VERSION, 1);
}

/// Codes whose check fits and whose content is wrong: put together by hand,
/// since no typing mistake makes one.
#[test]
fn a_code_with_a_fitting_check_and_wrong_content_is_refused() {
    let key = *server().as_bytes();

    // A kind of host that is not used.
    let mut kind = start(3, false);
    kind.bytes(&[192, 0, 2, 7]).put(7800, 16).bytes(&key);
    assert_eq!(refused(&text_of(&kind)), CodeError::Format);

    // Padding that is not zero.
    let good = v4_by_hand([192, 0, 2, 7], 7800, &key);
    assert!(JoinLink::parse_code(&text_of(&good)).is_ok());
    assert_eq!(refused(&checked(good.symbols(true))), CodeError::Format);

    // A whole symbol too many, and a symbol too few.
    let mut longer = good.clone();
    longer.put(0, 5);
    assert_eq!(refused(&text_of(&longer)), CodeError::Format);
    let mut shorter = good.symbols(false);
    shorter.pop();
    assert_eq!(refused(&checked(shorter)), CodeError::Format);

    // Addresses that are not the address of one host.
    for octets in [[0, 0, 0, 0], [255, 255, 255, 255], [224, 0, 0, 1]] {
        let bits = v4_by_hand(octets, 7800, &key);
        assert_eq!(refused(&text_of(&bits)), CodeError::Host, "{octets:?}");
    }
    let mut unspecified = start(1, false);
    unspecified.bytes(&[0; 16]).put(7800, 16).bytes(&key);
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
        bits.bytes(&key);
        assert_eq!(refused(&text_of(&bits)), CodeError::Host, "length {len}");
    }
    for value in [38, 63] {
        let mut bits = start(2, false);
        bits.put(1, 8).put(value, 6).put(7800, 16).bytes(&key);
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

    // A key that is no usable key: the identity point, and bytes that are
    // no point at all.
    let mut identity = [0_u8; 32];
    identity[0] = 1;
    let weak = v4_by_hand([192, 0, 2, 7], 7800, &identity);
    assert_eq!(refused(&text_of(&weak)), CodeError::Key(KeyError::WeakKey));
    let no_point = (0..=255_u8)
        .map(|first| {
            let mut bytes = [0xFF_u8; 32];
            bytes[0] = first;
            bytes
        })
        .find(|bytes| PublicKey::from_bytes(bytes).is_err())
        .expect("bytes that are no key");
    let bad = v4_by_hand([192, 0, 2, 7], 7800, &no_point);
    assert!(matches!(refused(&text_of(&bad)), CodeError::Key(_)));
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
    assert_eq!(CODE_CHECK_SYMBOLS, 6);
}
