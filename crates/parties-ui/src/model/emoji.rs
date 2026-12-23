//! The emoji picker: what it is open for, what it lists, and how a name
//! finds an emoji.
//!
//! The emoji and their names are the table of the `emojis` crate, which is
//! the list of the Unicode standard with the short names people type
//! (`:tada:`). The picker offers each emoji once: a hand, a face or a
//! person in its plain form, without its five skin tones.

use emojis::Emoji;

use super::MessageId;
use crate::msg;

/// What an emoji that is picked is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EmojiTarget {
    /// It goes into the message being written, where the caret is.
    Draft,
    /// It becomes the user's reaction to a message.
    Reaction(MessageId),
}

/// A page of the picker.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum EmojiGroup {
    /// The emoji the user picked last, newest first.
    #[default]
    Recent,
    Smileys,
    People,
    Nature,
    Food,
    Travel,
    Activities,
    Objects,
    Symbols,
    Flags,
}

impl EmojiGroup {
    /// The pages in the order the picker lists them.
    pub const ALL: [Self; 10] = [
        Self::Recent,
        Self::Smileys,
        Self::People,
        Self::Nature,
        Self::Food,
        Self::Travel,
        Self::Activities,
        Self::Objects,
        Self::Symbols,
        Self::Flags,
    ];

    /// The name of the page, as its tab says it to who rests on it and as
    /// the picker titles it.
    pub fn label(self) -> &'static str {
        match self {
            Self::Recent => msg::emoji_recent(),
            Self::Smileys => msg::emoji_smileys(),
            Self::People => msg::emoji_people(),
            Self::Nature => msg::emoji_nature(),
            Self::Food => msg::emoji_food(),
            Self::Travel => msg::emoji_travel(),
            Self::Activities => msg::emoji_activities(),
            Self::Objects => msg::emoji_objects(),
            Self::Symbols => msg::emoji_symbols(),
            Self::Flags => msg::emoji_flags(),
        }
    }

    /// The word the ids of the page's tab are made of.
    pub const fn slug(self) -> &'static str {
        match self {
            Self::Recent => "recent",
            Self::Smileys => "smileys",
            Self::People => "people",
            Self::Nature => "nature",
            Self::Food => "food",
            Self::Travel => "travel",
            Self::Activities => "activities",
            Self::Objects => "objects",
            Self::Symbols => "symbols",
            Self::Flags => "flags",
        }
    }

    /// The emoji that stands for the page on its tab.
    pub const fn sign(self) -> &'static str {
        match self {
            Self::Recent => "\u{1f552}",
            Self::Smileys => "\u{1f600}",
            Self::People => "\u{1f44b}",
            Self::Nature => "\u{1f43b}",
            Self::Food => "\u{1f354}",
            Self::Travel => "\u{2708}\u{fe0f}",
            Self::Activities => "\u{26bd}",
            Self::Objects => "\u{1f4a1}",
            Self::Symbols => "\u{2764}\u{fe0f}",
            Self::Flags => "\u{1f3c1}",
        }
    }

    /// The group of the table the page lists; `None` for the recent ones,
    /// which are the user's.
    const fn table(self) -> Option<emojis::Group> {
        Some(match self {
            Self::Recent => return None,
            Self::Smileys => emojis::Group::SmileysAndEmotion,
            Self::People => emojis::Group::PeopleAndBody,
            Self::Nature => emojis::Group::AnimalsAndNature,
            Self::Food => emojis::Group::FoodAndDrink,
            Self::Travel => emojis::Group::TravelAndPlaces,
            Self::Activities => emojis::Group::Activities,
            Self::Objects => emojis::Group::Objects,
            Self::Symbols => emojis::Group::Symbols,
            Self::Flags => emojis::Group::Flags,
        })
    }
}

/// The emoji picker, while it is open.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EmojiPicker {
    pub target: EmojiTarget,
    /// The page on show while nothing is searched for.
    pub group: EmojiGroup,
    /// The text of the search field: a name, or a part of one.
    pub search: String,
    /// The emoji the user picked last, newest first: at most
    /// [`EmojiPicker::MAX_RECENT`].
    pub recent: Vec<String>,
}

/// One emoji the picker offers: the emoji and its name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EmojiChoice {
    pub emoji: &'static str,
    /// "grinning face".
    pub name: &'static str,
}

