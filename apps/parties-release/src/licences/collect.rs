//! Finds the licence texts of everything of other people in a program.

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use super::Toolchain;
use super::expression::{Expression, recognise};
use super::graph::{Crate, Id, Linked};
use super::known::{NOT_IN_A_PROGRAM, VersionLine, WITHOUT_TEXT, WORKS, Work, WorkText};
use crate::{ReleaseError, file};

/// Something of other people in a program.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Part {
    /// What it is.
    pub kind: Kind,
    /// Its name.
    pub name: String,
    /// Its version, where one is known.
    pub version: Option<String>,
    /// Its licence, as an SPDX expression.
    pub licence: String,
    /// Its authors.
    pub authors: Vec<String>,
    /// Where it comes from.
    pub url: Option<String>,
    /// The texts of its licence.
    pub texts: Vec<String>,
}

/// The kinds of [`Part`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A crate.
    Crate(Id),
    /// A work inside of a crate, with its package URL.
    Work {
        /// The crate.
        inside: Id,
        /// The package URL, without the version.
        purl: Option<&'static str>,
    },
    /// The standard library of Rust.
    Std,
    /// What does not come through cargo and is in the package all the same.
    Beside {
        /// The package URL, with the version.
        purl: Option<String>,
    },
    /// A work inside of a Java library.
    JavaWork {
        /// The library: its group with its name, and its version.
        inside: Id,
    },
}

/// Everything of other people in `linked`, and what is `beside` it, by name,
/// each with the texts of its licence.
///
/// # Errors
///
/// A [`ReleaseError`] that names every crate whose text is missing, or that a
/// table of [`super::known`] does not fit any more.
pub fn parts(
    linked: &Linked,
    toolchain: &Toolchain,
    beside: &[Part],
) -> Result<Vec<Part>, ReleaseError> {
    let mut parts = vec![standard_library(toolchain)?];
    parts.extend_from_slice(beside);
    let mut wrong = Vec::new();
    for (id, one) in &linked.crates {
        if !one.ours {
            match of_crate(id, one) {
                Ok(part) => parts.push(part),
                Err(error) => wrong.push(error.to_string()),
            }
        }
        for work in WORKS.iter().filter(|work| work.inside == one.name) {
            match of_work(id, one, work) {
                Ok(part) => parts.push(part),
                Err(error) => wrong.push(error.to_string()),
            }
        }
    }
    if !wrong.is_empty() {
        return Err(ReleaseError::refused(wrong.join("\n")));
    }
    parts.sort_by_cached_key(|part| {
        (
            part.name.to_lowercase(),
            part.name.clone(),
            part.version.clone(),
        )
    });
    Ok(parts)
}

fn refused<T>(one: &Crate, what: &str) -> Result<T, ReleaseError> {
    Err(ReleaseError::refused(format!(
        "{} {}: {what}",
        one.name, one.version
    )))
}

fn of_crate(id: &Id, one: &Crate) -> Result<Part, ReleaseError> {
    let Some(licence) = one.licence.as_deref().and_then(Expression::parse) else {
        return refused(one, "it declares no licence that can be read");
    };
    let mut texts = Vec::new();
    let mut found = BTreeSet::new();
    for path in licence_files(&one.folder, "")? {
        let apart = NOT_IN_A_PROGRAM
            .iter()
            .any(|(name, start, _)| *name == one.name && path.starts_with(start));
        if apart {
            continue;
        }
        let text = read_text(&one.folder.join(&path))?;
        let licences = recognise(&text);
        // Offered beside a permissive licence, and not taken.
        if licences == BTreeSet::from(["GPL-2.0-only"]) {
            continue;
        }
        found.extend(licences);
        texts.push(text);
    }
    let by_hand = WITHOUT_TEXT
        .iter()
        .find(|known| known.name == one.name && one.version.starts_with(known.version));
    match (licence.satisfied_by(&found), by_hand) {
        (true, None) => {}
        (true, Some(_)) => {
            return refused(
                one,
                "it holds the text of its licence now: take it out of WITHOUT_TEXT \
                 (apps/parties-release/src/licences/known.rs)",
            );
        }
        (false, None) => {
            return refused(
                one,
                &format!(
                    "no text of its licence ({licence}) in its sources: look the \
                     copyright notice up in its repository, and put it into WITHOUT_TEXT \
                     (apps/parties-release/src/licences/known.rs)"
                ),
            );
        }
        (false, Some(known)) => {
            found.insert(known.licence.id());
            if !licence.satisfied_by(&found) {
                return refused(
                    one,
                    &format!(
                        "WITHOUT_TEXT takes it under {}, and it declares {licence}",
                        known.licence.id()
                    ),
                );
            }
            texts.push(known.licence.text(known.copyright));
        }
    }
    Ok(Part {
        kind: Kind::Crate(id.clone()),
        name: one.name.clone(),
        version: Some(one.version.clone()),
        licence: licence.to_string(),
        authors: one.authors.clone(),
        url: one.repository.clone().or_else(|| one.source.clone()),
        texts,
    })
}

