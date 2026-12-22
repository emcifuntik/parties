//! The made-up language of the tests: English that can be told from
//! English. Every letter has an accent, so a letter without one did not
//! come through a message; every message stands between two marks, so a
//! message that is glued into another one or cut can be seen; and vowels
//! stand twice, which makes a text about two fifths longer, as German and
//! Finnish are.

use std::borrow::Cow;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::{Catalogue, Language, Source, bundle};

/// Its tag, from the range that is kept for private use.
pub(crate) const TAG: &str = "qps";
/// The marks around a message. They are letters of every Latin font, so
/// they change no height of a line, and no English text has them.
pub const MARKS: (char, char) = ('\u{ab}', '\u{bb}');

impl Language {
    /// The made-up language. It is in no list until a test offers it.
    pub const PSEUDO: Self = Self(usize::MAX);
}

static OFFERED: AtomicBool = AtomicBool::new(false);

/// Puts the made-up language among the languages of the program: with it
/// there are two, and a choice to make.
pub fn offer() {
    OFFERED.store(true, Ordering::Relaxed);
}

pub(crate) fn offered() -> bool {
    OFFERED.load(Ordering::Relaxed)
}

impl Catalogue {
    pub(crate) fn pseudo(english: &Source, ids: &[&str]) -> Self {
        let mut bundle = bundle(english);
        bundle.set_transform(Some(accented));
        let mut catalogue = Self {
            bundle,
            fixed: Box::default(),
            marked: true,
        };
        catalogue.fill(ids, None);
        catalogue
    }
}

pub(crate) fn marked(text: &str) -> String {
    format!("{}{text}{}", MARKS.0, MARKS.1)
}

/// What of `text` stands outside of every message. If all of it came
/// through one, that has no letter without an accent. Where a message is
/// shown in several elements, `text` may be a part of one: its beginning,
/// without the mark that closes it, or its end, without the one that opens
/// it.
pub fn outside(text: &str) -> String {
    let mut depth = 0_u32;
    let mut outside = String::new();
    for letter in text.chars() {
        if letter == MARKS.0 {
            depth += 1;
        } else if letter == MARKS.1 {
            if depth == 0 {
                // What came before was the end of a message.
                outside.clear();
            }
            depth = depth.saturating_sub(1);
        } else if depth == 0 {
            outside.push(letter);
        }
    }
    outside
}

const PLAIN: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
const ACCENTED: &str = "\u{c5}\u{181}\u{c7}\u{110}\u{c9}\u{191}\u{11c}\u{124}\u{ce}\u{134}\u{136}\u{13d}\u{1e40}\u{d1}\u{d6}\u{1e56}\u{1ea0}\u{154}\u{160}\u{162}\u{db}\u{1e7c}\u{174}\u{1e8a}\u{dd}\u{17d}\u{e5}\u{180}\u{e7}\u{111}\u{e9}\u{192}\u{11d}\u{125}\u{ee}\u{135}\u{137}\u{13a}\u{1e41}\u{f1}\u{f6}\u{1e57}\u{1ea1}\u{155}\u{161}\u{163}\u{fb}\u{1e7d}\u{175}\u{1e8b}\u{fd}\u{17e}";

fn accented(text: &str) -> Cow<'_, str> {
    let mut longer = String::with_capacity(text.len() * 3);
    for letter in text.chars() {
        let changed = PLAIN
            .chars()
            .zip(ACCENTED.chars())
            .find_map(|(plain, accented)| (plain == letter).then_some(accented))
            .unwrap_or(letter);
        longer.push(changed);
        if matches!(letter, 'a' | 'e' | 'i' | 'o' | 'u') {
            longer.push(changed);
        }
    }
    longer.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_letter_gets_an_accent_of_its_own() {
        assert_eq!(PLAIN.chars().count(), ACCENTED.chars().count());
        let mut seen: Vec<char> = ACCENTED.chars().collect();
        seen.sort_unstable();
        seen.dedup();
        assert_eq!(seen.len(), 52);
        assert!(seen.iter().all(|letter| !letter.is_ascii()));
    }

    #[test]
    fn a_text_grows_by_about_two_fifths() {
        let text = "Choose your devices and how your voice is picked up.";
        let longer = accented(text).chars().count() as f32 / text.chars().count() as f32;
        assert!((1.25..1.5).contains(&longer), "{longer}");
    }

    #[test]
    fn what_is_outside_of_a_message_is_found() {
        assert_eq!(outside(&marked(&accented("Kick Sara?"))), "");
        assert_eq!(outside("\u{ab}Kick \u{ab}Sara\u{bb}?\u{bb}"), "");
        assert_eq!(outside("\u{ab}Idle\u{bb} \u{b7} 12 min"), " \u{b7} 12 min");
        // The end of a message that began in the element before.
        assert_eq!(outside(" invited Sara\u{bb} 12:30"), " 12:30");
        assert_eq!(outside("\u{ab}Kick Sara"), "");
    }
}
