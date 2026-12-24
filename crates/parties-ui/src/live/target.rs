//! From the text the join dialog holds to what it says about it, to the
//! party it asks how it is, and to the server the engine connects to.
//!
//! The dialog has one field. Its text is a join code, or the `parties://`
//! link that is another spelling of one; both hold the party's address,
//! the hash of its key and, usually, the secret that admits. Everything
//! here is read from the text alone: nothing is sent to say what a code
//! holds, and a typing mistake is told by the check of the code before the
//! client has contacted anyone.

use parties_core::ServerRef;
use parties_identity::{CodeError, JoinLink, ReadError};
use parties_store::PartyAddress;

use super::effect::{JoinTarget, Lookup};
use crate::model::JoinHolds;
use crate::msg;

/// What the dialog says about a text that does not start as a join code
/// does.
pub fn other_start() -> &'static str {
    msg::code_other_start()
}

/// What the dialog says about an address typed where a code belongs.
pub fn an_address() -> &'static str {
    msg::code_an_address()
}

/// What the dialog says about a code whose content makes no sense although
/// its check fits.
pub fn damaged() -> &'static str {
    msg::code_damaged()
}

/// What the dialog says about a text that starts as a link and is none.
pub fn no_link() -> &'static str {
    msg::code_no_link()
}

/// The sentence for a text that is no join code.
fn code_problem(text: &str, error: CodeError) -> JoinHolds {
    let reason = match error {
        // Shorter than a code: still being typed.
        CodeError::TooShort => return JoinHolds::Unfinished,
        CodeError::TooLong => msg::code_too_long().to_owned(),
        // An address has dots and colons, a join code has neither.
        CodeError::Character { .. } if text.contains(['.', ':']) => an_address().to_owned(),
        CodeError::Character { position } => msg::code_character(position),
        CodeError::Version => other_start().to_owned(),
        CodeError::Check => JoinHolds::typing_mistake().to_owned(),
        CodeError::Format | CodeError::Host | CodeError::Port => damaged().to_owned(),
    };
    JoinHolds::Invalid { reason }
}

/// What the text in the field of the join dialog holds: where it leads and
/// whether it admits, or what is wrong with it. Read from the text alone.
pub fn holds(text: &str) -> JoinHolds {
    let text = text.trim();
    if text.is_empty() {
        return JoinHolds::Nothing;
    }
    match JoinLink::read(text) {
        Ok(code) => JoinHolds::Party {
            address: format!("{}:{}", code.host(), code.port()),
            admits: code.join_code().is_some(),
        },
        Err(ReadError::Code(error)) => code_problem(text, error),
        Err(ReadError::Link(_)) => JoinHolds::Invalid {
            reason: no_link().to_owned(),
        },
    }
}

/// The party the field names, once it holds a whole join code or its
/// link: where it is, and the hash it names the party's key by. `None`
/// while the field holds less than that: nothing is asked about half a
/// code, and nothing at all about a code with a typing mistake.
pub fn lookup(text: &str) -> Option<Lookup> {
    let text = text.trim();
    let code = JoinLink::read(text).ok()?;
    Some(Lookup {
        text: text.to_owned().into(),
        address: PartyAddress::new(code.host().clone(), code.port()).ok()?,
        key_hash: *code.key_hash(),
        serial: 0,
    })
}

/// The server the join dialog names, with what the user brings along: the
/// hash of the code, which the key the server presents must have before
/// anything is sent to it, and the secret of the code.
///
/// # Errors
///
/// The sentence the dialog shows when its text is no join code.
pub fn server_ref(target: &JoinTarget) -> Result<ServerRef, String> {
    let code = JoinLink::read(&target.code).map_err(|_| match holds(&target.code) {
        JoinHolds::Invalid { reason } => reason,
        _ => msg::code_paste_whole().to_owned(),
    })?;
    let mut server = ServerRef::link(&code).map_err(|_| damaged().to_owned())?;
    if let Some(name) = &target.name {
        server = server.with_display_name(name.clone());
    }
    if target.new_key {
        server = server.replacing_pin();
    }
    Ok(server)
}