fn of_work(id: &Id, one: &Crate, work: &Work) -> Result<Part, ReleaseError> {
    let texts = match work.text {
        WorkText::Files(paths) => paths
            .iter()
            .map(|path| read_text(&one.folder.join(path)))
            .collect::<Result<_, _>>()?,
        WorkText::Standard(licence, copyright) => vec![licence.text(copyright)],
        WorkText::Own(text) => vec![text.to_owned()],
    };
    Ok(Part {
        kind: Kind::Work {
            inside: id.clone(),
            purl: work.purl,
        },
        name: work.name.to_owned(),
        version: work.version.map(|line| version_in(one, line)).transpose()?,
        licence: work.licence.to_owned(),
        authors: Vec::new(),
        url: Some(work.url.to_owned()),
        texts,
    })
}

fn version_in(one: &Crate, line: VersionLine) -> Result<String, ReleaseError> {
    // With the end of the last line, which `after` may be.
    let text = read_text(&one.folder.join(line.file))? + "\n";
    let version = text
        .split_once(line.before)
        .and_then(|(_, rest)| Some(rest.split_once(line.after)?.0));
    match version {
        Some(version) => Ok(version.trim().to_owned()),
        None => refused(one, &format!("no version in {}", line.file)),
    }
}

/// The licence files below `folder`, by path with forward slashes, in
/// order. `inside` is the path of the folder, empty or with a slash at its
/// end.
fn licence_files(folder: &Path, inside: &str) -> Result<Vec<String>, ReleaseError> {
    /// Folders whose content is in no program.
    const APART: [&str; 7] = [
        "tests", "test", "benches", "examples", "scripts", "train", "target",
    ];
    /// The name of a licence file has one of these, in lower case.
    const NAMES: [&str; 6] = [
        "license",
        "licence",
        "copying",
        "copyright",
        "notice",
        "patents",
    ];
    /// Files that speak of licences and are none.
    const SOURCES: [&str; 14] = [
        "rs", "c", "h", "cc", "cpp", "hpp", "s", "asm", "py", "js", "toml", "json", "html", "svg",
    ];
    let here = folder.join(inside);
    let mut found = Vec::new();
    for entry in fs::read_dir(&here).map_err(file(&here))? {
        let entry = entry.map_err(file(&here))?;
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        let kind = entry.file_type().map_err(file(&entry.path()))?;
        let lower = name.to_ascii_lowercase();
        if kind.is_dir() {
            if !name.starts_with('.') && !APART.contains(&name.as_str()) {
                found.extend(licence_files(folder, &format!("{inside}{name}/"))?);
            }
        } else if kind.is_file()
            && NAMES.iter().any(|part| lower.contains(part))
            && !SOURCES
                .iter()
                .any(|end| lower.rsplit_once('.').is_some_and(|(_, last)| last == *end))
        {
            found.push(format!("{inside}{name}"));
        }
    }
    found.sort();
    Ok(found)
}

/// Reads a text: UTF-8, or Latin-1 as some old licence files are.
pub(super) fn read_text(path: &Path) -> Result<String, ReleaseError> {
    let bytes = fs::read(path).map_err(file(path))?;
    let text = String::from_utf8(bytes)
        .unwrap_or_else(|error| error.into_bytes().into_iter().map(char::from).collect());
    Ok(tidy(&text))
}

