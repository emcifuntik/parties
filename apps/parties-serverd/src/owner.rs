//! `parties-server owner show` and `owner reset`: the ownership, from the
//! host, against a data directory no server is using
//! (`docs/rust-rewrite/07-server-management.md` section 2).
//!
//! | Command | What it does | Audit |
//! |---|---|---|
//! | `owner show` | Says who owns the server, whether the configuration decides it, and whether the join code that makes an owner is open | Reads only: nothing to audit |
//! | `owner reset` | Takes the ownership away and makes the join code that gives the server its next owner, as at the first start | One entry, a change of owner from the old one to none, with no actor and the reason "owner reset on the host" |
//!
//! Both take the lock of the data directory first ([`DataDir::lock`]), so
//! they refuse to run while a server uses it, and a server refuses to
//! start while they run. A server whose configuration names the owner key
//! (`[owner] key`, `PARTIES_OWNER_KEY`) is not reset: the configuration
//! decides at every start (D-27), so it is changed there.

use core::fmt::Write as _;

use parties_server::net::wall_clock;
use parties_server::{World, WorldError};
use thiserror::Error;
use zeroize::Zeroizing;

use crate::config::Config;
use crate::data_dir::{DataDir, DataError, DataLock};
use crate::serve::{NO_PUBLIC_ADDRESS_NOTICE, first_code_text, world_config};

/// The reason written into the audit entry of a reset.
pub const RESET_REASON: &str = "owner reset on the host";

/// Why an ownership command could not run.
#[derive(Debug, Error)]
pub enum OwnerError {
    /// The data directory: in use, missing, unreadable.
    #[error(transparent)]
    Data(#[from] DataError),
    /// The world could not be loaded from the database.
    #[error("the database cannot be loaded: {0}")]
    World(#[from] WorldError),
    /// The configuration names the owner key.
    #[error(
        "the configuration names the owner key ([owner] key or PARTIES_OWNER_KEY): change the owner there"
    )]
    Configured,
    /// The world refused or failed.
    #[error("the ownership cannot be reset: {0}")]
    Reset(String),
}

/// The data directory, its lock and the world.
type Opened = (DataDir, DataLock, World);

/// Opens the world of the data directory, holding its lock.
fn open(config: &Config) -> Result<Opened, OwnerError> {
    let dir = DataDir::new(config.data_dir.clone());
    if !dir.database().is_file() {
        return Err(DataError::NoDatabase(dir.root().to_path_buf()).into());
    }
    let lock = dir.lock()?;
    let (key, _) = dir.identity()?;
    let now = wall_clock();
    let storage = dir.open_database(now.0)?;
    let world = World::open(storage, world_config(config, &key), now)?;
    Ok((dir, lock, world))
}

/// What `owner show` prints.
///
/// # Errors
///
/// An [`OwnerError`].
pub fn show(config: &Config) -> Result<String, OwnerError> {
    let (_dir, _lock, world) = open(config)?;
    let durable = world.durable();
    let mut text = String::new();
    match durable.owner {
        Some(owner) => {
            let name = durable
                .members
                .get(&owner)
                .map_or("", |member| member.display_name.as_str());
            let _ = writeln!(text, "owner: member {} ({name})", owner.0);
        }
        None => text.push_str("owner: none\n"),
    }
    let _ = writeln!(
        text,
        "decided by: {}",
        if config.owner_key.is_some() {
            "the configuration ([owner] key)"
        } else {
            "the first join code"
        }
    );
    let first_code = match (durable.owner_code.is_some(), durable.owner.is_some()) {
        (true, false) if config.owner_key.is_none() => {
            "open (a start prints it again until it has been used)"
        }
        (false, false) if config.owner_key.is_none() => "none (a start makes one)",
        _ => "none",
    };
    let _ = writeln!(text, "first join code: {first_code}");
    // Where join codes lead, and the code that says only that: no secret.
    match world.join_link(None) {
        Some(code) => {
            let _ = writeln!(text, "public address: {}:{}", code.host(), code.port());
            let _ = writeln!(text, "address code: {}", code.to_code().as_str());
        }
        None => text.push_str(
            "public address: none ([public] address in server.toml): no join code can be made\n",
        ),
    }
    drop(world.into_storage());
    Ok(text)
}

/// What `owner reset` did.
#[derive(Debug)]
pub struct Reset {
    /// The owner there was, if any.
    pub previous: Option<u64>,
    /// What to print: the join code that makes the next owner, or why
    /// there is none yet.
    pub shown: Zeroizing<String>,
}

/// Takes the ownership away and makes the join code that gives the server
/// its next owner. The code is printed, and kept in `first-join-code.txt`
/// (which only the account of the server reads) so that the next start
/// prints the same one. Without a configured public address no code is
/// made here; the next start with one makes it.
///
/// # Errors
///
/// An [`OwnerError`].
pub fn reset(config: &Config) -> Result<Reset, OwnerError> {
    if config.owner_key.is_some() {
        return Err(OwnerError::Configured);
    }
    let (dir, _lock, mut world) = open(config)?;
    let now = wall_clock();
    let (previous, _) = world.reset_owner(RESET_REASON, now);
    let previous = previous.map_err(|error| OwnerError::Reset(error.to_string()))?;
    dir.remove_owner_code()?;
    let shown = if config.public_address.is_some() {
        let (secret, _) = world.issue_owner_code(now);
        let secret = secret.map_err(|error| OwnerError::Reset(error.to_string()))?;
        let code = world
            .join_link(Some(secret))
            .ok_or_else(|| OwnerError::Reset("no public address is configured".to_owned()))?;
        let text = first_code_text(&code);
        // When the file cannot be had, the next start makes another code.
        if let Err(error) = dir.write_owner_code(&text) {
            eprintln!("parties-server: {error}; the next start will make a new join code");
        }
        text
    } else {
        Zeroizing::new(NO_PUBLIC_ADDRESS_NOTICE.to_owned())
    };
    drop(world.into_storage());
    Ok(Reset {
        previous: previous.map(|owner| owner.0),
        shown,
    })
}
