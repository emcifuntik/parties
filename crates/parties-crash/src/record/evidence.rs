//! The line of a record that says what went wrong.

use serde_json::{Value, json};

use super::{GIVEN_UP, PANIC, dying};
use crate::allowed::{self, PanicText};
use crate::report::{Evidence, Part, Place};

/// Writes the line. Of the text of a panic it has what may be sent and no
/// more: the rest does not get onto the disk.
pub(super) fn write(to: &mut Vec<u8>, evidence: &Evidence) {
    let line = match evidence {
        Evidence::Panic {
            text,
            place,
            caught_by,
        } => {
            let panic = json!({
                "text": allowed::panic_text(text),
                "file": place.as_ref().map(|place| &place.file),
                "line": place.as_ref().map(|place| place.line),
                "caught_by": caught_by.map(Part::name),
            });
            format!("{PANIC} {panic}\n")
        }
        Evidence::GivenUp { part, names } => {
            let given_up = json!({ "part": part.name(), "names": names });
            format!("{GIVEN_UP} {given_up}\n")
        }
        Evidence::Crash(cause) => return dying::write_cause(to, *cause),
    };
    to.extend(line.into_bytes());
}

/// Reads the line of a panic. `None` if anything in it is not what
/// [`write`] writes.
pub(super) fn panic_of(line: &str) -> Option<Evidence> {
    let read: Value = serde_json::from_str(line).ok()?;
    let text = read.get("text")?.as_str()?.to_owned();
    let place = match (read.get("file")?, read.get("line")?) {
        (Value::Null, Value::Null) => None,
        (file, line) => Some(Place {
            file: file.as_str()?.to_owned(),
            line: line.as_u64()?.try_into().ok()?,
        }),
    };
    let caught_by = match read.get("caught_by")? {
        Value::Null => None,
        name => Some(Part::of_name(name.as_str()?)?),
    };
    let text = PanicText::Literal(text.into());
    Some(Evidence::Panic {
        text,
        place,
        caught_by,
    })
}

/// The same for a part that gave up.
pub(super) fn given_up_of(line: &str) -> Option<Evidence> {
    let read: Value = serde_json::from_str(line).ok()?;
    let name = |index: usize| {
        let name = read.get("names")?.get(index)?.as_str()?;
        (allowed::word(name) == name).then(|| name.to_owned().into())
    };
    Some(Evidence::GivenUp {
        part: Part::of_name(read.get("part")?.as_str()?)?,
        names: [name(0)?, name(1)?],
    })
}
