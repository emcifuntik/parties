//! What of a text may leave the machine. Every function here takes a text as
//! it was found and gives back what is allowed of it: an allow-list, not a
//! search for what is forbidden.

use std::borrow::Cow;

/// The longest text of a panic sent.
const MAX_WORDS_LEN: usize = 200;
/// The longest place in the source sent.
const MAX_PLACE_LEN: usize = 160;
/// The longest version, channel or driver version sent.
const MAX_WORD_LEN: usize = 48;
/// The longest name of a graphics card sent.
const MAX_CARD_LEN: usize = 80;

/// How the names of the graphics cards begin: the makers and their brands, and
/// what draws without a card. A name that begins otherwise may be anything.
const CARD_NAMES: [&str; 18] = [
    "NVIDIA",
    "GeForce",
    "Quadro",
    "AMD",
    "Radeon",
    "ATI ",
    "Intel",
    "Apple M",
    "Apple A",
    "Microsoft",
    "Qualcomm",
    "Adreno",
    "Mali",
    "llvmpipe",
    "Parallels",
    "VMware",
    "VirtualBox",
    "Virtio",
];

/// How the panics of the standard library and of the renderer begin that are
/// put together at run time, and so may hold anything after these words.
const KNOWN_PANICS: [&str; 24] = [
    "index out of bounds",
    "range start index",
    "range end index",
    "slice index starts at",
    "start byte index",
    "end byte index",
    "byte index",
    "called `Result::unwrap()` on an `Err` value",
    "called `Result::unwrap_err()` on an `Ok` value",
    "assertion `left == right` failed",
    "assertion `left != right` failed",
    "assertion failed",
    "internal error: entered unreachable code",
    "not implemented",
    "copy_from_slice: source slice length",
    "failed to spawn thread",
    "failed printing to",
    "wgpu error: Validation Error",
    "wgpu error: Out of Memory",
    "wgpu error: Internal Error",
    "wgpu error: device is lost",
    "wgpu error",
    "Cannot start a runtime from within a runtime",
    "Cannot drop a runtime",
];

/// The folders of our own source, below its root.
const OWN_SOURCES: [&str; 3] = ["crates/", "apps/", "vendor/"];

/// What the text of a panic is made of.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PanicText {
    /// It stands in the source as it is.
    Literal(Cow<'static, str>),
    /// It was put together at run time and may hold anything.
    PutTogether(String),
    /// The panic carried no text.
    None,
}

/// The text of a panic. One that stands in the source goes as it is. Of one
/// that was put together only the beginning goes, and only if it is one of
/// [`KNOWN_PANICS`]: the rest may hold what somebody wrote or sent.
pub(crate) fn panic_text(text: &PanicText) -> Cow<'static, str> {
    match text {
        PanicText::Literal(text) => {
            let line = text.lines().next().unwrap_or_default();
            Cow::Owned(line.chars().take(MAX_WORDS_LEN).collect())
        }
        PanicText::PutTogether(text) => KNOWN_PANICS
            .into_iter()
            .find(|known| text.starts_with(known))
            .unwrap_or("a text that was put together (left out)")
            .into(),
        PanicText::None => "no text".into(),
    }
}

/// A place in the source, without the folders before it: those of the machine
/// it was built on, which may be the user's own.
pub(crate) fn source_file(path: &str) -> String {
    let path = path.replace('\\', "/");
    let behind = |marker: &str, folders: usize| {
        let (_, rest) = path.split_once(marker)?;
        rest.splitn(folders + 1, '/')
            .nth(folders)
            .map(str::to_owned)
    };
    // `~/.cargo/registry/src/<registry>/<crate>/..`, a checkout, and the
    // standard library, as rustc names it and as it lies on the disk.
    let of_others = behind("/registry/src/", 1)
        .or_else(|| behind("/git/checkouts/", 0))
        .or_else(|| behind("/rustlib/src/rust/", 0))
        .or_else(|| {
            path.starts_with("/rustc/")
                .then(|| behind("/rustc/", 1))
                .flatten()
        });
    let kept = of_others.unwrap_or_else(|| {
        if OWN_SOURCES.iter().any(|folder| path.starts_with(folder)) {
            path.clone()
        } else {
            path.rsplit('/').next().unwrap_or_default().to_owned()
        }
    });
    let plain = kept.chars().map(|letter| match letter {
        '0'..='9' | 'a'..='z' | 'A'..='Z' | '.' | '_' | '-' | '+' | '/' => letter,
        _ => '_',
    });
    plain.take(MAX_PLACE_LEN).collect()
}

/// A word of the build: a version, a channel.
pub(crate) fn word(text: &str) -> String {
    let is_plain = |letter: &char| letter.is_ascii_alphanumeric() || ".-+_".contains(*letter);
    text.chars().filter(is_plain).take(MAX_WORD_LEN).collect()
}

/// The numbers a version begins with: "6.8.0-45-a-name" is "6.8.0".
pub(crate) fn numbers(text: &str) -> String {
    let is_number = |letter: &char| letter.is_ascii_digit() || *letter == '.';
    let numbers: String = text
        .chars()
        .take_while(is_number)
        .take(MAX_WORD_LEN)
        .collect();
    numbers.trim_matches('.').to_owned()
}

