//! Turns the Fluent files of `l10n/` into typed functions.
//!
//! The build script of a program that shows texts calls [`generate`] with
//! the name of its part, and the program includes what comes out:
//!
//! ```text
//! // l10n/en/ui/prompts.ftl
//! # $name (String) - a member
//! prompt-kick-title = Kick { $name }?
//!
//! // what the program calls
//! msg::prompt_kick_title("Sara")
//! ```
//!
//! So a wrong id, a missing argument and an argument of the wrong kind do
//! not compile, and neither does the crate when a file breaks a rule:
//!
//! - a file is whole Fluent, and an id stands once in a part;
//! - English has every message, and says of every argument in the comment
//!   above the message what it is: `# $count (Number) - how many`. A
//!   translator needs that line, and the type of the function is made of it;
//! - another language has no message that English has not, the same
//!   arguments in each one it has, and its own name (`language-name`), if
//!   English has that.
//!
//! A message another language lacks is no error: English is shown for it.
//! What it lacks is printed as a warning of the build.
//!
//! The functions of a program are private to it, so the compiler warns of
//! a message nobody shows.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::{env, fs};

use fluent_syntax::ast::{Entry, Expression, InlineExpression, Pattern, PatternElement};
use fluent_syntax::{ast, parser, serializer};

/// The language every other one falls back to, and the only one that must
/// be complete.
const ENGLISH: &str = "en";
/// The message a language says its own name with.
const LANGUAGE_NAME: &str = "language-name";

/// Reads `l10n/<language>/<part>` (a folder of files) or
/// `l10n/<language>/<part>.ftl` for every language, and writes
/// `messages.rs` and one stripped `.ftl` file per language into `OUT_DIR`.
///
/// # Panics
///
/// When a file breaks one of the rules above: that ends the build, with
/// every problem named.
pub fn generate(part: &str) {
    let root = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("cargo names the crate"))
        .join("..")
        .join("..")
        .join("l10n");
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("cargo names the directory"));
    println!("cargo:rerun-if-changed={}", root.display());
    let languages = read(&root, part);
    match compile(&languages) {
        Ok(compiled) => {
            for (tag, source) in &compiled.sources {
                fs::write(out.join(format!("{tag}.ftl")), source)
                    .expect("the build directory is writable");
            }
            fs::write(out.join("messages.rs"), &compiled.code)
                .expect("the build directory is writable");
            for missing in &compiled.missing {
                println!("cargo:warning={missing}");
            }
        }
        Err(problems) => panic!(
            "the texts of `{part}` have problems:\n  {}",
            problems.join("\n  ")
        ),
    }
}

/// One language of a part: its tag and its files, with their names.
struct Language {
    tag: String,
    files: Vec<(String, String)>,
}

/// The languages under `root`, English first and the others by their tags,
/// so that a language has the same number in every part.
fn read(root: &Path, part: &str) -> Vec<Language> {
    let mut tags: Vec<String> = fs::read_dir(root)
        .expect("the folder l10n is there")
        .map(|entry| entry.expect("the folder l10n can be read").path())
        .filter(|path| path.is_dir())
        .filter_map(|path| Some(path.file_name()?.to_str()?.to_owned()))
        .collect();
    tags.sort_by_key(|tag| (tag != ENGLISH, tag.clone()));
    tags.into_iter()
        .map(|tag| {
            let folder = root.join(&tag).join(part);
            let single = root.join(&tag).join(format!("{part}.ftl"));
            let mut paths: Vec<PathBuf> = if folder.is_dir() {
                fs::read_dir(&folder)
                    .expect("the folder of a language can be read")
                    .map(|entry| entry.expect("a file of a language can be read").path())
                    .filter(|path| path.extension().is_some_and(|end| end == "ftl"))
                    .collect()
            } else if single.is_file() {
                vec![single]
            } else {
                Vec::new()
            };
            paths.sort();
            let files = paths
                .into_iter()
                .map(|path| {
                    let source = fs::read_to_string(&path).expect("a Fluent file is UTF-8");
                    (path.display().to_string(), source.replace("\r\n", "\n"))
                })
                .collect();
            Language { tag, files }
        })
        .collect()
}

