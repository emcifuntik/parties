// SPDX-License-Identifier: MIT OR Apache-2.0

//! Changed by Parties (see the root Cargo.toml): what fonts have a glyph
//! for, so that none is asked in vain. Shaping a run once with every font
//! there is, for a character that none of them has, took a text of them
//! seconds.

use alloc::vec::Vec;
use core::ops::Range;

use skrifa::charmap::Charmap;
use skrifa::{FontRef, MetadataProvider};

use super::Font;

/// The characters that the fonts of a system have, all of them together.
pub struct Coverage {
    /// A bit for each code point.
    blocks: Vec<u64>,
    /// There is a font of which it cannot be told.
    unknown: bool,
}

impl Coverage {
    const CODE_POINTS: usize = 0x11_0000;

    pub fn new() -> Self {
        Self {
            blocks: alloc::vec![0; Self::CODE_POINTS / 64],
            unknown: false,
        }
    }

    /// Adds what `font` has.
    pub fn add(&mut self, font: &Font) {
        let Some(charmap) = charmap(font) else {
            self.unknown = true;
            return;
        };
        let own = charmap.mappings().map(|(code, _)| code);
        // A font of symbols has them from U+F000 on, and draws the characters
        // below U+0100 with them.
        let symbols = (0..=0xff).filter(|code: &u32| charmap.map(*code).is_some());
        for code in own.chain(symbols) {
            if let Some(block) = self.blocks.get_mut(code as usize / 64) {
                *block |= 1 << (code % 64);
            }
        }
    }

    fn has(&self, character: char) -> bool {
        let code = u32::from(character);
        self.blocks[code as usize / 64] & (1 << (code % 64)) != 0
    }

    /// Whether there may be a font that draws `cluster`.
    pub fn may_draw(&self, cluster: &str) -> bool {
        self.unknown || may_draw(cluster, |character| self.has(character))
    }
}

/// The map of the characters of `font`. `None` for one that is not Unicode or
/// of a rare format: harfrust reads some more of them.
fn charmap(font: &Font) -> Option<Charmap<'_>> {
    let font = FontRef::from_index(font.data(), font.data.index).ok()?;
    let charmap = font.charmap();
    charmap.has_map().then_some(charmap)
}

/// The texts of `clusters`, which are parts of `line`, each once.
pub fn distinct<'a>(line: &'a str, clusters: &[Range<usize>]) -> Vec<&'a str> {
    let texts = clusters.iter().map(|cluster| &line[cluster.clone()]);
    let mut texts: Vec<_> = texts.collect();
    texts.sort_unstable();
    texts.dedup();
    texts
}

/// Whether `font` may draw one of `clusters`.
pub fn may_draw_any(font: &Font, clusters: &[&str]) -> bool {
    let Some(charmap) = charmap(font) else {
        return true;
    };
    let has = |character: char| {
        charmap
            .map(character)
            .is_some_and(|glyph| glyph.to_u32() != 0)
    };
    clusters.iter().any(|cluster| may_draw(cluster, has))
}

/// Whether a font that has the characters `has` says may draw `cluster`.
/// It may without one of them that has another form (a letter with an
/// accent and the two apart, a syllable of Hangul and its letters), or that
/// is drawn as nothing or as a space: only the shaping can tell then.
fn may_draw(cluster: &str, has: impl Fn(char) -> bool) -> bool {
    use swash::text::Codepoint;

    // The letter that the cluster begins with and the character before, each
    // with the marks that join it: a mark may join either.
    let (mut letter, mut before): (Option<char>, Option<char>) = (None, None);
    cluster.chars().all(|character| {
        let mut bases = [letter, before].into_iter().flatten();
        let joined = bases.find_map(|base| char::compose(base, character));
        before = joined.or(Some(character));
        letter = joined.or(letter).or(before);
        // A character without another form is its own only part.
        joined.is_some()
            || needs_no_glyph(character)
            || has(character)
            || character.decompose().any(&has)
    })
}

/// What a font without it draws all the same: as nothing (the characters
/// that harfrust hides), as a space, or as another hyphen.
fn needs_no_glyph(character: char) -> bool {
    matches!(character,
        '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{17b4}'..='\u{17b5}' | '\u{180b}'..='\u{180f}'
        | '\u{2000}'..='\u{200f}' | '\u{2011}' | '\u{202a}'..='\u{202f}' | '\u{205f}'..='\u{206f}'
        | '\u{3000}' | '\u{fe00}'..='\u{fe0f}' | '\u{feff}' | '\u{fff0}'..='\u{fff8}'
        | '\u{1d173}'..='\u{1d17a}' | '\u{e0000}'..='\u{e0fff}')
}
