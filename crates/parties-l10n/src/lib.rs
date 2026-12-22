//! The texts of the interface at run time.
//!
//! The texts are in Fluent files under `l10n/`, a folder per language, and
//! in the program: nothing is read from the disk. The build script of a
//! program (`parties-l10n-build`) makes a table of them ([`Texts`]) and a
//! function per message, which is all a view ever sees of this:
//!
//! - A message without arguments is a `&'static str` out of a list that is
//!   filled when its language is first used: showing one costs an index.
//! - A message with arguments is formatted each time it is asked for, in
//!   about a microsecond: a view model asks when what it shows changed.
//!
//! The language is one for the process ([`set_language`]), and may change
//! while the program runs: texts asked for after that are in the new one.
//! What shows them has to ask again, which is the business of the program.
//!
//! A message a language lacks is shown in English.

#[cfg(feature = "pseudo")]
pub mod pseudo;

use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};

#[doc(hidden)]
pub use fluent_bundle::FluentValue;
use fluent_bundle::concurrent::FluentBundle;
use fluent_bundle::{FluentArgs, FluentResource};
use unic_langid::LanguageIdentifier;

/// Whether this build has the made-up language of the tests. A program that
/// ships refuses to be built with it.
pub const PSEUDO: bool = cfg!(feature = "pseudo");

/// One of the languages the program has: its place in the list of
/// [`Texts::languages`]. English is the first.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Language(usize);

impl Language {
    /// The language every program has and every other one falls back to.
    pub const ENGLISH: Self = Self(0);
}

/// The language in use, one for the process: all parts of a program are
/// built from the same folders, so a language has the same number in all.
static CURRENT: AtomicUsize = AtomicUsize::new(0);

/// The language in use.
pub fn language() -> Language {
    Language(CURRENT.load(Ordering::Relaxed))
}

/// Shows every text that is asked for from now on in `language`.
pub fn set_language(language: Language) {
    CURRENT.store(language.0, Ordering::Relaxed);
}

/// The messages of one language, as the build script embeds them.
#[derive(Debug)]
pub struct Source {
    /// The tag of the language: `en`, `pt-BR`.
    pub tag: &'static str,
    /// Its messages, in Fluent.
    pub messages: &'static str,
}

/// A number as an argument of a message: the plural form is chosen by it.
pub trait Number {
    #[doc(hidden)]
    fn value(self) -> FluentValue<'static>;
}

macro_rules! numbers {
    ($($kind:ty)*) => {
        $(impl Number for $kind {
            fn value(self) -> FluentValue<'static> {
                self.into()
            }
        })*
    };
}
numbers!(u8 u16 u32 u64 usize i32 i64);

/// A number that is more than its digits: it has some behind the point, or
/// a sign in front. A message takes it as it is written, in the general
/// plural form of the language: "1.0 hours".
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Decimal(String);

impl Decimal {
    /// `written` is what Rust writes for the number; `mark` is what the
    /// language puts where the point is.
    pub fn new(written: &str, mark: &str) -> Self {
        Self(written.replace('.', mark))
    }
}

impl<T: Number + Copy> Number for &T {
    fn value(self) -> FluentValue<'static> {
        (*self).value()
    }
}

impl Number for Decimal {
    fn value(self) -> FluentValue<'static> {
        self.0.into()
    }
}

/// The texts of a part of a program in every language.
pub struct Texts {
    sources: &'static [Source],
    /// The ids of the messages, in the order the functions number them by.
    ids: &'static [&'static str],
    loaded: OnceLock<Box<[OnceLock<Catalogue>]>>,
    #[cfg(feature = "pseudo")]
    pseudo: OnceLock<Catalogue>,
}

/// One language, read.
struct Catalogue {
    bundle: FluentBundle<FluentResource>,
    /// Per message its text if it has no argument; English where the
    /// language has none. Empty for a message with arguments.
    fixed: Box<[Box<str>]>,
    /// Whether the marks of the made-up language go around a message.
    #[cfg(feature = "pseudo")]
    marked: bool,
}