/// What [`generate`] writes.
#[derive(Debug)]
struct Compiled {
    /// The Rust source.
    code: String,
    /// Per language its messages without their comments.
    sources: Vec<(String, String)>,
    /// What a language has no text for, a line each.
    missing: Vec<String>,
}

/// The kind of an argument.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Text,
    Number,
}

/// What a message is called with, in the order of its comment.
type Arguments = Vec<(String, Kind)>;

/// A message of one language.
struct Message {
    text: String,
    comment: Vec<String>,
    /// The arguments its text has, each with whether a plural is chosen by
    /// it.
    used: BTreeMap<String, bool>,
}

fn compile(languages: &[Language]) -> Result<Compiled, Vec<String>> {
    let mut problems = Vec::new();
    let mut sources = Vec::new();
    let mut missing = Vec::new();
    let mut english: BTreeMap<String, Message> = BTreeMap::new();
    let mut arguments: BTreeMap<String, Arguments> = BTreeMap::new();
    if languages.first().is_none_or(|first| first.tag != ENGLISH) {
        return Err(vec!["there is no English".to_owned()]);
    }
    for language in languages {
        let (messages, source) = parse(language, &mut problems);
        if language.tag == ENGLISH {
            for (id, message) in &messages {
                arguments.insert(id.clone(), declared(id, message, &mut problems));
            }
            english = messages;
        } else {
            for (id, message) in &messages {
                match arguments.get(id) {
                    None => problems.push(format!(
                        "{}: `{id}` is not a message of English",
                        language.tag
                    )),
                    Some(known) => translated(&language.tag, id, message, known, &mut problems),
                }
            }
            let lacks: Vec<&str> = english
                .keys()
                .filter(|id| !messages.contains_key(*id))
                .map(String::as_str)
                .collect();
            if lacks.contains(&LANGUAGE_NAME) {
                problems.push(format!(
                    "{}: `{LANGUAGE_NAME}` is missing: a language says its own name",
                    language.tag
                ));
            }
            if !lacks.is_empty() {
                missing.push(format!(
                    "{}: {} of {} messages are shown in English: {}",
                    language.tag,
                    lacks.len(),
                    english.len(),
                    lacks.join(", ")
                ));
            }
        }
        sources.push((language.tag.clone(), source));
    }
    if !problems.is_empty() {
        return Err(problems);
    }
    Ok(Compiled {
        code: code(&sources, &english, &arguments),
        sources,
        missing,
    })
}

/// The messages of `language`, and its files as one source without the
/// comments: those are for the people who write, not for the program.
fn parse(language: &Language, problems: &mut Vec<String>) -> (BTreeMap<String, Message>, String) {
    let mut messages: BTreeMap<String, Message> = BTreeMap::new();
    let mut terms: Vec<String> = Vec::new();
    let mut references: Vec<(String, String)> = Vec::new();
    let mut stripped = ast::Resource { body: Vec::new() };
    for (name, source) in &language.files {
        let resource = match parser::parse(source.as_str()) {
            Ok(resource) => resource,
            Err((_, errors)) => {
                for error in errors {
                    let line = source[..error.pos.start].matches('\n').count() + 1;
                    problems.push(format!("{name}:{line}: {}", error.kind));
                }
                continue;
            }
        };
        for entry in resource.body {
            match entry {
                Entry::Message(mut message) => {
                    let id = message.id.name.to_owned();
                    let mut used = BTreeMap::new();
                    let Some(value) = message
                        .value
                        .as_ref()
                        .filter(|value| !value.elements.is_empty())
                    else {
                        problems.push(format!("{name}: `{id}` has no text"));
                        continue;
                    };
                    if !message.attributes.is_empty() {
                        problems.push(format!(
                            "{name}: `{id}` has attributes: nothing here shows them"
                        ));
                    }
                    walk(value, &mut used, &mut |to| {
                        references.push((id.clone(), to))
                    });
                    let text = plain(value);
                    let comment = message
                        .comment
                        .take()
                        .map(|comment| {
                            comment
                                .content
                                .iter()
                                .map(|&line| line.to_owned())
                                .collect()
                        })
                        .unwrap_or_default();
                    let known = messages.insert(
                        id.clone(),
                        Message {
                            text,
                            comment,
                            used,
                        },
                    );
                    if known.is_some() {
                        problems.push(format!("{name}: `{id}` stands twice"));
                    }
                    stripped.body.push(Entry::Message(message));
                }
                Entry::Term(mut term) => {
                    let id = format!("-{}", term.id.name);
                    walk(&term.value, &mut BTreeMap::new(), &mut |to| {
                        references.push((id.clone(), to));
                    });
                    terms.push(id);
                    term.comment = None;
                    stripped.body.push(Entry::Term(term));
                }
                Entry::Comment(_)
                | Entry::GroupComment(_)
                | Entry::ResourceComment(_)
                | Entry::Junk { .. } => {}
            }
        }
    }
    for (from, to) in references {
        if !messages.contains_key(&to) && !terms.contains(&to) {
            problems.push(format!(
                "{}: `{from}` refers to `{to}`, which is not there",
                language.tag
            ));
        }
    }
    let source = serializer::serialize(&stripped);
    (messages, source)
}

