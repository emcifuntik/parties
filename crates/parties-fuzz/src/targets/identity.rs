//! Join codes, `parties://` links, keys, fingerprints, recovery phrases
//! and the statements of a server's key: `parties-identity`.

use core::mem::discriminant;

use parties_identity::fingerprint::SixWords;
use parties_identity::fuzzing::text_of_fields;
use parties_identity::handshake::PasswordKdfParams;
use parties_identity::trust::{MAX_ROTATION_STATEMENTS, ROTATION_STATEMENT_LEN};
use parties_identity::{
    Fingerprint, Host, JoinCode, JoinLink, KeyHash, PhraseV2, PublicKey, RotationStatement,
    SigningKey,
};

use crate::alloc::bounded;
use crate::{Reached, Shape, Target};

/// The harnesses of this module.
pub const TARGETS: &[Target] = &[
    Target {
        name: "join_link",
        run: join_link,
        shape: Shape::Text,
        max_len: 600,
        inputs: 30_000,
        words: &[
            b"parties://",
            b"PARTIES://",
            b"[2001:db8::1]",
            b"127.0.0.1",
            b":7800",
            b"/join/",
            b"?k=",
            b"#",
            b"%2f",
            b"xn--",
        ],
    },
    Target {
        name: "join_code",
        run: join_code,
        shape: Shape::Text,
        max_len: 1100,
        inputs: 30_000,
        words: &[b"==", b"\n", b" "],
    },
    Target {
        name: "join_code_fields",
        run: join_code_fields,
        shape: Shape::Bytes,
        max_len: 260,
        inputs: 30_000,
        words: &[],
    },
    Target {
        name: "key_texts",
        run: key_texts,
        shape: Shape::Text,
        max_len: 200,
        inputs: 20_000,
        words: &[b":", b" ", b"-", b"abandon", b"zoo"],
    },
    Target {
        name: "recovery_phrase",
        run: recovery_phrase,
        shape: Shape::Text,
        max_len: 400,
        inputs: 20_000,
        words: &[b"abandon", b"about", b"zoo", b" "],
    },
    Target {
        name: "server_statements",
        run: server_statements,
        shape: Shape::Bytes,
        max_len: ROTATION_STATEMENT_LEN * (MAX_ROTATION_STATEMENTS + 2),
        inputs: 1_000,
        words: &[],
    },
];

fn as_text(data: &[u8]) -> Option<&str> {
    core::str::from_utf8(data).ok()
}

/// Every spelling of a link reads as the same link.
fn same_in_every_spelling(link: &JoinLink) {
    assert_eq!(
        JoinLink::parse(&link.to_uri()).as_ref(),
        Ok(link),
        "the link of a link"
    );
    let code = link.to_code();
    assert_eq!(code.len(), link.code_len());
    assert_eq!(
        JoinLink::parse_code(&code).as_ref(),
        Ok(link),
        "the code of a link"
    );
    assert_eq!(JoinLink::read(&link.to_uri()).as_ref(), Ok(link));
    assert_eq!(JoinLink::read(&code).as_ref(), Ok(link));
    let host = link.host().to_string();
    assert_eq!(Host::parse(&host).as_ref(), Ok(link.host()));
    assert_ne!(link.port(), 0);
}

fn join_link(data: &[u8]) -> Reached {
    let Some(text) = as_text(data) else {
        return Reached::at("not text");
    };
    let host = Host::parse(text);
    if let Ok(host) = &host {
        assert_eq!(Host::parse(&host.to_string()).as_ref(), Ok(host));
    }
    if let Ok(secret) = JoinCode::parse(text) {
        assert_eq!(JoinCode::parse(&secret.expose()).as_ref(), Ok(&secret));
        assert_eq!(
            JoinCode::parse(&secret.expose_compact()).as_ref(),
            Ok(&secret)
        );
    }
    let parsed = bounded(4096 + 8 * data.len(), || JoinLink::parse(text));
    match parsed {
        Ok(link) => {
            same_in_every_spelling(&link);
            Reached::at((
                link.join_code().is_some(),
                link.host().name().is_some(),
                link.host().ip().is_some_and(|ip| ip.is_ipv6()),
            ))
        }
        Err(error) => Reached::at((discriminant(&error), host.is_ok())),
    }
}

