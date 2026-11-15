//! From a result to the text that is printed: pure functions, one per
//! form.
//!
//! | Module | Form |
//! |---|---|
//! | [`table`] | What a person reads: tables and lists of fields |
//! | [`json`] | What a script reads: one JSON object on one line, with a stable shape |

pub mod json;
pub mod table;

use crate::output::{Names, Output};

/// The text of a result in the form the command line asked for.
#[must_use]
pub fn render(output: &Output, names: &Names, as_json: bool) -> String {
    if as_json {
        json::line(&json::output(output))
    } else {
        table::output(output, names)
    }
}
