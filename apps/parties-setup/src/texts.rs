//! What the installer says, from the messages in
//! `l10n/<language>/setup.ftl`: how they work is in
//! `docs/architecture/16-translation.md`. The log is in English, whatever
//! the dialogs are in: it is for whoever is asked for help.

use parties_update::Version;

use crate::system::StillRuns;

/// A function per message.
// There is an installer for Windows alone.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) mod msg {
    include!(concat!(env!("OUT_DIR"), "/messages.rs"));
}

/// A question: a dialog with a button that goes ahead.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Question {
    /// What is asked.
    pub title: String,
    /// What that means.
    pub text: String,
    /// The button that goes ahead.
    pub go: &'static str,
    /// The check box, not checked.
    pub choice: Option<&'static str>,
}

/// Shows everything in the language of the user, if there is a translation:
/// `wanted` is what they set in the system, as tags, best first.
pub fn speak(wanted: &[String]) {
    parties_l10n::set_language(msg::TEXTS.best(wanted.iter().map(String::as_str)));
}

/// Whether to install `version` over `before`.
#[must_use]
pub fn ask_install(version: &Version, before: Option<&Version>) -> Question {
    let version_text = version.to_string();
    match before {
        None => Question {
            title: msg::install_title(&version_text),
            text: msg::install_text().to_owned(),
            go: msg::install_go(),
            // An update leaves the setting the user made alone.
            choice: Some(msg::install_start_with_system()),
        },
        Some(before) if before == version => Question {
            title: msg::repair_title(&version_text),
            text: msg::repair_text().to_owned(),
            go: msg::repair_go(),
            choice: None,
        },
        Some(before) => Question {
            title: msg::update_title(&version_text),
            text: msg::update_text(&before.to_string()),
            go: msg::update_go(),
            choice: None,
        },
    }
}

/// Whether to remove the client, and the data with it.
#[must_use]
pub fn ask_uninstall() -> Question {
    Question {
        title: msg::remove_title().to_owned(),
        text: msg::remove_text().to_owned(),
        go: msg::remove_go(),
        choice: Some(msg::remove_data()),
    }
}

/// The title and the text for a client that still runs.
#[must_use]
pub fn still_runs(runs: StillRuns) -> (&'static str, &'static str) {
    let text = if runs.in_call {
        msg::running_in_call()
    } else {
        msg::running_text()
    };
    (msg::running_title(), text)
}

/// The title of a start that could not even begin.
#[must_use]
pub fn could_not_start() -> &'static str {
    msg::could_not_start()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_question_says_what_it_does() {
        let version = |text: &str| text.parse::<Version>().expect("a version");
        let (new, old) = (version("2.1.0"), version("2.0.0"));
        let install = ask_install(&new, None);
        assert_eq!(install.title, "Install Parties 2.1.0?");
        assert_eq!(install.choice, Some("Start Parties when I sign in"));
        assert_eq!(ask_install(&new, Some(&new)).title, "Repair Parties 2.1.0?");
        let update = ask_install(&new, Some(&old));
        assert_eq!((update.go, update.choice), ("Update", None));
        assert_eq!(
            update.text,
            "Version 2.0.0 is installed. Parties closes for the update and opens again; \
             your parties and settings stay as they are."
        );
        assert_eq!(ask_uninstall().go, "Remove");
        assert_ne!(
            still_runs(StillRuns { in_call: true }),
            still_runs(StillRuns { in_call: false })
        );
    }
}
