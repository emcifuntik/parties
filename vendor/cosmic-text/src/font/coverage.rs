// SPDX-License-Identifier: MIT OR Apache-2.0

//! Changed by Parties (see the root Cargo.toml): what fonts have a glyph
//! for, so that none is asked in vain. Shaping a run once with every font
//! there is, for a character that none of them has, took a text of them
//! seconds.

use alloc::sync::Arc;
use alloc::vec::Vec;
use core::ops::Range;

use skrifa::raw::tables::cmap::{CmapIterLimits, CmapSubtable};
use skrifa::raw::tables::name::MacRomanMapping;
use skrifa::raw::TableProvider;
use skrifa::FontRef;

use swash::text::{Category, Codepoint};

use super::Font;
use crate::HashMap;

/// A set of up to 64 fonts, one bit each.
type Fonts = u64;

const NONE: Fonts = 0;
const ALL: Fonts = Fonts::MAX;

/// How many code points Unicode has.
const CODE_POINTS: usize = 0x11_0000;

/// The most marks of a letter that harfrust puts into their order.
const MAX_SORTED_MARKS: usize = 32;

/// Which characters the fonts of a system have.
pub struct Coverage {
    /// The fonts, each with its number.
    fonts: HashMap<fontdb::ID, usize>,
    /// How many sets it takes for all of them.
    sets: usize,
    /// A bit for each code point that one of them has.
    characters: Vec<u64>,
    /// For each 64 code points the fonts that have one of them.
    blocks: Vec<Fonts>,
}

impl Coverage {
    const BLOCKS: usize = CODE_POINTS / 64;

    pub fn new(fonts: &[Arc<Font>]) -> Self {
        let sets = fonts.len().div_ceil(64);
        let mut coverage = Self {
            fonts: fonts.iter().map(|font| font.id()).zip(0..).collect(),
            sets,
            characters: alloc::vec![0; Self::BLOCKS],
            blocks: alloc::vec![NONE; Self::BLOCKS * sets],
        };
        for (number, font) in fonts.iter().enumerate() {
            for code in Characters::of(font).codes() {
                let (block, place) = (code as usize / 64, code % 64);
                coverage.characters[block] |= 1 << place;
                coverage.blocks[block * sets + number / 64] |= 1 << (number % 64);
            }
        }
        coverage
    }

    /// Whether there may be a font that draws `cluster`.
    pub fn may_draw(&self, cluster: &Cluster) -> bool {
        let has = |character: char| {
            let code = u32::from(character);
            if self.characters[code as usize / 64] & (1 << (code % 64)) != 0 {
                ALL
            } else {
                NONE
            }
        };
        cluster.drawn_by(has) != NONE
    }

    /// Which fonts may draw one of `clusters`, as far as it can be told from
    /// the blocks of characters they have.
    pub fn candidates(&self, clusters: &[Cluster]) -> Candidates<'_> {
        let set = |set: usize| {
            let has = |character: char| {
                let block = u32::from(character) as usize / 64;
                self.blocks[block * self.sets + set]
            };
            let mut fonts = NONE;
            for cluster in clusters {
                fonts |= cluster.drawn_by(has);
                if fonts == ALL {
                    break;
                }
            }
            fonts
        };
        Candidates {
            fonts: &self.fonts,
            sets: (0..self.sets).map(set).collect(),
        }
    }
}

/// The fonts that are worth asking.
pub struct Candidates<'a> {
    fonts: &'a HashMap<fontdb::ID, usize>,
    sets: Vec<Fonts>,
}

impl Candidates<'_> {
    pub fn contain(&self, font: fontdb::ID) -> bool {
        // One that is not known here may have anything.
        self.fonts
            .get(&font)
            .is_none_or(|number| self.sets[number / 64] & (1 << (number % 64)) != 0)
    }
}

/// How the codes of a character map stand for characters.
#[derive(Clone, Copy)]
enum Codes {
    Unicode,
    /// Those from U+F000 on are drawn for the characters below U+0100 too.
    Symbols,
    MacRoman,
}

/// What the character map of a font has: of the maps in it the one that
/// harfrust shapes with, read as harfrust reads it.
struct Characters<'a> {
    map: Option<(CmapSubtable<'a>, Codes)>,
    limits: CmapIterLimits,
}

impl<'a> Characters<'a> {
    fn of(font: &'a Font) -> Self {
        let font = FontRef::from_index(font.data(), font.data.index).ok();
        let cmap = font.as_ref().and_then(|font| font.cmap().ok());
        let best = cmap.and_then(|cmap| cmap.best_subtable());
        Self {
            map: best.map(|(_, record, map)| {
                let codes = if record.is_symbol() {
                    Codes::Symbols
                } else if record.is_mac_roman() {
                    Codes::MacRoman
                } else {
                    Codes::Unicode
                };
                (map, codes)
            }),
            limits: font.map_or_else(CmapIterLimits::default, |font| {
                CmapIterLimits::default_for_font(&font)
            }),
        }
    }

