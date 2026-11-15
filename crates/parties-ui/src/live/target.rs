//! From what the join dialog holds to the server the engine connects to.

use parties_core::{OwnerClaimToken, ServerRef};
use parties_identity::{Host, JoinCode, JoinLink};
use parties_store::PartyAddress;

use super::effect::JoinTarget;
use super::limits::DEFAULT_PORT;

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
    fn an_address_and_a_code_make_a_server() {
        let mut coded = target(" night.example.org:7800 ");
        coded.code = Some("7KQ2M9X01T".to_owned());
        coded.name = Some("Mila".to_owned());
        assert!(server_ref(&coded).is_ok());
    }
}
