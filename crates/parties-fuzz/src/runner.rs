//! The seeded runner: feeds a harness changed inputs on stable Rust.
//!
//! It has no coverage counters. What it has instead is the [`Reached`] a
//! harness returns: an input that got somewhere new joins the inputs that
//! are changed further. A run of a given number of inputs is the same
//! every time for the same seed and corpus.

use std::collections::HashSet;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use crate::Target;
use crate::mutate::{Random, mutate};

/// Inputs that joined during a run, at most.
const MAX_JOINED: usize = 2048;

/// How long a run goes on.
#[derive(Clone, Copy, Debug)]
pub enum Budget {
    /// This many changed inputs: the same run every time.
    Inputs(u64),
    /// This much time.
    Time(Duration),
}

/// What a run did.
#[derive(Clone, Copy, Debug)]
pub struct Report {
    /// Inputs that ran, those of the corpus included.
    pub inputs: u64,
    /// Different [`Reached`](crate::Reached) values seen.
    pub places: usize,
    /// How long it took.
    pub took: Duration,
}

/// An input that broke a harness.
#[derive(Debug)]
pub struct Failure {
    /// The input, made shorter where it still fails.
    pub input: Vec<u8>,
    /// Which input of the run it was.
    pub index: u64,
    /// What the harness said.
    pub message: String,
}

/// Set to a directory, every input is written there before it runs: the way
/// to the input when a parser ends the whole program, as C does.
pub const KEEP_VARIABLE: &str = "PARTIES_FUZZ_KEEP";

fn attempt(target: &Target, input: &[u8]) -> Result<u64, String> {
    static KEEP: LazyLock<Option<PathBuf>> =
        LazyLock::new(|| std::env::var_os(KEEP_VARIABLE).map(PathBuf::from));
    if let Some(directory) = KEEP.as_ref() {
        std::fs::write(directory.join(target.name), input).expect("the input is kept");
    }
    catch_unwind(AssertUnwindSafe(|| (target.run)(input).0)).map_err(|panic| {
        panic
            .downcast_ref::<String>()
            .cloned()
            .or_else(|| panic.downcast_ref::<&str>().map(|text| (*text).to_owned()))
            .unwrap_or_else(|| "a panic without a message".to_owned())
    })
}

/// Cuts pieces out of `input` as long as it still fails.
fn shorten(target: &Target, mut input: Vec<u8>) -> Vec<u8> {
    let mut piece = input.len() / 2;
    let mut left = 600;
    while piece > 0 && left > 0 {
        let mut at = 0;
        while at < input.len() && left > 0 {
            left -= 1;
            let mut shorter = input.clone();
            shorter.drain(at..(at + piece).min(shorter.len()));
            if attempt(target, &shorter).is_err() {
                input = shorter;
            } else {
                at += piece;
            }
        }
        piece /= 2;
    }
    input
}

/// Runs `target` over `corpus`, then over changed inputs made from it.
///
/// # Errors
///
/// The first [`Failure`].
pub fn run(
    target: &Target,
    corpus: &[Vec<u8>],
    seed: u64,
    budget: Budget,
) -> Result<Report, Box<Failure>> {
    let started = Instant::now();
    let mut pool: Vec<Vec<u8>> = corpus.to_vec();
    pool.push(Vec::new());
    let known = pool.len();
    let mut places = HashSet::new();
    let mut inputs = 0;
    let fail = |input: Vec<u8>, index| {
        let input = shorten(target, input);
        let message = attempt(target, &input).err().unwrap_or_default();
        Err(Box::new(Failure {
            input,
            index,
            message,
        }))
    };
    for input in &pool {
        match attempt(target, input) {
            Ok(place) => {
                places.insert(place);
            }
            Err(_) => return fail(input.clone(), inputs),
        }
        inputs += 1;
    }
    let mut random = Random::new(seed);
    loop {
        let over = match budget {
            Budget::Inputs(most) => inputs >= most,
            // Looking at the clock costs more than some harnesses.
            Budget::Time(most) => inputs.is_multiple_of(64) && started.elapsed() >= most,
        };
        if over {
            return Ok(Report {
                inputs,
                places: places.len(),
                took: started.elapsed(),
            });
        }
        let base = random.below(pool.len());
        let other = random.below(pool.len());
        let input = mutate(
            &mut random,
            target.shape,
            &pool[base],
            &pool[other],
            target.words,
            target.max_len,
        );
        match attempt(target, &input) {
            Ok(place) => {
                if places.insert(place) && pool.len() < known + MAX_JOINED {
                    pool.push(input);
                }
            }
            Err(_) => return fail(input, inputs),
        }
        inputs += 1;
    }
}

/// The committed corpus of `name`: `corpus/<name>/`, in the order of the
/// file names, so that a run is the same everywhere.
///
/// # Panics
///
/// When the directory cannot be read or is empty: every target has one.
#[must_use]
pub fn corpus(name: &str) -> Vec<Vec<u8>> {
    let directory = corpus_directory(name);
    let mut files: Vec<PathBuf> = std::fs::read_dir(&directory)
        .unwrap_or_else(|error| panic!("{}: {error}", directory.display()))
        .map(|entry| entry.expect("an entry of the corpus").path())
        .collect();
    files.sort();
    assert!(!files.is_empty(), "{} is empty", directory.display());
    files
        .iter()
        .map(|file| {
            std::fs::read(file).unwrap_or_else(|error| panic!("{}: {error}", file.display()))
        })
        .collect()
}

/// Where the corpus of `name` is.
#[must_use]
pub fn corpus_directory(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("corpus")
        .join(name)
}
