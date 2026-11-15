//! Running the server: the data directory, the world, the network part,
//! and a graceful stop.

use core::fmt::Write as _;
use core::net::SocketAddr;
use core::time::Duration;
use std::io::IsTerminal as _;
use std::path::PathBuf;
use std::sync::Arc;

use parties_identity::SigningKey;
use parties_server::local::{self, LocalAccess, LocalToken};
use parties_server::net::limits::NetLimits;
use parties_server::net::{NetConfig, NetError, Server, server_transport, wall_clock};
use parties_server::settings::WorldConfig;
use parties_server::{World, WorldError};
use thiserror::Error;
use zeroize::Zeroizing;

use crate::backup;
use crate::config::{Config, LogFormat, LogLevel};
use crate::data_dir::{DataDir, DataError, DataLock};

/// Why the server could not run.
#[derive(Debug, Error)]
pub enum RunError {
    /// The data directory.
    #[error(transparent)]
    Data(#[from] DataError),
    /// The world could not be loaded from the database.
    #[error("the database cannot be loaded: {0}")]
    World(#[from] WorldError),
    /// The ownership claim could not be issued.
    #[error("the ownership claim cannot be issued: {0}")]
    Claim(String),
    /// The runtime could not be made.
    #[error("the runtime cannot start: {0}")]
    Runtime(std::io::Error),
    /// The network part.
    #[error(transparent)]
    Net(#[from] NetError),
    /// The metrics listener could not be bound.
    #[error("the metrics listener cannot listen on {address}: {source}")]
    Metrics {
        /// `[metrics] listen`.
        address: SocketAddr,
        /// Why.
        source: std::io::Error,
    },
}

/// Starts logging to standard error. Log lines never carry message text,
/// tokens or keys: the server does not log them anywhere.
pub fn init_logging(config: &Config) {
    let level = match config.log_level {
        LogLevel::Error => tracing::Level::ERROR,
        LogLevel::Warn => tracing::Level::WARN,
        LogLevel::Info => tracing::Level::INFO,
        LogLevel::Debug => tracing::Level::DEBUG,
        LogLevel::Trace => tracing::Level::TRACE,
    };
    let builder = tracing_subscriber::fmt()
        .with_max_level(level)
        // Colours for a person at a terminal; a file or a service
        // manager that keeps the output gets plain text.
        .with_ansi(std::io::stderr().is_terminal())
        .with_writer(std::io::stderr);
    // A second subscriber (in tests) is not an error worth stopping for.
    let _ = match config.log_format {
        LogFormat::Text => builder.try_init(),
        LogFormat::Json => builder.json().try_init(),
    };
}

/// The world's configuration from the bootstrap file.
#[must_use]
pub fn world_config(config: &Config, key: &SigningKey) -> WorldConfig {
    let mut world = WorldConfig::new(key.public_key());
    world.owner_key = config.owner_key;
    world.max_sessions = config.max_connections;
    world.max_unauthenticated = config.max_unauthenticated;
    world.max_file_storage = config.max_file_storage_gb.saturating_mul(1024);
    world.listen_addresses = config.addresses.iter().map(ToString::to_string).collect();
    world.port = config.port;
    world
}

/// The network part's configuration.
#[must_use]
pub fn net_config(config: &Config, dir: &DataDir) -> NetConfig {
    NetConfig {
        listen: config
            .addresses
            .iter()
            .map(|&address| SocketAddr::new(address, config.port))
            .collect(),
        transport: server_transport(config.congestion),
        limits: NetLimits {
            max_unauthenticated: config.max_unauthenticated,
            ..NetLimits::default()
        },
        files_dir: dir.files(),
        uploads_dir: dir.uploads(),
        claim_file: Some(dir.claim_file()),
    }
}

/// A server ready to be started.
pub struct Opened {
    /// The data directory.
    pub dir: DataDir,
    /// The lock of the data directory, held while the server runs.
    pub lock: DataLock,
    /// The server's identity key.
    pub key: SigningKey,
    /// The key was made now: this is the first start.
    pub first_start: bool,
    /// The world, from the database.
    pub world: World,
    /// The open ownership claim, when the server has no owner and the
    /// configuration names none.
    pub claim: Option<Zeroizing<[u8; 32]>>,
}

/// The data directory ready, the world open; and the claim token when
/// the server has no owner and the configuration names none.
///
/// # Errors
///
/// A [`RunError`].
pub fn open(config: &Config) -> Result<Opened, RunError> {
    let dir = DataDir::new(config.data_dir.clone());
    dir.prepare()?;
    let lock = dir.lock()?;
    // The local token of a run that did not stop cleanly: no server
    // accepts it any more, and its file goes before anything else.
    dir.remove_local_token()?;
    let (key, first_start) = dir.identity()?;
    let now = wall_clock();
    let storage = dir.open_database(now.0)?;
    let mut world = World::open(storage, world_config(config, &key), now)?;
    let claim = if world.has_owner() || config.owner_key.is_some() {
        dir.remove_claim()?;
        None
    } else if let Some(token) = dir
        .read_claim()
        .as_deref()
        .and_then(|text| claim_token(text))
        .filter(|token| world.owner_claim_is_open(token.as_slice(), now))
    {
        // The claim of the last start, or of `owner reset`, is still open:
        // the token the operator has keeps working.
        Some(token)
    } else {
        let (token, _) = world.issue_owner_claim(now);
        let token = token.map_err(|error| RunError::Claim(error.to_string()))?;
        Some(Zeroizing::new(token))
    };
    Ok(Opened {
        dir,
        lock,
        key,
        first_start,
        world,
        claim,
    })
}

fn hex(bytes: &[u8]) -> Zeroizing<String> {
    let mut text = Zeroizing::new(String::with_capacity(bytes.len() * 2));
    for byte in bytes {
        let _ = write!(text, "{byte:02x}");
    }
    text
}

/// The token of a claim text: its one line of 64 hexadecimal digits.
#[must_use]
pub fn claim_token(text: &str) -> Option<Zeroizing<[u8; 32]>> {
    let line = text
        .lines()
        .map(str::trim)
        .find(|line| line.len() == 64 && line.bytes().all(|byte| byte.is_ascii_hexdigit()))?;
    let mut token = Zeroizing::new([0_u8; 32]);
    for (byte, pair) in token.iter_mut().zip(line.as_bytes().chunks_exact(2)) {
        let pair = core::str::from_utf8(pair).ok()?;
        *byte = u8::from_str_radix(pair, 16).ok()?;
    }
    Some(token)
}

/// What the operator is shown at a start without an owner; also the
/// content of `owner-claim.txt`.
#[must_use]
pub fn claim_text(key: &SigningKey, port: u16, token: &[u8; 32]) -> Zeroizing<String> {
    let token = hex(token);
    Zeroizing::new(format!(
        "This server has no owner yet.\n\
         Server fingerprint: {fingerprint}\n\
         Join link (put the server's host name in place of HOST): parties://HOST:{port}#k={key}\n\
         One-time ownership claim token (valid for 24 hours, admits its bearer once as the owner):\n\
         {token}\n",
        fingerprint = key.fingerprint(),
        key = key.public_key(),
        token = token.as_str(),
    ))
}

/// What the console is shown of an open claim. On a terminal, the claim
/// itself. Anywhere else (a pipe, a file, a container's or a service's
/// log, which keep what they are given), everything but the token, and
/// where the token is: `owner-claim.txt`, readable by the server's account
/// only.
#[must_use]
pub fn show_claim(
    text: &Zeroizing<String>,
    dir: &DataDir,
    key: &SigningKey,
    port: u16,
    terminal: bool,
) -> Zeroizing<String> {
    if terminal {
        return text.clone();
    }
    Zeroizing::new(format!(
        "This server has no owner yet.\n\
         Server fingerprint: {fingerprint}\n\
         Join link (put the server's host name in place of HOST): parties://HOST:{port}#k={key}\n\
         The one-time ownership claim token is in {path} (valid for 24 hours, admits its bearer once as the owner).\n\
         It is not printed here because standard output is not a terminal, and logs keep what is printed.\n",
        fingerprint = key.fingerprint(),
        key = key.public_key(),
        path = dir.claim_file().display(),
    ))
}

/// Why a running server offers no local access.
#[derive(Debug, Error)]
pub enum LocalAccessError {
    /// The server listens on no address a client on this host reaches over
    /// loopback.
    #[error("the server listens on no loopback address")]
    NoLoopback,
    /// There were no random bytes for a token.
    #[error(transparent)]
    Token(#[from] local::NoRandomness),
    /// The file of the token could not be written, or could not be
    /// restricted to the server's account.
    #[error(transparent)]
    File(#[from] DataError),
}

/// Makes the local token of this run, writes it to `local-token.txt` in
/// the data directory, readable by the server's account only, and tells
/// the server to accept it (`docs/rust-rewrite/07-server-management.md`
/// section 7). Returns where the file is.
///
/// The order matters: the server accepts the token only once its file is
/// written and restricted. When that fails there is no file and no token
/// is accepted: the server runs without local access, and the caller says
/// so.
///
/// The token is 32 random bytes, new at every call; the server keeps it
/// in memory only. Nothing of it is logged or printed.
///
/// # Errors
///
/// A [`LocalAccessError`]; the server accepts no local token then.
pub fn offer_local_access(server: &Server, dir: &DataDir) -> Result<PathBuf, LocalAccessError> {
    server.set_local_access(None);
    let address =
        local::loopback_address(&server.local_addrs()).ok_or(LocalAccessError::NoLoopback)?;
    let token = LocalToken::generate()?;
    let text = local::file_text(address, server.public_key(), &token);
    dir.write_local_token(&text)?;
    server.set_local_access(Some(LocalAccess::new(&token)));
    Ok(dir.local_token_file())
}

/// Ends local access: the server accepts no local token any more, and the
/// file of the token is removed. Part of a clean stop.
pub fn end_local_access(server: &Server, dir: &DataDir) {
    server.set_local_access(None);
    if let Err(error) = dir.remove_local_token() {
        tracing::warn!(%error, "the file of the local token cannot be removed");
    }
}

/// Serves until Ctrl-C or `SIGTERM`.
///
/// # Errors
///
/// A [`RunError`].
pub fn run(config: &Config) -> Result<(), RunError> {
    run_until(config, stopped())
}

/// Serves until `stop` completes, then stops cleanly: what [`run`] does
/// when Ctrl-C or `SIGTERM` arrives.
///
/// # Errors
///
/// A [`RunError`].
pub fn run_until(config: &Config, stop: impl Future<Output = ()>) -> Result<(), RunError> {
    let Opened {
        dir,
        lock,
        key,
        first_start,
        world,
        claim,
    } = open(config)?;
    if first_start {
        tracing::info!(directory = %dir.root().display(), "a new server identity was made");
    }
    if let Some(token) = &claim {
        let text = claim_text(&key, config.port, token);
        dir.write_claim(&text)?;
        // The console, not the log: the token is a credential, and only a
        // terminal is sure not to keep it.
        let shown = show_claim(
            &text,
            &dir,
            &key,
            config.port,
            std::io::stdout().is_terminal(),
        );
        println!("{}", shown.as_str());
    } else if first_start {
        println!(
            "Server fingerprint: {}\nJoin link (put the server's host name in place of HOST): parties://HOST:{}#k={}",
            key.fingerprint(),
            config.port,
            key.public_key()
        );
    }
    drop(claim);

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .thread_name("parties-net")
        .build()
        .map_err(RunError::Runtime)?;
    let result = runtime.block_on(async {
        // Bound before the server starts, so that a port in use stops
        // nothing that runs.
        let metrics = match config.metrics_listen {
            Some(address) => Some(
                tokio::net::TcpListener::bind(address)
                    .await
                    .map_err(|source| RunError::Metrics { address, source })?,
            ),
            None => None,
        };
        let server = Arc::new(Server::start(
            world,
            Arc::new(key),
            net_config(config, &dir),
        )?);
        for address in server.local_addrs() {
            tracing::info!(%address, "listening");
        }
        // The path of the file and why there is none are logged; the token
        // never is.
        match offer_local_access(&server, &dir) {
            Ok(file) => tracing::info!(
                file = %file.display(),
                "local access is on: `partiesctl --local` on this host manages the server"
            ),
            Err(error) => tracing::warn!(
                %error,
                "local access is off: no local token was written, and `partiesctl --local` cannot be used"
            ),
        }
        let mut tasks = Vec::new();
        if config.backup_interval_hours > 0 {
            let interval = Duration::from_secs(u64::from(config.backup_interval_hours) * 3600);
            let keep = usize::try_from(config.backup_keep).unwrap_or(usize::MAX);
            tasks.push(tokio::spawn(backup::schedule(dir.clone(), interval, keep)));
        }
        if let Some(listener) = metrics {
            if let Ok(address) = listener.local_addr() {
                tracing::info!(%address, "metrics listening");
            }
            tasks.push(tokio::spawn(crate::http::serve(
                listener,
                Arc::clone(&server),
            )));
        }
        stop.await;
        tracing::info!("stopping: closing every session");
        // First of all: from here on no local token is accepted, and its
        // file is gone.
        end_local_access(&server, &dir);
        for task in &tasks {
            task.abort();
        }
        for task in tasks {
            let _ = task.await;
        }
        // The tasks held the only other handles.
        let Ok(server) = Arc::try_unwrap(server) else {
            return Err(RunError::Net(NetError::WorldThread));
        };
        let world = server.shutdown().await?;
        // Closing the database checkpoints its write-ahead log.
        drop(world.into_storage());
        tracing::info!("stopped");
        Ok(())
    });
    drop(lock);
    result
}

/// Waits for Ctrl-C, or `SIGTERM` on Unix.
async fn stopped() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        if let Ok(mut term) = signal(SignalKind::terminate()) {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {}
                _ = term.recv() => {}
            }
            return;
        }
    }
    if tokio::signal::ctrl_c().await.is_err() {
        // No way to hear Ctrl-C: wait forever rather than stop at once.
        std::future::pending::<()>().await;
    }
}
