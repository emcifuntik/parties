//! `parties-server ban list` and `ban remove <id>`: the bans, from the
//! host, against a data directory no server is using
//! (`docs/rust-rewrite/07-server-management.md` section 2).
//!
//! | Command | What it does | Audit |
//! |---|---|---|
//! | `ban list` | Prints every ban the database holds: its id, who or which addresses it names, when it ends, why | Reads only: nothing to audit |
//! | `ban remove <id>` | Lifts the ban, as `UnbanMember` does | One entry, the lifting of the ban, with no actor and the reason "ban removed on the host" |
//!
//! Lifting a ban otherwise takes a connection to the server, and a ban can
//! be what keeps everybody who may lift it from connecting. These two need
//! no connection: whoever has the files of the server can always undo a
//! ban. They take the lock of the data directory first
//! ([`DataDir::lock`]), as the `owner` commands do, so they refuse to run
//! while a server uses it.
//!
//! The list shows what a moderator is not shown: the address a member was
//! banned with. It is in the database the host can read anyway, and it is
//! what tells the host which ban keeps an address out.

use core::fmt::Write as _;

use parties_server::ids::BanId;
use parties_server::model::Ban;
use parties_server::net::wall_clock;
use parties_server::{World, WorldError};
use thiserror::Error;

use crate::config::Config;
use crate::data_dir::{DataDir, DataError, DataLock};
use crate::serve::world_config;

/// The reason written into the audit entry of a ban lifted here.
pub const REMOVE_REASON: &str = "ban removed on the host";

/// Why a ban command could not run.
#[derive(Debug, Error)]
pub enum BanError {
    /// The data directory: in use, missing, unreadable, without its key.
    #[error(transparent)]
    Data(#[from] DataError),
    /// The world could not be loaded from the database.
    #[error("the database cannot be loaded: {0}")]
    World(#[from] WorldError),
    /// There is no ban with this id.
    #[error("there is no ban {0}: `parties-server ban list` shows the bans there are")]
    NoSuchBan(u64),
    /// The world refused or failed.
    #[error("the ban cannot be removed: {0}")]
    Remove(String),
}

/// The data directory, its lock and the world.
type Opened = (DataDir, DataLock, World);

/// Opens the world of the data directory, holding its lock.
fn open(config: &Config) -> Result<Opened, BanError> {
    let dir = DataDir::new(config.data_dir.clone());
    if !dir.database().is_file() {
        return Err(DataError::NoDatabase(dir.root().to_path_buf()).into());
    }
    let lock = dir.lock()?;
    // An offline command makes no key.
    let (key, _) = dir.identity(false)?;
    let now = wall_clock();
    let storage = dir.open_database(now.0)?;
    let world = World::open(storage, world_config(config, &key), now)?;
    Ok((dir, lock, world))
}

/// One ban as a line of `ban list`. `now_ms` is the time in milliseconds
/// since the Unix epoch.
fn line(ban: &Ban, now_ms: u64) -> String {
    let mut text = format!("{}", ban.id);
    if let Some(user) = ban.user {
        let _ = write!(text, "  member {} ({})", user.0, ban.display_name);
    }
    if let Some(range) = &ban.address_range {
        let _ = write!(text, "  addresses {range}");
    }
    if let Some(range) = &ban.member_address {
        let _ = write!(text, "  the member's address {range}");
    }
    match ban.expires_at {
        None => text.push_str("  for good"),
        Some(end) if end.0 <= now_ms => {
            let _ = write!(text, "  ended ({} ms since the Unix epoch)", end.0);
        }
        Some(end) => {
            let _ = write!(text, "  until {} ms since the Unix epoch", end.0);
        }
    }
    match ban.actor {
        Some(actor) => {
            let _ = write!(text, "  by member {}", actor.0);
        }
        None => text.push_str("  by the host"),
    }
    if !ban.reason.is_empty() {
        // On one line, whatever the reason holds.
        let reason: String = ban
            .reason
            .chars()
            .map(|c| if c.is_control() { ' ' } else { c })
            .collect();
        let _ = write!(text, "  reason: {reason}");
    }
    text
}

/// What `ban list` prints: one line for each ban, in the order of their
/// ids, which is the order they were made in.
///
/// # Errors
///
/// A [`BanError`].
pub fn list(config: &Config) -> Result<String, BanError> {
    let (_dir, _lock, world) = open(config)?;
    let now = wall_clock();
    let mut text = String::new();
    for ban in world.durable().bans.values() {
        text.push_str(&line(ban, now.0));
        text.push('\n');
    }
    if text.is_empty() {
        text.push_str("no bans\n");
    }
    drop(world.into_storage());
    Ok(text)
}

/// Lifts the ban `id`; the line `ban list` showed for it.
///
/// # Errors
///
/// [`BanError::NoSuchBan`] when there is none with this id, otherwise a
/// [`BanError`].
pub fn remove(config: &Config, id: u64) -> Result<String, BanError> {
    let (_dir, _lock, mut world) = open(config)?;
    let now = wall_clock();
    let Some(removed) = world
        .durable()
        .bans
        .get(&BanId(id))
        .map(|ban| line(ban, now.0))
    else {
        return Err(BanError::NoSuchBan(id));
    };
    let (result, _) = world.unban(BanId(id), REMOVE_REASON, now);
    result.map_err(|error| BanError::Remove(error.to_string()))?;
    drop(world.into_storage());
    Ok(removed)
}
