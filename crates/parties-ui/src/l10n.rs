//! The texts of the window: what makes them out of the messages in
//! `l10n/<language>/ui/`, and the choice of the language.
//!
//! The build script turns each message into a function of [`msg`], so a
//! view never holds a text of its own and never an id: a message that is
//! gone, or an argument that is, does not compile. How a text gets there,
//! and what is not translated, is in `docs/rust-rewrite/16-translation.md`.
//!
//! What is made here rather than in a message is what no single message can
//! say: a list of any length, two sentences one after the other, a number
//! with digits behind the point.

use parties_l10n::{Decimal, Language};

/// A function per message.
// A build without the feature `live` has no use for the texts of errors.
#[cfg_attr(not(feature = "live"), allow(dead_code))]
pub(crate) mod msg {
    include!(concat!(env!("OUT_DIR"), "/messages.rs"));
}

/// The name of the program: the same in every language.
pub const APP: &str = "Parties";

/// The languages the window can be shown in, English first.
pub fn languages() -> Vec<Language> {
    msg::TEXTS.languages()
}

/// The tag of `language`: "en", "pt-BR".
pub fn tag(language: Language) -> &'static str {
    msg::TEXTS.tag(language)
}

/// The name of `language` in the language itself: "English".
pub fn name(language: Language) -> String {
    msg::TEXTS.name(language)
}

/// The language to show: the one the user chose, by its tag, as long as the
/// program has it, else the one nearest to what the system asks for (tags,
/// best first), else English.
pub fn choose(chosen: Option<&str>, system: &[String]) -> Language {
    chosen
        .and_then(|chosen| {
            languages()
                .into_iter()
                .find(|language| tag(*language) == chosen)
        })
        .unwrap_or_else(|| msg::TEXTS.best(system.iter().map(String::as_str)))
}

/// "A", "A and B", "A, B and C".
pub(crate) fn list(items: &[String]) -> String {
    match items {
        [rest @ .., last] if !rest.is_empty() => msg::common_list_last(&row(rest), last),
        _ => row(items),
    }
}

/// "A, B, C": values one after the other, with no word between them.
pub(crate) fn row(items: &[String]) -> String {
    items
        .iter()
        .cloned()
        .reduce(|items, next| msg::common_list_next(&items, &next))
        .unwrap_or_default()
}

/// Two sentences, one after the other: what happened, and why.
pub(crate) fn sentences(first: &str, second: &str) -> String {
    msg::common_sentences(first, second)
}

/// A number with `digits` behind the point.
#[cfg_attr(not(feature = "live"), allow(dead_code))]
pub(crate) fn decimal(value: f64, digits: usize) -> Decimal {
    number(&format!("{value:.digits$}"))
}

/// A number as Rust writes it, with its sign and its point.
#[cfg_attr(not(feature = "live"), allow(dead_code))]
pub(crate) fn number(written: &str) -> Decimal {
    Decimal::new(written, msg::common_decimal_mark())
}

/// The two characters around a name that is drawn in another weight than
/// the sentence it is in. Unicode has them to set a part of a text off, and
/// they are never drawn, so a sentence that forgot to be split still reads
/// as it should.
const STRESS: (char, char) = ('\u{2068}', '\u{2069}');

/// A piece of a sentence with names in it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Part {
    Plain(String),
    Stressed(String),
}

/// `name`, to go into a message and to be found again in the sentence it
/// makes ([`split_stressed`]): where in the sentence a name stands is up to
/// the language.
#[cfg_attr(not(feature = "live"), allow(dead_code))]
pub(crate) fn stressed(name: &str) -> String {
    let name = name.replace([STRESS.0, STRESS.1], "");
    format!("{}{name}{}", STRESS.0, STRESS.1)
}

/// The pieces of `sentence`, in order, with the names that went into it
/// through [`stressed`] apart.
#[cfg_attr(not(feature = "live"), allow(dead_code))]
pub(crate) fn split_stressed(sentence: &str) -> Vec<Part> {
    let mut parts = Vec::new();
    let plain = |text: &str, parts: &mut Vec<Part>| {
        if !text.is_empty() {
            parts.push(Part::Plain(text.to_owned()));
        }
    };
    let mut rest = sentence;
    while let Some((before, after)) = rest.split_once(STRESS.0) {
        let Some((name, after)) = after.split_once(STRESS.1) else {
            break;
        };
        plain(before, &mut parts);
        parts.push(Part::Stressed(name.to_owned()));
        rest = after;
    }
    plain(rest, &mut parts);
    parts
}

#[cfg(test)]
mod tests {
    use super::*;

    fn owned(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| (*item).to_owned()).collect()
    }

    #[test]
    fn a_list_reads_as_one() {
        assert_eq!(list(&[]), "");
        assert_eq!(list(&owned(&["Sara"])), "Sara");
        assert_eq!(list(&owned(&["Sara", "Maks"])), "Sara and Maks");
        assert_eq!(list(&owned(&["Sara", "Maks", "Kai"])), "Sara, Maks and Kai");
        assert_eq!(row(&owned(&["60 fps", "1080p"])), "60 fps, 1080p");
    }

    #[test]
    fn a_name_is_found_again_wherever_the_sentence_has_it() {
        let (plain, name) = (
            |text: &str| Part::Plain(text.to_owned()),
            |text: &str| Part::Stressed(text.to_owned()),
        );
        assert_eq!(
            split_stressed(&msg::chat_joined_with_code(
                &stressed("Jonas"),
                &stressed("Mila")
            )),
            [
                name("Jonas"),
                plain(" joined with a join code from "),
                name("Mila")
            ]
        );
        // A name cannot break out of its place.
        assert_eq!(split_stressed(&stressed("Jo\u{2069}nas")), [name("Jonas")]);
        assert_eq!(split_stressed("Nobody"), [plain("Nobody")]);
        assert_eq!(split_stressed(""), []);
    }

    #[test]
    fn the_choice_of_the_user_comes_before_that_of_the_system() {
        let system = owned(&["xx-YY", "en-GB"]);
        assert_eq!(choose(None, &system), Language::ENGLISH);
        assert_eq!(choose(Some("en"), &owned(&["xx"])), Language::ENGLISH);
        // A language that a later version had, or none at all.
        assert_eq!(choose(Some("xx"), &system), Language::ENGLISH);
        assert_eq!(name(Language::ENGLISH), "English");
    }
}
