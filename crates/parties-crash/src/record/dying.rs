//! The part of a record a dying program writes: without memory from the heap,
//! and without a word about what fails, for there is nobody to hear it.

use std::io::Write;

use super::{CRASH, FRAME, IMAGE, NOTHING, OWNERS};
use crate::cause::Cause;
use crate::trace::Trace;

/// The longest line written.
const MAX_LINE_LEN: usize = 256;

/// Writes that the program dies, before anything is tried that could fail.
pub(crate) fn write_cause(to: impl Write, cause: Cause) {
    let mut line = Line::default();
    line.word(CRASH);
    line.number(cause.code.into());
    line.number(cause.detail.into());
    line.end(to);
}

/// Writes the calls.
pub(crate) fn write_frames(mut to: impl Write, trace: &Trace) {
    for frame in trace.frames() {
        let mut line = Line::default();
        line.word(FRAME);
        line.number(*frame);
        line.end(&mut to);
    }
}

/// Writes the modules.
pub(crate) fn write_images(mut to: impl Write, trace: &Trace) {
    for image in trace.images() {
        let mut line = Line::default();
        line.word(IMAGE);
        line.number(image.base);
        line.number(image.size);
        let owner = OWNERS.iter().find(|(owner, _)| *owner == image.owner);
        line.word(owner.map_or(NOTHING, |(_, word)| word));
        line.bytes(image.id.as_slice());
        line.number(image.age.into());
        line.number(image.stamp.into());
        line.text(image.name.as_slice());
        line.end(&mut to);
    }
}

/// A line that is put together in place.
struct Line {
    bytes: [u8; MAX_LINE_LEN],
    len: usize,
}

impl Default for Line {
    fn default() -> Self {
        Self {
            bytes: [0; MAX_LINE_LEN],
            len: 0,
        }
    }
}

impl Line {
    /// What does not fit is left out; the reader takes such a line for none.
    fn push(&mut self, byte: u8) {
        if let Some(slot) = self.bytes.get_mut(self.len) {
            *slot = byte;
            self.len += 1;
        }
    }

    fn text(&mut self, text: &[u8]) {
        if self.len > 0 {
            self.push(b' ');
        }
        let text = if text.is_empty() {
            NOTHING.as_bytes()
        } else {
            text
        };
        text.iter().for_each(|byte| self.push(*byte));
    }

    fn word(&mut self, word: &str) {
        self.text(word.as_bytes());
    }

    fn number(&mut self, number: u64) {
        self.bytes(&number.to_be_bytes());
    }

    fn bytes(&mut self, bytes: &[u8]) {
        if bytes.is_empty() {
            return self.word(NOTHING);
        }
        self.push(b' ');
        for byte in bytes {
            for digit in [byte >> 4, byte & 0xf] {
                self.push(
                    b"0123456789abcdef"
                        .get(usize::from(digit))
                        .copied()
                        .unwrap_or(b'0'),
                );
            }
        }
    }

    fn end(mut self, mut to: impl Write) {
        self.push(b'\n');
        // A crash has nobody to tell that the disk is full.
        let _ = to.write_all(self.bytes.get(..self.len).unwrap_or_default());
    }
}
