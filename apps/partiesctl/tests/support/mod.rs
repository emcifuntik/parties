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

use parties_identity::{Host, JoinLink, SigningKey};
use parties_server::net::limits::NetLimits;
use parties_server::net::{NetConfig, Server, server_transport, wall_clock};
use parties_server::settings::{PublicAddress, WorldConfig};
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
    /// The join code the server prints at its first start, as it prints
    /// it: whoever joins with it becomes the owner.
    pub first_code: String,
    pub dir: TempDir,
}

impl TestServer {
    /// Starts a new server: an empty world, no owner, and the join code
    /// that makes one. Its host configured the loopback address as the
    /// server's public one.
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
        let mut config = WorldConfig::new(key.public_key());
        config.public_address = Some(PublicAddress {
            host: Host::parse("127.0.0.1").expect("a host"),
            port: None,
        });
        let mut world = World::open(storage, config, wall_clock()).expect("the world opens");
        let (secret, _) = world.issue_owner_code(wall_clock());
        let secret = secret.expect("a join code for the owner");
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
            owner_code_file: None,
        };
        let server = {
            let _inside = runtime.enter();
            Server::start(world, Arc::clone(&key), config).expect("the server starts")
        };
        let address = server.local_addrs()[0];
        let first_code = JoinLink::new(
            Host::from_ip(address.ip()).expect("an address of one host"),
            address.port(),
            Some(secret),
            key.public_key(),
        )
        .expect("a port above zero")
        .to_code()
        .as_str()
        .to_owned();
        Self {
            runtime,
            server: Some(server),
            address,
            key,
            first_code,
            dir,
        }
    }

    /// A join code that names this server and has `secret` as its secret:
    /// one nobody made.
    pub fn code_with(&self, secret: &str) -> String {
        JoinLink::new(
            Host::from_ip(self.address.ip()).expect("an address of one host"),
            self.address.port(),
            Some(secret.parse().expect("a secret")),
            self.key.public_key(),
        )
        .expect("a port above zero")
        .to_code()
        .as_str()
        .to_owned()
    }

    /// The link to the server with its key: the trust anchor.
    pub fn link(&self) -> String {
        format!(
            "parties://{}#h={}",
            self.address,
            parties_identity::KeyHash::of(&self.key.public_key())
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

/// A new identity joins with the join code the server printed at its
/// first start, on standard input, and owns the server from then on.
/// Returns it with its user id.
pub fn owner_of(server: &TestServer, dir: &TempDir) -> (Actor, String) {
    let owner = Actor::new(dir, "owner");
    let status = owner
        .run_stdin(
            &server.link(),
            &[
                "--join-code-stdin",
                "--display-name",
                "Mila",
                "status",
                "--json",
            ],
            &format!("{}\n", server.first_code),
        )
        .ok()
        .json();
    assert_eq!(status["session"]["is_owner"], true);
    let id = text(&status["session"]["user_id"]);
    (owner, id)
}

/// Makes a join code as `owner` and has a new identity join with it. The
/// code travels on standard input. Returns the identity and its user id.
pub fn join(server: &TestServer, dir: &TempDir, owner: &Actor, name: &str) -> (Actor, String) {
    let created = owner.json(&server.link(), &["joincode", "create", "--label", name]);
    let code = text(&created["code"]);
    let actor = Actor::new(dir, name);
    let status = actor
        .run_stdin(
            &server.link(),
            &[
                "--join-code-stdin",
                "--display-name",
                name,
                "status",
                "--json",
            ],
            &format!("{code}\n"),
        )
        .ok()
        .json();
    let id = text(&status["session"]["user_id"]);
    (actor, id)
}
