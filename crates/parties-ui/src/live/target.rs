//! From what the join dialog holds to the server the engine connects to,
//! and to the server it asks how it is before that.

use parties_core::{OwnerClaimToken, ServerRef};
use parties_identity::{Host, JoinCode, JoinLink};
use parties_store::PartyAddress;

use super::effect::{JoinTarget, Lookup};
use super::limits::DEFAULT_PORT;
use crate::model::JoinDialog;

/// The join link a text is, when it is a whole one. Anything else that
/// starts like a link is a link that is still being typed, or a broken
/// one: neither names a party.
fn link(text: &str) -> Option<JoinLink> {
    let is_link = text
        .get(..8)
        .is_some_and(|scheme| scheme.eq_ignore_ascii_case("parties:"));
    if is_link {
        JoinLink::parse(text).ok()
    } else {
        None
    }
}

/// The join code a link in the address field carries, as the ten
/// characters the boxes of the dialog show. The user put the link there:
/// its code is theirs to see, as a code they type is.
pub fn link_code(text: &str) -> Option<String> {
    let link = link(text.trim())?;
    let code = link.join_code()?.expose_compact();
    let characters = JoinDialog::code_characters(&code);
    (characters.len() == JoinDialog::CODE_LEN).then(|| characters.into_iter().collect())
}

/// The party the address field names, once it names one: a whole join
/// link, which brings the party's key along, or a host with or without a
/// port. `None` while the field holds less than that: nothing is asked
/// about half an address.
pub fn lookup(text: &str) -> Option<Lookup> {
    let text = text.trim();
    let (host, port, key) = if text
        .get(..8)
        .is_some_and(|scheme| scheme.eq_ignore_ascii_case("parties:"))
    {
        let link = link(text)?;
        (link.host().clone(), link.port(), Some(*link.server_key()))
    } else {
        let (host, port) = host_and_port(text)?;
        (host, port, None)
    };
    Some(Lookup {
        text: text.to_owned(),
        address: PartyAddress::new(host, port).ok()?,
        key,
        serial: 0,
    })
}

/// A host and a port out of what was typed: "night.example.org",
/// "night.example.org:7801", "192.0.2.7:7800", `[2001:db8::1]:7800`. The
/// port of the product stands in for one that is left out.
fn host_and_port(text: &str) -> Option<(Host, u16)> {
    let (host, port) = match text.rsplit_once(':') {
        // The colons of a bare IPv6 address are not a port.
        Some((host, port)) if !host.contains(':') || host.ends_with(']') => {
            (host, port.parse().ok().filter(|port| *port != 0)?)
        }
        _ => (text, DEFAULT_PORT),
    };
    Some((Host::parse(host).ok()?, port))
}

