//! Fuzzing harnesses for everything in Parties that parses input of a
//! peer, a file or a link (docs/architecture/11-quality-and-release.md
//! section 2.1 has the list of parsers and what covers each).
//!
//! A harness is a function over bytes that panics when a property does not
//! hold. The same function runs in two places:
//!
//! - in `tests/seeded.rs`, on stable Rust, over a small corpus that is
//!   committed and inputs the [`runner`] makes out of it with a fixed seed;
//! - in the crate `fuzz/` at the root of the repository, under libFuzzer
//!   with coverage feedback, for `cargo fuzz` and a nightly toolchain.
//!
//! # The properties
//!
//! Every harness checks that nothing panics, and where they apply:
//!
//! - what a parser accepted, encoded and parsed again, is the same value;
//! - where a format has one encoding only, the encoding is the input;
//! - a parser holds memory in proportion to its input ([`alloc::bounded`]);
//! - it never reports more consumed bytes than it was given;
//! - two parsers of one format, on the two sides of the wire, agree.
//!
//! # Running
//!
//! ```text
//! cargo test -p parties-fuzz                       # seconds
//! PARTIES_FUZZ_SECONDS=60 cargo test -p parties-fuzz --release -- --nocapture
//! PARTIES_FUZZ_TARGET=join_link PARTIES_FUZZ_SEED=7 PARTIES_FUZZ_SECONDS=600 ...
//! PARTIES_FUZZ_WRITE_CORPUS=1 cargo test -p parties-fuzz --test corpus
//! ```
//!
//! An input that breaks a harness goes into `corpus/<target>/` with the
//! fix, under a name that says what it broke.

use core::hash::{Hash, Hasher};
use std::hash::DefaultHasher;

pub mod alloc;
pub mod mutate;
pub mod runner;
pub mod targets;

/// Where an input got in a harness: a number that differs when the harness
/// went another way. The runner keeps inputs that reached a new place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reached(pub u64);

impl Reached {
    /// The place named by `what`: results with their payloads left out.
    #[must_use]
    pub fn at(what: impl Hash) -> Self {
        // `DefaultHasher::new` has fixed keys: the same number every time.
        let mut hasher = DefaultHasher::new();
        what.hash(&mut hasher);
        Self(hasher.finish())
    }
}

/// How the runner changes inputs of a target.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    /// Byte by byte.
    Bytes,
    /// Mostly by characters.
    Text,
    /// Mostly by the fields of a protobuf message, with their lengths kept
    /// right.
    Protobuf,
}

/// One harness.
#[derive(Clone, Copy, Debug)]
pub struct Target {
    /// Its name: of the corpus directory, and of the binary in `fuzz/`.
    pub name: &'static str,
    /// The harness.
    pub run: fn(&[u8]) -> Reached,
    /// How its inputs are changed.
    pub shape: Shape,
    /// The longest input the runner makes: a little more than the format
    /// allows.
    pub max_len: usize,
    /// Inputs of an ordinary test run: as many as take about a second in a
    /// debug build.
    pub inputs: u64,
    /// Pieces of the format that random changes would hardly find.
    pub words: &'static [&'static [u8]],
}

/// The harness named `name`.
#[must_use]
pub fn target(name: &str) -> Option<&'static Target> {
    targets::ALL
        .iter()
        .copied()
        .flatten()
        .find(|target| target.name == name)
}
