//! Changes an input at random: what libFuzzer does, small enough to read
//! and the same on every machine for the same seed.

use crate::Shape;

/// A pseudo-random generator (`SplitMix64`): the same numbers for the same
/// seed everywhere. Not for secrets.
#[derive(Clone, Debug)]
pub struct Random(u64);

impl Random {
    /// The generator that starts from `seed`.
    #[must_use]
    pub const fn new(seed: u64) -> Self {
        Self(seed)
    }

    /// The next number.
    pub const fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut mixed = self.0;
        mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        mixed ^ (mixed >> 31)
    }

    /// A number below `end`; 0 when `end` is 0.
    pub fn below(&mut self, end: usize) -> usize {
        let end = end.max(1) as u64;
        // `end` came from a `usize`, so the rest of a division by it fits.
        usize::try_from(self.next() % end).unwrap_or(0)
    }

    /// One of `choices`, which are not empty.
    fn pick<'a, T>(&mut self, choices: &'a [T]) -> &'a T {
        &choices[self.below(choices.len())]
    }

    /// A length that is usually short.
    fn short(&mut self, most: usize) -> usize {
        let most = match self.below(8) {
            0..=4 => most.min(8),
            5..=6 => most.min(64),
            _ => most,
        };
        1 + self.below(most)
    }
}

/// Numbers at the edges of what fields hold.
const EDGES: [u64; 22] = [
    0,
    1,
    2,
    63,
    64,
    127,
    128,
    255,
    256,
    1000,
    1001,
    4096,
    16_383,
    16_384,
    65_535,
    65_536,
    0x3FFF_FFFF,
    0x7FFF_FFFF,
    0xFFFF_FFFF,
    0x3FFF_FFFF_FFFF_FFFF,
    0x7FFF_FFFF_FFFF_FFFF,
    u64::MAX,
];

/// Characters text rules stumble over: invisible, combining, composed by
/// normalization, wide, right to left, path separators, white space of
/// several kinds.
const CHARACTERS: [char; 48] = [
    '\0',
    '\t',
    '\n',
    '\r',
    '\u{1b}',
    ' ',
    '"',
    '#',
    '%',
    '&',
    '\'',
    '-',
    '.',
    '/',
    '0',
    ':',
    '=',
    '?',
    '@',
    'A',
    '[',
    '\\',
    ']',
    '\u{7f}',
    '\u{85}',
    '\u{a0}',
    '\u{ad}',
    '\u{df}',
    '\u{130}',
    '\u{301}',
    '\u{34f}',
    '\u{387}',
    '\u{61c}',
    '\u{fb1d}',
    '\u{1100}',
    '\u{1161}',
    '\u{1fef}',
    '\u{2000}',
    '\u{200b}',
    '\u{200d}',
    '\u{202e}',
    '\u{2126}',
    '\u{2329}',
    '\u{3000}',
    '\u{fe0f}',
    '\u{feff}',
    '\u{1f600}',
    '\u{e0061}',
];

/// Makes a new input out of `base`, of at most `most` bytes. `other` is a
/// second input to take pieces from; `words` are pieces the format knows.
#[must_use]
pub fn mutate(
    random: &mut Random,
    shape: Shape,
    base: &[u8],
    other: &[u8],
    words: &[&[u8]],
    most: usize,
) -> Vec<u8> {
    let mut input = base.to_vec();
    // Usually one or two changes, so that what follows a changed field
    // still means something; sometimes many.
    let changes = match random.below(10) {
        0..=5 => 1,
        6..=8 => 2 + random.below(3),
        _ => 5 + random.below(12),
    };
    for _ in 0..changes {
        match shape {
            Shape::Text if random.below(4) != 0 => change_text(random, &mut input, words),
            Shape::Protobuf if random.below(3) != 0 => change_fields(random, &mut input, other, 0),
            _ => change_bytes(random, &mut input, other, words),
        }
    }
    input.truncate(most);
    input
}

