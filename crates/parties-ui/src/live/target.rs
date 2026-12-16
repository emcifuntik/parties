//! From the text the join dialog holds to what it says about it, to the
//! party it asks how it is, and to the server the engine connects to.
//!
//! The dialog has one field. Its text is a join code, or the `parties://`
//! link that is another spelling of one; both hold the party's address,
//! its key and, usually, the secret that admits. Everything here is read
//! from the text alone: nothing is sent to say what a code holds, and a
//! typing mistake is told by the check of the code before the client has
//! contacted anyone.

use parties_core::ServerRef;
use parties_identity::{CodeError, JoinCode, JoinLink, ReadError};
use parties_store::PartyAddress;

use super::effect::{JoinTarget, Lookup};
use crate::model::JoinHolds;

/// What the dialog says about ten characters that were a join code once.
pub const SHORT_CODE: &str = "This is the short kind of join code that older versions made. Ask for a new one: a join code now holds the party's address too.";

/// What the dialog says about an address typed where a code belongs.
pub const AN_ADDRESS: &str = "This looks like an address. A party is added with a join code, which holds its address: ask a member for one.";

/// What the dialog says about a code whose content makes no sense although
/// its check fits.
pub const DAMAGED: &str = "This join code is damaged. Ask for a new one.";

/// What the dialog says about a text that starts as a link and is none.
pub const NO_LINK: &str = "This is not a complete join link.";

/// The sentence for a text that is no join code.
fn code_problem(text: &str, error: CodeError) -> JoinHolds {
    let reason = match error {
        // Shorter than a code: still being typed, unless it is one of the
        // codes of before.
        CodeError::TooShort if JoinCode::parse(text).is_ok() => SHORT_CODE.to_owned(),
        CodeError::TooShort => return JoinHolds::Unfinished,
        CodeError::TooLong => "This is longer than a join code.".to_owned(),
        // An address has dots and colons, a join code has neither.
        CodeError::Character { .. } if text.contains(['.', ':']) => AN_ADDRESS.to_owned(),
        CodeError::Character { position } => {
            format!("Character {position} cannot be part of a join code.")
        }
        CodeError::Version => {
            "A join code starts with 1. This one was mistyped, or made by a newer version of Parties."
                .to_owned()
        }
        CodeError::Check => JoinHolds::TYPING_MISTAKE.to_owned(),
        CodeError::Format | CodeError::Host | CodeError::Port | CodeError::Key(_) => {
            DAMAGED.to_owned()
        }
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
            reason: NO_LINK.to_owned(),
        },
    }
}

/// The party the field names, once it holds a whole join code or its
/// link: where it is, and the key an answer must be signed with. `None`
/// while the field holds less than that: nothing is asked about half a
/// code, and nothing at all about a code with a typing mistake.
pub fn lookup(text: &str) -> Option<Lookup> {
    let text = text.trim();
    let code = JoinLink::read(text).ok()?;
    Some(Lookup {
        text: text.to_owned(),
        address: PartyAddress::new(code.host().clone(), code.port()).ok()?,
        key: Some(*code.server_key()),
        serial: 0,
    })
}

/// The server the join dialog names, with what the user brings along: the
/// key of the code, which the server must present before anything is sent
/// to it, and the secret of the code.
///
/// # Errors
///
/// The sentence the dialog shows when its text is no join code.
pub fn server_ref(target: &JoinTarget) -> Result<ServerRef, String> {
    let code = JoinLink::read(&target.code).map_err(|_| match holds(&target.code) {
        JoinHolds::Invalid { reason } => reason,
        _ => "Paste a whole join code first.".to_owned(),
    })?;
    let mut server = ServerRef::link(&code).map_err(|_| DAMAGED.to_owned())?;
    if let Some(name) = &target.name {
        server = server.with_display_name(name.clone());
    }
    Ok(server)
}

#[cfg(test)]
mod tests {
    use parties_identity::Host;

    use super::*;

    fn target(code: &str) -> JoinTarget {
        JoinTarget {
            code: code.to_owned(),
            name: None,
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
            // As it is handed on, as a person types it back, and as its
            // link: the same thing each time.
            assert_eq!(holds(&with_secret.to_code()), party);
            assert_eq!(holds(&with_secret.to_code().to_ascii_lowercase()), party);
            assert_eq!(
                holds(&format!("  {}\n", with_secret.to_code_compact().as_str())),
                party
            );
            assert_eq!(holds(&with_secret.to_uri()), party);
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
        assert_eq!(holds("1"), JoinHolds::Unfinished);
        // One wrong symbol: a typing mistake, told before anything is
        // sent anywhere.
        let mut mistyped = whole.as_bytes().to_vec();
        mistyped[9] = if mistyped[9] == b'A' { b'B' } else { b'A' };
        let mistyped = String::from_utf8(mistyped).expect("ASCII");
        assert_eq!(reason(&mistyped), JoinHolds::TYPING_MISTAKE);
        assert_eq!(lookup(&mistyped), None, "and nobody is asked about it");
        assert_eq!(
            server_ref(&target(&mistyped)).err().as_deref(),
            Some(JoinHolds::TYPING_MISTAKE)
        );
        // A first symbol that is not the version.
        let other_version = format!("2{}", &whole[1..]);
        assert!(reason(&other_version).starts_with("A join code starts with 1."));
        // What was a join code once, and what was typed into "Add by
        // address" once.
        assert_eq!(reason("7KQ2M-9X01T"), SHORT_CODE);
        assert_eq!(reason("7kq2m9x01t"), SHORT_CODE);
        assert_eq!(reason("night.example.org"), AN_ADDRESS);
        assert_eq!(reason("192.0.2.7:7800"), AN_ADDRESS);
        assert_eq!(reason("[2001:db8::1]:7800"), AN_ADDRESS);
        // Other texts.
        assert_eq!(
            reason("night shift!"),
            "Character 11 cannot be part of a join code."
        );
        assert_eq!(reason(&"1".repeat(400)), "This is longer than a join code.");
        assert_eq!(reason("parties://night.example.org"), NO_LINK);
        assert_eq!(
            reason("parties://night.example.org:7800/j/7KQ2M-9X01T"),
            NO_LINK,
            "a link without the party's key is none"
        );
        // No sentence repeats the text.
        for text in [mistyped.as_str(), other_version.as_str(), "7KQ2M-9X01T"] {
            assert!(!reason(text).contains(&text[..5]));
        }
    }

    #[test]
    fn a_lookup_needs_a_whole_code_and_brings_its_key() {
        let key = crate::live::testing::key(1);
        let whole = code("night.example.org", 7801, Some("7KQ2M-9X01T"));
        for spelling in [
            whole.to_code().as_str().to_owned(),
            format!(" {} ", whole.to_code().to_ascii_lowercase()),
            whole.to_uri().as_str().to_owned(),
            code("night.example.org", 7801, None)
                .to_code()
                .as_str()
                .to_owned(),
        ] {
            let asked = lookup(&spelling).expect("a party");
            assert_eq!(asked.text, spelling.trim());
            assert_eq!(asked.address.to_string(), "night.example.org:7801");
            assert_eq!(asked.key, Some(key), "only this key's answer counts");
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
            ("1", "Paste a whole join code first."),
            ("night.example.org", AN_ADDRESS),
            ("7KQ2M-9X01T", SHORT_CODE),
            ("parties://night.example.org", NO_LINK),
        ] {
            assert_eq!(server_ref(&target(bad)).err().as_deref(), Some(said));
        }
    }
}
