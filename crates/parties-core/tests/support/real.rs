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
//! starts with the join code that makes its bearer the owner, as
//! `parties-server` does at its first start: [`RealServer::first_code`] is
//! the whole code, [`RealServer::owner_code`] its secret. The host of the
//! server configured the loopback address as its public one, so the join
//! codes it makes lead to it.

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
    /// The secret of the join code that makes its bearer the owner.
    owner_code: JoinCode,
    _dir: TempDir,
}

/// The secret of a whole join code, as `CreateJoinCode` answers one: what
/// a sign-in presents.
pub fn secret(whole: &str) -> JoinCode {
    JoinLink::parse_code(whole)
        .expect("a whole join code")
        .join_code()
        .expect("the code has a secret")
        .clone()
}

impl RealServer {
    /// Starts a new server with the identity key of `seed`: an empty
    /// world, no owner, and the join code that makes one.
    pub fn start(seed: u8) -> Self {
        Self::start_at(seed, "127.0.0.1:0".parse().expect("an address"))
    }

    /// The same, listening on `listen` only.
    pub fn start_at(seed: u8, listen: SocketAddr) -> Self {
        Self::start_with(seed, listen, NetLimits::default())
    }

    /// The same, with limits of the test's: a wait a test does not have
    /// the time for, made short.
    pub fn start_with_limits(seed: u8, limits: NetLimits) -> Self {
        Self::start_with(seed, "127.0.0.1:0".parse().expect("an address"), limits)
    }

    fn start_with(seed: u8, listen: SocketAddr, limits: NetLimits) -> Self {
        let dir = TempDir::new("server");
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
        // Reached where it listens: the port is the one it is given.
        config.public_address = Some(PublicAddress {
            host: Host::from_ip(listen.ip()).expect("an address of one host"),
            port: None,
        });
        let mut world = World::open(storage, config, wall_clock()).expect("the world opens");
        let (secret, _) = world.issue_owner_code(wall_clock());
        let owner_code = secret.expect("a join code for the owner");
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
            owner_code,
            _dir: dir,
        }
    }

    /// The secret of the join code that makes its bearer the owner, as a
    /// sign-in presents it.
    pub fn owner_code(&self) -> JoinCode {
        self.owner_code.clone()
    }

    /// The join code a new server prints at its first start, whole: where
    /// the server is, its key, and the secret that makes its bearer the
    /// owner.
    pub fn first_code(&self) -> JoinLink {
        JoinLink::new(
            Host::from_ip(self.address.ip()).expect("an address of one host"),
            self.address.port(),
            Some(self.owner_code()),
            self.key.public_key(),
        )
        .expect("a port above zero")
    }

    /// A join link to the server, with or without the secret of a join
    /// code.
    pub fn link(&self, code: Option<&str>) -> JoinLink {
        let code = code.map_or_else(String::new, |code| format!("/j/{code}"));
        format!(
            "parties://{}{code}#h={}",
            self.address,
            parties_identity::KeyHash::of(&self.key.public_key())
        )
        .parse()
        .expect("a join link")
    }

    /// Stops the server.
    pub async fn shutdown(self) {
        soon(self.server.shutdown()).await.expect("stopped");
    }

    /// Stops the server and reads the cache key its database holds: what
    /// it gave every session that signed in.
    pub async fn shutdown_reading_cache_key(self) -> Vec<u8> {
        let world = soon(self.server.shutdown()).await.expect("stopped");
        world
            .storage()
            .picture_cache_key()
            .expect("the database is readable")
            .expect("a server has a cache key from its first start")
            .expose()
            .to_vec()
    }
}
