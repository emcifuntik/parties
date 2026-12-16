//! The values of a command line that have a form of their own: a server, an
//! id, a set of permissions, a colour, an address range, an audit filter.
//!
//! Each reader is a pure function from the text to the value or to a
//! sentence for the user. A sentence never quotes a secret: the readers of
//! join codes say what is wrong, not what was typed.

use core::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use parties_core::NamedKey;
use parties_identity::join::code::{CodeError, MIN_CODE_LEN, ReadError};
use parties_identity::{Host, JoinCode, JoinLink, PublicKey};
use parties_perm::{CATALOGUE, Permissions};
use parties_proto::v2;
use parties_proto::version::DEFAULT_PORT;

use crate::command::{AddressRange, AuditTargetFilter, RoleRef, ServerAddress};
use crate::text;

/// The scheme of a server link.
const SCHEME: &str = "parties://";

/// The longest timeout a member may be given, in seconds: 28 days
/// (`TimeoutMember` of the schema).
pub const MAX_TIMEOUT_SECONDS: u32 = 28 * 24 * 3600;

/// Reads the server of `--server`.
///
/// | Form | Meaning |
/// |---|---|
/// | A join code: 32 characters or more of `A-Z a-z 0-9 - _` | Where the server is, the hash of its key (the trust anchor) and, usually, the secret of a first contact |
/// | `parties://host:port#h=<key hash>` | A link with the hash of the server's key: the key with that hash is the trust anchor |
/// | `parties://host:port/j/<secret>#h=<key hash>` | The link of a join code: the same as the code |
/// | `parties://host:port#k=<key>` | A link written by hand with the whole key: read as the hash of that key |
/// | `parties://host[:port]`, `host[:port]` | No key: the server must be pinned from an earlier run, or `--trust-on-first-use` is needed |
///
/// The port is 7800 where the form allows leaving it out. An IPv6 address is
/// written in square brackets.
///
/// # Errors
///
/// A sentence for the user. It does not repeat the text: a link may carry
/// a join code.
pub fn server(text: &str) -> Result<ServerAddress, String> {
    let text = text.trim();
    // A join code has neither a dot nor a colon, and its check lets no
    // address pass for one. What looks like a code and is none is told as
    // that, so that a typing mistake in a code is not called a bad
    // address.
    match JoinLink::parse_code(text) {
        Ok(code) => return Ok(server_of(&code)),
        Err(CodeError::EarlierForm) => return Err(EARLIER_FORM.to_owned()),
        Err(error) if looks_like_a_code(text) => {
            return Err(format!("not a join code: {error}"));
        }
        Err(_) => {}
    }
    if text.contains("#") {
        // With a fragment it is a join link, and `parties-identity` reads
        // it strictly.
        let link = JoinLink::parse(text).map_err(|error| format!("not a server link: {error}"))?;
        return Ok(server_of(&link));
    }
    let rest = match text.get(..SCHEME.len()) {
        Some(scheme) if scheme.eq_ignore_ascii_case(SCHEME) => &text[SCHEME.len()..],
        _ if text.contains("://") => {
            return Err("not a server link: the scheme is not parties://".to_owned());
        }
        _ => text,
    };
    let (authority, path) = match rest.find('/') {
        Some(at) => rest.split_at(at),
        None => (rest, ""),
    };
    let join_code = match path {
        "" | "/" => None,
        _ => {
            let code = path
                .strip_prefix("/j/")
                .ok_or("not a server link: the path is not /j/<join code>")?;
            Some(JoinCode::parse(code).map_err(|error| format!("not a server link: {error}"))?)
        }
    };
    let (host, port) = authority_of(authority)?;
    Ok(ServerAddress {
        host,
        port,
        key: None,
        join_code,
    })
}

/// The server a join code or its link names.
#[must_use]
pub fn server_of(code: &JoinLink) -> ServerAddress {
    ServerAddress {
        host: code.host().clone(),
        port: code.port(),
        key: Some(NamedKey::Hash(*code.key_hash())),
        join_code: code.join_code().cloned(),
    }
}

/// What a join code of the form before this one is told: Crockford's
/// Base32 in groups of five, with the whole key.
const EARLIER_FORM: &str = "not a join code: this is a join code of the earlier form (1XXXX-XXXXX-...), which is no longer read; ask for a new one";

