//! Who a message mentions: what the composer is writing behind an `@`, and
//! whom it offers for it.

use super::{Avatar, RoleId, UserId};

/// The mention the composer is writing: an `@` and what follows it up to
/// the caret.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MentionQuery {
    /// Where the `@` is in the text of the composer, in bytes.
    pub start: usize,
    /// What was typed behind it, up to the caret.
    pub text: String,
}

impl MentionQuery {
    /// The most characters behind the `@` that are still a mention being
    /// written: as many as the longest name has.
    pub const MAX_CHARS: usize = 32;

    /// The mention that is being written at `caret` (a place in `text`, in
    /// bytes), if the text there is one: the nearest `@` before the caret
    /// that stands at the start of the text or behind white space, with at
    /// most [`Self::MAX_CHARS`] characters between it and the caret, none
    /// of them a line break, and no white space right behind the `@`.
    pub fn at(text: &str, caret: usize) -> Option<Self> {
        let before = text.get(..caret)?;
        let start = before.rfind('@')?;
        let typed = &before[start + 1..];
        let opens = before[..start]
            .chars()
            .next_back()
            .is_none_or(char::is_whitespace);
        let written = !typed.starts_with(char::is_whitespace)
            && !typed.contains(['\n', '\r'])
            && typed.chars().count() <= Self::MAX_CHARS;
        (opens && written).then(|| Self {
            start,
            text: typed.to_owned(),
        })
    }

    /// Where the query ends in the text of the composer, in bytes.
    pub fn end(&self) -> usize {
        self.start + 1 + self.text.len()
    }

    /// What the composer reads at a mention of `name` that was just put
    /// into its text with [`Self::complete`], which left the caret at
    /// `caret`: the name and the space behind it. A list that holds this
    /// as its query and finds nobody for it is what "this mention is
    /// written" looks like: the composer then asks nothing as the user
    /// types on behind the name.
    pub fn written(name: &str, caret: usize) -> Self {
        let text = format!("{name} ");
        Self {
            start: caret.saturating_sub(text.len() + 1),
            text,
        }
    }

    /// Puts the mention of `name` where the query stands in `draft`:
    /// `@name` and a space take the place of the `@` and what was typed
    /// behind it. Returns the new text and where the caret belongs in it.
    ///
    /// A draft that no longer reads as it did when the query was made
    /// (the user typed on) has the mention put where the same text is
    /// found last, or at its end.
    pub fn complete(&self, draft: &str, name: &str) -> (String, usize) {
        let typed = format!("@{}", self.text);
        let found = draft
            .get(self.start..self.end())
            .filter(|there| *there == typed)
            .map(|_| self.start)
            .or_else(|| draft.rfind(&typed));
        let mention = format!("@{name} ");
        match found {
            Some(start) => {
                // What follows keeps the space it starts with: one space
                // stands between the name and it either way.
                let rest = &draft[start + typed.len()..];
                let rest = rest.strip_prefix(' ').unwrap_or(rest);
                let mut text = String::with_capacity(draft.len() + mention.len());
                text.push_str(&draft[..start]);
                text.push_str(&mention);
                let caret = text.len();
                text.push_str(rest);
                (text, caret)
            }
            None => {
                let mut text = draft.to_owned();
                if !text.is_empty() && !text.ends_with(char::is_whitespace) {
                    text.push(' ');
                }
                text.push_str(&mention);
                let caret = text.len();
                (text, caret)
            }
        }
    }
}

/// Who a mention names.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum MentionTarget {
    Member(UserId),
    Role(RoleId),
    /// Everyone who can read the channel.
    Everyone,
}

/// One row of the mention picker.
#[derive(Clone, Debug, PartialEq)]
pub struct MentionRow {
    pub target: MentionTarget,
    /// What the mention reads in the text, without the `@`.
    pub name: String,
    /// The line beside the name: the name a member gave themself when
    /// they go by another one here, "Role", "Everyone in this channel".
    pub detail: String,
    /// The picture of a member; a role and everyone have none.
    pub avatar: Option<Avatar>,
}

/// The list the composer shows while a mention is being written.
#[derive(Clone, Debug, PartialEq)]
pub struct MentionPicker {
    pub query: MentionQuery,
    /// Who the text finds, best first: at most [`Self::MAX_ROWS`]. Empty
    /// when it finds nobody; the list is then not shown.
    pub rows: Vec<MentionRow>,
    /// The row Enter and Tab take, by its place.
    pub selected: usize,
}

impl MentionPicker {
    /// The most rows the list shows.
    pub const MAX_ROWS: usize = 8;

