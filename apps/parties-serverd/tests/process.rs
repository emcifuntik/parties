//! The `parties-server` executable as a process: started on a temporary
//! data directory and loopback ports, given its owner through the join code
//! its first start prints, stopped, started again, backed up, restored, and
//! reset.
//!
//! How it is stopped: on Unix with `SIGTERM` (sent with the system's
//! `kill`), which the server answers by closing every session and the
//! database cleanly, and exits 0. On Windows a console program is stopped
//! gracefully with Ctrl-C or Ctrl-Break, which only
//! `GenerateConsoleCtrlEvent` sends, to a whole console process group; that
//! is a foreign function call (or a crate around one), and it would reach
//! the test runner too, which shares the console. So on Windows the test
//! terminates the process (`TerminateProcess`, what `Child::kill` does): the
//! hard stop of a crash or a power cut of the process, not of the machine.
//! What the test then shows is that a hard stop loses nothing committed:
//! SQLite in WAL mode with `synchronous = NORMAL` loses no transaction to a
//! process that dies, only to a machine that does.

use core::net::SocketAddr;
use core::time::Duration;
use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::Instant;

use parties_identity::{JoinCode, JoinLink, PublicKey, SigningKey};
use parties_serverd::http;
use parties_transport::handshake::client::{
    Authentication, ClientInfo, JoinCredential, Login, ServerCheck,
};
use parties_transport::{ClientConfig, ClientEndpoint, ClientSession, Refusal, ServerTrust};

/// The longest a process may take to start, answer or stop.
const PROCESS_STEP: Duration = Duration::from_secs(30);

/// The variables the server reads; the test's own environment must not
/// change what it does.
const ENVIRONMENT: [&str; 7] = [
    "PARTIES_PORT",
    "PARTIES_PUBLIC_ADDRESS",
    "PARTIES_PUBLIC_PORT",
    "PARTIES_DATA_DIR",
    "PARTIES_OWNER_KEY",
    "PARTIES_LOG_LEVEL",
    "PARTIES_METRICS_LISTEN",
];

struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "parties-serverd-process-{name}-{}",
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

/// A port nothing listens on now (the system's choice, given back).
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

/// A server that people reach at the loopback address, on the port it
/// listens on.
fn setup(root: &Path, name: &str) -> Setup {
    setup_with(root, name, "[public]\naddress = \"127.0.0.1\"\n\n")
}

