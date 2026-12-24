//! The services of the client on Linux, as far as there are any
//! (`docs/architecture/19-linux-client.md` has the plan for the rest).
//!
//! | Module | What it is |
//! |---|---|
//! | [`clipboard`] | The clipboard, held open while the client runs |
//! | [`tray`] | No tray yet: a close of the window quits |

pub mod clipboard;
pub mod tray;

#[cfg(test)]
mod tests;