/// What the ten characters that were a join code once are told.
const SHORT_FORM: &str = "not a join code: this is the short code of an older version (XXXXX-XXXXX); a join code now holds the server's address and the hash of its key too; ask for a new one";

/// Whether a text is meant as a join code rather than as an address: it
/// has the length of one, nothing an address is written with, and a
/// capital letter or an underscore, which a host name is not written
/// with. (A code of the shortest length without either is one in some
/// thirty million.)
fn looks_like_a_code(text: &str) -> bool {
    let of_a_code =
        |character: char| character.is_ascii_alphanumeric() || matches!(character, '-' | '_' | '=');
    let characters = text
        .chars()
        .filter(|character| !character.is_whitespace())
        .count();
    characters >= MIN_CODE_LEN
        && text
            .chars()
            .all(|character| of_a_code(character) || character.is_whitespace())
        && text
            .chars()
            .any(|character| character.is_ascii_uppercase() || character == '_')
}

/// Reads the join code of `--join-code`, of `PARTIESCTL_JOIN_CODE` or of
/// standard input: the whole code, or its `parties://` link. It must hold
/// a secret: a code that only says where a server is admits nobody.
///
/// # Errors
///
/// A sentence for the user. It does not repeat the text.
pub fn join_code(text: &str) -> Result<JoinLink, String> {
    let code = JoinLink::read(text).map_err(|error| {
        // Ten characters were a join code once, and after them one in
        // Base32 with the whole key.
        if JoinCode::parse(text.trim()).is_ok() {
            SHORT_FORM.to_owned()
        } else if error == ReadError::Code(CodeError::EarlierForm) {
            EARLIER_FORM.to_owned()
        } else {
            format!("not a join code: {error}")
        }
    })?;
    if code.join_code().is_none() {
        return Err(
            "this code only says where the server is: it holds no secret that admits anyone"
                .to_owned(),
        );
    }
    Ok(code)
}

/// Reads `host[:port]`; the port is 7800 when it is left out.
///
/// # Errors
///
/// A sentence for the user.
pub fn authority_of(text: &str) -> Result<(Host, u16), String> {
    // An IPv6 address has colons of its own inside its brackets.
    let (host, port) = match text.rsplit_once(':') {
        Some((host, port)) if !port.ends_with(']') => (host, Some(port)),
        _ => (text, None),
    };
    let host = Host::parse(host).map_err(|_| {
        "not a server address: the host is neither a name, an IPv4 address nor an IPv6 address in brackets"
            .to_owned()
    })?;
    let port = match port {
        None => DEFAULT_PORT,
        // Decimal digits without a sign or a leading zero, as in a link.
        Some(port) => {
            let plain = !port.starts_with('0') && port.bytes().all(|byte| byte.is_ascii_digit());
            match port.parse::<u16>() {
                Ok(port) if plain => port,
                _ => return Err("not a server address: the port is not 1 to 65535".to_owned()),
            }
        }
    };
    Ok((host, port))
}

/// Reads a public key: the text after `k=` in a link.
///
/// # Errors
///
/// A sentence for the user.
pub fn public_key(text: &str) -> Result<PublicKey, String> {
    text.parse::<PublicKey>()
        .map_err(|error| format!("not a public key: {error}"))
}

/// Reads an id: a positive whole number.
///
/// # Errors
///
/// A sentence for the user.
pub fn id(text: &str) -> Result<u64, String> {
    match text.parse::<u64>() {
        Ok(id) if id != 0 => Ok(id),
        _ => Err("an id is a positive whole number".to_owned()),
    }
}

/// Reads a count that must be at least 1.
///
/// # Errors
///
/// A sentence for the user.
pub fn count(text: &str) -> Result<u32, String> {
    match text.parse::<u32>() {
        Ok(count) if count != 0 => Ok(count),
        _ => Err("a whole number from 1 to 4294967295".to_owned()),
    }
}

/// Reads a number that may be 0.
///
/// # Errors
///
/// A sentence for the user.
pub fn number(text: &str) -> Result<u32, String> {
    text.parse::<u32>()
        .map_err(|_| "a whole number from 0 to 4294967295".to_owned())
}

