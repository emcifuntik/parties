//! What a start of the installer does: which questions it asks, what it
//! says, and the exit code.

use std::path::Path;
use std::time::Duration;

use parties_update::Version;
use parties_update::bundle::Bundle;
use parties_update::desktop::{CLIENT_EXE, Record, START_WITH_SYSTEM_OPTION};

use crate::args::Args;
use crate::install::{InstallError, Installed, install};
use crate::system::{StillRuns, System};
use crate::texts::msg;
use crate::uninstall::{UninstallError, uninstall};
use crate::version::check_version;

/// How long a client is waited for by somebody who looks at the screen.
/// They are asked again after it.
const PATIENCE: Duration = Duration::from_secs(20);
/// How long a silent start waits. An update is started by a client that is
/// on its way out: it ends its calls and closes its database first.
const SILENT_PATIENCE: Duration = Duration::from_secs(120);

/// How a start ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Exit {
    /// It did what it was asked.
    Done = 0,
    /// It failed. What was installed before is untouched.
    Failed = 1,
    /// The command line is not one.
    Usage = 2,
    /// The client did not close.
    Running = 3,
    /// A newer version is installed.
    Newer = 4,
    /// The user changed their mind.
    Cancelled = 5,
}

/// The dialogs.
pub trait Talk {
    /// Asks whether to install `version` over `before`. `Some` says yes,
    /// and whether the client is to start with the system.
    fn ask_install(&self, version: &Version, before: Option<&Version>) -> Option<bool>;

    /// Asks whether to remove the client. `Some` says yes, and whether the
    /// user's data goes too.
    fn ask_uninstall(&self) -> Option<bool>;

    /// Says that the client still runs. `true` is "try again".
    fn still_runs(&self, runs: StillRuns) -> bool;

    /// Says how it ended.
    fn tell(&self, title: &str, text: &str);
}

/// Does what `args` ask for. `package` is the package this executable
/// carries; empty when it carries none, and then it removes.
pub fn run(system: &System<'_>, talk: &dyn Talk, args: &Args, package: &[u8]) -> Exit {
    if package.is_empty() && !args.uninstall && args.silent {
        // Without a package this only removes, and it does not remove
        // without a question what nobody said is to be removed.
        (system.log)("this executable carries no package");
        Exit::Usage
    } else if args.uninstall || package.is_empty() {
        remove(system, talk, args)
    } else {
        let exit = put(system, talk, args, package);
        if args.update && exit != Exit::Done {
            // The client closed for this update: the user gets back the
            // one that is there.
            let client = system.folders.install.join(CLIENT_EXE);
            start(system, &client, &[]);
        }
        exit
    }
}

fn start(system: &System<'_>, client: &Path, args: &[&str]) -> bool {
    (system.log)("starting the client");
    let started = system.programs.start(client, args);
    if let Err(error) = &started {
        (system.log)(&format!("the client could not be started: {error}"));
    }
    started.is_ok()
}

const fn patience(args: &Args) -> Duration {
    if args.silent {
        SILENT_PATIENCE
    } else {
        PATIENCE
    }
}

fn put(system: &System<'_>, talk: &dyn Talk, args: &Args, package: &[u8]) -> Exit {
    let failed = |error: &InstallError| {
        (system.log)(&format!("{error:?}"));
        if !args.silent {
            talk.tell(msg::install_failed_title(), &error.to_string());
        }
        match error {
            InstallError::Newer(_) => Exit::Newer,
            InstallError::Running(_) => Exit::Running,
            _ => Exit::Failed,
        }
    };
    let bundle = match Bundle::read(package) {
        Ok(bundle) => bundle,
        Err(error) => return failed(&error.into()),
    };
    let before = Record::of(&system.folders.install);
    // Said before the question, not after it.
    if let Err(error) = check_version(before.as_ref(), &bundle, args.allow_older) {
        return failed(&error);
    }
    let mut start_with_system = args.start_with_system;
    if !args.silent {
        match talk.ask_install(
            &bundle.version,
            before.as_ref().map(|record| &record.version),
        ) {
            Some(wish) => start_with_system |= wish,
            None => return Exit::Cancelled,
        }
    }
    let installed: Installed = loop {
        match install(system, &bundle, args.allow_older, patience(args)) {
            Ok(installed) => break installed,
            Err(InstallError::Running(runs)) if !args.silent => {
                if !talk.still_runs(runs) {
                    return Exit::Cancelled;
                }
            }
            Err(error) => return failed(&error),
        }
    };
    if !args.silent && !installed.warnings.is_empty() {
        talk.tell(
            msg::installed_title(),
            &msg::installed_with_warnings(&installed.warnings.join("\n")),
        );
    }
    let option: &[&str] = if start_with_system {
        &[START_WITH_SYSTEM_OPTION]
    } else {
        &[]
    };
    // A silent installation by an administrator starts nothing, unless it
    // was told something only the client can do.
    if args.update || !args.silent || start_with_system {
        start(system, &installed.client, option);
    }
    Exit::Done
}

