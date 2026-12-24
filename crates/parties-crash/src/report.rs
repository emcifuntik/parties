//! The one place that decides what leaves the machine: [`build`]. Whatever
//! was found out about a crash goes through it, and the bytes it returns are
//! the bytes that are sent.
//!
//! The form is an event of Sentry in an envelope:
//! <https://develop.sentry.dev/sdk/data-model/envelopes/>.

use std::borrow::Cow;
use std::fmt::Write as _;
use std::hash::{DefaultHasher, Hash, Hasher};

use serde_json::{Value, json};

use crate::allowed::{self, PanicText};
use crate::cause::Cause;
use crate::facts::Facts;
use crate::os;
use crate::trace::{Image, Owner, Trace};

/// The name and the version this crate signs its reports with.
pub(crate) const SENDER: &str = concat!("parties-crash/", env!("CARGO_PKG_VERSION"));

/// A part of the program that can fail while the program goes on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    /// What draws the window.
    Renderer,
    /// What decodes the video of others.
    VideoDecoder,
    /// What encodes the user's own video.
    VideoEncoder,
}

impl Part {
    pub(crate) fn of_name(name: &str) -> Option<Self> {
        [Self::Renderer, Self::VideoDecoder, Self::VideoEncoder]
            .into_iter()
            .find(|part| part.name() == name)
    }

    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::Renderer => "renderer",
            Self::VideoDecoder => "video decoder",
            Self::VideoEncoder => "video encoder",
        }
    }
}

/// Where in the source a panic was.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Place {
    pub(crate) file: String,
    pub(crate) line: u32,
}

/// What was found out about something that went wrong. It may hold anything.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Evidence {
    /// A panic of Rust.
    Panic {
        text: PanicText,
        place: Option<Place>,
        /// The part that catches the panic and goes on.
        caught_by: Option<Part>,
    },
    /// A crash outside Rust.
    Crash(Cause),
    /// A part gave up, and the program goes on with another or without.
    /// The words are names that stand in the source.
    GivenUp {
        part: Part,
        names: [Cow<'static, str>; 2],
    },
}

/// The number and the time of a report.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Stamp {
    /// Random: it says nothing about the machine.
    pub(crate) id: [u8; 16],
    /// Seconds since 1970.
    pub(crate) seconds: u64,
}

/// The heading of a report: what the owner sees in the list of problems.
struct Heading {
    kind: String,
    text: String,
    /// The words that tell this problem from others, if the calls do not.
    same: Option<[String; 2]>,
}

fn heading(evidence: &Evidence) -> Heading {
    match evidence {
        Evidence::Panic { text, place, .. } => {
            let place = place.as_ref().map_or_else(String::new, |place| {
                format!("{}:{}", allowed::source_file(&place.file), place.line)
            });
            Heading {
                kind: "panic".to_owned(),
                text: format!("{} at {place}", allowed::panic_text(text)),
                same: Some(["panic".to_owned(), place]),
            }
        }
        Evidence::Crash(cause) => Heading {
            kind: cause.name(),
            text: cause.numbers(),
            same: None,
        },
        Evidence::GivenUp { part, names } => {
            let names: Vec<String> = names.iter().map(|name| allowed::word(name)).collect();
            let names = names.join(" ");
            Heading {
                kind: format!("{} given up", part.name()),
                text: names.clone(),
                same: Some([part.name().to_owned(), names]),
            }
        }
    }
}

/// The same number for the same problem, in this build.
pub(crate) fn problem_of(evidence: &Evidence, trace: &Trace) -> u64 {
    let heading = heading(evidence);
    let mut hasher = DefaultHasher::new();
    heading.kind.hash(&mut hasher);
    match heading.same {
        Some(same) => same.hash(&mut hasher),
        None => trace.innermost().hash(&mut hasher),
    }
    hasher.finish()
}

