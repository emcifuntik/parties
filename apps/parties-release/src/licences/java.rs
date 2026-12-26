//! The Java libraries in the package for Android.
//!
//! Which they are, and in which versions, only Gradle finds out. It writes
//! them into [`LIST`] (`apps/parties-android/host/app/licences.gradle`), each
//! with the licence its POM names and the licence files its archive holds.
//! So no list is kept by hand that a new version could leave behind.
//!
//! What no POM and no archive says stands in the repository of a library:
//! notices, and what of others its code was made from. Somebody has to read
//! that, and [`READ`] has what was found and in which version.

use serde_json::Value;

use super::collect::{Kind, Part, tidy};
use super::graph::Id;
use super::known::Standard;
use crate::ReleaseError;

/// Where Gradle writes the libraries, below the root of the source tree.
pub const LIST: &str = "apps/parties-android/host/app/build/java-libraries.json";

/// The licences of Java libraries: the end of the address a POM names, the
/// SPDX name, and the text. A licence that wants the notice of its author
/// repeated, as MIT does, needs more than an entry here: a POM has no notice.
const LICENCES: &[(&str, &str, &str)] = &[(
    "www.apache.org/licenses/LICENSE-2.0.txt",
    "Apache-2.0",
    include_str!("../../licences/Apache-2.0.txt"),
)];

/// What was read in the repository of a library. An entry whose library is
/// not packed any more, or in another version, fails: then somebody has to
/// look again.
#[derive(Clone, Copy, Debug)]
pub struct Read {
    /// The library, by group and name.
    pub library: &'static str,
    /// The version it was read in.
    pub version: &'static str,
    /// The notice of its authors.
    pub notice: &'static str,
    /// What its code was made from.
    pub works: &'static [Work],
}

/// Something of others in the code of a library.
#[derive(Clone, Copy, Debug)]
pub struct Work {
    /// Its name.
    pub name: &'static str,
    /// Its licence.
    pub licence: Standard,
    /// Whose it is.
    pub copyright: &'static str,
    /// Where it comes from.
    pub url: &'static str,
}

const KOTLIN: &str = "Kotlin Compiler\n\
    Copyright 2010-2020 JetBrains s.r.o and respective authors and developers";
const COROUTINES: &str = "kotlinx.coroutines library.\n\
    Copyright 2016-2021 JetBrains s.r.o and respective authors and developers";

const fn read(library: &'static str, version: &'static str, notice: &'static str) -> Read {
    Read {
        library,
        version,
        notice,
        works: &[],
    }
}

/// Read on 2026-12-26 in `license/README.md` and `license/NOTICE.txt` of
/// JetBrains/kotlin (tag v1.7.10) and in `license/NOTICE.txt` of
/// Kotlin/kotlinx.coroutines (tag 1.6.1). What else the first names is in the
/// compiler and in the libraries for other systems.
pub const READ: &[Read] = &[
    Read {
        works: &[
            Work {
                name: "GWT (parts of its collections, translated to Kotlin)",
                licence: Standard::Apache2,
                copyright: "Derived from GWT, (C) 2007-08 Google Inc.",
                url: "https://github.com/gwtproject/gwt",
            },
            Work {
                name: "Guava (UnsignedLongs, translated to Kotlin)",
                licence: Standard::Apache2,
                copyright: "Derived from Guava's UnsignedLongs, (C) 2011 The Guava Authors",
                url: "https://github.com/google/guava",
            },
            Work {
                name: "Boost special math functions (translated to Kotlin)",
                licence: Standard::Boost,
                copyright: "Derived from boost special math functions, \
                            Copyright Eric Ford & Hubert Holin 2001.",
                url: "https://www.boost.org/",
            },
        ],
        ..read("org.jetbrains.kotlin:kotlin-stdlib", "1.7.10", KOTLIN)
    },
    read(
        "org.jetbrains.kotlin:kotlin-stdlib-common",
        "1.7.10",
        KOTLIN,
    ),
    read(
        "org.jetbrains.kotlinx:kotlinx-coroutines-android",
        "1.6.1",
        COROUTINES,
    ),
    read(
        "org.jetbrains.kotlinx:kotlinx-coroutines-bom",
        "1.6.1",
        COROUTINES,
    ),
    read(
        "org.jetbrains.kotlinx:kotlinx-coroutines-core",
        "1.6.1",
        COROUTINES,
    ),
    read(
        "org.jetbrains.kotlinx:kotlinx-coroutines-core-jvm",
        "1.6.1",
        COROUTINES,
    ),
];