/// Collects the arguments of `pattern` into `used`, and gives every message
/// and term it refers to to `refers`.
fn walk(
    pattern: &Pattern<&str>,
    used: &mut BTreeMap<String, bool>,
    refers: &mut impl FnMut(String),
) {
    for element in &pattern.elements {
        if let PatternElement::Placeable { expression } = element {
            walk_expression(expression, used, refers);
        }
    }
}

fn walk_expression(
    expression: &Expression<&str>,
    used: &mut BTreeMap<String, bool>,
    refers: &mut impl FnMut(String),
) {
    match expression {
        Expression::Inline(inline) => walk_inline(inline, used, refers),
        Expression::Select { selector, variants } => {
            if let InlineExpression::VariableReference { id } = selector {
                used.insert(id.name.to_owned(), true);
            }
            walk_inline(selector, used, refers);
            for variant in variants {
                walk(&variant.value, used, refers);
            }
        }
    }
}

fn walk_inline(
    inline: &InlineExpression<&str>,
    used: &mut BTreeMap<String, bool>,
    refers: &mut impl FnMut(String),
) {
    match inline {
        InlineExpression::VariableReference { id } => {
            used.entry(id.name.to_owned()).or_insert(false);
        }
        InlineExpression::MessageReference { id, .. } => refers(id.name.to_owned()),
        InlineExpression::TermReference { id, .. } => refers(format!("-{}", id.name)),
        // The program gives Fluent no functions, so this names one that is
        // not there.
        InlineExpression::FunctionReference { id, arguments } => {
            refers(format!("{}()", id.name));
            for argument in &arguments.positional {
                walk_inline(argument, used, refers);
            }
        }
        InlineExpression::Placeable { expression } => walk_expression(expression, used, refers),
        InlineExpression::StringLiteral { .. } | InlineExpression::NumberLiteral { .. } => {}
    }
}

