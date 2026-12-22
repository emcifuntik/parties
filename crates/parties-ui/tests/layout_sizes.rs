//! The layout of every screen at every size a window takes: nothing leaves
//! the window, no text leaves its box, is left without room or loses much
//! of itself to an ellipsis, and no two children of a row or a column lie
//! over each other.
//!
//! The rules are the ones the end-to-end runner audits a running client
//! by (`apps/parties-e2e/src/audit.rs`), here over the fixtures and
//! without a window, so that a change to a page is checked in seconds at
//! the smallest size, at the sizes between and at a maximised window of a
//! 4K monitor at 100 %, 150 % and 200 %.

mod common;

use std::sync::atomic::{AtomicUsize, Ordering};

use common::{
    audit::audit,
    screens::{SIZES, drawn, screens},
};

/// `LAYOUT_ONLY` names the screens to audit (a part of a name), for a
/// quick look at one while it is being changed.
fn wanted(name: &str) -> bool {
    std::env::var("LAYOUT_ONLY").map_or(true, |only| name.contains(&only))
}

/// How many threads lay the screens out: one took over three minutes.
const THREADS: usize = 6;

#[test]
fn every_screen_holds_at_every_size() {
    let count = screens().len() * SIZES.len();
    let next = AtomicUsize::new(0);
    // Each thread takes the next screen at a size, from a list of its own:
    // the fixtures do not go from one thread to another.
    let work = || {
        let screens = screens();
        let mut report = Vec::new();
        loop {
            let at = next.fetch_add(1, Ordering::Relaxed);
            if at >= count {
                return report;
            }
            let (screen, size) = (&screens[at / SIZES.len()], SIZES[at % SIZES.len()]);
            if !wanted(&screen.name) {
                continue;
            }
            let found = audit(&drawn(screen, size).1, screen.long);
            if !found.is_empty() {
                let found = found.join("\n    ");
                let text = format!("{} at {}x{}:\n    {found}", screen.name, size.0, size.1);
                report.push((at, text));
            }
        }
    };
    let mut report: Vec<(usize, String)> = std::thread::scope(|scope| {
        let threads: Vec<_> = (0..THREADS).map(|_| scope.spawn(work)).collect();
        threads
            .into_iter()
            .flat_map(|thread| thread.join().expect("no screen panics"))
            .collect()
    });
    report.sort();
    let report: Vec<String> = report.into_iter().map(|(_, text)| text).collect();
    assert!(
        report.is_empty(),
        "{} screens at a size do not hold:\n{}",
        report.len(),
        report.join("\n")
    );
}
