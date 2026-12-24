//! A system on which nobody looks at crashes outside Rust yet (Android, iOS):
//! panics alone are reported there.

use std::convert::Infallible;
use std::fs::File;

pub(crate) fn install(_record: File) -> Result<(), Infallible> {
    Ok(())
}

pub(crate) fn arm(_on: bool) {}

pub(crate) fn record() -> Option<&'static File> {
    None
}