/// The server the join dialog names, with what the user brings along.
///
/// # Errors
///
/// The sentence the dialog shows when the address is neither a join link
/// nor a host, or the join code is not one.
pub fn server_ref(target: &JoinTarget) -> Result<ServerRef, String> {
    let text = target.address.trim();
    let typed_code = match &target.code {
        Some(code) => Some(
            JoinCode::parse(code)
                .map_err(|_| "A join code has ten letters and digits.".to_owned())?,
        ),
        None => None,
    };
    let is_link = text
        .get(..8)
        .is_some_and(|scheme| scheme.eq_ignore_ascii_case("parties:"));
    let mut server = if is_link {
        let link =
            JoinLink::parse(text).map_err(|_| "That is not a complete join link.".to_owned())?;
        let has_code = link.join_code().is_some();
        let mut server =
            ServerRef::link(&link).map_err(|_| "That is not a complete join link.".to_owned())?;
        // A code typed next to a link without one goes with it.
        if let (false, Some(code)) = (has_code, typed_code) {
            server = server.with_join_code(code);
        }
        server
    } else {
        let (host, port) = host_and_port(text)
            .ok_or_else(|| "That is neither an address nor a join link.".to_owned())?;
        let address = PartyAddress::new(host, port)
            .map_err(|_| "That is neither an address nor a join link.".to_owned())?;
        let mut server = ServerRef::address(address);
        if let Some(key) = target.accepted_key {
            server = server.with_server_key(key);
        }
        if let Some(code) = typed_code {
            server = server.with_join_code(code);
        }
        server
    };
    if let Some(name) = &target.name {
        server = server.with_display_name(name.clone());
    }
    // The claim of a new server stands in for a join code: the engine
    // presents it with this one connect and keeps it nowhere.
    if let Some(claim) = &target.claim {
        server = server.with_owner_claim(OwnerClaimToken::new(*claim.expose()));
    }
    Ok(server)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(address: &str) -> JoinTarget {
        JoinTarget {
            address: address.to_owned(),
            code: None,
            name: None,
            accepted_key: None,
            claim: None,
        }
    }

    #[test]
    fn a_host_takes_the_port_of_the_product_when_none_is_typed() {
        let (host, port) = host_and_port("night.example.org").expect("a host");
        assert_eq!(host.to_string(), "night.example.org");
        assert_eq!(port, DEFAULT_PORT);
        assert_eq!(
            host_and_port("night.example.org:7801").map(|at| at.1),
            Some(7801)
        );
        assert_eq!(host_and_port("192.0.2.7:9").map(|at| at.1), Some(9));
        assert_eq!(
            host_and_port("[2001:db8::1]:7802").map(|at| at.1),
            Some(7802)
        );
        assert_eq!(
            host_and_port("[2001:db8::1]").map(|at| at.1),
            Some(DEFAULT_PORT)
        );
    }

    #[test]
    fn what_is_not_an_address_is_refused_in_words() {
        for bad in [
            "",
            "night shift",
            "host:0",
            "host:port",
            "host:70000",
            "2001:db8::1",
        ] {
            assert!(host_and_port(bad).is_none(), "{bad}");
        }
        assert_eq!(
            server_ref(&target("night shift")).err().as_deref(),
            Some("That is neither an address nor a join link.")
        );
        assert_eq!(
            server_ref(&target("parties://night.example.org"))
                .err()
                .as_deref(),
            Some("That is not a complete join link.")
        );
        let mut coded = target("night.example.org");
        coded.code = Some("not a code".to_owned());
        assert_eq!(
            server_ref(&coded).err().as_deref(),
            Some("A join code has ten letters and digits.")
        );
    }

    #[test]
    fn a_lookup_needs_a_whole_address_or_a_whole_link() {
        let named = lookup(" night.example.org ").expect("a host");
        assert_eq!(named.text, "night.example.org");
        assert_eq!(named.address.to_string(), "night.example.org:7800");
        assert_eq!(named.key, None);
        assert_eq!(
            lookup("192.0.2.7:7801").map(|asked| asked.address.to_string()),
            Some("192.0.2.7:7801".to_owned())
        );
        // Half an address, and what is no address, name no party.
        for partial in [
            "",
            "   ",
            "night shift",
            "night.example.org:",
            "night.example.org:0",
            "night.example.org:port",
            "parties:",
            "parties://night.example.org",
            "parties://night.example.org:7800/j/7KQ2M-9X01T",
            // An address that names no single host is never asked.
            "0.0.0.0",
            "255.255.255.255:7800",
            "224.0.0.1",
        ] {
            assert_eq!(lookup(partial), None, "{partial:?}");
        }
        // A whole link names the party and brings its key.
        let key = crate::live::testing::key(1);
        let with_code = format!("parties://night.example.org:7801/j/7KQ2M-9X01T#k={key}");
        let linked = lookup(&with_code).expect("a link");
        assert_eq!(linked.address.to_string(), "night.example.org:7801");
        assert_eq!(linked.key, Some(key));
        assert_eq!(link_code(&with_code).as_deref(), Some("7KQ2M9X01T"));
        // A link without a code has none, and neither has an address.
        let bare = format!("PARTIES://night.example.org:7801#k={key}");
        assert!(lookup(&bare).is_some());
        assert_eq!(link_code(&bare), None);
        assert_eq!(link_code("night.example.org"), None);
        assert_eq!(link_code("parties://night.example.org/j/7KQ2M-9X01T"), None);
    }

    #[test]
    fn an_address_and_a_code_make_a_server() {
        let mut coded = target(" night.example.org:7800 ");
        coded.code = Some("7KQ2M9X01T".to_owned());
        coded.name = Some("Mila".to_owned());
        assert!(server_ref(&coded).is_ok());
    }
}
