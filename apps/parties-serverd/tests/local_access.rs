//! Local access as the executable offers it
//! (`docs/rust-rewrite/07-server-management.md` section 7), in process: the
//! code of `parties-server` run by `serve::run_until`, which is `serve::run`
//! with something else than Ctrl-C to stop it.
//!
//! This is where a clean stop is tested on every system: a test cannot send
//! Ctrl-C to a child process on Windows (`tests/process.rs` says why), but
//! it can end `run_until`, and what follows is the code a Ctrl-C runs.
//!
//! Everything is in a temporary directory and on loopback.

use core::net::SocketAddr;
use core::time::Duration;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use parties_identity::{PublicKey, SigningKey};
use parties_server::net::Server;
use parties_serverd::config::{self, Config};
use parties_serverd::data_dir::DataDir;
use parties_serverd::serve::{self, LocalAccessError};

/// The longest a step may take.
const STEP: Duration = Duration::from_secs(30);

struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "parties-serverd-local-{name}-{}",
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

/// A configuration on loopback with its data directory in `root`, read
/// without the environment of whoever runs the tests.
fn configuration(root: &Path) -> Config {
    let port = std::net::UdpSocket::bind("127.0.0.1:0")
        .and_then(|socket| socket.local_addr())
        .expect("a port")
        .port();
    let text = format!(
        "[listen]\naddresses = [\"127.0.0.1\"]\nport = {port}\n\n[log]\nlevel = \"warn\"\n\n[backup]\ninterval_hours = 0\n"
    );
    config::parse(&text, None, |_| None, Some(root.join("data")), None).expect("a configuration")
}

/// What `local-token.txt` says.
struct TokenFile {
    address: SocketAddr,
    key: PublicKey,
    token: String,
}

fn read_token_file(path: &Path) -> TokenFile {
    let text = std::fs::read_to_string(path).expect("the file of the local token");
    let value = |name: &str| {
        text.lines()
            .find_map(|line| line.strip_prefix(&format!("{name} = ")))
            .unwrap_or_else(|| panic!("no {name} in the file"))
            .trim()
            .to_owned()
    };
    TokenFile {
        address: value("address").parse().expect("an address"),
        key: value("server_key").parse().expect("a key"),
        token: value("token"),
    }
}

fn wait_for(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + STEP;
    while !done() {
        assert!(Instant::now() < deadline, "{what}: not in time");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// A server run by `serve::run_until` on a thread of its own.
struct Running {
    stop: tokio::sync::oneshot::Sender<()>,
    thread: std::thread::JoinHandle<Result<(), serve::RunError>>,
}

impl Running {
    fn start(config: &Config) -> Self {
        let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
        let config = config.clone();
        let thread = std::thread::spawn(move || {
            serve::run_until(&config, async {
                let _ = stopped.await;
            })
        });
        Self { stop, thread }
    }

    /// Stops the server the way Ctrl-C does, and waits for it.
    fn stop(self) {
        self.stop.send(()).expect("the server is running");
        self.thread
            .join()
            .expect("the server did not panic")
            .expect("a clean stop");
    }
}

#[test]
fn the_token_is_written_at_every_start_and_removed_at_a_clean_stop() {
    let root = TempDir::new("lifecycle");
    let config = configuration(&root.0);
    let dir = DataDir::new(config.data_dir.clone());
    let file = dir.local_token_file();

    // The first start: the file appears, for the server's account only.
    let running = Running::start(&config);
    wait_for("the file of the local token", || file.is_file());
    let first = read_token_file(&file);
    assert_eq!(
        first.address,
        SocketAddr::from(([127, 0, 0, 1], config.port)),
        "where the server listens on loopback"
    );
    let seed: [u8; 32] = std::fs::read(dir.key_file())
        .expect("the key file")
        .try_into()
        .expect("32 bytes");
    assert_eq!(first.key, SigningKey::from_seed(&seed).public_key());
    assert_eq!(first.token.len(), 64);
    assert!(first.token.bytes().all(|byte| byte.is_ascii_hexdigit()));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = std::fs::metadata(&file)
            .expect("there")
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    #[cfg(windows)]
    {
        let list = parties_serverd::private_file::windows_acl::show(&file).expect("icacls runs");
        assert!(!list.contains("(I)"), "nothing inherited: {list}");
        for broad in ["Everyone", "BUILTIN\\Users", "Authenticated Users"] {
            assert!(!list.contains(broad), "{broad} in {list}");
        }
    }

    // A clean stop removes it.
    running.stop();
    assert!(!file.exists(), "the file is gone after a clean stop");

    // The next start has a token of its own.
    let running = Running::start(&config);
    wait_for("the file of the local token", || file.is_file());
    let second = read_token_file(&file);
    assert_ne!(second.token, first.token, "a new token at every start");
    assert_eq!(second.key, first.key, "the same server");
    running.stop();
    assert!(!file.exists());

    // A run that did not stop cleanly leaves its file. The next start
    // removes it before anything else and writes its own: the old token is
    // in no file and in no server.
    let stale = format!(
        "address = 127.0.0.1:{}\nserver_key = {}\ntoken = {}\n",
        config.port, first.key, first.token
    );
    std::fs::write(&file, &stale).expect("written");
    let running = Running::start(&config);
    wait_for("a new file of the local token", || {
        std::fs::read_to_string(&file).is_ok_and(|text| text != stale && text.contains("token = "))
    });
    let third = read_token_file(&file);
    assert_ne!(third.token, first.token);
    assert_ne!(third.token, second.token);
    running.stop();
    assert!(!file.exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_token_that_cannot_be_written_is_not_accepted() {
    let root = TempDir::new("unwritable");
    let config = configuration(&root.0);
    let opened = serve::open(&config).expect("the data directory opens");
    let dir = opened.dir.clone();
    let server = Server::start(
        opened.world,
        Arc::new(opened.key),
        serve::net_config(&config, &dir),
    )
    .expect("the server starts");
    assert!(!server.has_local_access(), "a server starts without one");

    // Written and restricted: accepted from then on.
    let file = serve::offer_local_access(&server, &dir).expect("local access");
    assert_eq!(file, dir.local_token_file());
    assert!(server.has_local_access());
    let first = read_token_file(&file).token;

    // Offered again (which a start does once): a new token, a new file.
    serve::offer_local_access(&server, &dir).expect("local access");
    assert_ne!(read_token_file(&file).token, first);

    // The file cannot be written: something else stands where it goes.
    serve::end_local_access(&server, &dir);
    assert!(!server.has_local_access());
    assert!(!file.exists());
    std::fs::create_dir(&file).expect("a directory in the way");
    let error = serve::offer_local_access(&server, &dir).expect_err("no local access");
    assert!(matches!(error, LocalAccessError::File(_)), "{error}");
    assert!(
        !server.has_local_access(),
        "a token that is in no file is accepted by no server"
    );
    let said = error.to_string();
    assert!(said.contains("local-token.txt"), "{said}");

    // What the server says when the file cannot be restricted names the
    // file and the reason, and never a token.
    let restricted = LocalAccessError::File(parties_serverd::data_dir::DataError::NotPrivate {
        path: file.clone(),
        problem: "icacls.exe failed: exit code: 5".to_owned(),
    })
    .to_string();
    assert!(restricted.contains("cannot be restricted"), "{restricted}");
    assert!(restricted.contains("was not written"), "{restricted}");

    std::fs::remove_dir(&file).expect("removed");
    let world = tokio::time::timeout(STEP, server.shutdown())
        .await
        .expect("in time")
        .expect("stopped");
    drop(world.into_storage());
    drop(opened.lock);
}