    /// The row Enter and Tab take.
    pub fn chosen(&self) -> Option<&MentionRow> {
        self.rows.get(self.selected)
    }

    /// The place a step up (a negative `by`) or down leads to: past the
    /// last row is the first again, and before the first the last.
    pub fn stepped(&self, by: i32) -> usize {
        let rows = i32::try_from(self.rows.len()).unwrap_or(i32::MAX);
        if rows == 0 {
            return 0;
        }
        let place = i32::try_from(self.selected).unwrap_or(0).min(rows - 1);
        usize::try_from((place + by.signum()).rem_euclid(rows)).unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn query(start: usize, text: &str) -> Option<MentionQuery> {
        Some(MentionQuery {
            start,
            text: text.to_owned(),
        })
    }

    #[test]
    fn a_mention_starts_at_an_at_sign_behind_white_space() {
        assert_eq!(MentionQuery::at("@", 1), query(0, ""));
        assert_eq!(MentionQuery::at("@sa", 3), query(0, "sa"));
        assert_eq!(MentionQuery::at("hi @sa", 6), query(3, "sa"));
        // The caret is what counts, not the end of the text.
        assert_eq!(MentionQuery::at("hi @sara there", 5), query(3, "s"));
        // A name may hold a space.
        assert_eq!(MentionQuery::at("@Mila K", 7), query(0, "Mila K"));
        // The nearest one.
        assert_eq!(MentionQuery::at("@a @b", 5), query(3, "b"));
    }

    #[test]
    fn what_is_no_mention_is_none() {
        assert_eq!(MentionQuery::at("", 0), None);
        assert_eq!(MentionQuery::at("hello", 5), None);
        // An address is not a mention.
        assert_eq!(MentionQuery::at("mail me@home", 12), None);
        // Before the sign, and right behind a space after it.
        assert_eq!(MentionQuery::at("hi @sa", 3), None);
        assert_eq!(MentionQuery::at("@ sa", 4), None);
        // A line break ends it, and so does a text that is too long.
        assert_eq!(MentionQuery::at("@sa\nra", 6), None);
        let long = format!("@{}", "a".repeat(MentionQuery::MAX_CHARS));
        assert!(MentionQuery::at(&long, long.len()).is_some());
        let longer = format!("{long}a");
        assert_eq!(MentionQuery::at(&longer, longer.len()), None);
        // A caret that is nowhere in the text, or inside a character.
        assert_eq!(MentionQuery::at("@sa", 9), None);
        assert_eq!(MentionQuery::at("@é", 2), None);
    }

    #[test]
    fn a_chosen_name_takes_the_place_of_what_was_typed() {
        let typed = MentionQuery::at("hi @sa how", 6).expect("a mention");
        assert_eq!(
            typed.complete("hi @sa how", "Sara"),
            ("hi @Sara how".to_owned(), 9)
        );
        let alone = MentionQuery::at("@", 1).expect("a mention");
        assert_eq!(alone.complete("@", "Nadia K"), ("@Nadia K ".to_owned(), 9));
        // The user typed on meanwhile: the same text is found again.
        assert_eq!(alone.complete("so @", "Sara"), ("so @Sara ".to_owned(), 9));
        // What stands there afterwards is the name, up to the caret.
        assert_eq!(
            MentionQuery::written("Sara", 9),
            MentionQuery::at("so @Sara ", 9).expect("the name")
        );
        // Nothing of it is left: the mention goes to the end.
        assert_eq!(
            typed.complete("other text", "Sara"),
            ("other text @Sara ".to_owned(), 17)
        );
        assert_eq!(typed.complete("", "Sara"), ("@Sara ".to_owned(), 6));
    }

    #[test]
    fn the_choice_goes_round() {
        let row = |name: &str| MentionRow {
            target: MentionTarget::Everyone,
            name: name.to_owned(),
            detail: String::new(),
            avatar: None,
        };
        let mut picker = MentionPicker {
            query: MentionQuery {
                start: 0,
                text: String::new(),
            },
            rows: vec![row("a"), row("b"), row("c")],
            selected: 0,
        };
        assert_eq!(picker.stepped(1), 1);
        assert_eq!(picker.stepped(-1), 2);
        picker.selected = 2;
        assert_eq!(picker.stepped(1), 0);
        assert_eq!(picker.chosen().map(|row| row.name.as_str()), Some("c"));
        picker.rows.clear();
        assert_eq!(picker.stepped(1), 0);
        assert_eq!(picker.chosen(), None);
    }
}
