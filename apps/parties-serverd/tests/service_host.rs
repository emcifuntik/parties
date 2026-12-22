//! The server as the service manager runs it, with a service manager that
//! is a list: the phases it is told, the log file, and a stop that is as
//! clean as that of the console.

mod ports;

use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use parties_serverd::cli::Options;
use parties_serverd::service::host::{self, Phase, Report};
use parties_serverd::{http, log_file, serve};
use tokio::sync::Notify;

use ports::{free_tcp_port, free_udp_port};

struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "parties-service-host-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("a temporary directory");
        Self(path)
    }

    fn options(&self) -> Options {
        Options {
            config: None,
            data_dir: Some(self.0.clone()),
        }
    }

    fn log(&self) -> String {
        std::fs::read_to_string(log_file::path_in(&self.0)).expect("a log")
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Keeps what it is told, and does something when it hears a phase.
struct Told<F: Fn(Phase)> {
    phases: RefCell<Vec<Phase>>,
    then: F,
}

impl<F: Fn(Phase)> Told<F> {
    fn new(then: F) -> Self {
        Self {
            phases: RefCell::default(),
            then,
        }
    }
}

impl<F: Fn(Phase)> Report for Told<F> {
    fn report(&self, phase: Phase) {
        self.phases.borrow_mut().push(phase);
        (self.then)(phase);
    }
}

/// The only test of this file that logs: a process has one log.
#[test]
fn a_service_runs_when_the_server_listens_and_stops_as_cleanly_as_a_console() {
    let temp = TempDir::new("run");
    let metrics = free_tcp_port();
    std::fs::write(
        temp.0.join("server.toml"),
        format!(
            "[listen]\naddresses = [\"127.0.0.1\"]\nport = {}\n\n[public]\naddress = \"127.0.0.1\"\n\n[metrics]\nlisten = \"127.0.0.1:{metrics}\"\n",
            free_udp_port()
        ),
    )
    .expect("written");
    let token = temp.0.join("local-token.txt");
    let stop = Arc::new(Notify::new());

    let asked = Arc::clone(&stop);
    let address = std::net::SocketAddr::from(([127, 0, 0, 1], metrics));
    let told = Told::new(|phase| {
        if phase == Phase::Running {
            // Reported when it is true: the local token is there, and the
            // server answers. From another thread, as this one is the
            // server's, and the stop is asked for from there, as the
            // service manager does.
            assert!(token.exists(), "local access is on");
            let asked = Arc::clone(&asked);
            std::thread::spawn(move || {
                let healthy = (0..100).any(|_| {
                    std::thread::sleep(Duration::from_millis(50));
                    http::healthcheck(address, Duration::from_secs(2)).is_ok()
                });
                // Asked either way, so that a failure does not hang.
                asked.notify_one();
                assert!(healthy, "the server never became healthy");
            });
        }
    });
    host::serve(
        &temp.options(),
        &told,
        serve::init_file_logging,
        stop.notified(),
    );

    assert_eq!(
        *told.phases.borrow(),
        [
            Phase::Starting,
            Phase::Running,
            Phase::Stopping,
            Phase::Stopped { failed: false }
        ]
    );
    assert!(!token.exists(), "a clean stop removes the local token");
    assert!(
        !temp.0.join("parties.db-wal").exists(),
        "and closes the database"
    );
    let log = temp.log();
    for said in ["listening", "stopping: closing every session", "stopped"] {
        assert!(log.contains(said), "{said:?} in {log}");
    }
    assert!(!log.contains('\u{1b}'), "no colours in a file: {log}");
    // The code that makes an owner is in its file, and not in the log.
    let kept = std::fs::read_to_string(temp.0.join("first-join-code.txt")).expect("a code");
    let code = kept
        .lines()
        .find(|line| line.len() > 40 && !line.contains(' '))
        .expect("a line with the code");
    assert!(!log.contains(code));
}

#[test]
fn a_mistake_in_the_configuration_is_a_failure_and_is_in_the_log() {
    let temp = TempDir::new("mistake");
    std::fs::write(
        temp.0.join("server.toml"),
        "[listen]\nprot = 7800\n\n[public]\naddress = \"127.0.0.1\"\n",
    )
    .expect("written");
    let told = Told::new(|_| {});
    host::serve(
        &temp.options(),
        &told,
        |_, _| panic!("there is no configuration to log by"),
        std::future::pending(),
    );
    assert_eq!(
        *told.phases.borrow(),
        [Phase::Starting, Phase::Stopped { failed: true }]
    );
    let log = temp.log();
    assert!(log.contains("listen.prot"), "{log}");
    assert_eq!(log.lines().count(), 1, "{log}");
    assert!(!temp.0.join("parties.db").exists(), "nothing was started");
}