/// A server with `public` as the `[public]` section of its configuration.
/// The log level is the default one: what a server logs unless told
/// otherwise is part of what is tested.
fn setup_with(root: &Path, name: &str, public: &str) -> Setup {
    let data_dir = root.join(name);
    let port = free_udp_port();
    let metrics_port = free_tcp_port();
    // A literal TOML string: no escapes in a Windows path.
    let text = format!(
        "[listen]\naddresses = [\"127.0.0.1\"]\nport = {port}\n\n{public}[storage]\ndata_dir = '{}'\n\n[backup]\ninterval_hours = 0\n\n[metrics]\nlisten = \"127.0.0.1:{metrics_port}\"\n",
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

fn command(args: &[&str], config: &Path) -> Command {
    let mut command = bare_command(args);
    command.arg("--config").arg(config);
    command
}

/// The executable with `args` and nothing else: no configuration file is
/// named, and none of the environment of whoever runs the tests is read.
fn bare_command(args: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_parties-server"));
    command.args(args).stdin(Stdio::null());
    for name in ENVIRONMENT {
        command.env_remove(name);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        // No console window of its own.
        command.creation_flags(0x0800_0000);
    }
    command
}

/// Runs a short command to its end: whether it succeeded, and its output.
fn run(args: &[&str], config: &Path) -> (bool, String, String) {
    let output = command(args, config).output().expect("the command runs");
    (
        output.status.success(),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

/// A running server process, its standard output line by line, and its
/// log (standard error) as it has come so far.
struct Process {
    child: Child,
    lines: mpsc::Receiver<String>,
    stdout: Vec<String>,
    log: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
}

impl Process {
    fn start(setup: &Setup) -> Self {
        Self::start_with(setup, &[])
    }

    /// A start with flags of its own.
    fn start_with(setup: &Setup, args: &[&str]) -> Self {
        let mut child = command(args, &setup.config)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("the server starts");
        let (sender, lines) = mpsc::channel();
        let stdout = child.stdout.take().expect("piped");
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                if sender.send(line).is_err() {
                    break;
                }
            }
        });
        // Standard error is drained so that the server never blocks on
        // it, and kept: it is the server's log.
        let stderr = child.stderr.take().expect("piped");
        let log = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let kept = std::sync::Arc::clone(&log);
        std::thread::spawn(move || {
            for line in BufReader::new(stderr).lines() {
                let Ok(line) = line else { break };
                kept.lock().expect("not poisoned").push(line);
            }
        });
        Self {
            child,
            lines,
            stdout: Vec::new(),
            log,
        }
    }

    /// The lines of the log so far that contain `text`.
    fn logged(&self, text: &str) -> Vec<String> {
        self.log
            .lock()
            .expect("not poisoned")
            .iter()
            .filter(|line| line.contains(text))
            .cloned()
            .collect()
    }

    /// The join code among the lines printed so far: the line that is one.
    fn printed_code(&self) -> Option<JoinLink> {
        self.stdout
            .iter()
            .find_map(|line| JoinLink::parse_code(line).ok())
    }

    /// Waits for a line of standard output that contains `text`.
    fn line_with(&mut self, text: &str) -> String {
        let deadline = Instant::now() + PROCESS_STEP;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let line = self
                .lines
                .recv_timeout(left)
                .unwrap_or_else(|_| panic!("no line with {text:?} in {:?}", self.stdout));
            self.stdout.push(line.clone());
            if line.contains(text) {
                return line;
            }
        }
    }

    /// Waits until the health endpoint answers.
    fn healthy(&mut self, setup: &Setup) {
        let deadline = Instant::now() + PROCESS_STEP;
        while http::healthcheck(setup.metrics, Duration::from_secs(1)).is_err() {
            if let Ok(Some(status)) = self.child.try_wait() {
                panic!("the server exited: {status}; output {:?}", self.stdout);
            }
            assert!(Instant::now() < deadline, "the server never became healthy");
            std::thread::sleep(Duration::from_millis(50));
        }
        // What it printed meanwhile.
        while let Ok(line) = self.lines.try_recv() {
            self.stdout.push(line);
        }
    }

    /// Stops the process as the module documentation says.
    fn stop(mut self) {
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
                    return;
                }
                assert!(Instant::now() < deadline, "the server did not stop");
                std::thread::sleep(Duration::from_millis(50));
            }
        }
        #[cfg(not(unix))]
        {
            self.child.kill().expect("terminated");
            let _ = self.child.wait();
        }
    }
}