/// The name of a graphics card, if it is one.
pub(crate) fn card(name: &str) -> String {
    if !CARD_NAMES.iter().any(|known| name.starts_with(known)) {
        return "another graphics card".to_owned();
    }
    let is_plain = |letter: &char| letter.is_ascii_alphanumeric() || " ()-.,/+".contains(*letter);
    name.chars().filter(is_plain).take(MAX_CARD_LEN).collect()
}

/// The version of a driver: the first word of `text` that is one.
pub(crate) fn driver(text: &str) -> String {
    text.split_whitespace()
        .map(numbers)
        .find(|numbers| numbers.contains('.'))
        .unwrap_or_default()
}

/// The file name of a module of the system.
pub(crate) fn module(name: &[u8]) -> String {
    let name = String::from_utf8_lossy(name);
    word(name.rsplit(['/', '\\']).next().unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_that_was_put_together_keeps_only_its_known_beginning() {
        let sent = |text: &str| panic_text(&PanicText::PutTogether(text.to_owned())).into_owned();
        assert_eq!(
            sent("index out of bounds: the len is 3 but the index is 5"),
            "index out of bounds"
        );
        assert_eq!(
            sent("called `Result::unwrap()` on an `Err` value: NoSuchRoom(\"Kitchen\")"),
            "called `Result::unwrap()` on an `Err` value"
        );
        assert_eq!(
            sent("wgpu error: Validation Error\n\nCaused by:\n  label = `Oksana`"),
            "wgpu error: Validation Error"
        );
        for text in ["Oksana wrote: index out of bounds", "no user Oksana", ""] {
            assert_eq!(sent(text), "a text that was put together (left out)");
        }
        assert_eq!(
            panic_text(&PanicText::Literal("a frame\nof two".into())),
            "a frame"
        );
        let long = PanicText::Literal("x".repeat(9999).into());
        assert_eq!(panic_text(&long).len(), MAX_WORDS_LEN);
    }

    #[test]
    fn a_place_in_the_source_has_no_folders_of_the_machine() {
        for (path, sent) in [
            (
                r"crates\parties-ui\src\window.rs",
                "crates/parties-ui/src/window.rs",
            ),
            (
                r"C:\Users\Oksana\.cargo\registry\src\index.crates.io-19\lurq-0.85.0\src\app.rs",
                "lurq-0.85.0/src/app.rs",
            ),
            (
                "/home/oksana/.cargo/git/checkouts/rav1d-8f/1cdd/src/lib.rs",
                "rav1d-8f/1cdd/src/lib.rs",
            ),
            // As `apps/parties-android/build.ps1` names them.
            (
                r"/cargo\registry\src\index.crates.io-19\lurq-0.88.0\src\app.rs",
                "lurq-0.88.0/src/app.rs",
            ),
            (
                "/cargo/git/checkouts/rav1d-8f/1cdd/src/lib.rs",
                "rav1d-8f/1cdd/src/lib.rs",
            ),
            (
                "/rust/lib/rustlib/src/rust/library/std/src/rt.rs",
                "library/std/src/rt.rs",
            ),
            (
                "/rustc/0123abc/library/core/src/option.rs",
                "library/core/src/option.rs",
            ),
            (
                "/Users/oksana/.rustup/toolchains/x/lib/rustlib/src/rust/library/std/src/rt.rs",
                "library/std/src/rt.rs",
            ),
            (r"C:\Users\Oksana\secret plans\main.rs", "main.rs"),
            ("/home/oksana/crates/x.rs", "x.rs"),
            ("../oksana/x.rs", "x.rs"),
            ("", ""),
        ] {
            assert_eq!(source_file(path), sent, "{path}");
        }
    }

    #[test]
    fn a_card_is_named_only_if_it_is_one() {
        assert_eq!(
            card("NVIDIA GeForce RTX 4070 Ti"),
            "NVIDIA GeForce RTX 4070 Ti"
        );
        assert_eq!(
            card("Intel(R) Iris(R) Xe Graphics"),
            "Intel(R) Iris(R) Xe Graphics"
        );
        for other in ["Oksana's computer", "Oksana's Intel computer", ""] {
            assert_eq!(card(other), "another graphics card");
        }
        assert_eq!(
            card(&format!("AMD {}", "x".repeat(500))).len(),
            MAX_CARD_LEN
        );
        assert_eq!(driver("NVIDIA 32.0.15.7688"), "32.0.15.7688");
        assert_eq!(driver("Mesa 24.2.8-1ubuntu1 (LLVM 19.1)"), "24.2.8");
        assert_eq!(driver("of Oksana"), "");
    }

    #[test]
    fn versions_are_numbers_and_words() {
        assert_eq!(numbers("6.8.0-45-oksana"), "6.8.0");
        assert_eq!(numbers("oksana"), "");
        assert_eq!(word("2.0.1-beta.3+5"), "2.0.1-beta.3+5");
        assert_eq!(word("a name\n\"{}"), "aname");
        assert_eq!(module(br"C:\Windows\ntdll.dll"), "ntdll.dll");
    }
}
