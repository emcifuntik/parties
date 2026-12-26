//! What leaves the window for the system: a text for the clipboard, an
//! address for the browser.

use parties_proto::links::is_link;

use super::super::effect::Effect;
use super::super::view::ViewState;
use crate::msg;

/// The text a "copy" command puts on the clipboard, with the notice that
/// says so.
pub(super) fn copy(text: impl Into<String>, said: &str) -> Vec<Effect> {
    let text = text.into();
    if text.is_empty() {
        return Vec::new();
    }
    vec![Effect::Copy {
        text: text.into(),
        said: said.to_owned(),
    }]
}

/// "Open link", or a press on a link of a message. The address is text of
/// another person, and this is the one way to the browser: what is not an
/// `http` or `https` address from its first letter to its last goes nowhere,
/// whoever sent the command.
pub(super) fn open_link(view: &mut ViewState, address: String) -> Vec<Effect> {
    view.message_menu = None;
    if !is_link(&address) {
        return Vec::new();
    }
    vec![Effect::OpenLink { address }]
}

/// "Copy link".
pub(super) fn copy_link(view: &mut ViewState, address: String) -> Vec<Effect> {
    view.message_menu = None;
    copy(address, msg::link_copied())
}

#[cfg(test)]
mod tests {
    use super::super::super::testing::{NOW, sources};
    use super::super::route;
    use super::*;
    use crate::commands::Command;

    /// What `command` is routed to while the menu of a message is open,
    /// which every command here closes.
    fn effects(command: Command) -> Vec<Effect> {
        let mut view = ViewState::new(true, "Mila");
        view.message_menu = Some(1);
        let effects = route(&mut view, &sources(Vec::new()), command, NOW);
        assert_eq!(view.message_menu, None);
        effects
    }

    #[test]
    fn an_address_goes_to_the_browser_as_it_was_written() {
        for address in [
            "https://example.org/?id=1&host=https%3A%2F%2Fexample.org%2Fserver",
            "HTTP://example.org",
            "https://example.org/\u{433}\u{43e}\u{43b}\u{43e}\u{441}",
        ] {
            assert_eq!(
                effects(Command::OpenLink(address.to_owned())),
                [Effect::OpenLink {
                    address: address.to_owned()
                }]
            );
        }
    }

    #[test]
    fn what_is_not_exactly_one_web_address_opens_nothing() {
        for other in [
            "",
            "file:///C:/Windows/notepad.exe",
            "javascript:alert(1)",
            "C:\\Windows\\notepad.exe",
            "/usr/bin/true",
            "ms-settings:about",
            "example.org",
            "https://",
            "https://example.org\n",
            "https://example.org\nfile:///etc/passwd",
            " https://example.org",
            "https://example.org.",
            "see https://example.org",
            "https://example.org https://example.net",
            "https://example.org\u{202e}gro",
        ] {
            assert_eq!(
                effects(Command::OpenLink(other.to_owned())),
                [],
                "{other:?}"
            );
        }
    }

    #[test]
    fn a_copied_link_is_told() {
        assert_eq!(
            effects(Command::CopyLink("https://example.org".to_owned())),
            [Effect::Copy {
                text: "https://example.org".to_owned().into(),
                said: "Link copied".to_owned(),
            }]
        );
    }
}
