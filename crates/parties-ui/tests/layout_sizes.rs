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

use common::{
    audit::audit,
    screens::{SIZES, drawn, screens},
};

/// `LAYOUT_ONLY` names the screens to audit (a part of a name), for a
/// quick look at one while it is being changed.
fn wanted(name: &str) -> bool {
    std::env::var("LAYOUT_ONLY").map_or(true, |only| name.contains(&only))
}

#[test]
fn every_screen_holds_at_every_size() {
    let mut report = Vec::new();
    for screen in screens().iter().filter(|screen| wanted(&screen.name)) {
        for size in SIZES {
            let found = audit(&drawn(screen, size).1, screen.long);
            if !found.is_empty() {
                report.push(format!(
                    "{} at {}x{}:\n    {}",
                    screen.name,
                    size.0,
                    size.1,
                    found.join("\n    ")
                ));
            }
        }
    }
    assert!(
        report.is_empty(),
        "{} screens at a size do not hold:\n{}",
        report.len(),
        report.join("\n")
    );
}