fn change_bytes(random: &mut Random, input: &mut Vec<u8>, other: &[u8], words: &[&[u8]]) {
    let at = random.below(input.len() + 1);
    match random.below(12) {
        0 => {
            if let Some(byte) = input.get_mut(at) {
                *byte ^= 1 << random.below(8);
            }
        }
        1 => {
            if let Some(byte) = input.get_mut(at) {
                *byte = random.next() as u8;
            }
        }
        2 => {
            let step = 1 + random.below(16) as u8;
            let up = random.below(2) == 0;
            if let Some(byte) = input.get_mut(at) {
                *byte = if up {
                    byte.wrapping_add(step)
                } else {
                    byte.wrapping_sub(step)
                };
            }
        }
        // A number at the edge of a field, in either byte order.
        3 | 4 => {
            let edge = *random.pick(&EDGES);
            let width = *random.pick(&[1_usize, 2, 4, 8]);
            let bytes = if random.below(2) == 0 {
                edge.to_be_bytes()[8 - width..].to_vec()
            } else {
                edge.to_le_bytes()[..width].to_vec()
            };
            let end = (at + width).min(input.len());
            let replaced = if random.below(4) == 0 {
                at..at
            } else {
                at..end
            };
            input.splice(replaced, bytes);
        }
        5 => {
            let length = random.short(4096);
            let end = (at + length).min(input.len());
            input.drain(at..end);
        }
        6 => {
            let length = random.short(256);
            let fill = random.next() as u8;
            let random_bytes = random.below(2) == 0;
            let bytes: Vec<u8> = (0..length)
                .map(|_| {
                    if random_bytes {
                        random.next() as u8
                    } else {
                        fill
                    }
                })
                .collect();
            input.splice(at..at, bytes);
        }
        // A piece of the input again, somewhere else.
        7 => {
            let length = random.short(1024).min(input.len() - at);
            let piece = input[at..at + length].to_vec();
            let to = random.below(input.len() + 1);
            input.splice(to..to, piece);
        }
        8 => input.truncate(at),
        // The start of this input and the end of another.
        9 => {
            input.truncate(at);
            input.extend_from_slice(&other[random.below(other.len() + 1)..]);
        }
        10 => {
            let from = random.below(other.len() + 1);
            let length = random.short(512).min(other.len() - from);
            input.splice(at..at, other[from..from + length].iter().copied());
        }
        _ => {
            if let Some(word) = (!words.is_empty()).then(|| *random.pick(words)) {
                let end = if random.below(2) == 0 {
                    at
                } else {
                    (at + word.len()).min(input.len())
                };
                input.splice(at..end, word.iter().copied());
            }
        }
    }
}

/// Changes text by characters, so that it stays text.
fn change_text(random: &mut Random, input: &mut Vec<u8>, words: &[&[u8]]) {
    let mut text: Vec<char> = String::from_utf8_lossy(input).chars().collect();
    let at = random.below(text.len() + 1);
    match random.below(8) {
        0 | 1 => text.insert(at, *random.pick(&CHARACTERS)),
        2 => {
            if let Some(character) = text.get_mut(at) {
                *character = *random.pick(&CHARACTERS);
            }
        }
        3 => {
            let end = (at + random.short(64)).min(text.len());
            text.drain(at..end);
        }
        4 => {
            let end = (at + random.short(64)).min(text.len());
            let piece = text[at..end].to_vec();
            text.splice(at..at, piece);
        }
        5 => {
            let count = random.short(300);
            let character = *random.pick(&CHARACTERS);
            text.splice(at..at, core::iter::repeat_n(character, count));
        }
        6 => {
            if let Some(character) = text.get_mut(at) {
                *character = if character.is_lowercase() {
                    character.to_ascii_uppercase()
                } else {
                    character.to_ascii_lowercase()
                };
            }
        }
        _ => {
            if let Some(word) = (!words.is_empty()).then(|| *random.pick(words)) {
                text.splice(at..at, String::from_utf8_lossy(word).chars());
            }
        }
    }
    *input = text.into_iter().collect::<String>().into_bytes();
}

/// One field of a protobuf message: where it is, and where the content of
/// a length-delimited one is.
struct Field {
    start: usize,
    content: Option<usize>,
    end: usize,
}

fn varint(input: &[u8], at: &mut usize) -> Option<u64> {
    let mut value = 0_u64;
    for shift in (0..64).step_by(7) {
        let byte = *input.get(*at)?;
        *at += 1;
        value |= u64::from(byte & 0x7F) << shift;
        if byte & 0x80 == 0 {
            return Some(value);
        }
    }
    None
}

fn put_varint(output: &mut Vec<u8>, mut value: u64) {
    while value >= 0x80 {
        output.push(value as u8 | 0x80);
        value >>= 7;
    }
    output.push(value as u8);
}

