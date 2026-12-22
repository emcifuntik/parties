//! `THIRD-PARTY-NOTICES.txt`: a list of everything, and below it every text
//! once, with who uses it.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use super::Product;
use super::collect::{Kind, Part};
use super::expression::one_space;

/// Writes the notices of `product`, built for `target`.
#[must_use]
pub fn write(product: Product, target: &str, parts: &[Part]) -> String {
    // The numbers of the texts, by the text with its line breaks taken out.
    let mut numbers = BTreeMap::new();
    let mut texts: Vec<(&str, Vec<String>)> = Vec::new();
    let mut list = String::new();
    for part in parts {
        let name = match &part.version {
            Some(version) => format!("{} {version}", part.name),
            None => part.name.clone(),
        };
        let mut of_part = Vec::new();
        for text in &part.texts {
            let number = *numbers.entry(one_space(text)).or_insert_with(|| {
                texts.push((text, Vec::new()));
                texts.len()
            });
            let users = &mut texts[number - 1].1;
            if !users.contains(&name) {
                users.push(name.clone());
            }
            if !of_part.contains(&number) {
                of_part.push(number);
            }
        }
        let _ = writeln!(list, "\n{name}");
        if let Kind::Work { inside, .. } = &part.kind {
            let _ = writeln!(list, "    Part of: {} {}", inside.0, inside.1);
        }
        let _ = writeln!(list, "    Licence: {}", part.licence);
        if !part.authors.is_empty() {
            let _ = writeln!(list, "    Authors: {}", part.authors.join(", "));
        }
        if let Some(url) = &part.url {
            let _ = writeln!(list, "    Source:  {url}");
        }
        let of_part: Vec<_> = of_part.iter().map(usize::to_string).collect();
        let _ = writeln!(list, "    Texts:   {}", of_part.join(", "));
    }

    let mut out = format!(
        "THIRD-PARTY NOTICES\n\n\
         Software and data of other people in {}\n\
         ({target}). Parties itself is under the licence in the\n\
         file LICENSE. Where a licence below offers a choice, Parties uses the\n\
         work under a permissive one.\n\n\
         First comes the list, with the numbers of the licence texts of each entry;\n\
         then the texts.\n{list}",
        product.title(target)
    );
    let line = "=".repeat(78);
    for (at, (text, users)) in texts.iter().enumerate() {
        let users = wrapped(&format!("Text {}. Used by: {}", at + 1, users.join(", ")));
        let _ = write!(out, "\n{line}\n{users}\n{line}\n\n{text}\n");
    }
    out
}

/// The words in lines of at most 78 letters.
fn wrapped(text: &str) -> String {
    let mut out = String::new();
    let mut length = 0;
    for word in text.split(' ') {
        let more = word.chars().count();
        if length > 0 && length + 1 + more > 78 {
            out.push('\n');
            length = 0;
        } else if length > 0 {
            out.push(' ');
            length += 1;
        }
        out.push_str(word);
        length += more;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_stands_once_and_names_its_users() {
        let part = |name: &str, texts: &[&str]| Part {
            kind: Kind::Crate((name.to_owned(), "1.0.0".to_owned())),
            name: name.to_owned(),
            version: Some("1.0.0".to_owned()),
            licence: "MIT".to_owned(),
            authors: Vec::new(),
            url: None,
            texts: texts.iter().map(|&text| text.to_owned()).collect(),
        };
        let text = write(
            Product::Server,
            "here",
            &[
                part("one", &["the same\nwords", "others"]),
                part("two", &["the  same words"]),
            ],
        );
        assert!(text.contains("\none 1.0.0\n    Licence: MIT\n    Texts:   1, 2\n"));
        assert!(text.contains("\ntwo 1.0.0\n    Licence: MIT\n    Texts:   1\n"));
        assert!(text.contains("\nText 1. Used by: one 1.0.0, two 1.0.0\n"));
        assert!(text.contains("\nText 2. Used by: one 1.0.0\n"));
        assert_eq!(text.matches("the same\nwords").count(), 1);
        assert!(!text.contains("the  same words"));
    }

    #[test]
    fn long_lines_break_between_words() {
        let text = wrapped(&"word ".repeat(40));
        assert!(text.lines().all(|line| line.chars().count() <= 78));
        assert_eq!(text.split_whitespace().count(), 40);
    }
}
