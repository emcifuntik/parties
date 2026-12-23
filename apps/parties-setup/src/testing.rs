//! The machine the tests install on: folders in a temporary directory, a
//! registry in memory, a client that runs only in name.

use core::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io;
use std::path::Path;
use std::time::Duration;

use parties_update::bundle::{Bundle, pack};
use parties_update::desktop::{
    CLIENT_EXE, ICON_FILE, Record, SHORTCUT_FILE, UNINSTALL_EXE, UPDATES_DIR,
};
use parties_update::{MadeFor, Version};

use crate::install::install;
use crate::run::Talk;
use crate::system::{Asked, Folders, Programs, Registry, Shortcuts, StillRuns, System};

/// The bytes of the client of a version.
pub fn client_of(version: &str) -> Vec<u8> {
    format!("the client {version}").repeat(1000).into_bytes()
}

/// A release.
pub fn package(version: &str) -> Vec<u8> {
    package_with(version, &[])
}

/// A release with further files.
pub fn package_with(version: &str, more: &[&str]) -> Vec<u8> {
    let client = client_of(version);
    let mut files: Vec<(&str, &[u8])> = vec![
        (CLIENT_EXE, &client),
        (UNINSTALL_EXE, version.as_bytes()),
        (ICON_FILE, b"icon"),
        ("LICENSE.txt", b"MIT"),
    ];
    files.extend(more.iter().map(|name| (*name, &b"more"[..])));
    let version: Version = version.parse().expect("a version");
    pack(&version, "windows-x86_64", &MadeFor::NoUpdates, &files).expect("packed")
}

/// A registry in memory.
#[derive(Default)]
pub struct FakeRegistry {
    values: RefCell<BTreeMap<(String, String), String>>,
    refuses: Cell<bool>,
}

impl FakeRegistry {
    pub fn refuse(&self) {
        self.refuses.set(true);
    }

    pub fn value(&self, key: &str, name: &str) -> Option<String> {
        self.text(key, name)
    }

    pub fn keys(&self) -> Vec<String> {
        let mut keys: Vec<String> = self
            .values
            .borrow()
            .keys()
            .map(|(key, _)| key.clone())
            .collect();
        keys.dedup();
        keys
    }

    fn write(&self, key: &str, name: &str, value: String) -> io::Result<()> {
        if self.refuses.get() {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        self.values
            .borrow_mut()
            .insert((key.to_owned(), name.to_owned()), value);
        Ok(())
    }
}

impl Registry for FakeRegistry {
    fn text(&self, key: &str, name: &str) -> Option<String> {
        self.values
            .borrow()
            .get(&(key.to_owned(), name.to_owned()))
            .cloned()
    }

    fn set_text(&self, key: &str, name: &str, value: &str) -> io::Result<()> {
        self.write(key, name, value.to_owned())
    }

    fn set_number(&self, key: &str, name: &str, value: u32) -> io::Result<()> {
        self.write(key, name, value.to_string())
    }

    fn remove_value(&self, key: &str, name: &str) -> io::Result<()> {
        self.values
            .borrow_mut()
            .remove(&(key.to_owned(), name.to_owned()));
        Ok(())
    }

    fn remove_key(&self, key: &str) -> io::Result<()> {
        let below = format!("{key}\\");
        self.values
            .borrow_mut()
            .retain(|(other, _), _| other != key && !other.starts_with(&below));
        Ok(())
    }
}

/// Programs that are only written down, and a client that "runs": its
/// executable is held open, as Windows holds the one of a program.
#[derive(Default)]
pub struct FakePrograms {
    started: RefCell<Vec<String>>,
    ran: RefCell<Vec<String>>,
    runs_fail: Cell<bool>,
    asked: Cell<u32>,
    client: RefCell<Option<(File, Asked, u32)>>,
}

fn line(executable: &Path, args: &[&str]) -> String {
    assert!(executable.is_file(), "{}", executable.display());
    let name = executable.file_name().expect("a name").to_string_lossy();
    format!("{name} {}", args.join(" "))
}

impl FakePrograms {
    pub fn started(&self) -> Vec<String> {
        self.started.borrow().clone()
    }

    pub fn ran(&self) -> Vec<String> {
        self.ran.borrow().clone()
    }

    pub fn asked(&self) -> u32 {
        self.asked.get()
    }

    pub fn fail_runs(&self) {
        self.runs_fail.set(true);
    }
}

impl Programs for FakePrograms {
    fn ask_to_close(&self) -> Asked {
        self.asked.set(self.asked.get() + 1);
        self.client
            .borrow()
            .as_ref()
            .map_or(Asked::Nobody, |(_, asked, _)| *asked)
    }

    fn start(&self, executable: &Path, args: &[&str]) -> io::Result<()> {
        self.started.borrow_mut().push(line(executable, args));
        Ok(())
    }

    fn run(&self, executable: &Path, args: &[&str]) -> io::Result<bool> {
        self.ran.borrow_mut().push(line(executable, args));
        Ok(!self.runs_fail.get())
    }

