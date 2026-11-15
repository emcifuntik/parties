//! The real server in process, and `partiesctl` driven against it.
//!
//! [`TestServer`] is `parties_server::net::Server` over a world in a
//! temporary directory, on a loopback port the operating system picks: a
//! new server with no owner and an open ownership claim, as
//! `parties-server` is at its first start. It runs on a runtime of its
//! own, so a test calls [`partiesctl::run`] from a plain thread, the way
//! the executable does.
//!
//! Nothing here touches the user's files: every key file, every file of
//! known servers and every database lives under the build's directory for
//! test files, and the environment a run sees is the one the test hands
//! it.

// Every test binary uses a different part of this module.
#![allow(dead_code)]

use core::net::SocketAddr;
use core::time::Duration;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use parties_identity::SigningKey;
use parties_server::net::limits::NetLimits;
use parties_server::net::{NetConfig, Server, server_transport, wall_clock};
use parties_server::settings::WorldConfig;
use parties_server::{Storage, World};
use parties_store::Keystore;
use parties_transport::CongestionControl;

/// A directory of its own under the build's directory for test files,
/// removed when dropped.
pub struct TempDir(PathBuf);

impl TempDir {
    pub fn new(name: &str) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!(
            "ctl-{name}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("a temporary directory");
        Self(path)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    /// A path inside the directory, as text.
    pub fn file(&self, name: &str) -> String {
        self.0
            .join(name)
            .to_str()
            .expect("a path that is text")
            .to_owned()
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A real server and what a test needs to reach it.
pub struct TestServer {
    runtime: tokio::runtime::Runtime,
    server: Option<Server>,
    pub address: SocketAddr,
    pub key: Arc<SigningKey>,
    /// The ownership claim token, as the server prints it: 64 hex digits.
    pub claim: String,
    pub dir: TempDir,
}

impl TestServer {
    /// Starts a new server: an empty world, no owner, an open claim.
    pub fn start() -> Self {
        let dir = TempDir::new("server");
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("a runtime");
        let key = Arc::new(SigningKey::generate());
        let mut storage =
            Storage::open(&dir.path().join("parties.db")).expect("the database opens");
        if !storage
            .pending_migrations()
            .expect("the schema version is readable")
            .is_empty()
        {
            storage.migrate().expect("the database migrates");
        }
        let mut world = World::open(storage, WorldConfig::new(key.public_key()), wall_clock())
            .expect("the world opens");
        let (token, _) = world.issue_owner_claim(wall_clock());
        let token = token.expect("a claim");
        let claim: String = token.iter().map(|byte| format!("{byte:02x}")).collect();
        let config = NetConfig {
            listen: vec!["127.0.0.1:0".parse().expect("an address")],
            transport: server_transport(CongestionControl::default()),
            // A refused sign-in must not slow the next attempt of a test
            // down.
            limits: NetLimits {
                auth_backoff_base: Duration::from_millis(1),
                auth_backoff_max: Duration::from_millis(1),
                ..NetLimits::default()
            },
            files_dir: dir.path().join("files"),
            uploads_dir: dir.path().join("tmp"),
            claim_file: None,
        };
        let server = {
            let _inside = runtime.enter();
            Server::start(world, Arc::clone(&key), config).expect("the server starts")
        };
        let address = server.local_addrs()[0];
        Self {
            runtime,
            server: Some(server),
            address,
            key,
            claim,
            dir,
        }
    }

    /// The link to the server with its key: the trust anchor.
    pub fn link(&self) -> String {
        format!("parties://{}#k={}", self.address, self.key.public_key())
    }

    /// The link with a join code in it.
    pub fn join_link(&self, code: &str) -> String {
        format!(
            "parties://{}/j/{code}#k={}",
            self.address,
            self.key.public_key()
        )
    }

    /// The address alone: no key vouches for the server.
    pub fn bare(&self) -> String {
        self.address.to_string()
    }

    /// Offers local access with the code of the `parties-server`
    /// executable: a new local token in `local-token.txt` of the server's
    /// directory, which the server accepts from then on. Returns that
    /// directory, the "data directory" of this server, as text.
    pub fn offer_local_access(&self) -> String {
        let server = self.server.as_ref().expect("the server runs");
        let dir = parties_serverd::data_dir::DataDir::new(self.dir.path().to_path_buf());
        parties_serverd::serve::offer_local_access(server, &dir).expect("local access");
        self.dir
            .path()
            .to_str()
            .expect("a path that is text")
            .to_owned()
    }

    /// The metrics of the server, as its `/metrics` would give them.
    pub fn metrics(&self) -> String {
        self.server
            .as_ref()
            .expect("the server runs")
            .metrics_text()
    }

    /// The text of `owner-claim.txt`, as `parties-server` writes it.
    pub fn claim_file_text(&self) -> String {
        format!(
            "This server has no owner yet.\n\
             Server fingerprint: {}\n\
             Join link (put the server's host name in place of HOST): parties://HOST:{}#k={}\n\
             One-time ownership claim token (valid for 24 hours, admits its bearer once as the owner):\n\
             {}\n",
            self.key.fingerprint(),
            self.address.port(),
            self.key.public_key(),
            self.claim,
        )
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        if let Some(server) = self.server.take() {
            let stopped = self.runtime.block_on(async {
                tokio::time::timeout(Duration::from_secs(10), server.shutdown()).await
            });
            // A test that already failed must not fail again here.
            if !std::thread::panicking() {
                assert!(
                    matches!(stopped, Ok(Ok(_))),
                    "the server stops in time and cleanly"
                );
            }
        }
    }
}

/// What one run of the program produced.
#[derive(Debug)]
pub struct Outcome {
    pub code: u8,
    pub stdout: String,
    pub stderr: String,
}

impl Outcome {
    /// The JSON object of standard output.
    pub fn json(&self) -> serde_json::Value {
        assert_eq!(self.code, 0, "the run failed: {}", self.stderr);
        assert_eq!(
            self.stdout.lines().count(),
            1,
            "one JSON object on one line: {:?}",
            self.stdout
        );
        serde_json::from_str(&self.stdout).expect("standard output is JSON")
    }

    /// The JSON object of standard error: `{"error": {...}}`.
    pub fn error(&self) -> serde_json::Value {
        assert_eq!(self.stdout, "", "a failed run prints no result");
        let line = self
            .stderr
            .lines()
            .rfind(|line| line.starts_with('{'))
            .unwrap_or_else(|| panic!("no JSON error in {:?}", self.stderr));
        let value: serde_json::Value = serde_json::from_str(line).expect("the error is JSON");
        assert_eq!(value["error"]["exit_code"], self.code);
        value["error"].clone()
    }

    #[track_caller]
    pub fn ok(self) -> Self {
        assert_eq!(
            self.code, 0,
            "stdout: {}\nstderr: {}",
            self.stdout, self.stderr
        );
        self
    }

    #[track_caller]
    pub fn failed(self, code: u8) -> Self {
        assert_eq!(
            self.code, code,
            "stdout: {}\nstderr: {}",
            self.stdout, self.stderr
        );
        self
    }
}

/// Runs the program in process, with the environment of `env`, `stdin` as
/// standard input, and no keystore of the operating system.
pub fn run_with(
    args: &[&str],
    stdin: &str,
    env: &BTreeMap<&str, String>,
    keystore: Option<Arc<dyn Keystore>>,
) -> Outcome {
    let env = |name: &str| env.get(name).cloned();
    let keystore = move || {
        keystore
            .clone()
            .ok_or_else(|| "no keystore in this test".to_owned())
    };
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let code = partiesctl::run(
        core::iter::once("partiesctl").chain(args.iter().copied()),
        &mut partiesctl::Io {
            env: &env,
            stdin: &mut stdin.as_bytes(),
            stdout: &mut stdout,
            stderr: &mut stderr,
            keystore: &keystore,
        },
    );
    Outcome {
        code,
        stdout: String::from_utf8(stdout).expect("standard output is text"),
        stderr: String::from_utf8(stderr).expect("standard error is text"),
    }
}

/// An identity of a test: a key file, and a file of known servers of its
/// own.
pub struct Actor {
    pub key_file: String,
    pub known: String,
    pub public_key: String,
}

impl Actor {
    /// Makes a new identity with `identity new`.
    pub fn new(dir: &TempDir, name: &str) -> Self {
        let key_file = dir.file(&format!("{name}.key"));
        let made = run_with(
            &["identity", "new", &key_file, "--json"],
            "",
            &BTreeMap::new(),
            None,
        )
        .ok();
        let public_key = made.json()["identity"]["public_key"]
            .as_str()
            .expect("a key")
            .to_owned();
        Self {
            key_file,
            known: dir.file(&format!("{name}.known")),
            public_key,
        }
    }

    /// Runs a command as this identity against `server` (a link or an
    /// address), with `stdin` as standard input.
    pub fn run_stdin(&self, server: &str, args: &[&str], stdin: &str) -> Outcome {
        let mut all = vec![
            "--server",
            server,
            "--identity",
            &self.key_file,
            "--known-servers",
            &self.known,
            "--timeout",
            "20s",
        ];
        all.extend_from_slice(args);
        run_with(&all, stdin, &BTreeMap::new(), None)
    }

    pub fn run(&self, server: &str, args: &[&str]) -> Outcome {
        self.run_stdin(server, args, "")
    }

    /// Runs a command with `--json` and returns the object it printed.
    #[track_caller]
    pub fn json(&self, server: &str, args: &[&str]) -> serde_json::Value {
        let mut all = args.to_vec();
        all.push("--json");
        self.run(server, &all).ok().json()
    }
}

/// The text of a JSON string value.
#[track_caller]
pub fn text(value: &serde_json::Value) -> String {
    value
        .as_str()
        .unwrap_or_else(|| panic!("{value} is not a string"))
        .to_owned()
}