/// The text with one kind of line end, and without what nobody sees.
pub(super) fn tidy(text: &str) -> String {
    let text = text.trim_start_matches('\u{feff}').replace('\u{c}', "");
    let lines: Vec<_> = text.lines().map(str::trim_end).collect();
    lines.join("\n").trim_matches('\n').to_owned()
}

/// The standard library of Rust, from the statement of the toolchain. That
/// is an HTML page: what is in the source tree of Rust, and then the crates
/// it is built with, on any system, with their licence files.
fn standard_library(toolchain: &Toolchain) -> Result<Part, ReleaseError> {
    let page = toolchain.statement.replace("\r\n", "\n");
    let unread = || {
        ReleaseError::refused(
            "COPYRIGHT-library.html of the Rust toolchain has another form: \
             see standard_library in apps/parties-release/src/licences/collect.rs",
        )
    };
    let start = page.find("<h2 id=\"longer-version\">").ok_or_else(unread)?;
    let (tree, crates) = page[start..].split_once("<h3>").ok_or_else(unread)?;
    let mut texts = vec![without_tags(tree)];
    texts.extend(toolchain.texts.iter().map(|(_, text)| tidy(text)));
    let mut named = String::from(
        "The crates the Rust standard library is built with. Which of them a program \
         holds\ndepends on the system it is for.\n",
    );
    let mut of_crates = Vec::new();
    for section in crates.split("<h3>") {
        let (title, rest) = section.split_once("</h3>").ok_or_else(unread)?;
        let title = title.trim_start_matches(|letter: char| !letter.is_ascii_alphanumeric());
        let mut pieces = rest.split("<pre>");
        let about = pieces.next().ok_or_else(unread)?;
        let line = |label: &str| {
            let (_, rest) = about.split_once(label)?;
            Some(without_tags(rest.split_once("</p>")?.0))
        };
        let licence = line("<b>License:</b>").ok_or_else(unread)?;
        let authors = line("<b>Authors:</b>").unwrap_or_default();
        named.push_str(&format!("\n{title}\n    {licence}\n"));
        let authors: Vec<_> = authors
            .split(',')
            .map(|author| author.split('<').next().unwrap_or_default().trim())
            .filter(|author| !author.is_empty())
            .collect();
        if !authors.is_empty() {
            named.push_str(&format!("    {}\n", authors.join(", ")));
        }
        for piece in pieces {
            let (text, _) = piece.split_once("</pre>").ok_or_else(unread)?;
            of_crates.push(tidy(&without_entities(text)));
        }
    }
    if of_crates.is_empty() {
        return Err(unread());
    }
    texts.push(tidy(&named));
    texts.extend(of_crates);
    Ok(Part {
        kind: Kind::Std,
        name: "Rust standard library".to_owned(),
        version: Some(toolchain.version.clone()),
        licence: "MIT OR Apache-2.0".to_owned(),
        authors: vec!["The Rust Project Developers".to_owned()],
        url: Some("https://github.com/rust-lang/rust".to_owned()),
        texts,
    })
}

/// The words of a piece of HTML, without its empty lines.
fn without_tags(html: &str) -> String {
    let mut text = String::new();
    let mut rest = html;
    while let Some((before, tag)) = rest.split_once('<') {
        text.push_str(before);
        rest = tag.split_once('>').map_or("", |(_, after)| after);
    }
    text.push_str(rest);
    let lines = text.lines().map(str::trim).filter(|line| !line.is_empty());
    without_entities(&lines.collect::<Vec<_>>().join("\n"))
}