/// Builds the report that is sent, at the moment it is sent. **Nothing else in
/// the program decides what a report holds**: a field that is not written here
/// is in no report.
///
/// In it: a random number, the time, the program with its version and
/// channel, the system with its version, the kind of processor, the graphics
/// card with the version of its driver, what happened in the words of
/// [`allowed`], and the calls as addresses with the identity of the modules
/// they lie in: ours and those of the system. An address in none of them is
/// no call but a piece of memory, and is not told.
///
/// Not in it, because nobody asks for them or because [`allowed`] leaves them
/// out: names of people, parties, rooms, files and windows, messages,
/// addresses, keys, the name of the machine and of its user, folders, lines
/// of the log, and any memory, which could hold a key.
pub(crate) fn build(evidence: &Evidence, trace: &Trace, facts: &Facts, stamp: Stamp) -> Vec<u8> {
    let heading = heading(evidence);
    let handled = match evidence {
        Evidence::Panic { caught_by, .. } => caught_by.is_some(),
        Evidence::Crash(_) => false,
        Evidence::GivenUp { .. } => true,
    };
    let program = facts.program;
    // The outermost call first.
    let frames: Vec<Value> = trace
        .frames()
        .iter()
        .rev()
        .map(|address| call(*address, trace))
        .collect();
    let images: Vec<Value> = trace
        .images()
        .iter()
        .filter_map(|image| module(image, program.name()))
        .collect();
    let id = hexadecimal(&stamp.id);
    let mut event = json!({
        "event_id": id,
        "timestamp": stamp.seconds,
        "platform": "native",
        "level": if matches!(evidence, Evidence::Crash(_)) { "fatal" } else { "error" },
        "release": format!("{}@{}", program.name(), allowed::word(&facts.version)),
        "environment": allowed::word(&facts.channel),
        // Asks the receiver not to keep the address the report came from.
        "sdk": { "name": SENDER, "settings": { "infer_ip": "never" } },
        "contexts": {
            "os": { "name": os::SYSTEM, "version": allowed::numbers(&facts.system) },
            "device": { "arch": std::env::consts::ARCH },
        },
        "exception": { "values": [{
            "type": heading.kind,
            "value": heading.text,
            "mechanism": { "type": "parties", "handled": handled },
            "stacktrace": { "frames": frames },
        }] },
        "debug_meta": { "images": images },
    });
    if let Some(gpu) = &facts.gpu {
        event["contexts"]["gpu"] = json!({
            "name": allowed::card(&gpu.name),
            "driver_version": allowed::driver(&gpu.driver),
        });
    }
    if let Evidence::Panic {
        caught_by: Some(part),
        ..
    } = evidence
    {
        event["tags"] = json!({ "caught_by": part.name() });
    }
    if let Some(same) = heading.same {
        event["fingerprint"] = json!(same);
    }
    let event = event.to_string();
    let head = json!({ "event_id": id });
    let item = json!({ "type": "event", "length": event.len() });
    format!("{head}\n{item}\n{event}\n").into_bytes()
}

/// A call. Its address is told only if it lies in a module that is told.
fn call(address: u64, trace: &Trace) -> Value {
    match trace.module_of(address).map(|image| image.owner) {
        Some(Owner::Own | Owner::System) => json!({ "instruction_addr": address_text(address) }),
        Some(Owner::Other) => json!({ "function": "other" }),
        None => json!({ "function": "outside every module" }),
    }
}

/// A module, as far as it finds the debug information. `None` for one of
/// somebody else: its identity says what else is installed on the machine.
fn module(image: &Image, program: &'static str) -> Option<Value> {
    let name = match image.owner {
        Owner::Own => program.to_owned(),
        Owner::System => allowed::module(image.name.as_slice()),
        Owner::Other => return None,
    };
    let id = image.id.as_slice();
    let mut module = json!({
        "code_file": name,
        "image_addr": address_text(image.base),
        "image_size": image.size,
    });
    if cfg!(windows) {
        module["type"] = "pe".into();
        module["code_id"] = format!("{:08X}{:x}", image.stamp, image.size).into();
        module["debug_id"] = format!("{}-{:x}", guid(id), image.age).into();
        // The server with the debug information of Windows asks for this
        // name: that of the module with another ending.
        let stem = name.rsplit_once('.').map_or(&*name, |(stem, _)| stem);
        module["debug_file"] = if stem.is_empty() {
            String::new()
        } else {
            format!("{stem}.pdb")
        }
        .into();
    } else if cfg!(target_vendor = "apple") {
        module["type"] = "macho".into();
        module["code_id"] = hexadecimal(id).into();
        module["debug_id"] = guid(id).into();
    } else {
        module["type"] = "elf".into();
        module["code_id"] = hexadecimal(id).into();
        // The first sixteen bytes, read as a GUID with numbers in the order
        // of the processor.
        let order = [3, 2, 1, 0, 5, 4, 7, 6, 8, 9, 10, 11, 12, 13, 14, 15];
        let bytes = order.map(|index: usize| id.get(index).copied().unwrap_or_default());
        module["debug_id"] = guid(&bytes).into();
    }
    Some(module)
}

fn address_text(address: u64) -> String {
    format!("{address:#x}")
}

fn hexadecimal(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut text, byte| {
        // A string takes whatever is written to it.
        let _ = write!(text, "{byte:02x}");
        text
    })
}

/// The first sixteen bytes in the groups of a GUID.
fn guid(bytes: &[u8]) -> String {
    let mut text = String::new();
    for index in 0..16 {
        if matches!(index, 4 | 6 | 8 | 10) {
            text.push('-');
        }
        let _ = write!(
            text,
            "{:02x}",
            bytes.get(index).copied().unwrap_or_default()
        );
    }
    text
}

#[cfg(test)]
mod tests;