    fn has(&self, character: char) -> bool {
        let Some((map, codes)) = &self.map else {
            return false;
        };
        let drawn = |code: u32| {
            map.map_codepoint(code)
                .is_some_and(|glyph| glyph.to_u32() != 0)
        };
        let code = u32::from(character);
        match codes {
            Codes::MacRoman => MacRomanMapping
                .encode(character)
                .is_some_and(|code| drawn(u32::from(code))),
            Codes::Symbols if code <= 0xff => drawn(code) || drawn(0xf000 + code),
            Codes::Unicode | Codes::Symbols => drawn(code),
        }
    }

    /// The code points of all the characters it has.
    fn codes(&self) -> impl Iterator<Item = u32> + '_ {
        let mapped = self.map.iter().flat_map(|(map, _)| {
            // The codes of this format may go beyond a `u32`, which its
            // iterator does not expect.
            let array = match map {
                CmapSubtable::Format10(map) => {
                    let first = map.start_char_code();
                    let codes = u32::try_from(map.glyph_id_array().len()).unwrap_or(u32::MAX);
                    Some(first..first.saturating_add(codes))
                }
                _ => None,
            };
            let gone_through = array.is_none().then(|| map.iter_with_limits(self.limits));
            // The groups of a damaged map may go back and forth without end.
            let gone_through = gone_through.map(|codes| codes.take(CODE_POINTS));
            let gone_through = gone_through.into_iter().flatten().map(|(code, _)| code);
            array.into_iter().flatten().chain(gone_through)
        });
        // The oldest format, which has the first 256 codes only, has no
        // iterator, and the limits of the others end before the last character.
        let apart = (0..=0xff).chain([u32::from(char::MAX)]);
        let mac_roman = (0x80..=0xff).map(|code| u32::from(MacRomanMapping.decode(code)));
        let codes = mapped.chain(apart).chain(mac_roman);
        codes.filter(|code| char::from_u32(*code).is_some_and(|character| self.has(character)))
    }
}

/// What `clusters`, which are parts of `line`, ask of a font, each text once.
pub fn distinct(line: &str, clusters: &[Range<usize>]) -> Vec<Cluster> {
    let texts = clusters.iter().map(|cluster| &line[cluster.clone()]);
    let mut texts: Vec<_> = texts.collect();
    texts.sort_unstable();
    texts.dedup();
    texts.into_iter().map(Cluster::of).collect()
}

/// Whether `font` may draw one of `clusters`.
pub fn may_draw_any(font: &Font, clusters: &[Cluster]) -> bool {
    let characters = Characters::of(font);
    let has = |character: char| if characters.has(character) { ALL } else { NONE };
    clusters.iter().any(|cluster| cluster.drawn_by(has) != NONE)
}

/// What a cluster asks of a font. It is worked out once and not for each font:
/// a cluster may be as long as a message. harfrust puts other characters in the
/// place of those that a font has not, and only the shaping can tell which. So
/// this errs on the side of asking.
pub struct Cluster {
    /// The letter, which a font has to have.
    first: Option<char>,
    /// Or one of these, which the letter and what follows make: a syllable of
    /// Hangul in a font without its letters.
    becomes: Vec<char>,
    /// And all of these, in order, each once.
    others: Vec<char>,
}

impl Cluster {
    pub fn of(cluster: &str) -> Self {
        let mut rest = cluster.chars();
        let first = rest.next();
        let (mut becomes, mut others) = (Vec::new(), Vec::new());
        if let Some(first) = first {
            // harfrust moves the ring of AM before the marks above the letter,
            // and loses one of two: a font that lacks it draws the cluster all
            // the same.
            let marks_may_go = cluster.chars().any(is_vowel_am);
            let mut whole = first;
            // A mark may join the letter, what became of the letter with the
            // marks before, the character before, or the bare letter: harfrust
            // takes a letter with an accent apart first.
            let mut letters: Vec<char> = first.decompose().chain([first]).collect();
            let bare = letters.clone();
            let (mut letter, mut before) = (first, first);
            for character in rest {
                if let Some(more) = char::compose(whole, character) {
                    becomes.push(more);
                    whole = more;
                }
                let mut bases = [letter, before].into_iter().chain(bare.iter().copied());
                let joined = bases.find_map(|base| char::compose(base, character));
                before = joined.unwrap_or(character);
                letter = joined.unwrap_or(letter);
                letters.extend(joined);
                let needs_none = joined.is_some()
                    || joins_in_old_fonts(first, character)
                    || (marks_may_go && is_above_vowel_am(character));
                if !needs_none {
                    others.push(character);
                }
            }
            // It also puts the marks into their order, so one may join what the
            // letter became with a mark behind it.
            if cluster.chars().nth(MAX_SORTED_MARKS + 1).is_none() {
                let joins = |mark: char| {
                    letters
                        .iter()
                        .any(|one| char::compose(*one, mark).is_some())
                };
                others.retain(|mark| !joins(*mark));
            }
        }
        others.sort_unstable();
        others.dedup();
        Self {
            first,
            becomes,
            others,
        }
    }