/// The text with the characters HTML writes as entities.
fn without_entities(html: &str) -> String {
    let mut text = html.to_owned();
    for (entity, letter) in [
        ("&#34;", "\""),
        ("&#39;", "'"),
        ("&#60;", "<"),
        ("&#62;", ">"),
        // The last: what it leaves is no entity any more.
        ("&#38;", "&"),
    ] {
        text = text.replace(entity, letter);
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A crate in a folder of its own, with these files.
    fn a_crate(name: &str, licence: &str, files: &[(&str, &str)]) -> (tempfile::TempDir, Crate) {
        let temp = tempfile::tempdir().expect("a directory");
        for (path, text) in files {
            let path = temp.path().join(path);
            fs::create_dir_all(path.parent().expect("in a folder")).expect("made");
            fs::write(path, text).expect("written");
        }
        let one = Crate {
            name: name.to_owned(),
            version: "1.0.0".to_owned(),
            licence: Some(licence.to_owned()),
            folder: temp.path().to_owned(),
            ..Crate::default()
        };
        (temp, one)
    }

    fn read(one: &Crate) -> Result<Part, ReleaseError> {
        of_crate(&(one.name.clone(), one.version.clone()), one)
    }

    const MIT: &str = include_str!("../../licences/MIT.txt");
    const APACHE: &str = include_str!("../../licences/Apache-2.0.txt");

    #[test]
    fn the_texts_of_a_crate_are_found_and_the_ones_of_its_tests_are_not() {
        let (_temp, one) = a_crate(
            "one",
            "MIT OR Apache-2.0",
            &[
                ("LICENSE-MIT", MIT),
                ("src/inner/COPYING.txt", "\u{feff}inner  \r\nwords\r\n"),
                ("src/license.rs", "code"),
                ("tests/fonts/LICENSE", "of a font"),
            ],
        );
        let part = read(&one).expect("it has its text");
        assert_eq!(part.texts, [tidy(MIT), "inner\nwords".to_owned()]);
    }

    #[test]
    fn a_crate_without_its_text_is_named() {
        for (licence, files) in [
            ("MIT", &[][..]),
            // A sentence about a licence is not the licence.
            ("MIT OR Apache-2.0", &[("LICENSE", "MIT OR Apache-2.0")]),
            // One of two that both hold.
            ("MIT AND Unicode-3.0", &[("LICENSE", MIT)]),
        ] {
            let (_temp, one) = a_crate("nameless", licence, files);
            let said = read(&one).expect_err("refused").to_string();
            assert!(said.contains("nameless 1.0.0"), "{said}");
            assert!(said.contains("WITHOUT_TEXT"), "{said}");
        }
        let (_temp, mut one) = a_crate("nameless", "MIT", &[("LICENSE", MIT)]);
        one.licence = None;
        assert!(read(&one).is_err(), "no licence declared");
    }

    #[test]
    fn the_table_helps_a_crate_without_a_text_and_no_other() {
        let (_temp, one) = a_crate("lyon", "MIT OR Apache-2.0", &[]);
        let part = read(&one).expect("by the table");
        assert!(part.texts[0].starts_with("Copyright (c) 2013 Nicolas Silva\n\nPermission"));
        let (_temp, one) = a_crate("lyon", "MIT OR Apache-2.0", &[("LICENSE", APACHE)]);
        let said = read(&one).expect_err("not needed").to_string();
        assert!(said.contains("take it out"), "{said}");
        let (_temp, one) = a_crate("lyon", "ISC", &[]);
        assert!(read(&one).is_err(), "it changed its licence");
    }

    #[test]
    fn the_page_of_the_toolchain_is_read() {
        let page = "<h1>x</h1><h2 id=\"longer-version\">Longer</h2><p>Kept &#60;by&#62; its\n\
                    authors</p>\n<h3>* one-1.0</h3><p><b>Authors:</b> A &#60;a@b.c&#62;, B</p>\n\
                    <p><b>License:</b> MIT</p><pre>\nOne &#34;AS IS&#34;\n</pre></body>";
        let toolchain = |statement: &str| Toolchain {
            version: "1.0.0".to_owned(),
            statement: statement.to_owned(),
            texts: vec![("MIT.txt".to_owned(), "the text".to_owned())],
        };
        let part = standard_library(&toolchain(page)).expect("read");
        assert_eq!(part.texts[0], "LongerKept <by> its\nauthors");
        assert_eq!(part.texts[1], "the text");
        assert!(part.texts[2].ends_with("one-1.0\n    MIT\n    A, B"));
        assert_eq!(part.texts[3], "One \"AS IS\"");
        assert!(standard_library(&toolchain("<html></html>")).is_err());
    }
}