/// The fields of a message; `None` when `input` is none.
fn fields(input: &[u8]) -> Option<Vec<Field>> {
    let mut found = Vec::new();
    let mut at = 0;
    while at < input.len() {
        let start = at;
        let key = varint(input, &mut at)?;
        let content = match key & 7 {
            0 => {
                varint(input, &mut at)?;
                None
            }
            1 => {
                at += 8;
                None
            }
            2 => {
                let length = usize::try_from(varint(input, &mut at)?).ok()?;
                let content = at;
                at = at.checked_add(length)?;
                Some(content)
            }
            5 => {
                at += 4;
                None
            }
            _ => return None,
        };
        if key >> 3 == 0 || at > input.len() {
            return None;
        }
        found.push(Field {
            start,
            content,
            end: at,
        });
    }
    Some(found)
}

/// Changes a protobuf message by its fields and keeps every length right:
/// plain changes of bytes break a length almost every time.
fn change_fields(random: &mut Random, input: &mut Vec<u8>, other: &[u8], depth: usize) {
    let Some(found) = fields(input).filter(|found| !found.is_empty()) else {
        change_bytes(random, input, other, &[]);
        return;
    };
    let field = random.pick(&found);
    let whole = input[field.start..field.end].to_vec();
    // Into the content of a field, whose length is written again.
    if let Some(content) = field.content
        && depth < 8
        && random.below(3) != 0
    {
        let mut inner = input[content..field.end].to_vec();
        change_fields(random, &mut inner, other, depth + 1);
        let mut key_end = field.start;
        let Some(key) = varint(input, &mut key_end) else {
            return;
        };
        let mut again = Vec::with_capacity(inner.len() + 12);
        put_varint(&mut again, key);
        put_varint(&mut again, inner.len() as u64);
        again.extend_from_slice(&inner);
        input.splice(field.start..field.end, again);
        return;
    }
    match random.below(6) {
        0 => {
            input.drain(field.start..field.end);
        }
        // Twice, or very often: a repeated field, or one that is not.
        1 => {
            let times = if random.below(8) == 0 {
                random.short(4096)
            } else {
                1
            };
            // Never more than a frame holds.
            let times = times.min(1 + 70_000 / whole.len().max(1));
            input.splice(field.end..field.end, whole.repeat(times));
        }
        2 => {
            // Another number: the field of another meaning.
            let mut after = field.start;
            if let Some(key) = varint(input, &mut after) {
                let mut again = Vec::new();
                let numbers = *random.pick(&[8, 40, 300]);
                put_varint(
                    &mut again,
                    (key & 7) | ((1 + random.below(numbers) as u64) << 3),
                );
                input.splice(field.start..after, again);
            }
        }
        3 => {
            // Another number as the value, or an empty content.
            let mut after = field.start;
            if let Some(key) = varint(input, &mut after) {
                let mut again = Vec::new();
                if key & 7 == 0 {
                    put_varint(&mut again, *random.pick(&EDGES));
                    input.splice(after..field.end, again);
                } else if key & 7 == 2 {
                    input.splice(after..field.end, [0]);
                }
            }
        }
        // A field of the other input, whole.
        4 => {
            if let Some(theirs) = fields(other).filter(|theirs| !theirs.is_empty()) {
                let field_of_other = random.pick(&theirs);
                let piece = other[field_of_other.start..field_of_other.end].to_vec();
                input.splice(field.end..field.end, piece);
            }
        }
        // The fields in another order.
        _ => {
            input.drain(field.start..field.end);
            input.extend_from_slice(&whole);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_same_seed_makes_the_same_inputs() {
        for shape in [Shape::Bytes, Shape::Text, Shape::Protobuf] {
            let run = |seed| {
                let mut random = Random::new(seed);
                (0..200)
                    .map(|_| {
                        mutate(
                            &mut random,
                            shape,
                            b"\x0a\x03abc\x10\x05",
                            b"\x12\x01z",
                            &[b"word"],
                            4096,
                        )
                    })
                    .collect::<Vec<_>>()
            };
            assert_eq!(run(1), run(1), "{shape:?}");
            assert_ne!(run(1), run(2), "{shape:?}");
        }
    }

    #[test]
    fn a_change_by_fields_keeps_a_message_a_message() {
        // Field 1 holds a message whose field 2 holds bytes.
        let base = b"\x0a\x05\x12\x03abc\x10\x05";
        let mut random = Random::new(7);
        let mut kept = 0;
        for _ in 0..2000 {
            let mut input = base.to_vec();
            change_fields(&mut random, &mut input, base, 0);
            kept += usize::from(fields(&input).is_some());
        }
        assert!(kept > 1500, "{kept} of 2000 changed inputs are messages");
    }
}