    /// Which fonts may draw it, where `has` says which have a character.
    fn drawn_by(&self, has: impl Fn(char) -> Fonts) -> Fonts {
        let Some(first) = self.first else {
            return ALL;
        };
        let whole = self.becomes.iter().map(|&character| has(character));
        let mut fonts = whole.fold(have_a_form(first, &has), |fonts, more| fonts | more);
        for &character in &self.others {
            if fonts == NONE {
                break;
            }
            fonts &= have_a_form(character, &has);
        }
        fonts
    }
}

/// Pairs that Unicode keeps apart and harfrust joins, for the fonts that have
/// only the whole: Hebrew letters with points, and a letter of Bengali.
fn joins_in_old_fonts(letter: char, mark: char) -> bool {
    match letter {
        '\u{5d0}'..='\u{5ea}' | '\u{fb1d}'..='\u{fb4f}' => {
            matches!(mark, '\u{5b4}' | '\u{5b7}'..='\u{5b9}' | '\u{5bc}' | '\u{5bf}'..='\u{5c2}')
        }
        '\u{9af}' => mark == '\u{9bc}',
        _ => false,
    }
}

/// The vowel AM of Thai and of Lao, which harfrust takes apart into a ring and
/// the vowel AA, as Unicode does not.
pub fn is_vowel_am(character: char) -> bool {
    matches!(character, '\u{e33}' | '\u{eb3}')
}

/// A mark, which harfrust makes a part of the cluster before it.
pub fn is_mark(character: char) -> bool {
    let marks = [
        Category::NonspacingMark,
        Category::SpacingMark,
        Category::EnclosingMark,
    ];
    marks.contains(&character.category())
}

/// The marks above a letter of Thai or Lao that the ring of AM goes before.
fn is_above_vowel_am(character: char) -> bool {
    matches!(character,
        '\u{e31}' | '\u{e34}'..='\u{e37}' | '\u{e3b}' | '\u{e47}'..='\u{e4e}'
        | '\u{eb1}' | '\u{eb4}'..='\u{eb7}' | '\u{ebb}' | '\u{ec7}'..='\u{ece}')
}

/// Where old fonts of Thai keep the marks and letters that are drawn otherwise
/// beside a high or a low letter: those of Windows and those of Apple.
fn in_old_fonts_of_thai(character: char) -> impl Iterator<Item = char> {
    let has_another_form = matches!(character,
        '\u{e0d}' | '\u{e10}' | '\u{e31}' | '\u{e34}'..='\u{e3a}' | '\u{e47}'..='\u{e4d}');
    let forms = has_another_form.then_some(['\u{f700}'..='\u{f71a}', '\u{f884}'..='\u{f89e}']);
    forms.into_iter().flatten().flatten()
}

/// The fonts that draw `character` by itself: as it is, as nothing or as a
/// space, taken apart (only the shaping can tell whether they have every part),
/// or mirrored, which a bracket is in a text from right to left.
fn have_a_form(character: char, has: impl Fn(char) -> Fonts) -> Fonts {
    if needs_no_glyph(character) {
        return ALL;
    }
    let other = match character {
        // Shaped as a space (`shape_fallback`).
        '\t' => Some(' '),
        // The vowel AA, a part of the vowel AM.
        '\u{e33}' => Some('\u{e32}'),
        '\u{eb3}' => Some('\u{eb2}'),
        _ => None,
    };
    // A character that is not taken apart is its own only part.
    let forms = character.decompose().chain(other);
    let forms = forms.chain(character.mirror()).chain([character]);
    let forms = forms.chain(in_old_fonts_of_thai(character));
    forms.fold(NONE, |fonts, form| fonts | has(form))
}

/// What a font without it draws all the same: as nothing (the characters
/// that harfrust hides), as a space, or as another hyphen.
fn needs_no_glyph(character: char) -> bool {
    matches!(character,
        '\u{a0}' | '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{17b4}'..='\u{17b5}' | '\u{180b}'..='\u{180e}'
        | '\u{2000}'..='\u{200f}' | '\u{2011}' | '\u{202a}'..='\u{202f}' | '\u{205f}'..='\u{206f}'
        | '\u{3000}' | '\u{fe00}'..='\u{fe0f}' | '\u{feff}' | '\u{fff0}'..='\u{fff8}'
        | '\u{1d173}'..='\u{1d17a}' | '\u{e0000}'..='\u{e0fff}')
}