/// Reads a revision.
///
/// # Errors
///
/// A sentence for the user.
pub fn revision(text: &str) -> Result<u64, String> {
    text.parse::<u64>()
        .map_err(|_| "a revision is a whole number".to_owned())
}

/// Reads the category of a channel: an id, or `top` for the top level.
///
/// # Errors
///
/// A sentence for the user.
pub fn parent(text: &str) -> Result<u64, String> {
    match text {
        "top" => Ok(0),
        _ => id(text).map_err(|_| "the id of a category, or `top`".to_owned()),
    }
}

/// Reads a role: an id, or `@everyone`.
///
/// # Errors
///
/// A sentence for the user.
pub fn role(text: &str) -> Result<RoleRef, String> {
    match text {
        "@everyone" => Ok(RoleRef::Everyone),
        _ => id(text)
            .map(RoleRef::Id)
            .map_err(|_| "the id of a role, or `@everyone`".to_owned()),
    }
}

/// Reads one permission by its name in the catalogue of `parties-perm`,
/// whatever the case; `bitN` names a bit the catalogue does not define.
///
/// # Errors
///
/// A sentence for the user.
pub fn permission(name: &str) -> Result<Permissions, String> {
    if let Some(info) = CATALOGUE
        .iter()
        .find(|info| info.name.eq_ignore_ascii_case(name))
    {
        return Ok(info.flag);
    }
    if let Some(bit) = name.strip_prefix("bit")
        && let Ok(bit) = bit.parse::<u32>()
        && bit < 63
        && let Some(flag) = Permissions::from_bits(1 << bit)
    {
        return Ok(flag);
    }
    Err(format!(
        "`{}` is not a permission; `partiesctl permissions` lists them",
        text::visible(name)
    ))
}

/// Reads a set of permissions: names separated by commas, or `none`.
///
/// # Errors
///
/// A sentence for the user that names the first name that is none.
pub fn permissions(text: &str) -> Result<Permissions, String> {
    if text == "none" {
        return Ok(Permissions::EMPTY);
    }
    let mut set = Permissions::EMPTY;
    for name in text.split(',') {
        set |= permission(name.trim())?;
    }
    Ok(set)
}

/// The names of a set of permissions, in the order of the catalogue; a bit
/// the catalogue does not define is `bitN`.
#[must_use]
pub fn permission_names(set: Permissions) -> Vec<String> {
    set.iter()
        .map(|flag| {
            flag.name().map_or_else(
                || format!("bit{}", flag.bits().trailing_zeros()),
                str::to_owned,
            )
        })
        .collect()
}

/// Reads a colour: `#RRGGBB`, `RRGGBB`, or `none`.
///
/// # Errors
///
/// A sentence for the user.
pub fn color(text: &str) -> Result<u32, String> {
    if text == "none" {
        return Ok(0);
    }
    let digits = text.strip_prefix('#').unwrap_or(text);
    if digits.len() == 6 && digits.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        u32::from_str_radix(digits, 16).map_err(|_| "a colour is #RRGGBB".to_owned())
    } else {
        Err("a colour is #RRGGBB, or `none`".to_owned())
    }
}

/// Reads the kind of a channel.
///
/// # Errors
///
/// A sentence for the user.
pub fn channel_kind(text: &str) -> Result<v2::ChannelKind, String> {
    match text {
        "text" => Ok(v2::ChannelKind::Text),
        "voice" => Ok(v2::ChannelKind::Voice),
        "category" => Ok(v2::ChannelKind::Category),
        _ => Err("text, voice or category".to_owned()),
    }
}

/// Reads `true` or `false`.
///
/// # Errors
///
/// A sentence for the user.
pub fn flag(text: &str) -> Result<bool, String> {
    crate::settings::parse_flag(text).ok_or_else(|| "true or false".to_owned())
}

/// Reads how long a timeout lasts: a duration of at most 28 days, or `off`.
///
/// # Errors
///
/// A sentence for the user.
pub fn timeout(text: &str) -> Result<u32, String> {
    if text == "off" {
        return Ok(0);
    }
    let seconds = text::parse_seconds(text)?;
    if seconds > MAX_TIMEOUT_SECONDS {
        return Err("a timeout lasts at most 28 days".to_owned());
    }
    Ok(seconds)
}

