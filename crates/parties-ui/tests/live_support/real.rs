//! The real server, in process: `parties_server::net::Server` over a world
//! in a temporary directory.
//!
//! The scripted servers of this directory answer the way a test tells
//! them. This one answers the way the server does: its world carries out
//! every request (`parties-server`, `world/`), and its network part
//! serves the streams. A test against it shows that the engine and the
//! server agree, not only that the engine agrees with a script.
//!
//! A new server has no owner and admits nobody without a join code. It
//! starts with its first join code, as `parties-server` does at its first
//! start: whoever joins with [`RealServer::first_code`] becomes the owner.

use core::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use parties_identity::{Host, JoinCode, JoinLink, SigningKey};
use parties_server::net::limits::NetLimits;
use parties_server::net::{NetConfig, Server, server_transport, wall_clock};
use parties_server::settings::{PublicAddress, WorldConfig};
use parties_server::{Storage, World};
use parties_transport::CongestionControl;

use super::{key, soon};

/// A directory of its own under the build's directory for test files,
/// removed when dropped.
pub struct TempDir(PathBuf);

impl TempDir {
    pub fn new(name: &str) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!(
            "core-{name}-{}-{}",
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

    /// A path inside the directory.
    pub fn file(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A real server and what a test needs to reach it.
pub struct RealServer {
    pub server: Server,
    pub address: SocketAddr,
    pub key: Arc<SigningKey>,
    /// The secret of the first join code of a server without an owner;
    /// `None` once it has one.
    pub claim: Option<JoinCode>,
    _dir: TempDir,
}

impl RealServer {
    /// Starts a new server with the identity key of `seed`: an empty
    /// world, no owner, and its first join code. The public address it
    /// puts into its join codes is the loopback address it listens on.
    pub fn start(seed: u8) -> Self {
        Self::start_with_limits(seed, NetLimits::default())
    }

    /// The same with other limits than a server starts with: a test
    /// that cannot wait for what a limit is there to slow down.
    pub fn start_with_limits(seed: u8, limits: NetLimits) -> Self {
        Self::open(
            TempDir::new("server"),
            seed,
            limits,
            "127.0.0.1:0".parse().expect("an address"),
        )
    }

    /// Stops the server and starts it again at the same address, over the
    /// same database, with the identity key of `seed`: a party whose key
    /// changed.
    pub async fn restart_with_key(self, seed: u8) -> Self {
        let Self {
            server,
            address,
            _dir: dir,
            ..
        } = self;
        soon(server.shutdown()).await.expect("stopped");
        Self::open(dir, seed, NetLimits::default(), address)
    }

    fn open(dir: TempDir, seed: u8, limits: NetLimits, listen: SocketAddr) -> Self {
        let key = Arc::new(key(seed));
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
        // A server that has an owner already issues no first code.
        let claim = world.issue_owner_code(wall_clock()).0.ok();
        let server = Server::start(
            world,
            Arc::clone(&key),
            NetConfig {
                listen: vec![listen],
                transport: server_transport(CongestionControl::default()),
                limits,
                files_dir: dir.path().join("files"),
                uploads_dir: dir.path().join("tmp"),
                owner_code_file: None,
            },
        )
        .expect("the server starts");
        let address = server.local_addrs()[0];
        Self {
            server,
            address,
            key,
            claim,
            _dir: dir,
        }
    }

    /// The first join code of the server, whole, as the server prints it
    /// at its first start: whoever joins with it becomes the owner.
    pub fn first_code(&self) -> String {
        self.code_with(self.claim.clone()).to_code().to_string()
    }

    /// What a join code of this server holds: its address, its key, and
    /// `secret` if the code lets somebody in.
    pub fn code_with(&self, secret: Option<JoinCode>) -> JoinLink {
        JoinLink::new(
            Host::parse(&self.address.ip().to_string()).expect("a host"),
            self.address.port(),
            secret,
            self.key.public_key(),
        )
        .expect("a join code")
    }

    /// What a join code of the server holds, with or without the secret
    /// that lets somebody in.
    pub fn link(&self, secret: Option<&str>) -> JoinLink {
        self.code_with(secret.map(|secret| secret.parse().expect("the secret of a join code")))
    }

    /// Stops the server.
    pub async fn shutdown(self) {
        soon(self.server.shutdown()).await.expect("stopped");
    }
}
