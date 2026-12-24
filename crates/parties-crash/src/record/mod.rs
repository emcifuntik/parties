//! The records in the folder: what a dying program writes down for its next
//! start, and the reports that wait. Lines of plain words. That of a crash is
//! written without taking memory, into a file that was opened while all was
//! well.
//!
//! ```text
//! report <number> <seconds>
//! facts {"program":"parties-client", ..}
//! crash <code> <detail>
//! panic {"text":"..", ..}
//! given-up {"part":"video decoder", ..}
//! image <base> <size> <own|system|other> <identity> <age> <stamp> <name>
//! frame <address>
//! end
//! ```
//!
//! Numbers are hexadecimal; `-` stands for what is empty. One of `crash`,
//! `panic` and `given-up` says what went wrong. A record without any is that
//! of a program that ended as it should, or in a way nobody could see. A
//! report begins with `report` and ends with `end`; the record of a crash
//! may stop anywhere.
//!
//! **What waits is not what is sent.** [`crate::report::build`] makes the
//! report when it is sent, out of what is read here. So a file of somebody
//! else, or a damaged one, has no way out: a line that is not of this form
//! makes the whole file none of ours.

mod dying;
mod evidence;

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
pub(crate) use dying::{write_cause, write_frames, write_images};

use std::io::Write;
use std::str::SplitWhitespace;

use crate::allowed;
use crate::cause::Cause;
use crate::facts::Facts;
use crate::report::{Evidence, Stamp};
use crate::trace::{Image, Owner, Short, Trace};

/// The longest record read. The longest one written is a quarter of it.
pub(crate) const MAX_LEN: u64 = 64 * 1024;

const REPORT: &str = "report";
const FACTS: &str = "facts";
const CRASH: &str = "crash";
const PANIC: &str = "panic";
const GIVEN_UP: &str = "given-up";
const FRAME: &str = "frame";
const IMAGE: &str = "image";
const END: &str = "end";
const NOTHING: &str = "-";

/// The owners by the words of a record.
const OWNERS: [(Owner, &str); 3] = [
    (Owner::Own, "own"),
    (Owner::System, "system"),
    (Owner::Other, "other"),
];

/// Writes the first line: what runs. Again when it changes, the last one
/// counts.
pub(crate) fn write_facts(mut to: impl Write, facts: &Facts) -> std::io::Result<()> {
    to.write_all(format!("{FACTS} {}\n", facts.to_line()).as_bytes())
}

/// What a record says about something that went wrong.
#[derive(Debug)]
pub(crate) struct Problem {
    pub(crate) facts: Facts,
    pub(crate) evidence: Evidence,
    pub(crate) trace: Trace,
}

/// A report that waits, for the disk.
pub(crate) fn report(stamp: Stamp, facts: &Facts, evidence: &Evidence, trace: &Trace) -> Vec<u8> {
    let number = u128::from_be_bytes(stamp.id);
    let mut lines = format!("{REPORT} {number:032x} {:x}\n", stamp.seconds).into_bytes();
    // A vector takes whatever is written to it.
    let _ = write_facts(&mut lines, facts);
    evidence::write(&mut lines, evidence);
    dying::write_images(&mut lines, trace);
    dying::write_frames(&mut lines, trace);
    lines.extend_from_slice(END.as_bytes());
    lines.push(b'\n');
    lines
}

/// Reads a report that waits. `None` for a file that is not one, whole and
/// as [`report`] writes it.
pub(crate) fn read_report(bytes: &[u8]) -> Option<(Stamp, Problem)> {
    let text = std::str::from_utf8(bytes).ok()?;
    let (head, rest) = text.split_once('\n')?;
    let mut words = words_of(head, REPORT)?;
    let stamp = Stamp {
        id: u128::from_str_radix(words.next()?, 16).ok()?.to_be_bytes(),
        seconds: number(&mut words)?,
    };
    nothing_after(&mut words)?;
    let lines = rest.strip_suffix('\n')?.strip_suffix(END)?;
    let lines = lines.strip_suffix('\n')?;
    Some((stamp, problem_of(lines)?))
}

/// Reads the record of a run. `None` for one that tells of no crash. The
/// program may have died at any moment: a last line that is not whole does
/// not count.
pub(crate) fn read_crash(bytes: &[u8]) -> Option<Problem> {
    let end = bytes.iter().rposition(|byte| *byte == b'\n')?;
    let problem = problem_of(std::str::from_utf8(bytes.get(..end)?).ok()?)?;
    matches!(problem.evidence, Evidence::Crash(_)).then_some(problem)
}

fn problem_of(lines: &str) -> Option<Problem> {
    let (mut facts, mut evidence) = (None, None);
    let mut trace = Trace::default();
    for line in lines.lines() {
        let (kind, rest) = line.split_once(' ')?;
        let mut words = rest.split_whitespace();
        let found = match kind {
            FACTS => {
                facts = Some(Facts::from_line(rest)?);
                continue;
            }
            IMAGE => {
                trace.push_image(image_of(&mut words)?).then_some(())?;
                nothing_after(&mut words)?;
                continue;
            }
            FRAME => {
                trace.push_frame(number(&mut words)?).then_some(())?;
                nothing_after(&mut words)?;
                continue;
            }
            CRASH => {
                let cause = cause_of(&mut words)?;
                nothing_after(&mut words)?;
                Evidence::Crash(cause)
            }
            PANIC => evidence::panic_of(rest)?,
            GIVEN_UP => evidence::given_up_of(rest)?,
            _ => return None,
        };
        // One thing went wrong, and not two.
        if evidence.replace(found).is_some() {
            return None;
        }
    }
    Some(Problem {
        facts: facts?,
        evidence: evidence?,
        trace,
    })
}

fn words_of<'a>(line: &'a str, kind: &str) -> Option<SplitWhitespace<'a>> {
    let mut words = line.split_whitespace();
    (words.next()? == kind).then_some(words)
}

fn nothing_after(words: &mut SplitWhitespace<'_>) -> Option<()> {
    words.next().is_none().then_some(())
}

fn number(words: &mut SplitWhitespace<'_>) -> Option<u64> {
    u64::from_str_radix(words.next()?, 16).ok()
}

fn short_number(words: &mut SplitWhitespace<'_>) -> Option<u32> {
    number(words)?.try_into().ok()
}

fn cause_of(words: &mut SplitWhitespace<'_>) -> Option<Cause> {
    Some(Cause {
        code: short_number(words)?,
        detail: short_number(words)?,
    })
}

fn image_of(words: &mut SplitWhitespace<'_>) -> Option<Image> {
    let (base, size) = (number(words)?, number(words)?);
    let word = words.next()?;
    let (owner, _) = OWNERS.iter().find(|(_, known)| *known == word)?;
    let id = match words.next()? {
        NOTHING => Short::default(),
        digits => {
            let pairs = digits.as_bytes().chunks(2);
            let byte = |pair| u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok();
            Short::of(pairs.map(byte).collect::<Option<Vec<u8>>>()?)
        }
    };
    let (age, stamp) = (short_number(words)?, short_number(words)?);
    let name = match words.next()? {
        NOTHING => "",
        name => (allowed::module(name.as_bytes()) == name).then_some(name)?,
    };
    if *owner == Owner::Other {
        return Some(Image::of_others(base, size));
    }
    Some(Image {
        base,
        size,
        owner: *owner,
        id,
        age,
        stamp,
        name: Short::of(name.bytes()),
    })
}

#[cfg(test)]
mod tests;
