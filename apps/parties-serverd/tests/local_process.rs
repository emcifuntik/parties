//! `partiesctl --local` against the `parties-server` executable: two real
//! programs, each a process of its own, on a temporary data directory and
//! loopback (`docs/rust-rewrite/07-server-management.md` section 7).
//!
//! What this shows end to end, over a real connection between the two:
//! the server writes the file of its local token, for its own account
//! only, and never prints or logs the token; `partiesctl --local` finds the
//! server through its data directory and carries out commands for an
//! identity the server has never seen, with the owner's rights, marked as
//! local actions in the audit log; a server that presents another key than
//! the directory records is refused with the exit code 4 before the token
//! is sent; a wrong token is refused and counted; after a restart the
//! token of the run before is refused and counted, and the new one works;
//! `identity new` writes a key file for its own account only; after a stop
//! nothing is there to connect to. The token is in no argument, no output,
//! no log and no metric of either program.
//!
//! What is elsewhere: the lockout after a burst of wrong tokens (ten, with
//! the server's defaults) over real connections is in
//! `crates/parties-server/tests/net_local.rs` and
//! `apps/partiesctl/tests/local.rs`, against a server in process; a token
//! from an address that is not loopback is in `parties_server::local`,
//! where an address can be given.
//!
//! # The other program
//!
//! Cargo names the executables of the package under test only, so
//! `partiesctl` is looked for next to `parties-server`, where a build of
//! both puts it: run these tests with `cargo test -p parties-serverd -p
//! partiesctl`. Without `partiesctl` there, the tests that need it fail and
//! say this.
//!
//! # Stopping
//!
//! As in `tests/process.rs`: `SIGTERM` on Unix, a clean stop, after which
//! the file must be gone; on Windows the process is terminated, which is a
//! crash, after which the file is still there and the next start replaces
//! it. The clean stop on Windows is tested in `tests/local_access.rs`.

use core::net::SocketAddr;
use core::time::Duration;
use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use parties_identity::SigningKey;
use parties_serverd::http;

/// The longest a process may take to start, answer or stop.
const PROCESS_STEP: Duration = Duration::from_secs(30);

/// The variables the two programs read; the test's own environment must
/// not change what they do.
const ENVIRONMENT: [&str; 11] = [
    "PARTIES_PORT",
    "PARTIES_DATA_DIR",
    "PARTIES_OWNER_KEY",
    "PARTIES_LOG_LEVEL",
    "PARTIES_METRICS_LISTEN",
    "PARTIESCTL_SERVER",
    "PARTIESCTL_IDENTITY",
    "PARTIESCTL_KNOWN_SERVERS",
    "PARTIESCTL_JOIN_CODE",
    "PARTIESCTL_JOIN_PASSWORD",
    "PARTIESCTL_CLAIM_TOKEN",
];

struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "parties-serverd-local-process-{name}-{}",
            std::process::id()
        ));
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

fn free_udp_port() -> u16 {
    std::net::UdpSocket::bind("127.0.0.1:0")
        .and_then(|socket| socket.local_addr())
        .expect("a port")
        .port()
}

fn free_tcp_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .and_then(|listener| listener.local_addr())
        .expect("a port")
        .port()
}

/// A server's configuration on loopback, in `root`.
struct Setup {
    config: PathBuf,
    data_dir: PathBuf,
    address: SocketAddr,
    metrics: SocketAddr,
}

fn setup(root: &Path, name: &str) -> Setup {
    let data_dir = root.join(name);
    let port = free_udp_port();
    let metrics_port = free_tcp_port();
    // A literal TOML string: no escapes in a Windows path. The log at
    // "info", so that everything the server says about local access is in
    // what the test reads.
    let text = format!(
        "[listen]\naddresses = [\"127.0.0.1\"]\nport = {port}\n\n[storage]\ndata_dir = '{}'\n\n[log]\nlevel = \"info\"\n\n[backup]\ninterval_hours = 0\n\n[metrics]\nlisten = \"127.0.0.1:{metrics_port}\"\n",
        data_dir.display()
    );
    let config = root.join(format!("{name}.toml"));
    std::fs::write(&config, text).expect("the configuration is written");
    Setup {
        config,
        data_dir,
        address: SocketAddr::from(([127, 0, 0, 1], port)),
        metrics: SocketAddr::from(([127, 0, 0, 1], metrics_port)),
    }
}