impl Texts {
    /// For the code `parties-l10n-build` writes.
    #[doc(hidden)]
    pub const fn new(sources: &'static [Source], ids: &'static [&'static str]) -> Self {
        Self {
            sources,
            ids,
            loaded: OnceLock::new(),
            #[cfg(feature = "pseudo")]
            pseudo: OnceLock::new(),
        }
    }

    /// The languages the program has, English first.
    pub fn languages(&self) -> Vec<Language> {
        #[cfg(feature = "pseudo")]
        if pseudo::offered() {
            return (0..self.sources.len())
                .map(Language)
                .chain([Language::PSEUDO])
                .collect();
        }
        (0..self.sources.len()).map(Language).collect()
    }

    /// The tag of `language`: what a setting keeps.
    pub fn tag(&self, language: Language) -> &'static str {
        #[cfg(feature = "pseudo")]
        if language == Language::PSEUDO {
            return pseudo::TAG;
        }
        self.sources[language.0].tag
    }

    /// The language for a person who asks for `wanted`, best first: the
    /// first the program has, by its whole tag or else by its language
    /// alone ("de-AT" is answered with "de"), and English for none.
    pub fn best<'a>(&self, wanted: impl IntoIterator<Item = &'a str>) -> Language {
        let languages = self.languages();
        let find = |same: &dyn Fn(&str) -> bool| {
            languages
                .iter()
                .copied()
                .find(|&language| same(self.tag(language)))
        };
        let primary = |tag: &str| {
            tag.split(['-', '_'])
                .next()
                .unwrap_or_default()
                .to_ascii_lowercase()
        };
        wanted
            .into_iter()
            .find_map(|wanted| {
                find(&|tag| tag.eq_ignore_ascii_case(wanted))
                    .or_else(|| find(&|tag| primary(tag) == primary(wanted)))
            })
            .unwrap_or(Language::ENGLISH)
    }

    /// The name of `language` in the language itself, whichever is in use:
    /// its message `language-name`.
    pub fn name(&self, language: Language) -> String {
        self.catalogue(language)
            .format("language-name", None)
            .unwrap_or_default()
    }

    /// The text of the message `number`, which has no arguments.
    #[doc(hidden)]
    pub fn fixed(&self, number: usize) -> &str {
        &self.catalogue(language()).fixed[number]
    }

    /// The message `number` with its arguments.
    #[doc(hidden)]
    pub fn format<const N: usize>(
        &self,
        number: usize,
        arguments: [(&'static str, FluentValue<'_>); N],
    ) -> String {
        let arguments: FluentArgs = arguments.into_iter().collect();
        let id = self.ids[number];
        self.catalogue(language())
            .format(id, Some(&arguments))
            .or_else(|| {
                self.catalogue(Language::ENGLISH)
                    .format(id, Some(&arguments))
            })
            .expect("the build found the message in English")
    }

    fn catalogue(&self, language: Language) -> &Catalogue {
        #[cfg(feature = "pseudo")]
        if language == Language::PSEUDO {
            return self
                .pseudo
                .get_or_init(|| Catalogue::pseudo(&self.sources[0], self.ids));
        }
        let loaded = self
            .loaded
            .get_or_init(|| self.sources.iter().map(|_| OnceLock::new()).collect());
        loaded[language.0].get_or_init(|| {
            let english =
                (language != Language::ENGLISH).then(|| &*self.catalogue(Language::ENGLISH).fixed);
            Catalogue::new(&self.sources[language.0], self.ids, english)
        })
    }
}

impl Catalogue {
    fn new(source: &Source, ids: &[&str], english: Option<&[Box<str>]>) -> Self {
        let mut catalogue = Self {
            bundle: bundle(source),
            fixed: Box::default(),
            #[cfg(feature = "pseudo")]
            marked: false,
        };
        catalogue.fill(ids, english);
        catalogue
    }

    /// Makes the texts of the messages without arguments.
    fn fill(&mut self, ids: &[&str], english: Option<&[Box<str>]>) {
        self.fixed = ids
            .iter()
            .enumerate()
            .map(|(number, id)| match self.format(id, None) {
                Some(text) => text.into(),
                None => english
                    .map(|english| english[number].clone())
                    .unwrap_or_default(),
            })
            .collect();
    }

    /// The message `id`: `None` if this language has none, or if it has
    /// arguments and none are given.
    fn format(&self, id: &str, arguments: Option<&FluentArgs>) -> Option<String> {
        let message = self.bundle.get_message(id)?;
        let pattern = message.value()?;
        let mut errors = Vec::new();
        let text = self.bundle.format_pattern(pattern, arguments, &mut errors);
        if !errors.is_empty() {
            return None;
        }
        #[cfg(feature = "pseudo")]
        if self.marked {
            return Some(pseudo::marked(&text));
        }
        Some(text.into_owned())
    }
}

