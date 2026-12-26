//! `THIRD-PARTY-NOTICES.txt`: a list of everything, and below it every text
//! once, with who uses it. And `licences.json`, which says the same to the
//! page of a client for phones.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use serde_json::json;

use super::Product;
use super::collect::{Kind, Part};
use super::expression::one_space;

/// The texts of some parts, each once.
struct Texts<'a> {
    /// The texts, in the order in which the parts name them.
    all: Vec<&'a str>,
    /// The places in that list of the texts of each part.
    of_parts: Vec<Vec<usize>>,
}

impl<'a> Texts<'a> {
    /// Two texts that only break their lines differently are one.
    fn of(parts: &'a [Part]) -> Self {
        // The places of the texts, by the text with its line breaks taken out.
        let mut places = BTreeMap::new();
        let mut all = Vec::new();
        let mut of_parts = Vec::new();
        for part in parts {
            let mut of_part = Vec::new();
            for text in &part.texts {
                let place = *places.entry(one_space(text)).or_insert_with(|| {
                    all.push(text.as_str());
                    all.len() - 1
                });
                if !of_part.contains(&place) {
                    of_part.push(place);
                }
            }
            of_parts.push(of_part);
        }
        Self { all, of_parts }
    }
}

/// What a part is called: its name, with its version if it has one.
fn name_of(part: &Part) -> String {
    match &part.version {
        Some(version) => format!("{} {version}", part.name),
        None => part.name.clone(),
    }
}

/// The crate or the Java library a part is inside of.
fn owner_of(part: &Part) -> Option<String> {
    match &part.kind {
        Kind::Work { inside, .. } | Kind::JavaWork { inside } => {
            Some(format!("{} {}", inside.0, inside.1))
        }
        Kind::Crate(_) | Kind::Std | Kind::Beside { .. } => None,
    }
}

/// Writes what the page of a client shows: `own`, the text of our own
/// licence, and the parts with their texts. The numbers of the texts are
/// places in the list of them, from 0.
#[must_use]
pub fn write_page(own: &str, parts: &[Part]) -> String {
    let texts = Texts::of(parts);
    let parts: Vec<_> = parts
        .iter()
        .zip(&texts.of_parts)
        .map(|(part, of_part)| {
            json!({
                "name": part.name,
                "version": part.version,
                "part_of": owner_of(part),
                "licence": part.licence,
                "authors": part.authors,
                "source": part.url,
                "texts": of_part,
            })
        })
        .collect();
    json!({ "own": own, "parts": parts, "texts": texts.all }).to_string()
}

/// Writes the notices of `product`, built for `target`.
#[must_use]
pub fn write(product: Product, target: &str, parts: &[Part]) -> String {
    let texts = Texts::of(parts);
    let mut users = vec![Vec::<String>::new(); texts.all.len()];
    let mut list = String::new();
    for (part, of_part) in parts.iter().zip(&texts.of_parts) {
        let name = name_of(part);
        for &place in of_part {
            if !users[place].contains(&name) {
                users[place].push(name.clone());
            }
        }
        let _ = writeln!(list, "\n{name}");
        if let Some(owner) = owner_of(part) {
            let _ = writeln!(list, "    Part of: {owner}");
        }
        let _ = writeln!(list, "    Licence: {}", part.licence);
        if !part.authors.is_empty() {
            let _ = writeln!(list, "    Authors: {}", part.authors.join(", "));
        }
        if let Some(url) = &part.url {
            let _ = writeln!(list, "    Source:  {url}");
        }
        let of_part: Vec<_> = of_part.iter().map(|at| (at + 1).to_string()).collect();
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
    for (at, (text, users)) in texts.all.iter().zip(&users).enumerate() {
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