fn quiet(command: &mut Command) {
    for name in ENVIRONMENT {
        command.env_remove(name);
    }
    command.stdin(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        // No console window of its own.
        command.creation_flags(0x0800_0000);
    }
}

/// Everything a running server wrote to one of its standard streams.
#[derive(Clone, Default)]
struct Captured(Arc<Mutex<String>>);

impl Captured {
    fn follow(&self, stream: impl std::io::Read + Send + 'static) {
        let text = Arc::clone(&self.0);
        std::thread::spawn(move || {
            for line in BufReader::new(stream).lines() {
                let Ok(line) = line else { break };
                let mut text = text.lock().expect("not poisoned");
                text.push_str(&line);
                text.push('\n');
            }
        });
    }

    fn text(&self) -> String {
        self.0.lock().expect("not poisoned").clone()
    }
}

/// A running server process, with what it prints and logs.
struct Process {
    child: Child,
    stdout: Captured,
    stderr: Captured,
}

impl Process {
    fn start(setup: &Setup, environment: &[(&str, &str)]) -> Self {
        let mut command = Command::new(env!("CARGO_BIN_EXE_parties-server"));
        command.arg("--config").arg(&setup.config);
        quiet(&mut command);
        for (name, value) in environment {
            command.env(name, value);
        }
        let mut child = command
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("the server starts");
        let stdout = Captured::default();
        stdout.follow(child.stdout.take().expect("piped"));
        let stderr = Captured::default();
        stderr.follow(child.stderr.take().expect("piped"));
        Self {
            child,
            stdout,
            stderr,
        }
    }