fn join_code(data: &[u8]) -> Reached {
    let Some(text) = as_text(data) else {
        return Reached::at("not text");
    };
    match bounded(4096, || JoinLink::parse_code(text)) {
        Ok(link) => {
            // One link has one code: what was pasted is that code but for
            // white space and the padding a tool put behind it.
            let bare: String = text
                .chars()
                .filter(|character| !character.is_whitespace())
                .collect();
            assert_eq!(bare.trim_end_matches('='), link.to_code().as_str());
            same_in_every_spelling(&link);
            Reached::at("code")
        }
        Err(error) => Reached::at(discriminant(&error)),
    }
}

/// The fields of a code behind a check that is right.
fn join_code_fields(data: &[u8]) -> Reached {
    let text = text_of_fields(data);
    match JoinLink::parse_code(&text) {
        Ok(link) => {
            assert_eq!(
                link.to_code().as_str(),
                text.as_str(),
                "two codes, one link"
            );
            same_in_every_spelling(&link);
            Reached::at((
                link.join_code().is_some(),
                link.host().name().map(str::len),
                link.host().ip().is_some_and(|ip| ip.is_ipv6()),
            ))
        }
        Err(error) => Reached::at(discriminant(&error)),
    }
}

fn key_texts(data: &[u8]) -> Reached {
    let mut reached = Vec::new();
    if let Ok(key) = PublicKey::from_slice(data) {
        assert_eq!(key.as_bytes(), data, "a key has one encoding");
        assert_eq!(key.to_string().parse(), Ok(key));
        assert_eq!(key.fingerprint().to_string().parse(), Ok(key.fingerprint()));
        assert!(KeyHash::of(&key).matches(&key));
        reached.push("key bytes");
    }
    if let Some(text) = as_text(data) {
        if let Ok(key) = text.parse::<PublicKey>() {
            assert_eq!(key.to_string(), text, "a key has one text");
            reached.push("key");
        }
        if let Ok(hash) = text.parse::<KeyHash>() {
            assert_eq!(hash.to_string(), text, "a hash has one text");
            reached.push("hash");
        }
        if let Ok(fingerprint) = text.parse::<Fingerprint>() {
            assert_eq!(fingerprint.to_string().parse(), Ok(fingerprint));
            reached.push("fingerprint");
        }
        if let Ok(words) = text.parse::<SixWords>() {
            assert_eq!(words.to_string().parse(), Ok(words));
            reached.push("words");
        }
        if let Ok(key) = SigningKey::from_seed_hex(text) {
            assert!(key.to_seed_hex().eq_ignore_ascii_case(text));
            reached.push("seed");
        }
    }
    // The parameters a server sends for its password: a client must not be
    // made to work for minutes or to take gigabytes.
    if let Some((numbers, salt)) = data.split_first_chunk::<12>() {
        let [a, b, c, d, e, f, g, h, i, j, k, l] = *numbers;
        let params = PasswordKdfParams::new(
            u32::from_be_bytes([a, b, c, d]),
            u32::from_be_bytes([e, f, g, h]),
            u32::from_be_bytes([i, j, k, l]),
            salt,
        );
        match params {
            Ok(params) => {
                assert!(params.memory_kib() <= PasswordKdfParams::MAX_MEMORY_KIB);
                assert!(params.iterations() <= PasswordKdfParams::MAX_ITERATIONS);
                assert!(params.parallelism() <= PasswordKdfParams::MAX_PARALLELISM);
                reached.push("parameters");
            }
            Err(error) => return Reached::at((reached, discriminant(&error))),
        }
    }
    Reached::at(reached)
}

fn recovery_phrase(data: &[u8]) -> Reached {
    let Some(text) = as_text(data) else {
        return Reached::at("not text");
    };
    match PhraseV2::parse(text) {
        Ok(phrase) => {
            let written = phrase.expose();
            let again = PhraseV2::parse(&written).expect("a phrase that was written");
            assert_eq!(again.entropy(), phrase.entropy());
            assert_eq!(written.split(' ').count(), phrase.word_count());
            assert_eq!(
                PhraseV2::from_entropy(phrase.entropy())
                    .expect("its own entropy")
                    .expose()
                    .as_str(),
                written.as_str()
            );
            Reached::at(("phrase", phrase.word_count()))
        }
        Err(error) => Reached::at(discriminant(&error)),
    }
}

/// The statements by which a server changes its key.
fn server_statements(data: &[u8]) -> Reached {
    let list = bounded(1024 + 4 * data.len(), || {
        RotationStatement::list_from_bytes(data)
    });
    match list {
        Ok(statements) => {
            assert!(statements.len() <= MAX_ROTATION_STATEMENTS);
            assert_eq!(RotationStatement::list_to_bytes(&statements), data);
            Reached::at(statements.len())
        }
        Err(error) => Reached::at(discriminant(&error)),
    }
}