/// The messages of `source`, ready to be formatted. The build has read the
/// same messages with the same parser, so what cannot be read here is a
/// fault of the build and not of a translation.
fn bundle(source: &Source) -> FluentBundle<FluentResource> {
    let tag: LanguageIdentifier = source.tag.parse().expect("a folder is named by a tag");
    let resource =
        FluentResource::try_new(source.messages.to_owned()).expect("the build read the messages");
    let mut bundle = FluentBundle::new_concurrent(vec![tag]);
    // Fluent puts two invisible characters around an argument, which keep
    // a name in Arabic from turning the sentence around. No text had them
    // so far: a copied text would carry them, and a text that is compared
    // or measured would not be the one that is read. The first language
    // written from right to left has to decide this anew.
    bundle.set_use_isolating(false);
    bundle
        .add_resource(resource)
        .expect("the build found no message twice");
    bundle
}

#[cfg(test)]
mod tests {
    use super::*;

    static TEXTS: Texts = Texts::new(
        &[
            Source {
                tag: "en",
                messages: "close = Close\n\
                    kick = Kick { $name }?\n\
                    language-name = English\n\
                    rooms = { $count ->\n    [one] 1 room\n   *[other] { $count } rooms\n}\n",
            },
            Source {
                tag: "pl",
                messages: "language-name = Polski\n\
                    rooms = { $count ->\n    [one] { $count } pok\u{f3}j\n    [few] { $count } pokoje\n   *[many] { $count } pokoi\n}\n",
            },
            Source {
                tag: "pt-BR",
                messages: "language-name = Portugu\u{ea}s\n",
            },
        ],
        &["close", "kick", "rooms"],
    );
    const POLISH: Language = Language(1);

    fn rooms(language: Language, count: u32) -> String {
        let arguments: FluentArgs = [("count", count.value())].into_iter().collect();
        TEXTS
            .catalogue(language)
            .format("rooms", Some(&arguments))
            .expect("every language here has it")
    }

    #[test]
    fn a_number_chooses_the_form_its_language_has() {
        assert_eq!(rooms(Language::ENGLISH, 1), "1 room");
        assert_eq!(rooms(Language::ENGLISH, 0), "0 rooms");
        assert_eq!(rooms(POLISH, 3), "3 pokoje");
        assert_eq!(rooms(POLISH, 5), "5 pokoi");
    }

    #[test]
    fn a_decimal_is_written_with_the_mark_of_the_language() {
        let arguments: FluentArgs = [("count", Decimal::new("1.0", ",").value())]
            .into_iter()
            .collect();
        let text = TEXTS
            .catalogue(Language::ENGLISH)
            .format("rooms", Some(&arguments));
        assert_eq!(text.as_deref(), Some("1,0 rooms"));
    }

    #[test]
    fn what_a_language_lacks_is_english() {
        assert_eq!(TEXTS.name(POLISH), "Polski");
        assert_eq!(TEXTS.name(Language::ENGLISH), "English");
        assert_eq!(TEXTS.catalogue(POLISH).format("kick", None), None);
    }

    #[test]
    fn an_argument_goes_in_as_it_is() {
        assert_eq!(TEXTS.format(1, [("name", "Sara".into())]), "Kick Sara?");
        // Neither a character of Fluent nor an invisible one is added.
        assert_eq!(TEXTS.format(1, [("name", "{ $x }".into())]), "Kick { $x }?");
        // A message without its argument is none: it never shows an id.
        assert_eq!(
            TEXTS.catalogue(Language::ENGLISH).format("kick", None),
            None
        );
    }

    #[test]
    fn the_system_gets_the_nearest_language_or_english() {
        let best = |wanted: &[&str]| TEXTS.tag(TEXTS.best(wanted.iter().copied()));
        assert_eq!(best(&["pl"]), "pl");
        assert_eq!(best(&["PL-pl"]), "pl");
        assert_eq!(best(&["pt-PT"]), "pt-BR");
        assert_eq!(best(&["uk-UA", "pl-PL", "en-US"]), "pl");
        assert_eq!(best(&["uk-UA"]), "en");
        assert_eq!(best(&[]), "en");
    }
}