impl EmojiChoice {
    fn of(emoji: &'static Emoji) -> Self {
        Self {
            emoji: emoji.as_str(),
            name: emoji.name(),
        }
    }
}

impl EmojiPicker {
    /// How many picked emoji are remembered.
    pub const MAX_RECENT: usize = 27;
    /// How many emoji a search lists at most.
    pub const MAX_FOUND: usize = 90;
    /// The longest text the search reads: nothing is named longer.
    pub const MAX_SEARCH: usize = 40;
    /// The emoji a row of the picker holds.
    pub const COLUMNS: usize = 9;

    /// The picker as it opens for `target`: on the recent emoji when
    /// there are some, else on the first page of the table.
    pub fn open(target: EmojiTarget, recent: Vec<String>) -> Self {
        Self {
            target,
            group: if recent.is_empty() {
                EmojiGroup::Smileys
            } else {
                EmojiGroup::Recent
            },
            search: String::new(),
            recent,
        }
    }

    /// What the search looks for: the text of the field, trimmed, in
    /// lower case, without the colons of a short name. Empty when
    /// nothing is searched for.
    pub fn query(&self) -> String {
        self.search
            .trim()
            .trim_matches(':')
            .chars()
            .take(Self::MAX_SEARCH)
            .collect::<String>()
            .to_lowercase()
    }

    /// The title above the emoji: the name of the page, or what the
    /// search found.
    pub fn title(&self) -> String {
        let query = self.query();
        if query.is_empty() {
            self.group.label().to_owned()
        } else if self.shown().is_empty() {
            msg::emoji_none_called(&query)
        } else {
            msg::emoji_called(&query)
        }
    }

    /// The emoji on show: what the search finds, or the page.
    pub fn shown(&self) -> Vec<EmojiChoice> {
        let query = self.query();
        if !query.is_empty() {
            return find(&query);
        }
        match self.group.table() {
            Some(group) => group
                .emojis()
                .filter(|emoji| {
                    emoji
                        .skin_tone()
                        .is_none_or(|tone| tone == emojis::SkinTone::Default)
                })
                .map(EmojiChoice::of)
                .collect(),
            None => self
                .recent
                .iter()
                .filter_map(|emoji| emojis::get(emoji))
                .map(EmojiChoice::of)
                .collect(),
        }
    }
}

/// The emoji a search for `query` (in lower case) lists: those whose name
/// or one of whose short names holds it. The one that is called exactly
/// that comes first ("fire" before "firefighter"), then the ones that
/// begin with it, then the rest; at most [`EmojiPicker::MAX_FOUND`]. Each
/// emoji once, in its plain form.
pub fn find(query: &str) -> Vec<EmojiChoice> {
    let words = query.replace('_', " ");
    let short = query.replace(' ', "_");
    // The table is walked once and whole: it is a few thousand entries,
    // and the best match may be its last.
    let mut is = Vec::new();
    let mut begins = Vec::new();
    let mut holds = Vec::new();
    for emoji in emojis::iter() {
        if emoji
            .skin_tone()
            .is_some_and(|tone| tone != emojis::SkinTone::Default)
        {
            continue;
        }
        let name = emoji.name();
        let found = if name == words || emoji.shortcodes().any(|code| code == short) {
            &mut is
        } else if name.starts_with(&words)
            || emoji.shortcodes().any(|code| code.starts_with(&short))
        {
            &mut begins
        } else if name.contains(&words) || emoji.shortcodes().any(|code| code.contains(&short)) {
            &mut holds
        } else {
            continue;
        };
        if found.len() < EmojiPicker::MAX_FOUND {
            found.push(EmojiChoice::of(emoji));
        }
    }
    is.extend(begins);
    is.extend(holds);
    is.truncate(EmojiPicker::MAX_FOUND);
    is
}

/// Whether `text` is one emoji of the table: what a reaction may be.
pub fn is_emoji(text: &str) -> bool {
    emojis::get(text).is_some()
}

/// The name of an emoji, for who rests on it or cannot see it: "thumbs
/// up". Empty for a text that is no emoji of the table.
pub fn name_of(emoji: &str) -> &'static str {
    emojis::get(emoji).map_or("", Emoji::name)
}

