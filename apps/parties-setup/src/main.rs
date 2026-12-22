//! `parties-setup`: installs the Parties client for the current user, or
//! removes it. Everything it does is in the library (`parties_setup`),
//! where the tests run it on a machine of their own; here is the one place
//! that takes the real one.

#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
mod dialog;

use std::process::ExitCode;

/// The package of the release, or nothing: see `build.rs`.
#[cfg(windows)]
static PACKAGE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/package"));

#[cfg(windows)]
fn main() -> ExitCode {
    use std::cell::RefCell;
    use std::fs::File;
    use std::io::Write as _;

    use parties_setup::args;
    use parties_setup::run::{Exit, Talk as _, run};
    use parties_setup::system::System;
    use parties_setup::texts;
    use parties_setup::windows::{
        ClientPrograms, ShellShortcuts, UserRegistry, folders, languages, load_from_the_system_only,
    };

    load_from_the_system_only();
    texts::speak(&languages());
    let silent = std::env::args_os().any(|arg| arg == "--silent" || arg == "--update");
    let fail = |text: &str, exit: Exit| {
        if !silent {
            dialog::Dialogs.tell(texts::could_not_start(), text);
        }
        ExitCode::from(exit as u8)
    };
    let args = match args::parse(std::env::args_os().skip(1)) {
        Ok(args) => args,
        Err(error) => return fail(&error.to_string(), Exit::Usage),
    };
    let folders = match folders() {
        Ok(folders) => folders,
        Err(error) => return fail(&error.to_string(), Exit::Failed),
    };
    let log = RefCell::new(args.log.as_ref().and_then(|path| File::create(path).ok()));
    // A folder that is the current one of a process cannot be removed.
    let _ = std::env::set_current_dir(&folders.temp);
    let system = System {
        folders: &folders,
        registry: &UserRegistry,
        programs: &ClientPrograms {
            data: folders.data.clone(),
        },
        shortcuts: &ShellShortcuts,
        log: &|line| {
            if let Some(file) = &mut *log.borrow_mut() {
                let _ = writeln!(file, "{line}");
            }
        },
    };
    ExitCode::from(run(&system, &dialog::Dialogs, &args, PACKAGE) as u8)
}

/// There is an installer for Windows alone.
#[cfg(not(windows))]
fn main() -> ExitCode {
    eprintln!("parties-setup: this installer is for Windows");
    ExitCode::FAILURE
}