#[cfg(test)]
mod tests {
    use parties_identity::Host;

    use super::*;

    fn target(code: &str) -> JoinTarget {
        JoinTarget {
            number: 1,
            code: code.to_owned().into(),
            name: None,
            new_key: false,
        }
    }

    /// A join code of the party at `host`, with or without a secret.
    fn code(host: &str, port: u16, secret: Option<&str>) -> JoinLink {
        JoinLink::new(
            Host::parse(host).expect("a host"),
            port,
            secret.map(|secret| secret.parse().expect("a secret")),
            crate::live::testing::key(1),
        )
        .expect("a code")
    }

    fn reason(text: &str) -> String {
        match holds(text) {
            JoinHolds::Invalid { reason } => reason,
            other => panic!("{text:?} is refused, not {other:?}"),
        }
    }

    #[test]
    fn a_whole_code_says_where_it_leads_and_whether_it_admits() {
        for (host, shown) in [
            ("night.example.org", "night.example.org:7801"),
            ("192.0.2.7", "192.0.2.7:7801"),
            ("[2001:db8::1]", "[2001:db8::1]:7801"),
        ] {
            let with_secret = code(host, 7801, Some("7KQ2M-9X01T"));
            let party = JoinHolds::Party {
                address: shown.to_owned(),
                admits: true,
            };
            // As it is handed on, as a message wrapped and padded it, and
            // as its link: the same thing each time.
            let whole = with_secret.to_code();
            assert_eq!(holds(&whole), party);
            assert_eq!(
                holds(&format!("  {}\r\n {}==\n", &whole[..20], &whole[20..])),
                party
            );
            assert_eq!(holds(&with_secret.to_uri()), party);
            // Case is part of a code: in lower case it is none.
            assert!(matches!(
                holds(&whole.to_ascii_lowercase()),
                JoinHolds::Invalid { .. }
            ));
            // A code that only says where the party is admits nobody.
            let bare = code(host, 7801, None);
            assert_eq!(
                holds(&bare.to_code()),
                JoinHolds::Party {
                    address: shown.to_owned(),
                    admits: false,
                }
            );
            assert_eq!(holds(&bare.to_uri()), holds(&bare.to_code()));
        }
    }

    #[test]
    fn what_is_no_code_is_told_from_the_text_alone() {
        assert_eq!(holds(""), JoinHolds::Nothing);
        assert_eq!(holds("  \n "), JoinHolds::Nothing);
        let whole = code("night.example.org", 7800, Some("7KQ2M-9X01T")).to_code();
        // Half a code is a code that is still being typed.
        assert_eq!(holds(&whole[..20]), JoinHolds::Unfinished);
        assert_eq!(holds(&whole[..whole.len() - 1]), JoinHolds::Unfinished);
        assert_eq!(holds("F"), JoinHolds::Unfinished);
        // One wrong character: a typing mistake, told before anything is
        // sent anywhere.
        let mut mistyped = whole.as_bytes().to_vec();
        mistyped[9] = if mistyped[9] == b'A' { b'B' } else { b'A' };
        let mistyped = String::from_utf8(mistyped).expect("ASCII");
        assert_eq!(reason(&mistyped), JoinHolds::typing_mistake());
        assert_eq!(lookup(&mistyped), None, "and nobody is asked about it");
        assert_eq!(
            server_ref(&target(&mistyped)).err().as_deref(),
            Some(JoinHolds::typing_mistake())
        );
        // A first character that is not the version.
        let other_version = format!("Q{}", &whole[1..]);
        assert_eq!(reason(&other_version), other_start());
        assert!(other_start().contains("newer version of Parties"));
        // An address, typed where a code belongs.
        assert_eq!(reason("night.example.org"), an_address());
        assert_eq!(reason("192.0.2.7:7800"), an_address());
        assert_eq!(reason("[2001:db8::1]:7800"), an_address());
        // Other texts.
        assert_eq!(
            reason("night shift!"),
            "Character 11 cannot be part of a join code."
        );
        assert_eq!(reason(&"F".repeat(400)), "This is longer than a join code.");
        assert_eq!(
            reason(&format!("{}A", whole.as_str())),
            "This is longer than a join code."
        );
        assert_eq!(reason("parties://night.example.org"), no_link());
        assert_eq!(
            reason("parties://night.example.org:7800/j/7KQ2M-9X01T"),
            no_link(),
            "a link without the party's key is none"
        );
        // No sentence repeats the text.
        for text in [mistyped.as_str(), other_version.as_str()] {
            assert!(!reason(text).contains(&text[..5]));
        }
    }

