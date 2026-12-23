//! Reads the resources of an executable, for the tests of the programs.

use std::collections::BTreeMap;
use std::io;
use std::path::Path;

use crate::{ICON, ICON_GROUP, VERSION, split_icon};

/// The resources of an executable.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Resources {
    /// The version of the file: major, minor, patch, and a fourth.
    pub numbers: [u16; 4],
    /// The texts of the version resource, by name.
    pub texts: BTreeMap<String, String>,
    /// The pictures of the icons.
    pub icons: Vec<Vec<u8>>,
    /// How many icons there are. Windows shows the first.
    pub icon_groups: usize,
}

impl Resources {
    /// Reads the executable at `path`.
    ///
    /// # Errors
    ///
    /// When it cannot be read, is no 64-bit executable of Windows, or has no
    /// version resource.
    pub fn of(path: &Path) -> io::Result<Self> {
        let file = std::fs::read(path)?;
        read(&file).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "no executable of Windows with a version resource",
            )
        })
    }

    /// Whether the executable has this `.ico` file as its only icon.
    #[must_use]
    pub fn has_icon(&self, file: &[u8]) -> bool {
        self.icon_groups == 1
            && split_icon(file).is_some_and(|(_, pictures)| self.icons == pictures)
    }
}

/// The texts and the numbers of a version resource.
pub struct Version {
    pub numbers: [u16; 4],
    pub texts: BTreeMap<String, String>,
}

fn short(bytes: &[u8], at: usize) -> Option<u16> {
    let bytes = bytes.get(at..at.checked_add(2)?)?;
    Some(u16::from_le_bytes(bytes.try_into().ok()?))
}

fn long(bytes: &[u8], at: usize) -> Option<usize> {
    let bytes = bytes.get(at..at.checked_add(4)?)?;
    usize::try_from(u32::from_le_bytes(bytes.try_into().ok()?)).ok()
}

fn read(file: &[u8]) -> Option<Resources> {
    const PE32_PLUS: u16 = 0x20b;
    let header = long(file, 0x3c)?;
    if file.get(header..header + 4)? != b"PE\0\0" {
        return None;
    }
    let sections = usize::from(short(file, header + 6)?);
    let optional = header + 24;
    if short(file, optional)? != PE32_PLUS {
        return None;
    }
    // The third of the data directories.
    let resources = long(file, optional + 112 + 2 * 8)?;
    let table = optional + usize::from(short(file, header + 20)?);
    // Where an address of the loaded program is in the file.
    let place = |address: usize| {
        (0..sections).find_map(|number| {
            let section = table + 40 * number;
            let (size, start) = (long(file, section + 16)?, long(file, section + 12)?);
            let within = address.checked_sub(start).filter(|within| *within < size)?;
            Some(long(file, section + 20)? + within)
        })
    };
    let tree = file.get(place(resources)?..)?;

    let (mut icons, mut icon_groups, mut version) = (Vec::new(), 0, None);
    for (kind, names) in entries(tree, 0)? {
        for (_, languages) in entries(tree, names)? {
            let (_, data) = *entries(tree, languages)?.first()?;
            let start = place(long(tree, data)?)?;
            let data = file.get(start..start + long(tree, data + 4)?)?;
            if kind == usize::from(ICON) {
                icons.push(data.to_vec());
            } else if kind == usize::from(ICON_GROUP) {
                icon_groups += 1;
            } else if kind == usize::from(VERSION) {
                version = Some(self::version(data)?);
            }
        }
    }
    let version = version?;
    Some(Resources {
        numbers: version.numbers,
        texts: version.texts,
        icons,
        icon_groups,
    })
}

/// The entries of the directory at `at`: a number, and where it leads,
/// without the bit that says it is a directory.
fn entries(tree: &[u8], at: usize) -> Option<Vec<(usize, usize)>> {
    let count = usize::from(short(tree, at + 12)?) + usize::from(short(tree, at + 14)?);
    (0..count)
        .map(|number| {
            let entry = at + 16 + 8 * number;
            Some((long(tree, entry)?, long(tree, entry + 4)? & 0x7fff_ffff))
        })
        .collect()
}

/// Reads a version resource.
pub fn version(data: &[u8]) -> Option<Version> {
    let (_, fixed, children) = block(data)?;
    let numbers = [
        short(fixed, 10)?,
        short(fixed, 8)?,
        short(fixed, 14)?,
        short(fixed, 12)?,
    ];
    let mut texts = BTreeMap::new();
    for (name, _, tables) in blocks(children)? {
        if name != "StringFileInfo" {
            continue;
        }
        for (_, _, strings) in blocks(tables)? {
            for (name, text, _) in blocks(strings)? {
                texts.insert(name, letters(text));
            }
        }
    }
    Some(Version { numbers, texts })
}

/// A block of a version resource: its name, its value and its children.
type Block<'a> = (String, &'a [u8], &'a [u8]);

fn block(data: &[u8]) -> Option<Block<'_>> {
    let whole = data.get(..usize::from(short(data, 0)?))?;
    let text = short(data, 4)? == 1;
    let length = usize::from(short(data, 2)?) * if text { 2 } else { 1 };
    let name = letters(whole.get(6..)?);
    let start = (6 + 2 * (name.encode_utf16().count() + 1)).next_multiple_of(4);
    let end = start + length;
    let value = whole.get(start..end).unwrap_or_default();
    let children = whole.get(end.next_multiple_of(4)..).unwrap_or_default();
    Some((name, value, children))
}

fn blocks(mut data: &[u8]) -> Option<Vec<Block<'_>>> {
    let mut found = Vec::new();
    while !data.is_empty() {
        let length = usize::from(short(data, 0)?);
        if length == 0 {
            return None;
        }
        found.push(block(data)?);
        data = data.get(length.next_multiple_of(4)..).unwrap_or_default();
    }
    Some(found)
}

/// UTF-16 up to its zero.
fn letters(bytes: &[u8]) -> String {
    let letters: Vec<_> = bytes
        .chunks_exact(2)
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
        .take_while(|letter| *letter != 0)
        .collect();
    String::from_utf16_lossy(&letters)
}
