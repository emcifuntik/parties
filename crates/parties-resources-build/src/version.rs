//! The version resource: numbers for programs, and texts for people.
//!
//! It is a tree of blocks. Each begins with its length, the length of its
//! value, whether the value is text, and its name in UTF-16; value and
//! children begin at multiples of four.

use crate::{ENGLISH, PRODUCT, Program};

/// UTF-16, in the numbers of Windows.
const UNICODE: u16 = 1200;

/// A version as Windows compares it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Numbers {
    /// Major, minor and patch.
    numbers: [u16; 3],
    /// Whether it is a test version: `2.1.0-beta.1`.
    test: bool,
}

impl Numbers {
    /// Reads a semantic version.
    pub fn parse(version: &str) -> Option<Self> {
        let version = version.split('+').next()?;
        let (numbers, test) = match version.split_once('-') {
            Some((numbers, _)) => (numbers, true),
            None => (version, false),
        };
        let numbers: Vec<_> = numbers
            .split('.')
            .map(str::parse)
            .collect::<Result<_, _>>()
            .ok()?;
        Some(Self {
            numbers: numbers.try_into().ok()?,
            test,
        })
    }

    /// `VS_FIXEDFILEINFO`.
    fn fixed(self) -> Vec<u8> {
        const SIGNATURE: u32 = 0xfeef_04bd;
        const FORMAT: u32 = 0x0001_0000;
        const ALL_FLAGS: u32 = 0x3f;
        const TEST_VERSION: u32 = 0x02;
        const WINDOWS_NT: u32 = 0x0004_0004;
        const APPLICATION: u32 = 1;
        let [major, minor, patch] = self.numbers.map(u32::from);
        let (high, low) = (major << 16 | minor, patch << 16);
        let flags = if self.test { TEST_VERSION } else { 0 };
        // The version of the file and of the product; at the end no
        // subtype and no date.
        [
            SIGNATURE,
            FORMAT,
            high,
            low,
            high,
            low,
            ALL_FLAGS,
            flags,
            WINDOWS_NT,
            APPLICATION,
            0,
            0,
            0,
        ]
        .iter()
        .flat_map(|number| number.to_le_bytes())
        .collect()
    }
}

/// Writes the resource.
pub fn write(program: &Program<'_>, version: &str, numbers: Numbers, copyright: &str) -> Vec<u8> {
    let inner = program.file.trim_end_matches(".exe");
    let texts: Vec<_> = [
        ("FileDescription", program.description),
        ("FileVersion", version),
        ("InternalName", inner),
        ("LegalCopyright", copyright),
        ("OriginalFilename", program.file),
        ("ProductName", PRODUCT),
        ("ProductVersion", version),
    ]
    .iter()
    .map(|(name, text)| {
        let text = wide(text);
        // Counted in letters, unlike every other length here.
        let length = text.len() / 2;
        block(name, true, length, &text, &[])
    })
    .collect();
    let table = format!("{ENGLISH:04x}{UNICODE:04x}");
    let table = block(&table, true, 0, &[], &texts);
    let mut languages = ENGLISH.to_le_bytes().to_vec();
    languages.extend(UNICODE.to_le_bytes());
    let languages = block("Translation", false, languages.len(), &languages, &[]);
    let fixed = numbers.fixed();
    block(
        "VS_VERSION_INFO",
        false,
        fixed.len(),
        &fixed,
        &[
            block("StringFileInfo", true, 0, &[], &[table]),
            block("VarFileInfo", true, 0, &[], &[languages]),
        ],
    )
}

/// A block with its children.
fn block(name: &str, text: bool, length: usize, value: &[u8], children: &[Vec<u8>]) -> Vec<u8> {
    let mut out = vec![0, 0];
    out.extend(half(length).to_le_bytes());
    out.extend(u16::from(text).to_le_bytes());
    out.extend(wide(name));
    let parts = std::iter::once(value).chain(children.iter().map(Vec::as_slice));
    for part in parts.filter(|part| !part.is_empty()) {
        out.resize(out.len().next_multiple_of(4), 0);
        out.extend(part);
    }
    let whole = half(out.len()).to_le_bytes();
    out[..2].copy_from_slice(&whole);
    out
}

fn half(length: usize) -> u16 {
    u16::try_from(length).expect("a version resource is small")
}

/// UTF-16 with a zero at the end.
fn wide(text: &str) -> Vec<u8> {
    text.encode_utf16()
        .chain([0])
        .flat_map(u16::to_le_bytes)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::read;

    #[test]
    fn a_version_is_read() {
        let read = |text| Numbers::parse(text).map(|read| (read.numbers, read.test));
        assert_eq!(read("2.10.3"), Some(([2, 10, 3], false)));
        assert_eq!(read("2.1.0-beta.1+5"), Some(([2, 1, 0], true)));
        for wrong in ["", "2", "2.1", "2.1.0.4", "2.1.x", "2.1.70000"] {
            assert_eq!(read(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn what_is_written_is_read_back() {
        let program = Program {
            file: "one.exe",
            description: "Odd",
            icon: None,
        };
        let numbers = Numbers::parse("2.1.0-beta.1").expect("a version");
        let written = write(
            &program,
            "2.1.0-beta.1",
            numbers,
            "Copyright \u{a9} Somebody",
        );
        let info = read::version(&written).expect("whole");
        assert_eq!(info.numbers, [2, 1, 0, 0]);
        let text = |name: &str| info.texts.get(name).map(String::as_str);
        assert_eq!(text("ProductName"), Some(PRODUCT));
        assert_eq!(text("FileDescription"), Some("Odd"));
        assert_eq!(text("FileVersion"), Some("2.1.0-beta.1"));
        assert_eq!(text("LegalCopyright"), Some("Copyright \u{a9} Somebody"));
        assert_eq!(text("OriginalFilename"), Some("one.exe"));
        assert_eq!(text("InternalName"), Some("one"));
    }
}
