//! The `parties-server` executable as a process: started on a temporary
//! data directory and loopback ports, claimed through what its first start
//! prints, stopped, started again, backed up, restored, and reset.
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

use parties_identity::{PublicKey, SigningKey};
use parties_serverd::http;
use parties_transport::handshake::client::{
    Authentication, ClientInfo, JoinCredential, Login, OwnerClaimToken, ServerCheck,
};
use parties_transport::{ClientConfig, ClientEndpoint, ClientSession, ServerTrust};

/// The longest a process may take to start, answer or stop.
const PROCESS_STEP: Duration = Duration::from_secs(30);

/// The variables the server reads; the test's own environment must not
/// change what it does.
const ENVIRONMENT: [&str; 5] = [
    "PARTIES_PORT",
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

fn setup(root: &Path, name: &str) -> Setup {
    let data_dir = root.join(name);
    let port = free_udp_port();
    let metrics_port = free_tcp_port();
    // A literal TOML string: no escapes in a Windows path.
    let text = format!(
        "[listen]\naddresses = [\"127.0.0.1\"]\nport = {port}\n\n[storage]\ndata_dir = '{}'\n\n[log]\nlevel = \"warn\"\n\n[backup]\ninterval_hours = 0\n\n[metrics]\nlisten = \"127.0.0.1:{metrics_port}\"\n",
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
    let mut command = Command::new(env!("CARGO_BIN_EXE_parties-server"));
    command
        .args(args)
        .arg("--config")
        .arg(config)
        .stdin(Stdio::null());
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

/// A running server process, its standard output line by line.
struct Process {
    child: Child,
    lines: mpsc::Receiver<String>,
    stdout: Vec<String>,
}

impl Process {
    fn start(setup: &Setup) -> Self {
        let mut child = command(&[], &setup.config)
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
        // Standard error is drained so that the server never blocks on it.
        let mut stderr = child.stderr.take().expect("piped");
        std::thread::spawn(move || {
            let mut sink = Vec::new();
            let _ = stderr.read_to_end(&mut sink);
        });
        Self {
            child,
            lines,
            stdout: Vec::new(),
        }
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

impl Drop for Process {
    fn drop(&mut self) {
        // A test that failed leaves no server behind.
        if matches!(self.child.try_wait(), Ok(None)) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

/// The server key and the token of `owner-claim.txt`.
fn read_claim(data_dir: &Path) -> (PublicKey, [u8; 32], String) {
    let text = std::fs::read_to_string(data_dir.join("owner-claim.txt")).expect("the claim file");
    let key = text
        .split("#k=")
        .nth(1)
        .and_then(|rest| rest.split_whitespace().next())
        .and_then(|key| key.parse().ok())
        .expect("the server key in the join link");
    let hex = text
        .lines()
        .map(str::trim)
        .find(|line| line.len() == 64 && line.bytes().all(|b| b.is_ascii_hexdigit()))
        .expect("the token")
        .to_owned();
    let mut token = [0_u8; 32];
    for (index, byte) in token.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&hex[index * 2..index * 2 + 2], 16).expect("hex");
    }
    (key, token, hex)
}

fn server_key(data_dir: &Path) -> PublicKey {
    let seed: [u8; 32] = std::fs::read(data_dir.join("identity.key"))
        .expect("the key file")
        .try_into()
        .expect("32 bytes");
    SigningKey::from_seed(&seed).public_key()
}

/// Signs in with `user`, with the claim when given.
async fn sign_in(
    address: SocketAddr,
    server: &PublicKey,
    user: &SigningKey,
    claim: Option<[u8; 32]>,
) -> (ClientEndpoint, ClientSession) {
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
        join: claim.map(|token| JoinCredential::OwnerClaim(OwnerClaimToken::new(token))),
        ..Login::default()
    };
    match greeted.authenticate(user, &login).await.expect("an answer") {
        Authentication::Accepted(session) => (endpoint, *session),
        Authentication::Refused(refused) => panic!("refused: {:?}", refused.refusal),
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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_executable_is_claimed_stopped_restarted_backed_up_restored_and_reset() {
    let root = TempDir::new("lifecycle");
    let first = setup(&root.0, "server");
    let owner = SigningKey::from_seed(&[11; 32]);

    // The first start: the claim is in the file, and only its place is
    // printed, standard output being a pipe.
    let mut process = Process::start(&first);
    let notice = process.line_with("claim token is in");
    assert!(notice.contains("owner-claim.txt"), "{notice}");
    process.healthy(&first);
    let (key, token, hex) = read_claim(&first.data_dir);
    assert_eq!(key, server_key(&first.data_dir));
    assert!(
        process.stdout.iter().all(|line| !line.contains(&hex)),
        "the token is not printed to a pipe"
    );

    // While it runs, the offline commands are refused.
    let (ok, _, error) = run(&["owner", "show"], &first.config);
    assert!(!ok);
    assert!(error.contains("another parties-server process"), "{error}");

    // The claim makes its bearer the owner.
    let (endpoint, session) = sign_in(first.address, &key, &owner, Some(token)).await;
    let me = session.accepted.user_id;
    assert_eq!(session.ready.owner_id, me);
    let text = metrics(first.metrics);
    assert!(text.starts_with("HTTP/1.1 200"), "{text}");
    assert!(text.contains("\nparties_sessions 1\n"), "{text}");
    assert!(!text.contains("Process Owner"), "no names in the metrics");
    assert!(!text.contains("127.0.0.1"), "no addresses in the metrics");
    drop(session);
    drop(endpoint);
    process.stop();
    assert!(
        !first.data_dir.join("owner-claim.txt").exists(),
        "a spent claim is removed"
    );

    // Stopped: the owner is in the database.
    let (ok, shown, error) = run(&["owner", "show"], &first.config);
    assert!(ok, "{error}");
    assert!(shown.contains(&format!("owner: member {me}")), "{shown}");

    // Started again: no claim, the same owner, a backup while it runs.
    let mut process = Process::start(&first);
    process.healthy(&first);
    assert!(
        process.stdout.iter().all(|line| !line.contains("no owner")),
        "{:?}",
        process.stdout
    );
    let (endpoint, session) = sign_in(first.address, &key, &owner, None).await;
    assert_eq!(session.ready.owner_id, me);
    let (ok, backup, error) = run(&["backup"], &first.config);
    assert!(ok, "{error}");
    let backup = PathBuf::from(backup.trim());
    assert!(backup.is_file(), "{}", backup.display());
    drop(session);
    drop(endpoint);
    process.stop();

    // A restore: the backup and the identity key in a new directory.
    let restored = setup(&root.0, "restored");
    std::fs::create_dir_all(&restored.data_dir).expect("made");
    std::fs::copy(&backup, restored.data_dir.join("parties.db")).expect("copied");
    std::fs::copy(
        first.data_dir.join("identity.key"),
        restored.data_dir.join("identity.key"),
    )
    .expect("copied");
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

    // The owner lost their key: a reset on the host opens a new claim.
    let (ok, said, error) = run(&["owner", "reset"], &first.config);
    assert!(ok, "{error}");
    assert!(said.contains(&format!("member {me}")), "{said}");
    assert!(said.contains("claim token is in"), "{said}");
    let (_, new_token, new_hex) = read_claim(&first.data_dir);
    assert!(
        !said.contains(&new_hex),
        "the token is not printed to a pipe"
    );
    let heir = SigningKey::from_seed(&[12; 32]);
    let mut process = Process::start(&first);
    process.healthy(&first);
    let (endpoint, session) = sign_in(first.address, &key, &heir, Some(new_token)).await;
    assert_eq!(session.ready.owner_id, session.accepted.user_id);
    assert_ne!(session.accepted.user_id, me);
    drop(session);
    drop(endpoint);
    process.stop();
}
