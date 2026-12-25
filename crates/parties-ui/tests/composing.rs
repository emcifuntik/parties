//! What joins and parts characters, swash, does it by the rules of Unicode for
//! all of them. It is given whatever a member writes, to tell which font may
//! draw it. This workspace builds a corrected copy (`vendor/swash`, why: the
//! root `Cargo.toml`): the released one joins letters of Hangul to what is no
//! character. This is what the copy is held to, and the next release of swash
//! before the copy goes.

use std::collections::BTreeSet;

use swash::text::Codepoint;

const SYLLABLES: std::ops::RangeInclusive<u32> = 0xac00..=0xd7a3;

/// How many final consonants a syllable of Hangul may have, none being one.
const FINALS: u32 = 28;

fn characters() -> impl Iterator<Item = char> {
    '\0'..=char::MAX
}

fn parts(character: char) -> Vec<char> {
    character.decompose().collect()
}

/// The letters of Hangul: today's, and the old ones of all three blocks.
fn letters_of_hangul() -> impl Iterator<Item = char> {
    let blocks = [
        '\u{1100}'..='\u{11ff}',
        '\u{a960}'..='\u{a97f}',
        '\u{d7b0}'..='\u{d7ff}',
    ];
    blocks.into_iter().flatten()
}

/// The syllable that `first` and `second` make, by section 3.12 of the Unicode
/// Standard.
fn syllable(first: char, second: char) -> Option<char> {
    let (first, second) = (u32::from(first), u32::from(second));
    let code = match (first, second) {
        (0x1100..=0x1112, 0x1161..=0x1175) => {
            let pair = (first - 0x1100) * 21 + (second - 0x1161);
            SYLLABLES.start() + pair * FINALS
        }
        (0xac00..=0xd7a3, 0x11a8..=0x11c2) if (first - 0xac00) % FINALS == 0 => {
            first + (second - 0x11a7)
        }
        _ => return None,
    };
    char::from_u32(code)
}

#[test]
fn every_character_parts_into_what_cannot_be_parted_further() {
    for character in characters() {
        let parts = parts(character);
        assert!(!parts.is_empty(), "{character:?}");
        let again = parts.iter().flat_map(|part| part.decompose());
        assert_eq!(again.collect::<Vec<_>>(), parts, "{character:?}");
        assert!(
            character.decompose_compatible().count() >= 1,
            "{character:?}"
        );
    }
}

#[test]
fn two_characters_join_only_to_one_that_parts_into_them() {
    let mut firsts: BTreeSet<char> = letters_of_hangul().collect();
    let mut seconds = firsts.clone();
    for character in characters() {
        if let [first, rest @ ..] = parts(character).as_slice()
            && *first != character
        {
            firsts.extend([*first, character]);
            seconds.extend(rest);
        }
    }
    let mut joined = 0;
    for &first in &firsts {
        for &second in &seconds {
            let whole = char::compose(first, second);
            if let Some(syllable) = syllable(first, second) {
                assert_eq!(whole, Some(syllable), "{first:?} {second:?}");
            }
            if let Some(whole) = whole {
                let both = [parts(first), parts(second)].concat();
                assert_eq!(parts(whole), both, "{first:?} {second:?}");
                joined += 1;
            }
        }
    }
    // Every syllable of Hangul, and the letters with marks of Unicode 13.
    let syllables = SYLLABLES.count();
    assert!(joined > syllables + 900, "{joined} pairs join");
    assert_eq!(char::compose('e', '\u{301}'), Some('\u{e9}'));
}