/// `recent` with `emoji` picked: it comes first, once, and the oldest goes
/// when there are more than [`EmojiPicker::MAX_RECENT`]. A text that is no
/// emoji of the table changes nothing.
pub fn picked(mut recent: Vec<String>, emoji: &str) -> Vec<String> {
    if !is_emoji(emoji) {
        return recent;
    }
    recent.retain(|known| known != emoji);
    recent.insert(0, emoji.to_owned());
    recent.truncate(EmojiPicker::MAX_RECENT);
    recent
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(query: &str) -> Vec<&'static str> {
        find(query).into_iter().map(|choice| choice.emoji).collect()
    }

    #[test]
    fn a_name_finds_its_emoji_and_what_begins_with_it_comes_first() {
        let fire = found("fire");
        assert_eq!(fire.first(), Some(&"\u{1f525}"), "{fire:?}");
        // "firecracker" holds it too, and "campfire" only inside.
        assert!(fire.contains(&"\u{1f9e8}"));
        // A short name finds it as well, with or without its colons.
        assert!(found("tada").contains(&"\u{1f389}"));
        assert!(found("+1").contains(&"\u{1f44d}"));
        let picker = EmojiPicker {
            search: " :TADA: ".to_owned(),
            ..EmojiPicker::open(EmojiTarget::Draft, Vec::new())
        };
        assert_eq!(picker.query(), "tada");
        assert!(
            picker
                .shown()
                .iter()
                .any(|choice| choice.emoji == "\u{1f389}")
        );
        assert_eq!(picker.title(), "Emoji called \"tada\"");
    }

    #[test]
    fn nothing_found_says_so_and_lists_nothing() {
        let picker = EmojiPicker {
            search: "qqqq".to_owned(),
            ..EmojiPicker::open(EmojiTarget::Draft, Vec::new())
        };
        assert!(picker.shown().is_empty());
        assert_eq!(picker.title(), "No emoji is called \"qqqq\"");
    }

    #[test]
    fn a_search_is_bounded() {
        // Every emoji with an "a" in its name is far more than a search lists.
        assert_eq!(find("a").len(), EmojiPicker::MAX_FOUND);
    }

    #[test]
    fn a_page_lists_each_emoji_once_without_skin_tones() {
        for group in EmojiGroup::ALL {
            let picker = EmojiPicker {
                group,
                ..EmojiPicker::open(EmojiTarget::Draft, Vec::new())
            };
            let shown = picker.shown();
            if group == EmojiGroup::Recent {
                assert!(shown.is_empty());
                continue;
            }
            assert!(!shown.is_empty(), "{group:?}");
            let mut seen = std::collections::HashSet::new();
            for choice in &shown {
                assert!(seen.insert(choice.emoji), "{} twice", choice.name);
                assert!(!choice.name.contains("skin tone"), "{}", choice.name);
            }
            // The sign of the page is an emoji the table knows.
            assert!(is_emoji(group.sign()), "{group:?}");
        }
    }

    #[test]
    fn the_picker_opens_on_the_recent_ones_when_there_are_some() {
        assert_eq!(
            EmojiPicker::open(EmojiTarget::Draft, Vec::new()).group,
            EmojiGroup::Smileys
        );
        let picker = EmojiPicker::open(EmojiTarget::Draft, vec!["\u{1f525}".to_owned()]);
        assert_eq!(picker.group, EmojiGroup::Recent);
        assert_eq!(picker.shown()[0].name, "fire");
    }

    #[test]
    fn a_picked_emoji_comes_first_once_and_the_oldest_goes() {
        let recent = picked(Vec::new(), "\u{1f525}");
        let recent = picked(recent, "\u{1f44d}");
        let recent = picked(recent, "\u{1f525}");
        assert_eq!(recent, ["\u{1f525}", "\u{1f44d}"]);
        // What is no emoji is not remembered.
        assert_eq!(picked(recent.clone(), "fire"), recent);

        let mut many = Vec::new();
        for choice in find("a") {
            many = picked(many, choice.emoji);
        }
        assert_eq!(many.len(), EmojiPicker::MAX_RECENT);
    }

    #[test]
    fn an_emoji_has_a_name_and_a_word_has_none() {
        assert_eq!(name_of("\u{1f44d}"), "thumbs up");
        assert_eq!(name_of("thumbs up"), "");
        assert!(is_emoji("\u{1f44d}\u{1f3fd}"));
        assert!(!is_emoji("\u{1f44d}\u{1f44d}"));
    }
}
