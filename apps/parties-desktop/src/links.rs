//! `parties://` links that reach the shell from outside: the command line,
//! a second instance, the system's link handler.
//!
//! Such a text comes from a web page or a chat of another program. It is
//! checked as a join link before it goes anywhere (`parties_identity`
//! checks every part), and it is never logged: a link with a join code is
//! a credential.

use parties_identity::{JoinLink, LinkError};

/// The scheme of a join link, with its colon.
const SCHEME: &str = "parties:";

/// Whether an argument is meant as a link: it starts with `parties:`, in
/// any case. Whether it *is* one, [`check`] says.
#[must_use]
pub fn looks_like_link(text: &str) -> bool {
    text.get(..SCHEME.len())
        .is_some_and(|start| start.eq_ignore_ascii_case(SCHEME))
}

/// Checks that `text` is a join link, and returns it as it was given: the
/// join dialog parses it again, as it parses what a user pastes.
///
/// # Errors
///
/// The [`LinkError`] of the first part that is wrong. It does not repeat
/// the text.
pub fn check(text: &str) -> Result<String, LinkError> {
    JoinLink::parse(text).map(|_| text.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_link_is_told_by_its_scheme() {
        assert!(looks_like_link("parties://x"));
        assert!(looks_like_link("PARTIES:whatever"));
        assert!(!looks_like_link("party://x"));
        assert!(!looks_like_link("--parties://x"));
        assert!(!looks_like_link("parties"));
        // A character of several bytes where the scheme would end.
        assert!(!looks_like_link("partie\u{444}://x"));
    }

    #[test]
    fn only_a_whole_join_link_passes() {
        let server = parties_identity::SigningKey::from_seed(&[3; 32]).public_key();
        let link = format!(
            "parties://127.0.0.1:7800#h={}",
            parties_identity::KeyHash::of(&server)
        );
        assert_eq!(check(&link).as_deref(), Ok(link.as_str()));
        assert_eq!(
            check("parties://127.0.0.1:7800"),
            Err(LinkError::MissingKey)
        );
        assert_eq!(check("parties://"), Err(LinkError::Port));
        assert!(check(&format!("{link} --data-dir x")).is_err());
        assert!(check(&"p".repeat(10_000)).is_err());
    }
}