    /// The codes the fixture shows are real ones: every reader takes them.
    #[test]
    fn the_codes_of_the_fixture_are_join_codes() {
        use crate::fixtures::{FIXTURE_JOIN_CODE, REFUSED_JOIN_CODE};

        let party = JoinHolds::Party {
            address: "night.example.org:7800".to_owned(),
            admits: true,
        };
        assert_eq!(holds(FIXTURE_JOIN_CODE), party);
        assert_eq!(holds(REFUSED_JOIN_CODE), party);
        let state = crate::fixtures::glass_party_settings(
            &crate::fixtures::Pictures::default(),
            crate::model::PartySettingsPage::JoinCodes,
        );
        let created = state
            .party_admin
            .join_codes
            .created
            .expect("the frame shows a new code");
        assert_eq!(created.code, FIXTURE_JOIN_CODE);
        assert_eq!(
            JoinLink::read(&created.link).ok(),
            JoinLink::read(&created.code).ok(),
            "the link of the QR code is the code in another spelling"
        );
        assert_eq!(
            created.link,
            JoinLink::read(&created.code)
                .expect("a code")
                .to_uri()
                .as_str()
        );
    }

    #[test]
    fn a_lookup_needs_a_whole_code() {
        let whole = code("night.example.org", 7801, Some("7KQ2M-9X01T"));
        for spelling in [
            whole.to_code().as_str().to_owned(),
            format!(" {} ", whole.to_code().as_str()),
            whole.to_uri().as_str().to_owned(),
            code("night.example.org", 7801, None)
                .to_code()
                .as_str()
                .to_owned(),
        ] {
            let asked = lookup(&spelling).expect("a party");
            assert_eq!(asked.text, spelling.trim());
            assert_eq!(asked.address.to_string(), "night.example.org:7801");
        }
        // Half a code, an address, a link without a key: no party, and
        // nobody is asked anything.
        for partial in [
            "",
            "   ",
            "night.example.org",
            "192.0.2.7:7801",
            "parties:",
            "parties://night.example.org",
            "parties://night.example.org:7800/j/7KQ2M-9X01T",
            "7KQ2M-9X01T",
            &whole.to_code()[..40],
        ] {
            assert_eq!(lookup(partial), None, "{partial:?}");
        }
    }

    #[test]
    fn the_code_of_every_port_makes_a_server() {
        for port in 1..=u16::MAX {
            let text = code("127.0.0.1", port, None).to_code().to_string();
            assert!(holds(&text).is_party(), "{port}: {text}");
            assert!(server_ref(&target(&text)).is_ok(), "{port}: {text}");
        }
    }

    #[test]
    fn a_code_alone_makes_a_server() {
        let whole = code("night.example.org", 7800, Some("7KQ2M-9X01T"));
        let mut joined = target(&format!(" {} ", whole.to_code().as_str()));
        joined.name = Some("Mila".to_owned());
        let server = server_ref(&joined).expect("a server");
        // The secret is in no debug output.
        let printed = format!("{server:?} {joined:?}");
        assert!(!printed.contains("7KQ2M") && !printed.contains(&whole.to_code()[..11]));
        assert!(server_ref(&target(&whole.to_uri())).is_ok());
        assert!(server_ref(&target(&code("night.example.org", 7800, None).to_code())).is_ok());
        for (bad, said) in [
            ("", "Paste a whole join code first."),
            ("F", "Paste a whole join code first."),
            ("night.example.org", an_address()),
            ("7KQ2M-9X01T", "Paste a whole join code first."),
            ("parties://night.example.org", no_link()),
        ] {
            assert_eq!(server_ref(&target(bad)).err().as_deref(), Some(said));
        }
    }
}
