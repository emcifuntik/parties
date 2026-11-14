//! `parties-server owner show` and `owner reset`: the ownership, from the
//! host, against a data directory no server is using
//! (`docs/rust-rewrite/07-server-management.md` section 2).
//!
//! | Command | What it does | Audit |
//! |---|---|---|
//! | `owner show` | Says who owns the server, whether the configuration decides it, and whether a claim is open | Reads only: nothing to audit |
//! | `owner reset` | Takes the ownership away and opens a new one-time claim, as at the first start | One entry, a change of owner from the old one to none, with no actor and the reason "owner reset on the host" |
//!
//! Both take the lock of the data directory first ([`DataDir::lock`]), so
//! they refuse to run while a server uses it, and a server refuses to
//! start while they run. A server whose configuration names the owner key
//! (`[owner] key`, `PARTIES_OWNER_KEY`) is not reset: the configuration
//! decides at every start (D-27), so it is changed there.

use core::fmt::Write as _;

use parties_identity::SigningKey;
use parties_server::net::wall_clock;
use parties_server::{World, WorldError};
use thiserror::Error;
use zeroize::Zeroizing;

use crate::config::Config;
use crate::data_dir::{DataDir, DataError, DataLock};
use crate::serve::{claim_text, show_claim, world_config};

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

/// The data directory, its lock, the server key and the world.
type Opened = (DataDir, DataLock, SigningKey, World);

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
    Ok((dir, lock, key, world))
}

/// What `owner show` prints.
///
/// # Errors
///
/// An [`OwnerError`].
pub fn show(config: &Config) -> Result<String, OwnerError> {
    let (_dir, _lock, _key, world) = open(config)?;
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
            "the claim"
        }
    );
    let now = wall_clock();
    let claim = match durable.claim.as_ref() {
        Some(claim) if claim.expires_at > now => "open",
        Some(_) => "expired (a start issues a new one)",
        None => "none",
    };
    let _ = writeln!(text, "claim: {claim}");
    drop(world.into_storage());
    Ok(text)
}

/// What `owner reset` did.
#[derive(Debug)]
pub struct Reset {
    /// The owner there was, if any.
    pub previous: Option<u64>,
    /// What to print: the claim, or where it is.
    pub shown: Zeroizing<String>,
}

/// Takes the ownership away and opens a new claim, written to
/// `owner-claim.txt`.
///
/// # Errors
///
/// An [`OwnerError`].
pub fn reset(config: &Config, terminal: bool) -> Result<Reset, OwnerError> {
    if config.owner_key.is_some() {
        return Err(OwnerError::Configured);
    }
    let (dir, _lock, key, mut world) = open(config)?;
    let now = wall_clock();
    let (previous, _) = world.reset_owner(RESET_REASON, now);
    let previous = previous.map_err(|error| OwnerError::Reset(error.to_string()))?;
    let (token, _) = world.issue_owner_claim(now);
    let token = Zeroizing::new(token.map_err(|error| OwnerError::Reset(error.to_string()))?);
    let text = claim_text(&key, config.port, &token);
    dir.write_claim(&text)?;
    drop(world.into_storage());
    Ok(Reset {
        previous: previous.map(|owner| owner.0),
        shown: show_claim(&text, &dir, &key, config.port, terminal),
    })
}