/// Reads a range of addresses: `203.0.113.0/24`, `2001:db8::/32`, or one
/// address. The bits after the prefix are set to zero.
///
/// # Errors
///
/// A sentence for the user.
pub fn address_range(text: &str) -> Result<AddressRange, String> {
    let bad = || "an address range is ADDRESS/PREFIX, for example 203.0.113.0/24".to_owned();
    let (address, prefix) = match text.split_once('/') {
        Some((address, prefix)) => (address, Some(prefix)),
        None => (text, None),
    };
    let address: IpAddr = address.parse().map_err(|_| bad())?;
    let width: u8 = if address.is_ipv4() { 32 } else { 128 };
    let prefix_len = match prefix {
        None => width,
        Some(prefix) => match prefix.parse::<u8>() {
            Ok(prefix) if prefix <= width => prefix,
            _ => {
                return Err(format!(
                    "the prefix of an IPv{} range is 0 to {width}",
                    if width == 32 { 4 } else { 6 }
                ));
            }
        },
    };
    let address = match address {
        IpAddr::V4(address) => {
            let mask = u32::MAX
                .checked_shl(32 - u32::from(prefix_len))
                .unwrap_or(0);
            IpAddr::V4(Ipv4Addr::from(u32::from(address) & mask))
        }
        IpAddr::V6(address) => {
            let mask = u128::MAX
                .checked_shl(128 - u32::from(prefix_len))
                .unwrap_or(0);
            IpAddr::V6(Ipv6Addr::from(u128::from(address) & mask))
        }
    };
    Ok(AddressRange {
        address,
        prefix_len,
    })
}

/// The kinds of thing an audit entry can be about, with their names on the
/// command line and in the output.
pub const AUDIT_TARGET_KINDS: [(v2::AuditTargetKind, &str); 7] = [
    (v2::AuditTargetKind::Server, "server"),
    (v2::AuditTargetKind::Channel, "channel"),
    (v2::AuditTargetKind::Role, "role"),
    (v2::AuditTargetKind::Member, "member"),
    (v2::AuditTargetKind::Message, "message"),
    (v2::AuditTargetKind::JoinCode, "join_code"),
    (v2::AuditTargetKind::Ban, "ban"),
];

/// Reads the target filter of the audit log: `KIND` or `KIND:ID`.
///
/// # Errors
///
/// A sentence for the user.
pub fn audit_target(text: &str) -> Result<AuditTargetFilter, String> {
    let (kind, target) = match text.split_once(':') {
        Some((kind, target)) => (kind, Some(target)),
        None => (text, None),
    };
    let kind = AUDIT_TARGET_KINDS
        .iter()
        .find(|(_, name)| *name == kind)
        .map(|(kind, _)| *kind)
        .ok_or_else(|| {
            format!(
                "a target is KIND or KIND:ID, and the kinds are {}",
                AUDIT_TARGET_KINDS.map(|(_, name)| name).join(", ")
            )
        })?;
    let id = match target {
        None => 0,
        Some(target) => id(target)?,
    };
    Ok(AuditTargetFilter { kind, id })
}

/// The prefix of the names of audit actions in the schema.
const AUDIT_ACTION_PREFIX: &str = "AUDIT_ACTION_";

/// The name of an audit action on the command line and in the output:
/// the name of the schema in lower case, without its prefix
/// (`member_kicked`).
#[must_use]
pub fn audit_action_name(action: v2::AuditAction) -> String {
    action
        .as_str_name()
        .strip_prefix(AUDIT_ACTION_PREFIX)
        .unwrap_or_else(|| action.as_str_name())
        .to_ascii_lowercase()
}

/// Every audit action this version knows, in the order of the schema.
#[must_use]
pub fn audit_actions() -> Vec<v2::AuditAction> {
    // The numbers of the schema are grouped below 100.
    (1..100)
        .filter_map(|number| v2::AuditAction::try_from(number).ok())
        .collect()
}

/// Reads an audit action by its name.
///
/// # Errors
///
/// A sentence for the user.
pub fn audit_action(text: &str) -> Result<v2::AuditAction, String> {
    let name = format!("{AUDIT_ACTION_PREFIX}{}", text.to_ascii_uppercase());
    match v2::AuditAction::from_str_name(&name) {
        Some(action) if action != v2::AuditAction::Unspecified => Ok(action),
        _ => Err(format!(
            "not an audit action; the actions are {}",
            audit_actions()
                .into_iter()
                .map(audit_action_name)
                .collect::<Vec<_>>()
                .join(", ")
        )),
    }
}

