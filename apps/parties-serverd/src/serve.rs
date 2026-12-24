//! Running the server: the data directory, the world, the network part,
//! and a graceful stop.

use core::net::SocketAddr;
use core::time::Duration;
use std::io::IsTerminal as _;
use std::path::PathBuf;
use std::sync::Arc;

use parties_identity::{JoinCode, JoinLink, SigningKey};
use parties_server::local::{self, LocalAccess, LocalToken};
use parties_server::net::limits::NetLimits;
use parties_server::net::{NetConfig, NetError, Server, server_transport, wall_clock};
use parties_server::settings::{PublicAddress, WorldConfig};
use parties_server::{World, WorldError};
use thiserror::Error;
use tracing_subscriber::fmt::MakeWriter;
use zeroize::Zeroizing;

use crate::backup;
use crate::config::{Config, LogFormat, LogLevel};
use crate::crash_reports;
use crate::data_dir::{DataDir, DataError, DataLock, Database};
use crate::log_file::LogFile;

/// Why the server could not run.
#[derive(Debug, Error)]
pub enum RunError {
    /// The data directory.
    #[error(transparent)]
    Data(#[from] DataError),
    /// The world could not be loaded from the database.
    #[error("the database cannot be loaded: {0}")]
    World(#[from] WorldError),
    /// The join code for the first owner could not be made.
    #[error("the first join code cannot be made: {0}")]
    FirstCode(String),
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
/// tokens, keys or join codes. The join code of a server without an owner
/// is no exception: it goes to the console and to `first-join-code.txt`,
/// and the log gets one line that says where it is (finding C-11 of
/// `docs/architecture/14-conflicts-review.md`, which takes back the
/// exception of decision D-34: logs are shipped and kept where the code
/// must not be).
pub fn init_logging(config: &Config) {
    // Colours for a person at a terminal; a file or a service manager that
    // keeps the output gets plain text.
    log_to(config, std::io::stderr, std::io::stderr().is_terminal());
}

/// [`init_logging`], into a file: for a server without a console.
pub fn init_file_logging(config: &Config, file: LogFile) {
    log_to(config, std::sync::Mutex::new(file), false);
}

fn log_to<W>(config: &Config, writer: W, colours: bool)
where
    W: for<'writer> MakeWriter<'writer> + Send + Sync + 'static,
{
    let level = match config.log_level {
        LogLevel::Error => tracing::Level::ERROR,
        LogLevel::Warn => tracing::Level::WARN,
        LogLevel::Info => tracing::Level::INFO,
        LogLevel::Debug => tracing::Level::DEBUG,
        LogLevel::Trace => tracing::Level::TRACE,
    };
    let builder = tracing_subscriber::fmt()
        .with_max_level(level)
        .with_ansi(colours)
        .with_writer(writer);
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
    world.public_address = config.public_address.clone().map(|host| PublicAddress {
        host,
        port: config.public_port,
    });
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
            max_new_identities_per_address: config.max_new_identities_per_address,
            always_retry: config.always_retry,
            ..NetLimits::default()
        },
        files_dir: dir.files(),
        uploads_dir: dir.uploads(),
        owner_code_file: Some(dir.owner_code_file()),
    }
}

/// How a server without an owner stands with the join code that makes one.
#[derive(Debug)]
pub enum FirstCode {
    /// The server has an owner, or its configuration names one: there is
    /// no such code.
    NotNeeded,
    /// The server has no owner, and no public address is configured: a
    /// join code would not say where the server is, so none is made.
    NoPublicAddress,
    /// The code. Whoever joins with it becomes the owner.
    Code(JoinLink),
}

/// A server ready to be started.
pub struct Opened {
    /// The data directory.
    pub dir: DataDir,
    /// The lock of the data directory, held while the server runs.
    pub lock: DataLock,
    /// The server's identity key, from the database.
    pub key: SigningKey,
    /// The database was made now, and with it the key: this is the first
    /// start.
    pub first_start: bool,
    /// The world, from the database.
    pub world: World,
    /// The join code that makes its bearer the owner, when the server has
    /// no owner and the configuration names none.
    pub first_code: FirstCode,
}

/// The data directory ready, the world open; and the join code for the
/// first owner when the server has no owner and the configuration names
/// none: the code of the last start when nobody has used it, a new one
/// otherwise.
///
/// # Errors
///
/// A [`RunError`].
pub fn open(config: &Config) -> Result<Opened, RunError> {
    let dir = DataDir::new(config.data_dir.clone());
    dir.prepare()?;
    let lock = dir.lock()?;
    // As early as the directory is this process's alone.
    crash_reports::start(config, &dir);
    // The local token of a run that did not stop cleanly: no server
    // accepts it any more, and its file goes before anything else.
    dir.remove_local_token()?;
    let now = wall_clock();
    let Database {
        storage,
        key,
        created: first_start,
    } = dir.open_database(now.0)?;
    let mut world = World::open(storage, world_config(config, &key), now)?;
    let first_code = first_code(&dir, &mut world, config)?;
    Ok(Opened {
        dir,
        lock,
        key,
        first_start,
        world,
        first_code,
    })
}

/// Settles the join code for the first owner at a start: see [`open`].
fn first_code(dir: &DataDir, world: &mut World, config: &Config) -> Result<FirstCode, RunError> {
    // The owner key of the configuration counts while it is in effect:
    // one that `owner reset` set aside names nobody, and the first join
    // code decides again.
    if world.has_owner() || world.owner_key_in_effect().is_some() {
        dir.remove_owner_code()?;
        return Ok(FirstCode::NotNeeded);
    }
    if config.public_address.is_none() {
        return Ok(FirstCode::NoPublicAddress);
    }
    // The code of the last start, or of `owner reset`, when nobody has
    // used it: the code the operator already holds keeps working, and is
    // printed again.
    let kept = dir
        .read_owner_code()
        .as_deref()
        .and_then(|text| kept_secret(text))
        .filter(|secret| world.owner_code_is_open(secret));
    let secret = match kept {
        Some(secret) => secret,
        None => {
            let (secret, _) = world.issue_owner_code(wall_clock());
            secret.map_err(|error| RunError::FirstCode(error.to_string()))?
        }
    };
    // With the address of this start: the host may have changed it.
    world
        .join_link(Some(secret))
        .map(FirstCode::Code)
        .ok_or_else(|| RunError::FirstCode("no public address is configured".to_owned()))
}

/// The secret of the join code in the text of `first-join-code.txt`: the
/// line that is a join code.
#[must_use]
pub fn kept_secret(text: &str) -> Option<JoinCode> {
    text.lines()
        .filter_map(|line| JoinLink::parse_code(line).ok())
        .find_map(|code| code.join_code().cloned())
}

/// What the operator is shown at a start without an owner; also the
/// content of `first-join-code.txt`.
#[must_use]
pub fn first_code_text(code: &JoinLink) -> Zeroizing<String> {
    Zeroizing::new(format!(
        "This server has no owner yet. Whoever joins with this join code becomes its owner:\n\
         \n\
         {code}\n\
         \n\
         Paste it into \"Add a party\" in Parties. It works once. It is printed at every start until it has been used.\n\
         It leads to {host}:{port}, the public address of the configuration.\n",
        code = code.to_code().as_str(),
        host = code.host(),
        port = code.port(),
    ))
}

/// What the operator is told at a start without an owner and without a
/// public address.
pub const NO_PUBLIC_ADDRESS_NOTICE: &str = "This server has no owner yet, and it cannot make the join code that would give it one: no public address is configured.\n\
     Set `address` under `[public]` in server.toml (or PARTIES_PUBLIC_ADDRESS) to the address people reach this server at, and start it again.";

/// What the operator of a server with a configured owner is shown at its
/// first start: the code that says where the server is and which key it
/// has, by the key's hash. It is no secret and admits nobody: the owner, whose key the
/// configuration names, needs nothing else to get in.
#[must_use]
pub fn address_code_text(code: &JoinLink) -> String {
    format!(
        "The owner of this server is the key the configuration names. To add the server in Parties, paste this code into \"Add a party\":\n\
         \n\
         {code}\n\
         \n\
         It holds the server's address ({host}:{port}) and the hash of its key, and no secret: it lets in the owner and members, nobody else.\n",
        code = code.to_code().as_str(),
        host = code.host(),
        port = code.port(),
    )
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
/// the server to accept it (`docs/architecture/07-server-management.md`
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

/// Says at a start how people get in: the join code for the first owner,
/// on the console and once in the log; or why there is none.
fn announce(dir: &DataDir, world: &World, first_code: &FirstCode, first_start: bool) {
    match first_code {
        FirstCode::Code(code) => {
            let text = first_code_text(code);
            // Kept for the next start, where only the account of the
            // server reads it. When that cannot be had, the code of this
            // start still works, and the next start makes another.
            if let Err(error) = dir.write_owner_code(&text) {
                tracing::warn!(
                    %error,
                    "the first join code is not kept for the next start, which will make a new one"
                );
            }
            println!("{}", text.as_str());
            tracing::info!(
                file = %dir.owner_code_file().display(),
                "this server has no owner yet: the join code that makes one was printed to the console and is in this file"
            );
        }
        FirstCode::NoPublicAddress => {
            println!("{NO_PUBLIC_ADDRESS_NOTICE}");
            tracing::warn!(
                "no owner and no public address: no join code can be made; set `address` under `[public]` in server.toml"
            );
        }
        FirstCode::NotNeeded => match world.join_link(None) {
            Some(code) if first_start => println!("{}", address_code_text(&code)),
            Some(_) => {}
            None => tracing::warn!(
                "no public address is configured: members cannot make join codes; set `address` under `[public]` in server.toml"
            ),
        },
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
    run_reporting(config, stop, || {})
}

/// [`run_until`], and calls `serving` once the server listens: for a
/// service manager that wants to know.
///
/// # Errors
///
/// A [`RunError`].
pub fn run_reporting(
    config: &Config,
    stop: impl Future<Output = ()>,
    serving: impl FnOnce(),
) -> Result<(), RunError> {
    let Opened {
        dir,
        lock,
        key,
        first_start,
        world,
        first_code,
    } = open(config)?;
    match &config.file {
        Some(file) => tracing::info!(file = %file.display(), "configuration read"),
        None => tracing::info!(
            "no configuration file: the defaults and the environment apply (server.toml in the data directory is read when there is one)"
        ),
    }
    if first_start {
        tracing::info!(directory = %dir.root().display(), "a new server was made, with a new identity key");
    }
    // What the start has to say about the configuration and the stored
    // settings: one line each.
    for notice in world.start_notices() {
        tracing::warn!("{notice}");
    }
    announce(&dir, &world, &first_code, first_start);
    drop(first_code);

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
        serving();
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