/// The package URL of a library.
#[must_use]
pub fn purl((library, version): &Id) -> String {
    format!("pkg:maven/{}@{version}", library.replacen(':', "/", 1))
}

/// The libraries in what Gradle wrote, and what is known to be inside of them.
///
/// # Errors
///
/// A [`ReleaseError`] that names every library whose licence is not known, and
/// every entry of [`READ`] that does not fit any more.
pub fn parts(list: &str) -> Result<Vec<Part>, ReleaseError> {
    let unread = |error: &dyn std::fmt::Display| {
        ReleaseError::refused(format!("the Java libraries of Gradle ({LIST}): {error}"))
    };
    let list: Vec<Value> = serde_json::from_str(list).map_err(|error| unread(&error))?;
    if list.is_empty() {
        return Err(unread(&"there are none"));
    }
    let mut wrong = Vec::new();
    let mut parts = Vec::new();
    for library in &list {
        match part(library) {
            Ok(part) => parts.push(part),
            Err(what) => wrong.push(what),
        }
    }
    for read in READ {
        match inside(read, &mut parts) {
            Ok(works) => parts.extend(works),
            Err(what) => wrong.push(what),
        }
    }
    if wrong.is_empty() {
        Ok(parts)
    } else {
        Err(ReleaseError::refused(wrong.join("\n")))
    }
}

/// Puts the notice of an entry to its library, and returns the works in it.
fn inside(read: &Read, parts: &mut [Part]) -> Result<Vec<Part>, String> {
    const HERE: &str = "READ in apps/parties-release/src/licences/java.rs";
    let Read {
        library, version, ..
    } = read;
    let Some(part) = parts.iter_mut().find(|part| part.name == *library) else {
        return Err(format!("{library} is not packed: take it out of {HERE}"));
    };
    if part.version.as_deref() != Some(version) {
        return Err(format!(
            "{library} {}: its repository was read for {version}: look at the licences and \
             notices there again, and correct {HERE}",
            part.version.as_deref().unwrap_or_default()
        ));
    }
    part.texts.push(read.notice.to_owned());
    let works = read.works.iter().map(|work| Part {
        kind: Kind::JavaWork {
            inside: ((*library).to_owned(), (*version).to_owned()),
        },
        name: work.name.to_owned(),
        version: None,
        licence: work.licence.id().to_owned(),
        authors: Vec::new(),
        url: Some(work.url.to_owned()),
        texts: vec![tidy(&work.licence.text(work.copyright))],
    });
    Ok(works.collect())
}