#[cfg(test)]
mod tests {
    use parties_identity::SigningKey;

    use super::*;

    fn key() -> PublicKey {
        SigningKey::from_seed(&[7; 32]).public_key()
    }

    /// The key of [`key`], as a code or a link names it.
    fn named() -> Option<NamedKey> {
        Some(NamedKey::Hash(parties_identity::KeyHash::of(&key())))
    }

    #[test]
    fn a_link_with_a_key_names_the_trust_anchor() {
        // With the hash, as a link is written; and with the whole key, as
        // an operator writes one by hand.
        let hash = parties_identity::KeyHash::of(&key());
        for fragment in [format!("h={hash}"), format!("k={}", key())] {
            let read =
                server(&format!("parties://voice.example.org:7800#{fragment}")).expect("read");
            assert_eq!(read.host.name(), Some("voice.example.org"));
            assert_eq!(read.port, 7800);
            assert_eq!(read.key, named());
            assert_eq!(read.join_code, None);
        }

        let read =
            server(&format!("parties://[::1]:7801/j/7KQ2M-9X01T#k={}", key())).expect("read");
        assert_eq!(read.port, 7801);
        assert_eq!(read.key, named());
        assert_eq!(
            read.join_code.map(|code| code.expose().to_string()),
            Some("7KQ2M-9X01T".to_owned())
        );
    }

    /// A join code of today: the server of [`key`] at 192.0.2.7, port
    /// 7800, with a secret.
    const CODE: &str = "EcAAAgceeDzuKiegDrAcptcE_4CYxRkqnRqYeycAuyr-";

    /// The same in the form before: Base32 in groups, with the whole key.
    const EARLIER: &str = "17000-0G73S-W3SVH-A4YG0-XEMJK-CCFH9-RMGAQ-VTN0Y-RK5V2-ZK5A7-ETQBX-FKVJ9-11XTK-92H3D-4B0KN-W9XT";

    #[test]
    fn a_join_code_is_read_and_what_is_none_is_told_for_what_it_is() {
        // As it is handed on, and as a message wrapped and padded it.
        for text in [
            CODE.to_owned(),
            format!("{}\n{}==", &CODE[..20], &CODE[20..]),
        ] {
            let read = server(&text).expect("a join code");
            assert_eq!(read.host.to_string(), "192.0.2.7");
            assert_eq!(read.port, 7800);
            assert_eq!(read.key, named());
            assert!(read.join_code.is_some());
            assert_eq!(join_code(&text).map(|code| server_of(&code)), Ok(read));
        }
        // Case is part of a code: in lower case it is none, and is told
        // as a mistyped code where it still looks like one.
        let mut mistyped = CODE.to_owned();
        mistyped.replace_range(10..11, "x");
        for read in [
            server(&mistyped),
            join_code(&mistyped).map(|_| unreachable!()),
        ] {
            let error = read.expect_err("a mistyped code");
            assert!(error.starts_with("not a join code: "), "{error}");
            assert!(error.contains("typing mistake"), "{error}");
            assert!(!error.contains(&mistyped[..11]), "{error}");
        }

        // The form before this one, in the spellings it was read in: told
        // for what it is, by both readers, without being repeated.
        for text in [
            EARLIER.to_owned(),
            EARLIER.to_ascii_lowercase(),
            EARLIER.replace('-', ""),
        ] {
            for read in [server(&text), join_code(&text).map(|_| unreachable!())] {
                let error = read.expect_err("an earlier form");
                assert_eq!(error, EARLIER_FORM);
                assert!(error.contains("earlier form") && error.contains("ask for a new one"));
                assert!(!error.contains("W3SVH"));
            }
        }
        // The ten characters of before that: told by the reader of join
        // codes. As a server they are a host name, as they always were.
        let error = join_code("7KQ2M-9X01T").expect_err("the short code");
        assert_eq!(error, SHORT_FORM);
        assert!(error.contains("older version") && error.contains("ask for a new one"));
        assert!(!error.contains("7KQ2M"));
    }