/// A start that must be refused: what the executable said before it
/// exited with a failure. A server that starts after all is stopped, and
/// the test fails.
fn refused_start(setup: &Setup) -> String {
    let mut child = command(&[], &setup.config)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("the executable runs");
    let mut stderr = child.stderr.take().expect("piped");
    let reader = std::thread::spawn(move || {
        let mut text = String::new();
        let _ = stderr.read_to_string(&mut text);
        text
    });
    let deadline = Instant::now() + PROCESS_STEP;
    let status = loop {
        if let Some(status) = child.try_wait().expect("waitable") {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("the server started where it had to refuse");
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    assert!(!status.success(), "a refused start exits with a failure");
    reader.join().expect("the reader ends")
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

/// The join code in `first-join-code.txt`: the line that is one.
fn kept_code(data_dir: &Path) -> Option<JoinLink> {
    let text = std::fs::read_to_string(data_dir.join("first-join-code.txt")).ok()?;
    text.lines()
        .find_map(|line| JoinLink::parse_code(line).ok())
}

/// The secret of a join code.
fn secret(code: &JoinLink) -> JoinCode {
    code.join_code().expect("the code has a secret").clone()
}

fn server_key(data_dir: &Path) -> PublicKey {
    let seed: [u8; 32] = std::fs::read(data_dir.join("identity.key"))
        .expect("the key file")
        .try_into()
        .expect("32 bytes");
    SigningKey::from_seed(&seed).public_key()
}

/// Signs in with `user`, with the secret of a join code when given.
async fn sign_in(
    address: SocketAddr,
    server: &PublicKey,
    user: &SigningKey,
    join: Option<JoinCode>,
) -> (ClientEndpoint, ClientSession) {
    try_sign_in(address, server, user, join)
        .await
        .unwrap_or_else(|refusal| panic!("refused: {refusal:?}"))
}

/// Signs in with `user`, or says why the server refused.
async fn try_sign_in(
    address: SocketAddr,
    server: &PublicKey,
    user: &SigningKey,
    join: Option<JoinCode>,
) -> Result<(ClientEndpoint, ClientSession), Refusal> {
    let endpoint = ClientEndpoint::bind(
        "127.0.0.1:0".parse().expect("an address"),
        ClientConfig::default(),
    )
    .expect("a client socket");
    let check = tokio::time::timeout(
        PROCESS_STEP,
        endpoint.connect(address, &ServerTrust::pinned(*server)),
    )
    .await
    .expect("in time")
    .expect("connected");
    let ServerCheck::Trusted(trusted) = check else {
        panic!("the key is pinned");
    };
    let info = ClientInfo {
        name: "parties-serverd tests".to_owned(),
        version: "2.0.0".to_owned(),
        platform: "loopback".to_owned(),
    };
    let greeted = trusted.hello(&info).await.expect("greeted");
    let login = Login {
        display_name: "Process Owner".to_owned(),
        join: join.map(JoinCredential::Code),
        ..Login::default()
    };
    match greeted.authenticate(user, &login).await.expect("an answer") {
        Authentication::Accepted(session) => Ok((endpoint, *session)),
        Authentication::Refused(refused) => Err(refused.refusal),
    }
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

/// What the server logs about its first join code, by the message: where
/// the code is, and never the code (finding C-11).
const LOGGED_CODE: &str =
    "the join code that makes one was printed to the console and is in this file";

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_executable_gets_its_owner_and_is_stopped_restarted_backed_up_restored_and_reset() {
    let root = TempDir::new("lifecycle");
    let first = setup(&root.0, "server");
    let owner = SigningKey::from_seed(&[11; 32]);

    // The first start: a join code on the console and in a file for the
    // next start, and nowhere else. The log has one line that says where
    // the code is (at the level that is on unless the host says
    // otherwise): logs are shipped and kept where the file is not.
    let mut process = Process::start(&first);
    let notice = process.line_with("no owner yet");
    assert!(notice.contains("becomes its owner"), "{notice}");
    process.line_with("the public address of the configuration");
    process.healthy(&first);
    let code = process.printed_code().expect("the join code is printed");
    let key = server_key(&first.data_dir);
    // The code is all a person needs: where the server is, the hash of
    // its key, and what admits them.
    assert_eq!(code.host().to_string(), "127.0.0.1");
    assert_eq!(code.port(), first.address.port());
    assert!(code.key_hash().matches(&key));
    assert_eq!(
        process
            .stdout
            .iter()
            .filter(|line| JoinLink::parse_code(line).is_ok())
            .count(),
        1,
        "one code, printed once: {:?}",
        process.stdout
    );
    let code_text = code.to_code();
    let logged = process.logged(LOGGED_CODE);
    assert_eq!(logged.len(), 1, "logged once: {logged:?}");
    assert!(logged[0].contains("first-join-code.txt"), "{logged:?}");
    assert!(
        logged[0].contains("INFO"),
        "at the default level: {logged:?}"
    );
    assert!(
        process.logged(code_text.as_str()).is_empty(),
        "the log does not hold the join code"
    );
    assert!(
        process
            .logged(secret(&code).expose_compact().as_str())
            .is_empty(),
        "nor its secret"
    );
    assert_eq!(kept_code(&first.data_dir), Some(code.clone()));

    // While it runs, the offline commands are refused.
    for offline in [
        &["owner", "show"][..],
        &["ban", "list"],
        &["ban", "remove", "1"],
    ] {
        let (ok, _, error) = run(offline, &first.config);
        assert!(!ok, "{offline:?}");
        assert!(error.contains("another parties-server process"), "{error}");
    }
    process.stop();

    // Stopped: the bans are listed and lifted without a connection.
    let (ok, said, error) = run(&["ban", "list"], &first.config);
    assert!(ok, "{error}");
    assert_eq!(said, "no bans\n");
    let (ok, _, error) = run(&["ban", "remove", "1"], &first.config);
    assert!(!ok);
    assert!(error.contains("there is no ban 1"), "{error}");

    // Nobody used it: the next start prints the same code again, and
    // `owner show` says that it is open.
    let (ok, said, error) = run(&["owner", "show"], &first.config);
    assert!(ok, "{error}");
    assert!(said.contains("owner: none"), "{said}");
    assert!(said.contains("first join code: open"), "{said}");
    assert!(
        !said.contains(code_text.as_str()),
        "`owner show` shows no secret"
    );
    let mut process = Process::start(&first);
    process.line_with("the public address of the configuration");
    process.healthy(&first);
    assert_eq!(
        process.printed_code(),
        Some(code.clone()),
        "an unused code survives a restart"
    );
    assert_eq!(process.logged(LOGGED_CODE).len(), 1);
    assert!(process.logged(code_text.as_str()).is_empty());

    // Whoever joins with it becomes the owner.
    let (endpoint, session) = sign_in(first.address, &key, &owner, Some(secret(&code))).await;
    let me = session.accepted.user_id;
    assert_eq!(session.ready.owner_id, me);
    let text = metrics(first.metrics);
    assert!(text.starts_with("HTTP/1.1 200"), "{text}");
    assert!(text.contains("\nparties_sessions 1\n"), "{text}");
    assert!(!text.contains("Process Owner"), "no names in the metrics");
    assert!(!text.contains("127.0.0.1"), "no addresses in the metrics");
    // Used: it admits nobody else, and its file is gone.
    let second = SigningKey::from_seed(&[13; 32]);
    assert_eq!(
        try_sign_in(first.address, &key, &second, Some(secret(&code)))
            .await
            .err(),
        Some(Refusal::JoinRequired)
    );
    drop(session);
    drop(endpoint);
    process.stop();
    assert!(
        !first.data_dir.join("first-join-code.txt").exists(),
        "the file of a used code is removed"
    );

    // Stopped: the owner is in the database.
    let (ok, shown, error) = run(&["owner", "show"], &first.config);
    assert!(ok, "{error}");
    assert!(shown.contains(&format!("owner: member {me}")), "{shown}");

    assert!(said_none(&shown_owner(&first)), "nothing is left to use");

    // Started again: no code is printed or logged, the same owner, a
    // backup while it runs.
    let mut process = Process::start(&first);
    process.healthy(&first);
    assert!(
        process.stdout.iter().all(|line| !line.contains("no owner")),
        "{:?}",
        process.stdout
    );
    assert_eq!(process.printed_code(), None);
    assert!(process.logged(LOGGED_CODE).is_empty());
    assert!(process.logged(code_text.as_str()).is_empty());
    assert!(!first.data_dir.join("first-join-code.txt").exists());
    let (endpoint, session) = sign_in(first.address, &key, &owner, None).await;
    assert_eq!(session.ready.owner_id, me);
    let (ok, backup, error) = run(&["backup"], &first.config);
    assert!(ok, "{error}");
    let backup = PathBuf::from(backup.trim());
    assert!(backup.is_file(), "{}", backup.display());
    drop(session);
    drop(endpoint);
    process.stop();

    // A restore: the backup in a new directory. The database alone is a
    // server that lost its identity key, and a start refuses it: it says
    // what a new key would mean for the members, and makes none.
    let restored = setup(&root.0, "restored");
    std::fs::create_dir_all(&restored.data_dir).expect("made");
    std::fs::copy(&backup, restored.data_dir.join("parties.db")).expect("copied");
    let refusal = refused_start(&restored);
    for said in ["identity.key", "--new-identity", "new join code"] {
        assert!(
            refusal.contains(said),
            "the refusal says {said:?}: {refusal}"
        );
    }
    assert!(!restored.data_dir.join("identity.key").exists());
    // The backup holds the key beside the database: with it put back,
    // the restored server is the same server.
    let backup_key = backup.with_extension("key");
    assert!(backup_key.is_file(), "{}", backup_key.display());
    std::fs::copy(&backup_key, restored.data_dir.join("identity.key")).expect("copied");
    let mut process = Process::start(&restored);
    process.healthy(&restored);
    let (endpoint, session) = sign_in(restored.address, &key, &owner, None).await;
    assert_eq!(
        session.ready.owner_id, me,
        "the restored server has its owner"
    );
    drop(session);
    drop(endpoint);
    process.stop();

    // The host has no copy of the key and says so: the server gets a new
    // identity. Its members are still its members, under a key no client
    // of theirs knows.
    let anew = setup(&root.0, "anew");
    std::fs::create_dir_all(&anew.data_dir).expect("made");
    std::fs::copy(&backup, anew.data_dir.join("parties.db")).expect("copied");
    let mut process = Process::start_with(&anew, &["--new-identity"]);
    process.healthy(&anew);
    let new_key = server_key(&anew.data_dir);
    assert_ne!(new_key, key, "a new identity");
    let (endpoint, session) = sign_in(anew.address, &new_key, &owner, None).await;
    assert_eq!(session.ready.owner_id, me);
    drop(session);
    drop(endpoint);
    process.stop();

    // The owner lost their key: a reset on the host prints the join code
    // that makes the next owner, and the next start prints it again.
    let (ok, said, error) = run(&["owner", "reset"], &first.config);
    assert!(ok, "{error}");
    assert!(said.contains(&format!("member {me}")), "{said}");
    let new_code = said
        .lines()
        .find_map(|line| JoinLink::parse_code(line).ok())
        .expect("the reset prints a join code");
    assert_ne!(new_code, code);
    assert!(new_code.key_hash().matches(&key));
    assert_eq!(kept_code(&first.data_dir), Some(new_code.clone()));
    let heir = SigningKey::from_seed(&[12; 32]);
    let mut process = Process::start(&first);
    process.line_with("the public address of the configuration");
    process.healthy(&first);
    assert_eq!(process.printed_code(), Some(new_code.clone()));
    // The code of before the reset is as dead as a used one.
    assert_eq!(
        try_sign_in(first.address, &key, &heir, Some(secret(&code)))
            .await
            .err(),
        Some(Refusal::JoinRequired)
    );
    let (endpoint, session) = sign_in(first.address, &key, &heir, Some(secret(&new_code))).await;
    assert_eq!(session.ready.owner_id, session.accepted.user_id);
    assert_ne!(session.accepted.user_id, me);
    drop(session);
    drop(endpoint);
    process.stop();
}

/// What `owner show` prints of a stopped server.
fn shown_owner(setup: &Setup) -> String {
    let (ok, shown, error) = run(&["owner", "show"], &setup.config);
    assert!(ok, "{error}");
    shown
}

/// Whether `owner show` says that no first join code is open.
fn said_none(shown: &str) -> bool {
    shown.contains("first join code: none")
}

/// A server whose host did not say where people reach it cannot make a
/// join code. It starts, says so on the console and in the log, and makes
/// none: no code is printed, logged or kept.
#[test]
fn without_a_public_address_the_executable_says_that_it_makes_no_join_code() {
    let root = TempDir::new("no-address");
    let setup = setup_with(&root.0, "server", "");
    let mut process = Process::start(&setup);
    let notice = process.line_with("no public address is configured");
    assert!(notice.contains("no owner yet"), "{notice}");
    let how = process.line_with("[public]");
    assert!(how.contains("PARTIES_PUBLIC_ADDRESS"), "{how}");
    process.healthy(&setup);
    assert_eq!(process.printed_code(), None);
    assert!(process.logged(LOGGED_CODE).is_empty());
    assert_eq!(process.logged("no public address").len(), 1);
    assert!(!setup.data_dir.join("first-join-code.txt").exists());
    process.stop();

    let shown = shown_owner(&setup);
    assert!(shown.contains("owner: none"), "{shown}");
    assert!(shown.contains("public address: none"), "{shown}");
    // `check-config` says the same before anything is started.
    let (ok, described, error) = run(&["check-config"], &setup.config);
    assert!(ok, "{error}");
    assert!(
        described.contains("public address: none: the server makes no join codes"),
        "{described}"
    );
}

/// Where the configuration names the owner, the first start prints the
/// code that says where the server is, without a secret; no later start
/// prints anything, and no code makes an owner.
#[test]
fn with_a_configured_owner_the_first_start_prints_the_address_code_only() {
    let root = TempDir::new("configured");
    let owner = SigningKey::from_seed(&[11; 32]).public_key();
    let setup = setup_with(
        &root.0,
        "server",
        &format!(
            "[public]\naddress = \"voice.example.org\"\nport = 7801\n\n[owner]\nkey = \"{owner}\"\n\n"
        ),
    );
    let mut process = Process::start(&setup);
    process.line_with("and no secret");
    process.healthy(&setup);
    let code = process.printed_code().expect("the address code is printed");
    assert_eq!(code.host().to_string(), "voice.example.org");
    assert_eq!(
        code.port(),
        7801,
        "the public port, not the one it listens on"
    );
    assert!(code.key_hash().matches(&server_key(&setup.data_dir)));
    assert_eq!(code.join_code(), None, "it admits nobody");
    assert!(process.logged(LOGGED_CODE).is_empty());
    assert!(!setup.data_dir.join("first-join-code.txt").exists());
    process.stop();

    let mut process = Process::start(&setup);
    process.healthy(&setup);
    assert_eq!(process.printed_code(), None, "{:?}", process.stdout);
    process.stop();
    let shown = shown_owner(&setup);
    assert!(
        shown.contains("public address: voice.example.org:7801"),
        "{shown}"
    );
    assert!(
        shown.contains(&format!("address code: {}", code.to_code().as_str())),
        "{shown}"
    );
}

/// Finding C-14: `server.toml` in the data directory is the configuration
/// when no `--config` names another. A host who edits it and restarts is
/// not left wondering why nothing changed.
#[test]
fn server_toml_in_the_data_directory_is_read_without_a_flag() {
    let root = TempDir::new("default-config");
    let data_dir = root.0.join("data");
    std::fs::create_dir_all(&data_dir).expect("made");
    let file = data_dir.join("server.toml");
    std::fs::write(
        &file,
        "[listen]\naddresses = [\"127.0.0.1\"]\nport = 7911\n\n[public]\naddress = \"203.0.113.9\"\n",
    )
    .expect("the configuration is written");
    let dir_text = data_dir.to_str().expect("a path");

    let output = bare_command(&["check-config", "--data-dir", dir_text])
        .output()
        .expect("the command runs");
    let described = String::from_utf8_lossy(&output.stdout).into_owned();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        described.contains(&format!("configuration file: {}", file.display())),
        "{described}"
    );
    assert!(described.contains("port 7911"), "{described}");
    assert!(
        described.contains("public address: 203.0.113.9"),
        "{described}"
    );

    // A mistake in that file is an error that names it, not a silent
    // start with the defaults.
    std::fs::write(&file, "[listen]\nprot = 7911\n").expect("written");
    let output = bare_command(&["check-config", "--data-dir", dir_text])
        .output()
        .expect("the command runs");
    assert!(!output.status.success());
    let error = String::from_utf8_lossy(&output.stderr).into_owned();
    assert!(error.contains("server.toml"), "{error}");

    // Without the file the defaults hold, and the output says that no
    // file was read.
    std::fs::remove_file(&file).expect("removed");
    let output = bare_command(&["check-config", "--data-dir", dir_text])
        .output()
        .expect("the command runs");
    let described = String::from_utf8_lossy(&output.stdout).into_owned();
    assert!(output.status.success());
    assert!(
        described.contains("configuration file: none"),
        "{described}"
    );
}
