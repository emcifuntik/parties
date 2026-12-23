//! How people are found by what was typed of their name.

/// Whether `name` is found by what was typed into a search for people:
/// the name holds the text, whatever the case of either. Letters with a
/// mark are not folded: "e" does not find "é". `typed` is in lower case
/// already ([`str::to_lowercase`]); an empty text finds everybody.
///
/// The member list and the mention picker of the composer search with the
/// same rule.
pub fn name_matches(name: &str, typed: &str) -> bool {
    typed.is_empty() || name.to_lowercase().contains(typed)
}

/// Puts the best matches of a mention first: names that start with what
/// was typed before names that only hold it, then by name. `typed` is in
/// lower case.
pub fn mention_order(name: &str, typed: &str) -> (bool, String) {
    let lower = name.to_lowercase();
    (!lower.starts_with(typed), lower)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_found_whatever_their_case() {
        assert!(name_matches("Sara", ""));
        assert!(name_matches("Sara", "sa"));
        assert!(name_matches("SARA", "ar"));
        assert!(!name_matches("Sara", "sb"));
        // A mark on a letter is part of the letter.
        assert!(name_matches("Zoé", "zoé"));
        assert!(!name_matches("Zoé", "zoe"));
    }

    #[test]
    fn a_name_that_starts_with_the_text_comes_first() {
        let mut names = vec!["Lisa", "Sara", "sam", "Isak"];
        names.sort_by_key(|name| mention_order(name, "sa"));
        assert_eq!(names, ["sam", "Sara", "Isak", "Lisa"]);
    }
}