/// `pattern` as one line, for the documentation of its function.
fn plain(pattern: &Pattern<&str>) -> String {
    let resource = ast::Resource {
        body: vec![Entry::Message(ast::Message {
            id: ast::Identifier { name: "m" },
            value: Some(pattern.clone()),
            attributes: Vec::new(),
            comment: None,
        })],
    };
    let whole = serializer::serialize(&resource);
    whole
        .trim_start_matches("m =")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// The arguments the comment of an English message names, checked against
/// the ones its text has.
fn declared(id: &str, message: &Message, problems: &mut Vec<String>) -> Arguments {
    let mut known = Arguments::new();
    for line in &message.comment {
        let Some(line) = line.trim_start().strip_prefix('$') else {
            continue;
        };
        let parts = line.split_once(" (").and_then(|(name, rest)| {
            let (kind, said) = rest.split_once(") - ")?;
            let kind = match kind {
                "String" => Kind::Text,
                "Number" => Kind::Number,
                _ => return None,
            };
            (!said.trim().is_empty()).then_some((name, kind))
        });
        match parts {
            Some((name, _)) if known.iter().any(|(known, _)| known == name) => {
                problems.push(format!("en: `{id}`: `${name}` stands twice in its comment"));
            }
            Some((name, kind)) => known.push((name.to_owned(), kind)),
            None => problems.push(format!(
                "en: `{id}`: write an argument as `# $name (String) - what it is` or `(Number)`, not `# ${line}`"
            )),
        }
    }
    for (name, chooses) in &message.used {
        match known.iter().find(|(known, _)| known == name) {
            None => problems.push(format!(
                "en: `{id}`: the comment above it does not say what `${name}` is"
            )),
            Some((_, Kind::Text)) if *chooses => problems.push(format!(
                "en: `{id}` chooses a form by `${name}`, which is not a (Number)"
            )),
            Some(_) => {}
        }
    }
    for (name, _) in &known {
        if !message.used.contains_key(name) {
            problems.push(format!("en: `{id}` has no `${name}` in its text"));
        }
    }
    known
}

/// Checks a message of another language against the arguments of the
/// English one. It may leave one out: a language can say a thing without
/// its number.
fn translated(
    tag: &str,
    id: &str,
    message: &Message,
    known: &Arguments,
    problems: &mut Vec<String>,
) {
    for (name, chooses) in &message.used {
        match known.iter().find(|(known, _)| known == name) {
            None => problems.push(format!("{tag}: `{id}`: English has no `${name}` here")),
            Some((_, Kind::Text)) if *chooses => problems.push(format!(
                "{tag}: `{id}` chooses a form by `${name}`, which is a text and not a number"
            )),
            Some(_) => {}
        }
    }
    for (name, _) in known {
        if !message.used.contains_key(name) {
            problems.push(format!("{tag}: `{id}` leaves out `${name}`"));
        }
    }
}

/// The Rust source: the table of the texts and a function per message.
fn code(
    sources: &[(String, String)],
    english: &BTreeMap<String, Message>,
    arguments: &BTreeMap<String, Arguments>,
) -> String {
    let mut code = String::from(
        "/// The texts of this program in every language it has.\n\
         pub static TEXTS: ::parties_l10n::Texts = ::parties_l10n::Texts::new(\n    &[\n",
    );
    for (tag, _) in sources {
        let _ = writeln!(
            code,
            "        ::parties_l10n::Source {{ tag: {tag:?}, messages: include_str!(concat!(env!(\"OUT_DIR\"), \"/{tag}.ftl\")) }},"
        );
    }
    code.push_str("    ],\n    &[\n");
    // The name of a language is no text of the one in use: the crate
    // `parties-l10n` looks it up in each.
    let english = || {
        english
            .iter()
            .filter(|(id, _)| id.as_str() != LANGUAGE_NAME)
    };
    for (id, _) in english() {
        let _ = writeln!(code, "        {id:?},");
    }
    code.push_str("    ],\n);\n");
    for (number, (id, message)) in english().enumerate() {
        let function = id.replace('-', "_");
        let _ = writeln!(code, "\n#[doc = {:?}]", format!("`{}`", message.text));
        let arguments = &arguments[id];
        if arguments.is_empty() {
            let _ = writeln!(
                code,
                "pub fn {function}() -> &'static str {{\n    TEXTS.fixed({number})\n}}"
            );
            continue;
        }
        let list: Vec<String> = arguments
            .iter()
            .map(|(name, kind)| match kind {
                Kind::Text => format!("{}: &str", name.replace('-', "_")),
                Kind::Number => {
                    format!("{}: impl ::parties_l10n::Number", name.replace('-', "_"))
                }
            })
            .collect();
        let values: Vec<String> = arguments
            .iter()
            .map(|(name, kind)| {
                let value = name.replace('-', "_");
                match kind {
                    Kind::Text => format!("({name:?}, {value}.into())"),
                    Kind::Number => format!("({name:?}, {value}.value())"),
                }
            })
            .collect();
        let _ = writeln!(
            code,
            "pub fn {function}({}) -> String {{\n    TEXTS.format({number}, [{}])\n}}",
            list.join(", "),
            values.join(", ")
        );
    }
    code
}

#[cfg(test)]
mod tests {
    use super::*;

    fn language(tag: &str, source: &str) -> Language {
        Language {
            tag: tag.to_owned(),
            files: vec![(format!("{tag}.ftl"), source.to_owned())],
        }
    }

    fn problems(languages: &[Language]) -> String {
        compile(languages).expect_err("a problem").join("\n")
    }

    const ROOMS: &str = "language-name = English\n\
        # How many rooms there are.\n\
        # $count (Number) - the rooms\n\
        rooms = { $count ->\n    [one] 1 room\n   *[other] { $count } rooms\n}\n\
        # $name (String) - a member\n\
        kick = Kick { $name }?\n";

    #[test]
    fn a_message_becomes_a_function_with_the_types_of_its_arguments() {
        let compiled = compile(&[language("en", ROOMS)]).expect("whole files");
        let code = &compiled.code;
        assert!(code.contains("pub fn kick(name: &str) -> String {"));
        // Its name is asked of a language, whichever is in use.
        assert!(!code.contains("language_name"));
        assert!(code.contains("pub fn rooms(count: impl ::parties_l10n::Number) -> String {"));
        assert!(code.contains("#[doc = \"`Kick { $name }?`\"]"));
        // The comments stay with the people who write.
        assert!(!compiled.sources[0].1.contains('#'));
        assert!(compiled.missing.is_empty());
    }

    #[test]
    fn an_argument_without_its_line_is_a_problem() {
        let said = problems(&[language("en", "kick = Kick { $name }?\n")]);
        assert!(said.contains("does not say what `$name` is"), "{said}");
        let said = problems(&[language(
            "en",
            "# $name - a member\nkick = Kick { $name }?\n",
        )]);
        assert!(said.contains("write an argument as"), "{said}");
        let said = problems(&[language(
            "en",
            "# $name (String) - a member\n# $name (String) - a member\nkick = Kick { $name }?\n",
        )]);
        assert!(said.contains("stands twice in its comment"), "{said}");
        let said = problems(&[language(
            "en",
            "# $name (String) - a member\nkick = Kick?\n",
        )]);
        assert!(said.contains("has no `$name` in its text"), "{said}");
    }

    #[test]
    fn a_plural_is_chosen_by_a_number() {
        let said = problems(&[language(
            "en",
            "# $count (String) - the rooms\n\
             rooms = { $count ->\n    [one] 1 room\n   *[other] { $count } rooms\n}\n",
        )]);
        assert!(said.contains("which is not a (Number)"), "{said}");
    }

    #[test]
    fn a_broken_file_names_its_line() {
        let said = problems(&[language("en", "one = One\ntwo = { $\n")]);
        assert!(said.contains("en.ftl:2:"), "{said}");
        let said = problems(&[language("en", "one = One\none = Two\n")]);
        assert!(said.contains("`one` stands twice"), "{said}");
        let said = problems(&[language("en", "one = { two }\n")]);
        assert!(said.contains("refers to `two`"), "{said}");
        let said = problems(&[language("en", "one = { NUMBER(1) }\n")]);
        assert!(said.contains("refers to `NUMBER()`"), "{said}");
    }

    #[test]
    fn a_translation_may_lack_messages_and_adds_none() {
        let german = "language-name = Deutsch\n\
            kick = { $name } entfernen?\n";
        let compiled =
            compile(&[language("en", ROOMS), language("de", german)]).expect("whole files");
        assert_eq!(
            compiled.missing,
            ["de: 1 of 3 messages are shown in English: rooms"]
        );
        let said = problems(&[
            language("en", ROOMS),
            language("de", "kick = { $member }?\nban = Sperren\n"),
        ]);
        assert!(said.contains("English has no `$member` here"), "{said}");
        assert!(said.contains("`kick` leaves out `$name`"), "{said}");
        assert!(said.contains("`ban` is not a message of English"), "{said}");
        assert!(said.contains("a language says its own name"), "{said}");
    }

    #[test]
    fn a_translation_may_choose_by_a_number_english_does_not_choose_by() {
        let english = "# $count (Number) - the characters\n\
            long = That is { $count } characters.\n";
        let polish =
            "long = { $count ->\n    [one] Znak\n    [few] Znaki\n   *[other] Znak\u{f3}w\n}\n";
        assert!(compile(&[language("en", english), language("pl", polish)]).is_ok());
    }
}
