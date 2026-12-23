//! Backups of the server (`docs/architecture/07-server-management.md`
//! section 11): the database, copied with SQLite's online backup, into
//! `backups/`, on a schedule while the server runs (`[backup]` of
//! `server.toml`) and on demand (`parties-server backup`).
//!
//! | File | Made by | Removed |
//! |---|---|---|
//! | `scheduled-<ms>.db` | The schedule | The oldest beyond `[backup] keep` |
//! | `manual-<ms>.db` | `parties-server backup` | Never by the server |
//! | `parties-v<n>-<ms>.db` | The start before a migration | Never by the server |
//!
//! `<ms>` is the time of the copy in milliseconds since the Unix epoch,
//! zero-padded to 20 digits, so that the names sort by time. A copy is
//! written to a `.partial` name and renamed when it is complete: a file
//! with the final name is always a whole database.
//!
//! A backup is the database and nothing else, and the database holds the
//! server's identity key (decision D-38): a backup brings the server back
//! as the server its members know, and whoever holds a backup holds the
//! key. Every copy is owner-only before a byte is written to it, in a
//! `backups/` that is owner-only too ([`crate::data_dir`]).
//!
//! # Restoring
//!
//! 1. Stop the server.
//! 2. Move `parties.db`, `parties.db-wal` and `parties.db-shm` aside.
//! 3. Copy the backup's `.db` file to `parties.db` in the data directory.
//! 4. Start the server. A backup made by an older build is migrated as any
//!    old database is, after a copy of its own.
//!
//! The files under `files/` are not in the database; a restore of the
//! database alone leaves attachments the restored messages do not name,
//! and the retention task removes them in time.

use core::time::Duration;
use std::fs;
use std::path::{Path, PathBuf};

use parties_server::Storage;
use parties_server::net::wall_clock;

use crate::data_dir::{DataDir, DataError};

/// The prefix of a scheduled backup.
pub const SCHEDULED_PREFIX: &str = "scheduled-";

/// The prefix of a backup made by `parties-server backup`.
pub const MANUAL_PREFIX: &str = "manual-";

/// The most entries of `backups/` looked at when the scheduled backups are
/// counted; a directory with more is not pruned beyond them.
pub const MAX_BACKUP_SCAN: usize = 10_000;

/// The name of a backup made at `now_ms`.
#[must_use]
pub fn backup_name(prefix: &str, now_ms: u64) -> String {
    format!("{prefix}{now_ms:020}.db")
}

/// Copies the database of `dir` into `backups/` under `prefix`; the path of
/// the copy. The server may be running: the copy is made with SQLite's
/// online backup, as of one transaction. The copy holds the server's
/// identity key, as the database does.
///
/// # Errors
///
/// [`DataError::NoDatabase`] when there is no database,
/// [`DataError::Database`] when the copy fails, [`DataError::Io`] when a
/// file cannot be written or renamed into place.
pub fn backup_now(dir: &DataDir, prefix: &str, now_ms: u64) -> Result<PathBuf, DataError> {
    let source = dir.database();
    if !source.is_file() {
        return Err(DataError::NoDatabase(dir.root().to_path_buf()));
    }
    dir.prepare()?;
    // The files SQLite opens beside the database are owner-only before it
    // writes to them, also when no server runs.
    dir.protect_database()?;
    let backups = dir.backups();
    let target = backups.join(backup_name(prefix, now_ms));
    if target.exists() {
        return Err(DataError::Io {
            path: target,
            source: std::io::ErrorKind::AlreadyExists.into(),
        });
    }
    let partial = target.with_extension("db.partial");
    // A partial copy left by a crash is not a backup.
    let _ = fs::remove_file(&partial);
    // Made owner-only and empty first: SQLite takes an empty file as a new
    // database and writes the copy into it.
    dir.create_private(&partial)?;
    if let Err(source) = Storage::backup_file(&source, &partial) {
        let _ = fs::remove_file(&partial);
        return Err(DataError::Database {
            path: dir.database(),
            source,
        });
    }
    fs::rename(&partial, &target).map_err(|source| DataError::Io {
        path: target.clone(),
        source,
    })?;
    Ok(target)
}

/// Removes the oldest scheduled backups of `backups` beyond `keep`; how
/// many were removed. Other files are left alone.
///
/// # Errors
///
/// [`DataError::Io`] when the directory cannot be read or a file cannot be
/// removed.
pub fn prune(backups: &Path, keep: usize) -> Result<usize, DataError> {
    let io = |source| DataError::Io {
        path: backups.to_path_buf(),
        source,
    };
    let mut scheduled: Vec<PathBuf> = Vec::new();
    for entry in fs::read_dir(backups).map_err(io)?.take(MAX_BACKUP_SCAN) {
        let entry = entry.map_err(io)?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if is_scheduled(name) {
            scheduled.push(entry.path());
        }
    }
    // The names sort by time.
    scheduled.sort();
    let excess = scheduled.len().saturating_sub(keep);
    for path in scheduled.iter().take(excess) {
        fs::remove_file(path).map_err(|source| DataError::Io {
            path: path.clone(),
            source,
        })?;
    }
    Ok(excess)
}

