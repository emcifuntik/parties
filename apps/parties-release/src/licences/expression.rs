//! Licences: what a crate declares, and what a text is.
//!
//! A crate declares an SPDX expression, `(MIT OR Apache-2.0) AND
//! Unicode-3.0`. A file named `LICENSE` may hold any of them, several, or
//! only a sentence that names them. So the text is looked at: a crate is
//! done when the licences whose text was found satisfy its expression.

use core::fmt;
use std::collections::BTreeSet;

/// An SPDX licence expression.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Expression {
    /// A licence, with its exception if it has one.
    Licence(String),
    /// All of them.
    All(Vec<Self>),
    /// Any of them.
    Any(Vec<Self>),
}

impl Expression {
    /// Reads an expression. The slash of old crates means `OR`.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let spaced = text
            .replace('/', " OR ")
            .replace('(', " ( ")
            .replace(')', " ) ");
        let words: Vec<_> = spaced.split_whitespace().collect();
        let mut rest = words.as_slice();
        let read = Self::any(&mut rest)?;
        rest.is_empty().then_some(read)
    }

    fn any(rest: &mut &[&str]) -> Option<Self> {
        let mut parts = vec![Self::all(rest)?];
        while take(rest, "OR") {
            parts.push(Self::all(rest)?);
        }
        Some(one_or(parts, Self::Any))
    }

    fn all(rest: &mut &[&str]) -> Option<Self> {
        let mut parts = vec![Self::one(rest)?];
        while take(rest, "AND") {
            parts.push(Self::one(rest)?);
        }
        Some(one_or(parts, Self::All))
    }

    fn one(rest: &mut &[&str]) -> Option<Self> {
        if take(rest, "(") {
            let inner = Self::any(rest)?;
            return take(rest, ")").then_some(inner);
        }
        let mut licence = word(rest)?.to_owned();
        if take(rest, "WITH") {
            licence = format!("{licence} WITH {}", word(rest)?);
        }
        Some(Self::Licence(licence))
    }

    /// Whether these licences are enough.
    #[must_use]
    pub fn satisfied_by(&self, licences: &BTreeSet<&str>) -> bool {
        match self {
            Self::Licence(licence) => licences.contains(licence.as_str()),
            Self::All(parts) => parts.iter().all(|part| part.satisfied_by(licences)),
            Self::Any(parts) => parts.iter().any(|part| part.satisfied_by(licences)),
        }
    }
}

fn one_or(mut parts: Vec<Expression>, many: fn(Vec<Expression>) -> Expression) -> Expression {
    if parts.len() == 1 {
        parts.remove(0)
    } else {
        many(parts)
    }
}

fn take(rest: &mut &[&str], wanted: &str) -> bool {
    let found = rest.first() == Some(&wanted);
    if found {
        *rest = &rest[1..];
    }
    found
}

/// The next word, if it is a licence or an exception.
fn word<'a>(rest: &mut &[&'a str]) -> Option<&'a str> {
    let (first, others) = rest.split_first()?;
    if matches!(*first, "(" | ")" | "OR" | "AND" | "WITH") {
        return None;
    }
    *rest = others;
    Some(first)
}

impl fmt::Display for Expression {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (parts, between) = match self {
            Self::Licence(licence) => return out.write_str(licence),
            Self::All(parts) => (parts, " AND "),
            Self::Any(parts) => (parts, " OR "),
        };
        for (at, part) in parts.iter().enumerate() {
            if at > 0 {
                out.write_str(between)?;
            }
            match part {
                Self::Licence(licence) => out.write_str(licence)?,
                _ => write!(out, "({part})")?,
            }
        }
        Ok(())
    }
}

/// A licence, and the phrases its text has, in lower case with one space
/// between two words. Then the phrases it has not, which tell it from
/// another.
type Marks = (
    &'static str,
    &'static [&'static str],
    &'static [&'static str],
);