fn remove(system: &System<'_>, talk: &dyn Talk, args: &Args) -> Exit {
    let mut remove_data = args.remove_data;
    if !args.silent {
        match talk.ask_uninstall() {
            Some(wish) => remove_data |= wish,
            None => return Exit::Cancelled,
        }
    }
    loop {
        match uninstall(system, remove_data, patience(args)) {
            Ok(left) => {
                if !args.silent {
                    let mut text = if remove_data {
                        msg::removed_with_data().to_owned()
                    } else {
                        msg::removed_data_stays().to_owned()
                    };
                    if !left.is_empty() {
                        text.push_str("\n\n");
                        text.push_str(&msg::removed_but_left(&left.join("\n")));
                    }
                    talk.tell(msg::removed_title(), &text);
                }
                return Exit::Done;
            }
            Err(UninstallError::Running(runs)) if !args.silent => {
                if !talk.still_runs(runs) {
                    return Exit::Cancelled;
                }
            }
            Err(error) => {
                (system.log)(&format!("{error:?}"));
                if !args.silent {
                    talk.tell(msg::remove_failed_title(), &error.to_string());
                }
                return match error {
                    UninstallError::Running(_) => Exit::Running,
                    _ => Exit::Failed,
                };
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::system::Asked;
    use crate::testing::{Answers, Machine, package};

    const SILENT: Args = Args {
        silent: true,
        update: false,
        allow_older: false,
        start_with_system: false,
        uninstall: false,
        remove_data: false,
        log: None,
    };
    const UPDATE: Args = Args {
        update: true,
        ..SILENT
    };

    #[test]
    fn a_user_installs_with_one_yes() {
        let machine = Machine::new();
        let talk = Answers {
            install: Some(true),
            ..Answers::default()
        };
        let exit = run(
            &machine.system(),
            &talk,
            &Args::default(),
            &package("2.0.0"),
        );
        assert_eq!(exit, Exit::Done);
        assert_eq!(talk.heard(), ["install 2.0.0"]);
        assert_eq!(machine.version(), Some("2.0.0".to_owned()));
        assert_eq!(
            machine.programs.started(),
            [format!("{CLIENT_EXE} {START_WITH_SYSTEM_OPTION}")]
        );
    }

    #[test]
    fn a_user_who_says_no_has_nothing_installed() {
        let machine = Machine::new();
        let talk = Answers::default();
        let exit = run(
            &machine.system(),
            &talk,
            &Args::default(),
            &package("2.0.0"),
        );
        assert_eq!(exit, Exit::Cancelled);
        assert!(machine.is_untouched());
        assert!(machine.programs.started().is_empty());
    }

    #[test]
    fn an_update_asks_nothing_and_brings_the_client_back() {
        let machine = Machine::with("2.0.0");
        let talk = Answers::default();
        // The client that started the update is still on its way out.
        machine.run_client(Asked::Closing, 5);
        let exit = run(&machine.system(), &talk, &UPDATE, &package("2.0.1"));
        assert_eq!(exit, Exit::Done);
        assert!(talk.heard().is_empty());
        assert_eq!(machine.version(), Some("2.0.1".to_owned()));
        assert_eq!(machine.programs.started(), [format!("{CLIENT_EXE} ")]);
    }

    #[test]
    fn an_update_that_fails_brings_the_old_client_back() {
        for (package, exit) in [
            (b"not a package".to_vec(), Exit::Failed),
            (package("1.9.0"), Exit::Newer),
        ] {
            let machine = Machine::with("2.0.0");
            let talk = Answers::default();
            assert_eq!(run(&machine.system(), &talk, &UPDATE, &package), exit);
            assert!(talk.heard().is_empty());
            assert_eq!(machine.version(), Some("2.0.0".to_owned()));
            assert_eq!(machine.programs.started(), [format!("{CLIENT_EXE} ")]);
        }
    }

    #[test]
    fn an_older_one_is_installed_when_the_client_asks_for_it() {
        let told = Args {
            allow_older: true,
            ..UPDATE
        };
        for (args, exit, version) in [
            (&UPDATE, Exit::Newer, "2.1.0"),
            (&told, Exit::Done, "2.0.9"),
        ] {
            let machine = Machine::with("2.1.0");
            let talk = Answers::default();
            let done = run(&machine.system(), &talk, args, &package("2.0.9"));
            assert_eq!(done, exit, "{args:?}");
            assert!(talk.heard().is_empty());
            assert_eq!(machine.version().as_deref(), Some(version), "{args:?}");
            assert_eq!(machine.programs.started(), [format!("{CLIENT_EXE} ")]);
        }
        // With it a newer one is as good as without.
        let machine = Machine::with("2.0.0");
        let done = run(
            &machine.system(),
            &Answers::default(),
            &told,
            &package("2.0.1"),
        );
        assert_eq!(done, Exit::Done);
        assert_eq!(machine.version().as_deref(), Some("2.0.1"));
    }

    #[test]
    fn a_client_in_a_call_is_waited_for_as_long_as_the_user_wants() {
        let machine = Machine::with("2.0.0");
        machine.run_client(Asked::InCall, u32::MAX);
        let talk = Answers {
            install: Some(false),
            retries: 2.into(),
            ..Answers::default()
        };
        let exit = run(
            &machine.system(),
            &talk,
            &Args::default(),
            &package("2.0.1"),
        );
        assert_eq!(exit, Exit::Cancelled);
        assert_eq!(
            talk.heard(),
            [
                "install 2.0.1 over 2.0.0",
                "still runs, in a call",
                "still runs, in a call",
                "still runs, in a call"
            ]
        );
        assert_eq!(machine.version(), Some("2.0.0".to_owned()));
        // Silently: it gives up and says why.
        let exit = run(&machine.system(), &talk, &SILENT, &package("2.0.1"));
        assert_eq!(exit, Exit::Running);
        assert_eq!(machine.version(), Some("2.0.0".to_owned()));
        assert!(machine.programs.started().is_empty());
    }

    #[test]
    fn an_older_installer_says_so_before_it_asks() {
        let machine = Machine::with("2.0.1");
        let talk = Answers {
            install: Some(false),
            ..Answers::default()
        };
        let exit = run(
            &machine.system(),
            &talk,
            &Args::default(),
            &package("2.0.0"),
        );
        assert_eq!(exit, Exit::Newer);
        assert_eq!(
            talk.heard(),
            ["Parties was not installed: version 2.0.1 is installed, which is newer than this one"]
        );
    }

    #[test]
    fn removing_asks_and_keeps_the_data_unless_told() {
        let args = Args {
            uninstall: true,
            ..Args::default()
        };
        let machine = Machine::with("2.0.0");
        let no = Answers::default();
        assert_eq!(run(&machine.system(), &no, &args, &[]), Exit::Cancelled);
        assert_eq!(machine.version(), Some("2.0.0".to_owned()));
        let yes = Answers {
            uninstall: Some(false),
            ..Answers::default()
        };
        assert_eq!(run(&machine.system(), &yes, &args, &[]), Exit::Done);
        assert_eq!(machine.version(), None);
        assert!(machine.has_data());
        assert_eq!(run(&machine.system(), &yes, &args, &[]), Exit::Failed);
    }

    #[test]
    fn an_executable_without_a_package_removes_nothing_unasked() {
        let machine = Machine::with("2.0.0");
        let talk = Answers::default();
        for args in [SILENT, UPDATE] {
            assert_eq!(run(&machine.system(), &talk, &args, &[]), Exit::Usage);
        }
        assert_eq!(machine.version(), Some("2.0.0".to_owned()));
    }
}
