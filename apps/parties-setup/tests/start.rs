//! The executable itself, as far as it can be started on a machine somebody
//! uses: with a command line that is refused before anything is looked at.

#![cfg(windows)]

use std::process::Command;

/// That it starts at all says that the manifest is in it: without version 6
/// of the common controls the loader does not find the task dialog.
#[test]
fn it_starts_and_refuses_a_command_line_it_does_not_know() {
    for args in [
        &["--silent", "--no-such-option"][..],
        // Without a package it would only remove, and it does not do that
        // because of an option that belongs to an installation.
        &["--silent", "--uninstall", "--update"],
    ] {
        let status = Command::new(env!("CARGO_BIN_EXE_parties-setup"))
            .args(args)
            .status()
            .expect("started");
        assert_eq!(status.code(), Some(2), "{args:?}");
    }
}