const MARKS: &[Marks] = &[
    (
        "MIT",
        &[
            "permission is hereby granted, free of charge, to any person",
            "substantial portions of the software",
        ],
        &[],
    ),
    (
        "Apache-2.0",
        &[
            "apache license",
            "version 2.0",
            "terms and conditions for use, reproduction, and distribution",
        ],
        &[],
    ),
    (
        "BSD-2-Clause",
        &[
            "redistribution and use in source and binary forms",
            "binary form must reproduce",
        ],
        &["endorse or promote"],
    ),
    (
        "BSD-3-Clause",
        &[
            "redistribution and use in source and binary forms",
            "binary form must reproduce",
            "endorse or promote",
        ],
        &[],
    ),
    (
        "ISC",
        &[
            "permission to use, copy, modify, and",
            "distribute this software for any purpose with or without fee",
            "provided that the above copyright notice",
        ],
        &[],
    ),
    (
        "Zlib",
        &[
            "without any express or implied warranty",
            "altered source versions must be plainly marked",
        ],
        &[],
    ),
    ("BSL-1.0", &["boost software license - version 1.0"], &[]),
    ("CC0-1.0", &["cc0 1.0 universal"], &[]),
    ("MPL-2.0", &["mozilla public license version 2.0"], &[]),
    ("Unicode-3.0", &["unicode license v3"], &[]),
    (
        "GPL-2.0-only",
        &["gnu general public license", "version 2, june 1991"],
        &[],
    ),
];

/// The licences whose text is in `text`, which may be written as a comment.
#[must_use]
pub fn recognise(text: &str) -> BTreeSet<&'static str> {
    let bare: Vec<_> = text
        .lines()
        .map(|line| line.trim_start_matches(['/', '*', '#', ' ']))
        .collect();
    let plain = one_space(&bare.join("\n")).to_lowercase();
    MARKS
        .iter()
        .filter(|(_, has, has_not)| {
            has.iter().all(|phrase| plain.contains(phrase))
                && !has_not.iter().any(|phrase| plain.contains(phrase))
        })
        .map(|(licence, ..)| *licence)
        .collect()
}

/// The text with one space between two words: what is the same in two
/// files that break their lines differently.
#[must_use]
pub fn one_space(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_expression_is_read_written_and_answered() {
        for (text, written, enough, not_enough) in [
            ("MIT", "MIT", &["MIT"][..], &["ISC"][..]),
            ("MIT/Apache-2.0", "MIT OR Apache-2.0", &["Apache-2.0"], &[]),
            (
                "(MIT OR Apache-2.0) AND Unicode-3.0",
                "(MIT OR Apache-2.0) AND Unicode-3.0",
                &["MIT", "Unicode-3.0"],
                &["MIT", "Apache-2.0"],
            ),
            (
                "Apache-2.0 WITH LLVM-exception OR MIT AND ISC",
                "Apache-2.0 WITH LLVM-exception OR (MIT AND ISC)",
                &["Apache-2.0 WITH LLVM-exception"],
                &["Apache-2.0", "MIT"],
            ),
        ] {
            let read = Expression::parse(text).expect(text);
            assert_eq!(read.to_string(), written);
            let set = |licences: &[&'static str]| licences.iter().copied().collect();
            assert!(read.satisfied_by(&set(enough)), "{text}");
            assert!(!read.satisfied_by(&set(not_enough)), "{text}");
        }
        for wrong in ["", "MIT OR", "(MIT", "MIT Apache-2.0", "AND MIT", "MIT)"] {
            assert_eq!(Expression::parse(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn a_text_is_told_from_a_sentence_about_it() {
        assert!(recognise("MIT OR Apache-2.0").is_empty());
        assert!(recognise("Licensed under the Apache License, Version 2.0").is_empty());
        let only = |licence| BTreeSet::from([licence]);
        assert_eq!(
            recognise(include_str!("../../licences/MIT.txt")),
            only("MIT")
        );
        assert_eq!(
            recognise(include_str!("../../licences/Apache-2.0.txt")),
            only("Apache-2.0")
        );
        assert_eq!(
            recognise(include_str!("../../licences/BSD-3-Clause.txt")),
            only("BSD-3-Clause")
        );
        assert_eq!(
            recognise(include_str!("../../licences/BSL-1.0.txt")),
            only("BSL-1.0")
        );
        let comment = include_str!("../../licences/MIT.txt").replace('\n', "\n// ");
        assert_eq!(recognise(&comment), only("MIT"));
    }
}