    #[test]
    fn a_long_name_without_a_dot_is_an_address_and_not_a_mistyped_code() {
        // As long as a join code, of its characters, and written as host
        // names are: in lower case.
        let name = "media-relay-of-the-night-shift-in-the-cellar";
        assert!(name.len() >= MIN_CODE_LEN);
        let read = server(name).expect("a host name");
        assert_eq!(read.host.name(), Some(name));
        assert_eq!(read.key, None);
        assert!(!looks_like_a_code(name));
        assert!(looks_like_a_code(CODE));
        assert!(!looks_like_a_code(&CODE[..MIN_CODE_LEN - 1]));
        assert!(!looks_like_a_code(
            "voice.example.org:7800/EcAAAgceeDzuKiegDrAcptcE"
        ));
    }

    #[test]
    fn an_address_without_a_key_is_read_leniently() {
        for (text, host, port) in [
            ("voice.example.org", "voice.example.org", 7800),
            ("voice.example.org:7900", "voice.example.org", 7900),
            ("parties://voice.example.org", "voice.example.org", 7800),
            ("PARTIES://voice.example.org:1/", "voice.example.org", 1),
            ("127.0.0.1:65535", "127.0.0.1", 65535),
            ("[::1]", "[::1]", 7800),
            ("[::1]:7900", "[::1]", 7900),
        ] {
            let read = server(text).expect(text);
            assert_eq!(read.host.to_string(), host, "{text}");
            assert_eq!(read.port, port, "{text}");
            assert_eq!(read.key, None);
            assert_eq!(read.join_code, None);
        }
        let read = server("parties://voice.example.org/j/7KQ2M-9X01T").expect("read");
        assert!(read.join_code.is_some());
        assert_eq!(read.key, None);
    }

    #[test]
    fn a_bad_server_is_refused_without_repeating_it() {
        for text in [
            "",
            "https://voice.example.org",
            "voice.example.org:0",
            "voice.example.org:65536",
            "voice.example.org:port",
            "voice example",
            "::1",
            "parties://voice.example.org/invite/7KQ2M-9X01T",
            "parties://voice.example.org/j/SECRETCODE-TOO-LONG",
            "parties://voice.example.org:7800#k=notakey",
            "parties://voice.example.org:7800#h=notahash",
            "parties://voice.example.org#k=AAAA",
            "0.0.0.0:7800",
        ] {
            let error = server(text).expect_err(text);
            assert!(!error.contains("SECRETCODE"), "{error}");
        }
    }

    #[test]
    fn ids_and_numbers_are_checked() {
        assert_eq!(id("18446744073709551615"), Ok(u64::MAX));
        for bad in ["0", "-1", "18446744073709551616", "1.5", "abc", "", "0x10"] {
            assert!(id(bad).is_err(), "{bad}");
        }
        assert_eq!(count("1"), Ok(1));
        assert!(count("0").is_err());
        assert!(count("4294967296").is_err());
        assert_eq!(number("0"), Ok(0));
        assert!(number("-1").is_err());
        assert_eq!(parent("top"), Ok(0));
        assert_eq!(parent("5"), Ok(5));
        assert!(parent("0").is_err());
        assert_eq!(role("@everyone"), Ok(RoleRef::Everyone));
        assert_eq!(role("12"), Ok(RoleRef::Id(12)));
        assert!(role("everyone").is_err());
    }

    #[test]
    fn permissions_are_named_as_in_the_catalogue() {
        for info in CATALOGUE {
            assert_eq!(permission(info.name), Ok(info.flag));
            assert_eq!(permission(&info.name.to_lowercase()), Ok(info.flag));
        }
        assert_eq!(
            permissions("ViewChannel, SendMessages,kickmembers"),
            Ok(Permissions::VIEW_CHANNEL | Permissions::SEND_MESSAGES | Permissions::KICK_MEMBERS)
        );
        assert_eq!(permissions("none"), Ok(Permissions::EMPTY));
        let error = permissions("ViewChannel,Fly").expect_err("refused");
        assert!(error.contains("`Fly`") && error.contains("partiesctl permissions"));
        assert!(permissions("").is_err());
        assert!(permissions("ViewChannel,").is_err());
        // A name with a control character is shown, not printed raw.
        assert!(
            permission("a\u{1b}b")
                .expect_err("refused")
                .contains("\\u{1b}")
        );
        // A reserved bit keeps a name of its own, both ways.
        let reserved = permission("bit15").expect("a bit");
        assert_eq!(reserved.bits(), 1 << 15);
        assert!(permission("bit63").is_err());
        assert!(permission("bit").is_err());
        assert_eq!(
            permission_names(Permissions::VIEW_CHANNEL | reserved | Permissions::ADMINISTRATOR),
            ["ViewChannel", "bit15", "Administrator"]
        );
        assert_eq!(
            permissions(&permission_names(Permissions::KNOWN).join(",")),
            Ok(Permissions::KNOWN)
        );
    }