/// Reads one library, or says in words why it cannot be shipped.
fn part(library: &Value) -> Result<Part, String> {
    let named = |field: &str| {
        library[field]
            .as_str()
            .ok_or_else(|| format!("a Java library without a {field}: {library}"))
    };
    let (group, name, version) = (named("group")?, named("name")?, named("version")?);
    let strings = |field: &str| -> Vec<String> {
        let all = library[field].as_array().into_iter().flatten();
        all.filter_map(Value::as_str).map(str::to_owned).collect()
    };

    let mut ids = Vec::new();
    let mut texts = Vec::new();
    for licence in library["licences"].as_array().into_iter().flatten() {
        let address = licence["url"].as_str().unwrap_or_default();
        let known = LICENCES.iter().find(|(end, ..)| address.ends_with(end));
        let Some((_, id, text)) = known else {
            return Err(format!(
                "{group}:{name} {version}: its POM names the licence {licence}, whose text is not \
                 in LICENCES (apps/parties-release/src/licences/java.rs)"
            ));
        };
        if !ids.contains(id) {
            ids.push(*id);
            texts.push(tidy(text));
        }
    }
    if ids.is_empty() {
        return Err(format!(
            "{group}:{name} {version}: its POM names no licence"
        ));
    }
    texts.extend(strings("texts").iter().map(|text| tidy(text)));
    let id = (format!("{group}:{name}"), version.to_owned());
    Ok(Part {
        kind: Kind::Beside {
            purl: Some(purl(&id)),
        },
        name: id.0,
        version: Some(id.1),
        licence: ids.join(" AND "),
        authors: strings("authors"),
        url: library["url"].as_str().map(str::to_owned),
        texts,
    })
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    /// What Gradle writes: a library `org.example:one` with these licences and
    /// texts, and the ones of [`READ`], in `kotlin` for 1.7.10.
    pub fn a_list(licences: &str, texts: &str, kotlin: &str) -> String {
        let one = ("org.example:one", "1.2", licences, texts);
        let read = READ.iter().map(|read| {
            let version = if read.version == "1.7.10" {
                kotlin
            } else {
                read.version
            };
            (read.library, version, APACHE, "[]")
        });
        let all: Vec<_> = std::iter::once(one)
            .chain(read)
            .map(|(library, version, licences, texts)| {
                let (group, name) = library.split_once(':').expect("two names");
                format!(
                    r#"{{ "group": "{group}", "name": "{name}", "version": "{version}", "url": null,
                          "authors": ["A"], "licences": {licences}, "texts": {texts} }}"#
                )
            })
            .collect();
        format!("[{}]", all.join(","))
    }

    fn library(licences: &str, texts: &str) -> String {
        a_list(licences, texts, "1.7.10")
    }

    pub const APACHE: &str = r#"[{ "name": "The Apache Software License, Version 2.0",
                               "url": "https://www.apache.org/licenses/LICENSE-2.0.txt" }]"#;

    #[test]
    fn a_library_has_the_text_its_pom_names_and_what_its_archive_holds() {
        let parts = parts(&library(APACHE, r#"["a notice\r\n"]"#)).expect("read");
        let one = &parts[0];
        assert_eq!(
            (one.name.as_str(), one.licence.as_str()),
            ("org.example:one", "Apache-2.0")
        );
        assert_eq!((one.version.as_deref(), &one.url), (Some("1.2"), &None));
        assert_eq!(one.authors, ["A"]);
        let purl = Some("pkg:maven/org.example/one@1.2".to_owned());
        assert_eq!(one.kind, Kind::Beside { purl });
        assert!(one.texts[0].contains("Grant of Copyright License"));
        assert_eq!(one.texts[1..], ["a notice"]);
    }

    #[test]
    fn what_was_read_in_a_repository_goes_with_the_library() {
        let parts = parts(&library(APACHE, "[]")).expect("read");
        let library = "org.jetbrains.kotlin:kotlin-stdlib";
        let kotlin = parts
            .iter()
            .find(|part| part.name == library)
            .expect("there");
        assert_eq!(kotlin.texts[1..], [KOTLIN]);
        let kind = Kind::JavaWork {
            inside: (library.to_owned(), "1.7.10".to_owned()),
        };
        let works: Vec<_> = parts.iter().filter(|part| part.kind == kind).collect();
        let licences: Vec<_> = works.iter().map(|part| part.licence.as_str()).collect();
        assert_eq!(licences, ["Apache-2.0", "Apache-2.0", "BSL-1.0"]);
        assert!(works[0].texts[0].starts_with("Derived from GWT, (C) 2007-08 Google Inc.\n\n"));
        assert!(works[2].texts[0].contains("Boost Software License - Version 1.0"));
    }

    #[test]
    fn another_version_has_to_be_read_again() {
        let newer = parts(&a_list(APACHE, "[]", "2.2.0"))
            .expect_err("newer")
            .to_string();
        assert!(
            newer.contains("kotlin-stdlib 2.2.0: its repository was read for 1.7.10"),
            "{newer}"
        );
        assert!(!newer.contains("coroutines"), "{newer}");
        let gone = library(APACHE, "[]").replace("kotlinx-coroutines-android", "other");
        let gone = parts(&gone).expect_err("gone").to_string();
        assert!(
            gone.contains("kotlinx-coroutines-android is not packed"),
            "{gone}"
        );
    }

    #[test]
    fn a_library_without_a_licence_or_its_text_is_named() {
        let eclipse = r#"[{ "name": "EPL", "url": "https://www.eclipse.org/legal/epl-2.0" }]"#;
        let both = format!("{}, {}", &APACHE[..APACHE.len() - 1], &eclipse[1..]);
        for (licences, why) in [("[]", "names no licence"), (eclipse, "EPL"), (&both, "EPL")] {
            let said = parts(&library(licences, "[]")).expect_err(why).to_string();
            assert!(said.contains("org.example:one 1.2: "), "{said}");
            assert!(said.contains(why), "{said}");
        }
        for wrong in ["", "[]", "[{}]", "{}"] {
            assert!(parts(wrong).is_err(), "{wrong}");
        }
    }
}
