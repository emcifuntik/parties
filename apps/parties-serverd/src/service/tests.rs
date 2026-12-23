//! The `service` commands on a machine that is not one: what they ask of
//! the service manager, in which order, and what they do when it refuses.

use std::cell::{Cell, RefCell};

use super::*;

/// A service manager with one service or none.
#[derive(Default)]
struct Fake {
    service: RefCell<Option<Status>>,
    /// What the service does after it was asked to start or stop: one state
    /// for each look at it.
    script: RefCell<Vec<State>>,
    calls: RefCell<Vec<String>>,
    created: RefCell<Option<Definition>>,
    strangers: RefCell<Vec<String>>,
    refuse_access_lists: Cell<bool>,
    refuse_everything: Cell<bool>,
    waited: Cell<Duration>,
}

impl Fake {
    fn installed(state: State) -> Self {
        Self {
            service: RefCell::new(Some(Status {
                state,
                account: SERVICE_ACCOUNT.to_owned(),
                command_line: r#""C:\Program Files\Parties Server\parties-server.exe" service run --data-dir "D:\Parties Data""#
                    .to_owned(),
            })),
            ..Self::default()
        }
    }

    /// The states to come, the first one first.
    fn then(self, states: &[State]) -> Self {
        *self.script.borrow_mut() = states.iter().rev().copied().collect();
        self
    }

    fn calls(&self) -> Vec<String> {
        self.calls.borrow().clone()
    }

    fn call(&self, name: &str) -> Result<(), SystemError> {
        if self.refuse_everything.get() {
            return Err(SystemError::AccessDenied);
        }
        self.calls.borrow_mut().push(name.to_owned());
        Ok(())
    }
}

impl System for Fake {
    fn status(&self) -> Result<Option<Status>, SystemError> {
        Ok(self.service.borrow().clone())
    }

    fn create(&self, definition: &Definition) -> Result<(), SystemError> {
        self.call("create")?;
        *self.created.borrow_mut() = Some(definition.clone());
        *self.service.borrow_mut() = Some(Status {
            state: State::Stopped { exit_code: 0 },
            account: definition.account.to_owned(),
            command_line: definition.arguments.join(" "),
        });
        Ok(())
    }

    fn delete(&self) -> Result<(), SystemError> {
        self.call("delete")?;
        *self.service.borrow_mut() = None;
        Ok(())
    }

    fn start(&self) -> Result<(), SystemError> {
        self.call("start")?;
        if let Some(status) = self.service.borrow_mut().as_mut() {
            status.state = State::Starting;
        }
        Ok(())
    }

    fn stop(&self) -> Result<(), SystemError> {
        self.call("stop")?;
        if let Some(status) = self.service.borrow_mut().as_mut() {
            status.state = State::Stopping;
        }
        Ok(())
    }

    fn strangers(&self, _: &Path) -> Result<Vec<String>, SystemError> {
        Ok(self.strangers.borrow().clone())
    }

    fn give_data_dir(&self, dir: &Path, account: &str) -> Result<(), SystemError> {
        assert!(
            self.service.borrow().is_some(),
            "the account exists only with the service"
        );
        self.call(&format!("give {} to {account}", dir.display()))?;
        if self.refuse_access_lists.get() {
            return Err(SystemError::Other("icacls.exe failed".to_owned()));
        }
        Ok(())
    }

    fn pause(&self, time: Duration) {
        self.waited.set(self.waited.get() + time);
        if let Some(next) = self.script.borrow_mut().pop()
            && let Some(status) = self.service.borrow_mut().as_mut()
        {
            status.state = next;
        }
    }
}

struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("parties-service-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("a temporary directory");
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The program and its data in `root`, which stands for a whole computer.
fn place(root: &Path) -> Place {
    Place {
        executable: root.join("Program Files/Parties Server/parties-server.exe"),
        data_dir: root.join("ProgramData/Parties"),
        profiles: Some(root.join("Users")),
        programs: Some(root.join("Program Files")),
    }
}

const RUNNING: State = State::Running { process: Some(7) };
const STOPPED: State = State::Stopped { exit_code: 0 };

#[test]
fn an_installed_service_has_an_account_of_its_own_and_is_started_again_after_a_failure() {
    let temp = TempDir::new("install");
    let place = place(&temp.0);
    let fake = Fake::default();
    let text = install(&fake, &place, |options| {
        // What the service will read is what is checked.
        assert_eq!(options.config, None);
        assert_eq!(options.data_dir.as_ref(), Some(&place.data_dir));
        Ok(())
    })
    .expect("installed");
    let dir = place.data_dir.display().to_string();
    assert_eq!(
        fake.calls(),
        [
            "create".to_owned(),
            format!(r"give {dir} to NT SERVICE\PartiesServer"),
        ],
        "and it is not started: the public address comes first"
    );
    let created = fake.created.borrow().clone().expect("a service");
    assert_eq!(created.executable, place.executable);
    assert_eq!(created.account, format!(r"NT SERVICE\{SERVICE_NAME}"));
    assert_eq!(created.recovery, RECOVERY);
    assert!(created.recovery.delays.is_sorted());
    // The command line is one this program understands, and it names the
    // data directory whatever the environment of the service says.
    assert_eq!(
        cli::parse(&created.arguments),
        Ok(cli::Command::Service(
            ServiceAction::Run,
            Options {
                config: None,
                data_dir: Some(place.data_dir.clone()),
            }
        ))
    );
    for said in [
        dir.as_str(),
        "server.toml",
        "parties-server.log",
        "firewall",
        "service start",
        "first-join-code.txt",
    ] {
        assert!(text.contains(said), "{said:?} in {text}");
    }
    assert!(!text.contains("not under Program Files"), "{text}");
    assert!(matches!(
        install(&fake, &place, |_| Ok(())),
        Err(ServiceError::AlreadyInstalled)
    ));
}

#[test]
fn nothing_is_registered_when_something_is_wrong() {
    let temp = TempDir::new("refused");
    let good = place(&temp.0);

    // The program in a profile, however the name is written.
    let mut bad = good.clone();
    bad.executable = temp.0.join("USERS/me/Downloads/parties-server.exe");
    let fake = Fake::default();
    assert!(matches!(
        install(&fake, &bad, |_| Ok(())),
        Err(ServiceError::InProfile(_))
    ));

    // A directory that is not a server's.
    let mut bad = good.clone();
    bad.data_dir = temp.0.clone();
    std::fs::write(temp.0.join("letters.txt"), "mine").expect("written");
    let error = install(&fake, &bad, |_| Ok(())).expect_err("refused");
    assert!(error.to_string().contains("letters.txt"), "{error}");

    // A mistake in the configuration.
    let error = install(&fake, &good, |_| {
        Err(LoadError::TooLarge(PathBuf::from("server.toml")))
    })
    .expect_err("refused");
    assert!(matches!(error, ServiceError::Load(_)), "{error}");
    assert_eq!(fake.calls(), Vec::<String>::new());

    // Somebody who is no administrator.
    fake.refuse_everything.set(true);
    let error = install(&fake, &good, |_| Ok(())).expect_err("refused");
    assert!(error.to_string().contains("administrator"), "{error}");
    fake.refuse_everything.set(false);

    // Without its data directory the service is of no use: it goes again.
    fake.refuse_access_lists.set(true);
    let error = install(&fake, &good, |_| Ok(())).expect_err("refused");
    assert!(matches!(error, ServiceError::System(_)), "{error}");
    assert_eq!(fake.calls().last().map(String::as_str), Some("delete"));
    assert!(fake.service.borrow().is_none());
}

#[test]
fn a_data_directory_somebody_else_prepared_is_not_taken() {
    let temp = TempDir::new("strangers");
    let place = place(&temp.0);
    let fake = Fake::default();
    *fake.strangers.borrow_mut() = vec!["parties.db (belongs to S-1-5-21-1-2-3-1002)".to_owned()];
    let error = install(&fake, &place, |_| {
        panic!("a configuration of somebody else is not read")
    })
    .expect_err("refused");
    let text = error.to_string();
    for said in [
        "parties.db",
        "S-1-5-21-1-2-3-1002",
        "ProgramData",
        "--data-dir",
        "/setowner",
    ] {
        assert!(text.contains(said), "{said:?} in {text}");
    }
    assert_eq!(fake.calls(), Vec::<String>::new());
    assert!(fake.service.borrow().is_none());
}

/// The identifier in this source is the one Windows computes. `showsid`
/// asks nothing of a service and changes nothing.
#[cfg(windows)]
#[test]
fn the_identifier_of_the_service_account_is_the_right_one() {
    let output = std::process::Command::new("sc.exe")
        .args(["showsid", SERVICE_NAME])
        .output()
        .expect("sc.exe runs");
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    assert!(
        text.split_whitespace()
            .any(|word| word == SERVICE_ACCOUNT_SID),
        "{text}"
    );
}

#[test]
fn a_program_outside_program_files_is_installed_with_a_warning() {
    let temp = TempDir::new("elsewhere");
    let mut place = place(&temp.0);
    place.executable = temp.0.join("Parties/parties-server.exe");
    let text = install(&Fake::default(), &place, |_| Ok(())).expect("installed");
    assert!(text.contains("not under Program Files"), "{text}");
}

#[test]
fn only_a_directory_of_a_server_gets_new_access_lists() {
    let temp = TempDir::new("data-dir");
    // Not there yet, and empty.
    check_data_dir(&temp.0.join("missing")).expect("a new one");
    let dir = temp.0.join("data");
    std::fs::create_dir(&dir).expect("made");
    check_data_dir(&dir).expect("an empty one");

    // One a server has used: everything the server itself makes.
    let data = data_dir::DataDir::new(dir.clone());
    data.prepare().expect("prepared");
    let lock = data.lock().expect("locked");
    let database = data.open_database(1).expect("a database");
    data.write_owner_code("a code").expect("written");
    data.write_local_token("a token").expect("written");
    std::fs::write(dir.join("server.toml"), "").expect("written");
    drop(log_file::LogFile::open(&dir).expect("a log"));
    check_data_dir(&dir).expect("a server's");
    drop((database, lock));

    std::fs::write(dir.join("holiday.jpg"), "").expect("written");
    let error = check_data_dir(&dir).expect_err("not only a server's");
    assert!(error.to_string().contains("holiday.jpg"), "{error}");
    assert!(check_data_dir(&dir.join("server.toml")).is_err(), "a file");

    let whole = if cfg!(windows) { r"C:\" } else { "/" };
    let error = check_data_dir(Path::new(whole)).expect_err("a drive");
    assert!(error.to_string().contains("whole drive"), "{error}");
}

#[test]
fn a_start_waits_until_the_server_serves() {
    let fake = Fake::installed(STOPPED).then(&[State::Starting, State::Starting, RUNNING]);
    assert_eq!(start(&fake).expect("started"), "The service runs.");
    assert_eq!(fake.calls(), ["start"]);
    assert_eq!(fake.waited.get(), STATE_POLL * 3);
    // Once more, there is nothing to do.
    start(&fake).expect("runs");
    assert_eq!(fake.calls(), ["start"]);

    // One that is just stopping is let go first.
    let fake = Fake::installed(State::Stopping).then(&[STOPPED, RUNNING]);
    start(&fake).expect("started");
    assert_eq!(fake.calls(), ["start"]);

    let error = start(&Fake::default()).expect_err("none");
    assert!(matches!(error, ServiceError::NotInstalled));
}

#[test]
fn a_server_that_does_not_start_is_said_to_and_the_log_is_named() {
    let fake = Fake::installed(STOPPED).then(&[State::Starting, State::Stopped { exit_code: 1 }]);
    let error = start(&fake).expect_err("it stopped");
    assert!(matches!(error, ServiceError::DidNotStart(1)));
    assert!(error.to_string().contains("parties-server.log"), "{error}");

    // One that never says anything is not waited for without end.
    let fake = Fake::installed(STOPPED);
    assert!(matches!(
        start(&fake),
        Err(ServiceError::TooSlow("started"))
    ));
    assert_eq!(fake.waited.get(), STATE_TIMEOUT);
}

#[test]
fn a_stop_waits_until_the_database_is_closed() {
    let fake = Fake::installed(RUNNING).then(&[State::Stopping, STOPPED]);
    assert_eq!(stop(&fake).expect("stopped"), "The service has stopped.");
    assert_eq!(fake.calls(), ["stop"]);
    assert_eq!(stop(&fake).expect("stopped"), "The service does not run.");
    assert_eq!(fake.calls(), ["stop"]);

    // A service that starts takes no stop: it is asked when it runs.
    let fake = Fake::installed(State::Starting).then(&[RUNNING, STOPPED]);
    stop(&fake).expect("stopped");
    assert_eq!(fake.calls(), ["stop"]);
}

#[test]
fn an_uninstall_stops_the_service_and_leaves_the_data() {
    let fake = Fake::installed(RUNNING).then(&[State::Stopping, STOPPED]);
    let text = uninstall(&fake).expect("removed");
    assert_eq!(fake.calls(), ["stop", "delete"]);
    assert!(text.contains(r"D:\Parties Data"), "{text}");
    assert!(matches!(uninstall(&fake), Err(ServiceError::NotInstalled)));
}

#[test]
fn the_status_says_where_the_data_and_the_log_are() {
    let text = status(&Fake::installed(RUNNING)).expect("runs");
    for said in [
        "running, process 7",
        SERVICE_ACCOUNT,
        "\ndata directory: D:\\Parties Data\n",
        "parties-server.log",
    ] {
        assert!(text.contains(said), "{said:?} in {text}");
    }
    let failed = Fake::installed(State::Stopped { exit_code: 1 });
    let Err(ServiceError::NotRunning(text)) = status(&failed) else {
        panic!("a service that does not run has an exit code of its own");
    };
    assert!(text.contains("exit code 1"), "{text}");
}