    /// Waits until the health endpoint answers.
    fn healthy(&mut self, setup: &Setup) {
        let deadline = Instant::now() + PROCESS_STEP;
        while http::healthcheck(setup.metrics, Duration::from_secs(1)).is_err() {
            if let Ok(Some(status)) = self.child.try_wait() {
                panic!(
                    "the server exited: {status}; it said {:?} {:?}",
                    self.stdout.text(),
                    self.stderr.text()
                );
            }
            assert!(Instant::now() < deadline, "the server never became healthy");
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// Waits until the log holds `text`.
    fn logged(&self, text: &str) {
        let deadline = Instant::now() + PROCESS_STEP;
        while !self.stderr.text().contains(text) {
            assert!(
                Instant::now() < deadline,
                "no {text:?} in the log: {:?}",
                self.stderr.text()
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Everything the server printed and logged so far.
    fn said(&self) -> String {
        format!("{}\n{}", self.stdout.text(), self.stderr.text())
    }

    /// Stops the process as the module documentation says. Returns whether
    /// that was a clean stop.
    fn stop(mut self) -> bool {
        #[cfg(unix)]
        {
            let pid = self.child.id().to_string();
            let sent = Command::new("kill")
                .args(["-TERM", &pid])
                .status()
                .expect("kill runs");
            assert!(sent.success());
            let deadline = Instant::now() + PROCESS_STEP;
            loop {
                if let Some(status) = self.child.try_wait().expect("waitable") {
                    assert!(status.success(), "a graceful stop exits 0: {status}");
                    return true;
                }
                assert!(Instant::now() < deadline, "the server did not stop");
                std::thread::sleep(Duration::from_millis(50));
            }
        }
        #[cfg(not(unix))]
        {
            self.child.kill().expect("terminated");
            let _ = self.child.wait();
            false
        }
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        // A test that failed leaves no server behind.
        if matches!(self.child.try_wait(), Ok(None)) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

/// `partiesctl`, built next to `parties-server`.
fn partiesctl_path() -> PathBuf {
    let server = Path::new(env!("CARGO_BIN_EXE_parties-server"));
    let path = server.with_file_name(format!("partiesctl{}", std::env::consts::EXE_SUFFIX));
    assert!(
        path.is_file(),
        "{} is not there: this test drives the partiesctl executable, which Cargo builds only \
         with its own package. Run `cargo test -p parties-serverd -p partiesctl`",
        path.display()
    );
    path
}

struct Finished {
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

/// Runs `partiesctl` to its end, in an environment that points nowhere near
/// the files of whoever runs the tests.
fn partiesctl(home: &Path, args: &[&str], environment: &[(&str, &str)]) -> Finished {
    let mut command = Command::new(partiesctl_path());
    quiet(&mut command);
    command
        .args(args)
        .env("APPDATA", home)
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", home)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (name, value) in environment {
        command.env(name, value);
    }
    let mut child = command.spawn().expect("partiesctl starts");
    let mut stdout = child.stdout.take().expect("piped");
    let mut stderr = child.stderr.take().expect("piped");
    let out = std::thread::spawn(move || {
        let mut text = String::new();
        let _ = stdout.read_to_string(&mut text);
        text
    });
    let err = std::thread::spawn(move || {
        let mut text = String::new();
        let _ = stderr.read_to_string(&mut text);
        text
    });
    let deadline = Instant::now() + PROCESS_STEP;
    let status = loop {
        if let Some(status) = child.try_wait().expect("waitable") {
            break status;
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("partiesctl did not end in time");
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    Finished {
        code: status.code(),
        stdout: out.join().expect("read"),
        stderr: err.join().expect("read"),
    }
}

/// The value of a line `name = value` of `local-token.txt`.
fn value_of(text: &str, name: &str) -> String {
    text.lines()
        .find_map(|line| line.strip_prefix(&format!("{name} = ")))
        .unwrap_or_else(|| panic!("no {name} in the file of the local token"))
        .trim()
        .to_owned()
}

fn wait_for_file(path: &Path) -> String {
    let deadline = Instant::now() + PROCESS_STEP;
    loop {
        if let Ok(text) = std::fs::read_to_string(path)
            && text.contains("token = ")
        {
            return text;
        }
        assert!(
            Instant::now() < deadline,
            "{} never appeared",
            path.display()
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Asserts that only the account of this process can read `path`.
fn assert_private(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = std::fs::metadata(path).expect("there").permissions().mode();
        assert_eq!(mode & 0o777, 0o600, "{}", path.display());
    }
    #[cfg(windows)]
    {
        let list = parties_serverd::private_file::windows_acl::show(path).expect("icacls runs");
        // "(I)" marks an inherited entry; none is left.
        assert!(!list.contains("(I)"), "{list}");
        for broad in ["Everyone", "BUILTIN\\Users", "Authenticated Users"] {
            assert!(!list.contains(broad), "{broad} in {list}");
        }
    }
    #[cfg(not(any(unix, windows)))]
    let _ = path;
}

/// `GET /metrics` of a running server.
fn metrics(address: SocketAddr) -> String {
    let mut stream =
        std::net::TcpStream::connect_timeout(&address, PROCESS_STEP).expect("connected");
    stream
        .set_read_timeout(Some(PROCESS_STEP))
        .expect("a timeout");
    stream
        .write_all(b"GET /metrics HTTP/1.1\r\nHost: localhost\r\n\r\n")
        .expect("sent");
    let mut text = String::new();
    stream.read_to_string(&mut text).expect("read");
    text
}

fn metric(text: &str, name: &str) -> u64 {
    text.lines()
        .find_map(|line| line.strip_prefix(name))
        .unwrap_or_else(|| panic!("no {name} in the metrics"))
        .trim()
        .parse()
        .expect("a count")
}

const LOCAL_ADMITTED: &str = "parties_local_logins_total{result=\"admitted\"}";
const LOCAL_REFUSED: &str = "parties_local_logins_total{result=\"refused\"}";

/// The JSON object a run of `partiesctl --json` printed on standard
/// output.
fn printed(run: &Finished) -> serde_json::Value {
    assert_eq!(run.code, Some(0), "the run failed: {}", run.stderr);
    serde_json::from_str(run.stdout.trim()).expect("standard output is one JSON object")
}

/// The JSON error a failed run of `partiesctl --json` wrote to standard
/// error: the object under `"error"`.
fn error_of(run: &Finished) -> serde_json::Value {
    assert_eq!(run.stdout, "", "a failed run prints no result");
    let line = run
        .stderr
        .lines()
        .rfind(|line| line.starts_with('{'))
        .unwrap_or_else(|| panic!("no JSON error in {:?}", run.stderr));
    let value: serde_json::Value = serde_json::from_str(line).expect("the error is JSON");
    value["error"].clone()
}

/// Writes the text of a `local-token.txt` into a directory of its own, for
/// this account only: a data directory as `--server-data` takes it.
fn data_dir_with(root: &Path, name: &str, file: &str) -> String {
    let directory = root.join(name);
    std::fs::create_dir_all(&directory).expect("a directory");
    let path = directory.join("local-token.txt");
    std::fs::write(&path, file).expect("written");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).expect("chmod");
    }
    directory.to_str().expect("a path that is text").to_owned()
}

/// What one test run knows of the secrets, to look for them where they
/// must not be.
struct Secrets(Vec<String>);

impl Secrets {
    /// Nothing of `text` holds a token.
    #[track_caller]
    fn absent_from(&self, text: &str, what: &str) {
        for token in &self.0 {
            assert!(!text.contains(token.as_str()), "a token is in {what}");
            assert!(
                !text.contains(&token.to_uppercase()),
                "a token is in {what}"
            );
        }
    }
}

#[test]
fn partiesctl_manages_the_server_over_local_and_the_token_changes_with_every_start() {
    let root = TempDir::new("lifecycle");
    let home = root.0.join("home");
    let server = setup(&root.0, "server");
    let token_file = server.data_dir.join("local-token.txt");
    let data_dir = server.data_dir.to_str().expect("a path that is text");

    // The first start: the file is there, for the server's account only,
    // and the log says where it is and nothing of what is in it.
    let mut process = Process::start(&server, &[("NO_COLOR", "1")]);
    process.healthy(&server);
    let first_file = wait_for_file(&token_file);
    process.logged("local access is on");
    assert_private(&token_file);
    let first_token = value_of(&first_file, "token");
    assert_eq!(first_token.len(), 64);
    assert_eq!(
        value_of(&first_file, "address"),
        server.address.to_string(),
        "the loopback address the server listens on"
    );
    let seed: [u8; 32] = std::fs::read(server.data_dir.join("identity.key"))
        .expect("the key file")
        .try_into()
        .expect("32 bytes");
    let server_key = SigningKey::from_seed(&seed).public_key();
    assert_eq!(value_of(&first_file, "server_key"), server_key.to_string());
    assert!(
        process.said().contains("local-token.txt"),
        "the log names the file"
    );
    let mut secrets = Secrets(vec![first_token.clone()]);
    secrets.absent_from(&process.said(), "what the server printed and logged");

    // An identity for the operator: a key file of their own, private. The
    // server has never seen it.
    let key_file = root.0.join("operator.key");
    let key_path = key_file.to_str().expect("a path that is text");
    let made = partiesctl(&home, &["identity", "new", key_path, "--json"], &[]);
    assert_eq!(made.code, Some(0), "{}", made.stderr);
    assert_private(&key_file);

    // The arguments of every run below: the data directory and the key
    // file, never a token.
    let local = |args: &[&str]| -> Finished {
        let mut all = vec!["--local", "--server-data", data_dir, "--identity", key_path];
        all.extend_from_slice(args);
        for argument in &all {
            assert!(!argument.contains(&first_token));
        }
        partiesctl(&home, &all, &[])
    };

    // A command over `--local`: admitted without a join code, with the
    // rights of the owner, and not the owner.
    let status = local(&["status", "--json"]);
    secrets.absent_from(&status.stdout, "the output of partiesctl");
    secrets.absent_from(&status.stderr, "the errors of partiesctl");
    let status = printed(&status);
    assert_eq!(status["server"]["address"], server.address.to_string());
    assert_eq!(status["server"]["key"], server_key.to_string());
    assert_eq!(status["session"]["is_owner"], false);
    let me = status["session"]["user_id"]
        .as_str()
        .expect("an id")
        .to_owned();
    assert!(
        status["session"]["permissions"]
            .as_array()
            .expect("permissions")
            .iter()
            .any(|name| name == "ManageServer")
    );

    // A command that needs a right, with a reason for the audit log.
    let created = local(&[
        "channel",
        "create",
        "ops",
        "--reason",
        "from the console",
        "--json",
    ]);
    assert_eq!(printed(&created)["channel"]["name"], "ops");
    // The same through the variable the server itself reads.
    let by_variable = partiesctl(
        &home,
        &["--local", "--identity", key_path, "channel", "list"],
        &[("PARTIES_DATA_DIR", data_dir)],
    );
    assert_eq!(by_variable.code, Some(0), "{}", by_variable.stderr);
    assert!(by_variable.stdout.contains("ops"), "{}", by_variable.stdout);

    // The audit log has it as a local action of that member.
    let log = local(&["audit", "tail", "--json"]);
    secrets.absent_from(&log.stdout, "the audit log");
    let log = printed(&log);
    let entry = log["entries"]
        .as_array()
        .expect("entries")
        .iter()
        .find(|entry| entry["action"] == "channel_created")
        .expect("the channel is in the audit log")
        .clone();
    assert_eq!(entry["local"], true);
    assert_eq!(entry["actor_id"], me.as_str());
    assert_eq!(entry["reason"], "from the console");
    let table = local(&["audit", "tail"]);
    assert_eq!(table.code, Some(0), "{}", table.stderr);
    let lines: Vec<&str> = table.stdout.lines().collect();
    let column = lines[0].find("LOCAL").expect("the column");
    let line = lines
        .iter()
        .find(|line| line.contains("channel_created"))
        .expect("the channel");
    assert!(line[column..].starts_with("local"), "{line}");

    // The server counted local logins it admitted, and logged them as
    // such, without the token.
    let counted = metrics(server.metrics);
    assert!(metric(&counted, LOCAL_ADMITTED) >= 5, "{counted}");
    assert_eq!(metric(&counted, LOCAL_REFUSED), 0);
    secrets.absent_from(&counted, "the metrics");
    process.logged("local=true");

    // A server that presents another key than the one on record: the trust
    // refusal, before the token is sent. The record here is a copy of the
    // file that names another key; the token in it is the right one.
    let other_key = SigningKey::from_seed(&[77; 32]).public_key();
    let forged = first_file.replace(&server_key.to_string(), &other_key.to_string());
    assert_ne!(forged, first_file);
    let forged_dir = data_dir_with(&root.0, "another-server", &forged);
    let admitted_before = metric(&metrics(server.metrics), LOCAL_ADMITTED);
    let mismatch = partiesctl(
        &home,
        &[
            "--local",
            "--server-data",
            &forged_dir,
            "--identity",
            key_path,
            "status",
            "--json",
        ],
        &[],
    );
    assert_eq!(mismatch.code, Some(4), "{}", mismatch.stderr);
    secrets.absent_from(&mismatch.stderr, "the errors of partiesctl");
    let error = error_of(&mismatch);
    assert_eq!(error["reason"], "local_key_mismatch");
    assert_eq!(
        error["fingerprint"],
        server_key.fingerprint().to_string(),
        "the key the server presented"
    );
    let said = partiesctl(
        &home,
        &[
            "--local",
            "--server-data",
            &forged_dir,
            "--identity",
            key_path,
            "status",
        ],
        &[],
    );
    assert_eq!(said.code, Some(4));
    assert!(said.stderr.contains("nothing was sent"), "{}", said.stderr);
    // The server saw no login from either run: the token never reached it.
    let counted = metrics(server.metrics);
    assert_eq!(metric(&counted, LOCAL_ADMITTED), admitted_before);
    assert_eq!(metric(&counted, LOCAL_REFUSED), 0);

    // A wrong token, with the right address and key: refused, with the
    // answer a wrong join code gets, and counted.
    let wrong_token = "5a".repeat(32);
    secrets.0.push(wrong_token.clone());
    let wrong_dir = data_dir_with(
        &root.0,
        "wrong-token",
        &first_file.replace(&first_token, &wrong_token),
    );
    let wrong = partiesctl(
        &home,
        &[
            "--local",
            "--server-data",
            &wrong_dir,
            "--identity",
            key_path,
            "status",
            "--json",
        ],
        &[],
    );
    assert_eq!(wrong.code, Some(3), "{}", wrong.stderr);
    secrets.absent_from(&wrong.stderr, "the errors of partiesctl");
    let error = error_of(&wrong);
    assert_eq!(error["reason"], "sign_in_refused");
    assert_eq!(error["refusal"], "JOIN_REQUIRED");
    let counted = metrics(server.metrics);
    assert_eq!(metric(&counted, LOCAL_REFUSED), 1, "{counted}");
    assert_eq!(metric(&counted, LOCAL_ADMITTED), admitted_before);
    process.logged("a login that presented a local token was refused");
    secrets.absent_from(&process.said(), "what the server printed and logged");
    // One wrong token locks nobody out: the right one still works.
    assert_eq!(local(&["status"]).code, Some(0));

    // The server stops.
    let clean = process.stop();
    if clean {
        assert!(
            !token_file.exists(),
            "a clean stop removes the file of the local token"
        );
        let gone = local(&["status", "--json"]);
        assert_eq!(gone.code, Some(3), "{}", gone.stderr);
        assert_eq!(error_of(&gone)["reason"], "local_unavailable");
    } else {
        // The process was terminated: its file is still there, and its
        // token is in no server. Nothing answers.
        assert!(token_file.exists());
        let dead = local(&["--timeout", "2s", "status"]);
        assert_eq!(dead.code, Some(3), "{}", dead.stderr);
        secrets.absent_from(&dead.stderr, "the errors of partiesctl");
    }

    // The next start: another token, in a new file; the old one is gone
    // from the directory whatever way the server stopped.
    let mut process = Process::start(&server, &[("NO_COLOR", "1")]);
    process.healthy(&server);
    process.logged("local access is on");
    let second_file = wait_for_file(&token_file);
    let second_token = value_of(&second_file, "token");
    assert_ne!(second_token, first_token, "a new token at every start");
    assert_eq!(value_of(&second_file, "server_key"), server_key.to_string());
    assert_private(&token_file);
    secrets.0.push(second_token);

    // The token of the run before, kept by someone who copied the file: the
    // same server, the same address, the same key. It is refused and
    // counted.
    let copied_dir = data_dir_with(&root.0, "copied-before-the-restart", &first_file);
    let stale = partiesctl(
        &home,
        &[
            "--local",
            "--server-data",
            &copied_dir,
            "--identity",
            key_path,
            "status",
            "--json",
        ],
        &[],
    );
    assert_eq!(stale.code, Some(3), "{}", stale.stderr);
    secrets.absent_from(&stale.stderr, "the errors of partiesctl");
    let error = error_of(&stale);
    assert_eq!(error["reason"], "sign_in_refused");
    assert_eq!(error["refusal"], "JOIN_REQUIRED");
    let counted = metrics(server.metrics);
    assert_eq!(metric(&counted, LOCAL_REFUSED), 1, "{counted}");
    assert_eq!(metric(&counted, LOCAL_ADMITTED), 0, "{counted}");

    // The token of this run works, and what the last run did is there.
    let listed = local(&["channel", "list"]);
    assert_eq!(listed.code, Some(0), "{}", listed.stderr);
    assert!(listed.stdout.contains("ops"), "{}", listed.stdout);
    let counted = metrics(server.metrics);
    assert_eq!(metric(&counted, LOCAL_ADMITTED), 1);
    secrets.absent_from(&counted, "the metrics");
    secrets.absent_from(&process.said(), "what the server printed and logged");

    let clean = process.stop();
    assert_eq!(clean, !token_file.exists());

    // partiesctl wrote nothing into its configuration directory.
    assert!(!home.exists());
}

// Not here: a server whose token file cannot be restricted. The restriction
// on Windows is the work of `icacls` under `%SystemRoot%`, and a process
// started with that variable pointing nowhere cannot open a socket either
// (Winsock needs it), so the failure cannot be staged for a whole server.
// It is staged in parts: `private_file` (a file that cannot be restricted
// is removed again, unwritten), `data_dir` (that is `NotPrivate`, with the
// reason), and `tests/local_access.rs` (a server whose token file cannot be
// written accepts no token and says why).
