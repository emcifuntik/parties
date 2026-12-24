//! No text of the interface is written in the code: it is a message in
//! `l10n/`. `tests/translated.rs` sees what the fixtures draw; this reads
//! the source, and so sees also what only a live party makes the window
//! say.
//!
//! What counts as a text is a guess on the safe side: a literal with two
//! words in it, or one word that starts like a sentence.

use std::fs;
use std::path::{Path, PathBuf};

/// The files that say nothing to a person: test data, and the tools and
/// errors a log or a program reads.
const SILENT: &[&str] = &["fixtures", "mcp", "authenticator.rs", "testing.rs"];

/// What stands before a literal that is for the log or the compiler.
const BEFORE: &[&str] = &[
    "expect(",
    "expect_err(",
    "panic!(",
    "assert!(",
    "unreachable!(",
    "debug_struct(",
    "debug_tuple(",
    "env!(",
    "var_os(",
    "#[error(",
    "reason = ",
    "feature = ",
];

/// Words that are the same in every language, or are no text.
const ALLOWED: &[&str] = &[
    // The keys as the toolkit names them.
    "ArrowDown",
    "ArrowLeft",
    "ArrowRight",
    "ArrowUp",
    "Backspace",
    "ContextMenu",
    "Control",
    "Delete",
    "Digit",
    "End",
    "Enter",
    "Escape",
    "Home",
    "Meta",
    "PageDown",
    "PageUp",
    "Super",
    "Tab",
    // Names: of the program, of its fonts, of formats, of the parts of a
    // system.
    "Parties",
    "Parties {version}",
    "Parties Inter",
    "Parties Geist Mono",
    "Media Foundation",
    "F{number}",
    // The lights by the names in their ids. What the window calls them are
    // messages.
    "Night",
    "Ember",
    "Smoke",
    "Ocean",
    "Dusk",
    "Rose",
    "Honey",
    "Moss",
    // What only the log and the debugger show.
    "CardOpener(..)",
    "Picture",
    "(unnamed)",
    "(others)",
    "credential id",
    "the client database could not be read: {error}",
    "the runtime is shutting down",
    "parties: the MCP endpoint could not start",
    // The answer to a tool that waits for a picture of the window.
    "the renderer of the window failed",
];

fn sources(folder: &Path, found: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(folder).expect("a folder of the source") {
        let path = entry.expect("an entry of it").path();
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        // The parts of a module of tests are in a folder of its name.
        let has_tests = name.ends_with("tests.rs") || name.ends_with("tests");
        if SILENT.contains(&&*name) || has_tests {
            continue;
        }
        if path.is_dir() {
            sources(&path, found);
        } else if name.ends_with(".rs") {
            found.push(path);
        }
    }
}

/// The string literals of `source`, each with the line it is on and the
/// code before it. Comments are passed over, and so is what follows
/// the first module of tests, which stand last in a file.
fn literals(source: &str) -> Vec<(usize, &str, &str)> {
    let end = source
        .match_indices("#[cfg(test)]\nmod ")
        .find(|(at, _)| {
            let module = source[*at..].lines().nth(1);
            module.is_some_and(|line| line.ends_with('{'))
        })
        .map_or(source.len(), |(at, _)| at);
    let source = &source[..end];
    let bytes = source.as_bytes();
    let mut found = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        let rest = &source[at..];
        if rest.starts_with("//") {
            at += rest.find('\n').unwrap_or(rest.len());
        } else if rest.starts_with("'\"'") || rest.starts_with("'\\") {
            at += 3;
        } else if let Some(raw) = rest.strip_prefix("r#\"") {
            at += 3 + raw.find("\"#").expect("a raw text ends") + 2;
        } else if bytes[at] == b'"' {
            let start = at + 1;
            at = start;
            while bytes[at] != b'"' {
                at += if bytes[at] == b'\\' { 2 } else { 1 };
            }
            let line = source[..start].matches('\n').count() + 1;
            found.push((line, &source[start..at], source[..start - 1].trim_end()));
            at += 1;
        } else {
            at += rest.chars().next().map_or(1, char::len_utf8);
        }
    }
    found
}

fn reads_like_a_text(literal: &str) -> bool {
    let is_word = |word: &str| {
        word.len() > 1
            && word
                .trim_end_matches([',', '.', ':', '?', '!'])
                .chars()
                .all(|letter| letter.is_alphabetic() || letter == '\'')
    };
    let words = literal.split_whitespace().filter(|word| is_word(word));
    let sentence_like = literal
        .chars()
        .next()
        .is_some_and(|first| first.is_uppercase())
        && literal
            .chars()
            .filter(|letter| letter.is_lowercase())
            .count()
            > 2;
    words.count() > 1 || sentence_like
}

#[test]
fn no_text_is_written_in_the_code() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    sources(&root, &mut files);
    let mut loose = Vec::new();
    for file in &files {
        // A checkout on Windows may end its lines with CRLF.
        let source = fs::read_to_string(file)
            .expect("a source file")
            .replace("\r\n", "\n");
        for (line, literal, before) in literals(&source) {
            // The log takes sentences over several arguments, so the
            // statement they are in is looked for.
            let statement = &before[before.rfind(';').map_or(0, |at| at + 1)..];
            let logged = statement
                .rfind("tracing::")
                .is_some_and(|at| !statement[at..].contains(")\n"));
            if reads_like_a_text(literal)
                && !ALLOWED.contains(&literal)
                && !BEFORE.iter().any(|end| before.ends_with(end))
                && !logged
            {
                let file = file.strip_prefix(&root).unwrap_or(file);
                loose.push(format!("{}:{line}: {literal:?}", file.display()));
            }
        }
    }
    assert!(files.len() > 50, "only {} files were read", files.len());
    assert!(
        loose.is_empty(),
        "{} texts belong into l10n/en:\n{}",
        loose.len(),
        loose.join("\n")
    );
}