    fn pause(&self, _: Duration) {
        let mut client = self.client.borrow_mut();
        if let Some((_, _, left)) = &mut *client {
            *left = left.saturating_sub(1);
            if *left == 0 {
                *client = None;
            }
        }
    }
}

struct FakeShortcuts;

impl Shortcuts for FakeShortcuts {
    fn create(&self, at: &Path, target: &Path, icon: &Path) -> io::Result<()> {
        fs::write(at, format!("{} {}", target.display(), icon.display()))
    }
}

/// The machine.
pub struct Machine {
    _temp: tempfile::TempDir,
    pub folders: Folders,
    pub registry: FakeRegistry,
    pub programs: FakePrograms,
    log: Box<dyn Fn(&str)>,
}

thread_local! {
    /// How many steps are left until the power goes, on the machine of
    /// this thread's test: the log is a function that borrows nothing.
    static LEFT: Cell<Option<u32>> = const { Cell::new(None) };
}

impl Machine {
    /// One without a client, whose user has data of an earlier one.
    pub fn new() -> Self {
        let temp = tempfile::tempdir().expect("a directory");
        let folders = Folders {
            install: temp.path().join("Programs").join("Parties"),
            start_menu: temp.path().join("Start Menu"),
            data: temp.path().join("Parties"),
            temp: temp.path().join("Temp"),
        };
        fs::create_dir_all(&folders.temp).expect("made");
        fs::create_dir_all(folders.data.join(UPDATES_DIR).join("2.0.0")).expect("made");
        fs::write(folders.data.join("parties.db"), b"the user's").expect("written");
        LEFT.set(None);
        Self {
            _temp: temp,
            folders,
            registry: FakeRegistry::default(),
            programs: FakePrograms::default(),
            log: Box::new(|_| match LEFT.get() {
                // Without the message of a panic: this one is meant.
                Some(0) => std::panic::resume_unwind(Box::new("the power goes")),
                Some(left) => LEFT.set(Some(left - 1)),
                None => {}
            }),
        }
    }

    /// One with a version of the client.
    pub fn with(version: &str) -> Self {
        let machine = Self::new();
        install(
            &machine.system(),
            &Bundle::read(&package(version)).expect("a package"),
            false,
            Duration::ZERO,
        )
        .expect("installed");
        machine
    }

    pub fn system(&self) -> System<'_> {
        System {
            folders: &self.folders,
            registry: &self.registry,
            programs: &self.programs,
            shortcuts: &FakeShortcuts,
            log: &*self.log,
        }
    }

    /// The power goes at the step with this number.
    pub fn interrupt_at(&self, step: u32) {
        LEFT.set(Some(step));
    }

    pub fn interrupt_never(&self) {
        LEFT.set(None);
    }

    /// The client runs from now on, answers `asked` and ends after
    /// `looks` looks.
    pub fn run_client(&self, asked: Asked, looks: u32) {
        let mut options = fs::OpenOptions::new();
        options.read(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt as _;
            // Reading is shared, writing and removing are not.
            options.share_mode(1);
        }
        let file = options
            .open(self.folders.install.join(CLIENT_EXE))
            .expect("installed");
        *self.programs.client.borrow_mut() = Some((file, asked, looks));
    }

    /// The version of the client that is there, and that the record says
    /// is there.
    pub fn version(&self) -> Option<String> {
        let version = Record::of(&self.folders.install)?.version.to_string();
        let client = fs::read(self.folders.install.join(CLIENT_EXE)).ok()?;
        assert!(client == client_of(&version), "the client of the record");
        Some(version)
    }

    pub fn installed_files(&self) -> Vec<String> {
        let mut files: Vec<String> = fs::read_dir(&self.folders.install)
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        files.sort();
        files
    }

    pub fn shortcut(&self) -> Option<String> {
        fs::read_to_string(self.folders.start_menu.join(SHORTCUT_FILE)).ok()
    }

    pub fn has_data(&self) -> bool {
        self.folders.data.join("parties.db").exists()
    }

    pub fn is_untouched(&self) -> bool {
        !self.folders.install.exists()
            && self.shortcut().is_none()
            && self.registry.keys().is_empty()
    }
}

/// A user who has made up their mind.
#[derive(Default)]
pub struct Answers {
    pub install: Option<bool>,
    pub uninstall: Option<bool>,
    pub retries: Cell<u32>,
    pub heard: RefCell<Vec<String>>,
}

impl Answers {
    pub fn heard(&self) -> Vec<String> {
        self.heard.borrow().clone()
    }
}

impl Talk for Answers {
    fn ask_install(&self, version: &Version, before: Option<&Version>) -> Option<bool> {
        self.heard.borrow_mut().push(match before {
            Some(before) => format!("install {version} over {before}"),
            None => format!("install {version}"),
        });
        self.install
    }

    fn ask_uninstall(&self) -> Option<bool> {
        self.uninstall
    }

    fn still_runs(&self, runs: StillRuns) -> bool {
        self.heard.borrow_mut().push(if runs.in_call {
            "still runs, in a call".to_owned()
        } else {
            "still runs".to_owned()
        });
        let left = self.retries.get();
        self.retries.set(left.saturating_sub(1));
        left > 0
    }

    fn tell(&self, title: &str, text: &str) {
        self.heard.borrow_mut().push(format!("{title}: {text}"));
    }
}