    #[test]
    fn colours_kinds_and_flags_are_read() {
        assert_eq!(color("#ff8800"), Ok(0x00ff_8800));
        assert_eq!(color("FF8800"), Ok(0x00ff_8800));
        assert_eq!(color("none"), Ok(0));
        for bad in ["#ff880", "#ff88000", "red", "#gg0000", "+ff880"] {
            assert!(color(bad).is_err(), "{bad}");
        }
        assert_eq!(channel_kind("voice"), Ok(v2::ChannelKind::Voice));
        assert!(channel_kind("stage").is_err());
        assert_eq!(flag("true"), Ok(true));
        assert_eq!(flag("no"), Ok(false));
        assert!(flag("1").is_err());
    }

    #[test]
    fn a_timeout_is_at_most_28_days() {
        assert_eq!(timeout("10m"), Ok(600));
        assert_eq!(timeout("off"), Ok(0));
        assert_eq!(timeout("28d"), Ok(MAX_TIMEOUT_SECONDS));
        assert!(timeout("29d").expect_err("refused").contains("28 days"));
        assert!(timeout("soon").is_err());
    }

    #[test]
    fn address_ranges_are_read_and_masked() {
        let range = address_range("203.0.113.77/24").expect("a range");
        assert_eq!(range.address.to_string(), "203.0.113.0");
        assert_eq!(range.prefix_len, 24);
        let range = address_range("203.0.113.77").expect("a range");
        assert_eq!(range.address.to_string(), "203.0.113.77");
        assert_eq!(range.prefix_len, 32);
        let range = address_range("2001:db8:1:2::9/32").expect("a range");
        assert_eq!(range.address.to_string(), "2001:db8::");
        assert_eq!(range.prefix_len, 32);
        let range = address_range("10.1.2.3/0").expect("a range");
        assert_eq!(range.address.to_string(), "0.0.0.0");
        let range = address_range("::1/128").expect("a range");
        assert_eq!(range.address.to_string(), "::1");
        assert!(
            address_range("203.0.113.0/33")
                .expect_err("refused")
                .contains("0 to 32")
        );
        assert!(
            address_range("::/129")
                .expect_err("refused")
                .contains("0 to 128")
        );
        for bad in ["example.org/24", "203.0.113/24", "203.0.113.0/", "/24", ""] {
            assert!(address_range(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn audit_filters_are_read() {
        assert_eq!(
            audit_target("member:42"),
            Ok(AuditTargetFilter {
                kind: v2::AuditTargetKind::Member,
                id: 42
            })
        );
        assert_eq!(
            audit_target("join_code"),
            Ok(AuditTargetFilter {
                kind: v2::AuditTargetKind::JoinCode,
                id: 0
            })
        );
        assert!(
            audit_target("user:42")
                .expect_err("refused")
                .contains("join_code")
        );
        assert!(audit_target("member:0").is_err());

        assert_eq!(
            audit_action("member_kicked"),
            Ok(v2::AuditAction::MemberKicked)
        );
        assert_eq!(
            audit_action("ROLE_CREATED"),
            Ok(v2::AuditAction::RoleCreated)
        );
        assert!(audit_action("unspecified").is_err());
        assert!(
            audit_action("kicked")
                .expect_err("refused")
                .contains("member_kicked")
        );
        for action in audit_actions() {
            assert_eq!(audit_action(&audit_action_name(action)), Ok(action));
        }
        assert!(audit_actions().len() >= 30);
    }
}