/// Whether `name` is a whole scheduled backup.
fn is_scheduled(name: &str) -> bool {
    name.strip_prefix(SCHEDULED_PREFIX)
        .and_then(|rest| rest.strip_suffix(".db"))
        .is_some_and(|digits| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
}

/// Makes a scheduled backup every `interval` and keeps the newest `keep`.
/// Runs until its task is dropped; a failure is logged and the next round
/// tries again.
pub async fn schedule(dir: DataDir, interval: Duration, keep: usize) {
    let mut ticks = tokio::time::interval_at(tokio::time::Instant::now() + interval, interval);
    ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        ticks.tick().await;
        let round = {
            let dir = dir.clone();
            tokio::task::spawn_blocking(move || {
                let path = backup_now(&dir, SCHEDULED_PREFIX, wall_clock().0)?;
                let removed = prune(&dir.backups(), keep)?;
                Ok::<_, DataError>((path, removed))
            })
        };
        match round.await {
            Ok(Ok((path, removed))) => tracing::info!(
                backup = %path.file_name().map(|name| name.to_string_lossy()).unwrap_or_default(),
                removed,
                "database backed up"
            ),
            Ok(Err(error)) => tracing::error!(%error, "the scheduled backup failed"),
            Err(error) => tracing::error!(%error, "the scheduled backup did not finish"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Temp(PathBuf);

    impl Temp {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "parties-serverd-backup-{name}-{}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&path);
            Self(path)
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn names_sort_by_time_and_only_scheduled_ones_are_pruned() {
        assert!(backup_name(SCHEDULED_PREFIX, 9) < backup_name(SCHEDULED_PREFIX, 10));
        assert!(is_scheduled(&backup_name(SCHEDULED_PREFIX, 1)));
        assert!(!is_scheduled(&backup_name(MANUAL_PREFIX, 1)));
        assert!(!is_scheduled("scheduled-00000000000000000001.db.partial"));
        assert!(!is_scheduled("scheduled-.db"));

        let temp = Temp::new("prune");
        fs::create_dir_all(&temp.0).expect("made");
        for ms in [5, 1, 3, 2, 4] {
            fs::write(temp.0.join(backup_name(SCHEDULED_PREFIX, ms)), b"x").expect("written");
        }
        fs::write(temp.0.join(backup_name(MANUAL_PREFIX, 0)), b"x").expect("written");
        fs::write(temp.0.join("parties-v1-0.db"), b"x").expect("written");
        assert_eq!(prune(&temp.0, 2).expect("pruned"), 3);
        let mut left: Vec<String> = fs::read_dir(&temp.0)
            .expect("there")
            .map(|entry| {
                entry
                    .expect("an entry")
                    .file_name()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        left.sort();
        assert_eq!(
            left,
            [
                backup_name(MANUAL_PREFIX, 0),
                "parties-v1-0.db".to_owned(),
                backup_name(SCHEDULED_PREFIX, 4),
                backup_name(SCHEDULED_PREFIX, 5),
            ]
        );
        assert_eq!(prune(&temp.0, 2).expect("pruned"), 0);
    }

    #[test]
    fn a_backup_is_a_whole_database_that_opens() {
        let temp = Temp::new("copy");
        let dir = DataDir::new(temp.0.clone());
        dir.prepare().expect("made");
        assert!(matches!(
            backup_now(&dir, MANUAL_PREFIX, 1),
            Err(DataError::NoDatabase(_))
        ));
        // A database held open by a writer, as a running server holds it.
        let database = dir.open_database(1).expect("opened");
        let path = backup_now(&dir, MANUAL_PREFIX, 2).expect("copied");
        assert!(path.ends_with(backup_name(MANUAL_PREFIX, 2)));
        let copy = Storage::open(&path).expect("the copy opens");
        assert_eq!(
            copy.schema_version().expect("readable"),
            database.storage.schema_version().expect("readable")
        );
        assert!(copy.pending_migrations().expect("readable").is_empty());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = fs::metadata(&path).expect("there").permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        #[cfg(windows)]
        {
            let list = crate::data_dir::windows_acl::show(&path).expect("icacls runs");
            assert!(!list.contains("(I)"), "{list}");
        }
        // The same name twice is refused rather than overwritten.
        assert!(backup_now(&dir, MANUAL_PREFIX, 2).is_err());
    }

    /// What C-7 was about, and decision D-38 settles: the backup alone
    /// brings the server back as the server its members know. A backup
    /// copied into an empty directory, as the restore steps say, starts
    /// with the key the server had.
    #[test]
    fn a_backup_restores_the_server_with_its_identity() {
        let temp = Temp::new("restore");
        let dir = DataDir::new(temp.0.join("old"));
        dir.prepare().expect("made");
        let key = dir.open_database(1).expect("opened").key.public_key();
        let backup = backup_now(&dir, MANUAL_PREFIX, 2).expect("copied");

        let restored = DataDir::new(temp.0.join("new"));
        restored.prepare().expect("made");
        fs::copy(&backup, restored.database()).expect("the database is put back");
        let again = restored.open_database(3).expect("the backup opens");
        assert!(!again.created, "the server is not made anew");
        assert_eq!(again.key.public_key(), key);
    }
}
