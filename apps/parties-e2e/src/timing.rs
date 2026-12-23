//! Where the time of a run goes: how long each scenario took, how long
//! the clients took to answer each of their tools, and how long the
//! runner itself waited for what.
//!
//! A run that takes twice as long as the one before says nothing about
//! why. These two tables do: a scenario that grew is seen at once, and a
//! tool whose answers got slow (a recording that never comes to rest, a
//! window that presents a frame a second) stands out from the ones that
//! are merely called often.

use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

/// The calls of one tool: how many, how long together, the longest.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Calls {
    pub count: u64,
    pub total: Duration,
    pub longest: Duration,
}

static CALLS: Mutex<BTreeMap<String, Calls>> = Mutex::new(BTreeMap::new());
static WAITS: Mutex<BTreeMap<String, Calls>> = Mutex::new(BTreeMap::new());
static SCENARIOS: Mutex<Vec<(String, Duration)>> = Mutex::new(Vec::new());

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A client answered `tool` after `took`.
pub fn called(tool: &str, took: Duration) {
    let mut calls = lock(&CALLS);
    let entry = calls.entry(tool.to_owned()).or_default();
    entry.count += 1;
    entry.total += took;
    entry.longest = entry.longest.max(took);
}

/// The runner waited `took` for something of the kind `kind`: a window
/// to come to rest, a state that never came. The time includes the calls
/// of tools made while waiting.
pub fn waited(kind: &str, took: Duration) {
    let mut waits = lock(&WAITS);
    let entry = waits.entry(kind.to_owned()).or_default();
    entry.count += 1;
    entry.total += took;
    entry.longest = entry.longest.max(took);
}

/// The scenario `name` took `took`.
pub fn scenario(name: &str, took: Duration) {
    lock(&SCENARIOS).push((name.to_owned(), took));
}

/// The scenarios in the order they ran, as "first-run 12 s, home 7 s".
#[must_use]
pub fn scenarios() -> String {
    lock(&SCENARIOS)
        .iter()
        .map(|(name, took)| format!("{name} {} s", took.as_secs()))
        .collect::<Vec<_>>()
        .join(", ")
}

/// The tools by the time their answers took together, the slowest
/// first, as "frames_sheet 412 calls 96 s (longest 2.7 s)". Tools that
/// took less than a second together are left out.
#[must_use]
pub fn tools() -> String {
    table(&lock(&CALLS), "calls")
}

/// What the runner waited for, the longest together first, as "a window
/// to come to rest 2100 times 61 s (longest 0.4 s)".
#[must_use]
pub fn waits() -> String {
    table(&lock(&WAITS), "times")
}

fn table(calls: &BTreeMap<String, Calls>, unit: &str) -> String {
    let mut rows: Vec<(String, Calls)> = calls
        .iter()
        .filter(|(_, calls)| calls.total >= Duration::from_secs(1))
        .map(|(tool, calls)| (tool.clone(), *calls))
        .collect();
    rows.sort_by_key(|row| std::cmp::Reverse(row.1.total));
    rows.iter()
        .map(|(tool, calls)| {
            format!(
                "{tool} {} {unit} {} s (longest {:.1} s)",
                calls.count,
                calls.total.as_secs(),
                calls.longest.as_secs_f64()
            )
        })
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_slowest_tools_come_first_and_the_quick_ones_are_left_out() {
        called("timing-test-quick", Duration::from_millis(3));
        called("timing-test-slow", Duration::from_millis(1500));
        called("timing-test-slow", Duration::from_millis(700));
        called("timing-test-slower", Duration::from_secs(5));
        let text = tools();
        let slow = text
            .find("timing-test-slow 2 calls 2 s (longest 1.5 s)")
            .expect(&text);
        let slower = text.find("timing-test-slower 1 calls 5 s").expect(&text);
        assert!(slower < slow, "{text}");
        assert!(!text.contains("timing-test-quick"), "{text}");
        scenario("timing-test", Duration::from_secs(7));
        assert!(scenarios().contains("timing-test 7 s"));
    }
}
