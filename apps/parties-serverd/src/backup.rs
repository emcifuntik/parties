//! Backups of the server (`docs/rust-rewrite/07-server-management.md`
//! section 11): the database, copied with SQLite's online backup, and the
//! identity key beside it, into `backups/`, on a schedule while the server
//! runs (`[backup]` of `server.toml`) and on demand (`parties-server
//! backup`).
//!
//! | File | Made by | Removed |
//! |---|---|---|
//! | `scheduled-<ms>.db` | The schedule | The oldest beyond `[backup] keep` |
//! | `manual-<ms>.db` | `parties-server backup` | Never by the server |
//! | `parties-v<n>-<ms>.db` | The start before a migration | Never by the server |
//! | The same name ending in `.key` | With its database | With its database |
//!
//! `<ms>` is the time of the copy in milliseconds since the Unix epoch,
//! zero-padded to 20 digits, so that the names sort by time. A copy is
//! written to a `.partial` name and renamed when it is complete: a file
//! with the final name is always a whole database.
//!
//! The `.key` file is the server's identity key, the 32 bytes of
//! `identity.key`, with the protection of that file. The database alone
//! does not bring a server back: members know the server by its key, and a
//! server that starts with another is a stranger to all of them. So a
//! backup is the two files, and whoever holds a backup holds the key:
//! `backups/` is to be kept as `identity.key` is. The key is written
//! first, so that a database with its final name has its key beside it. A
//! data directory that has lost its key still gets its database copied,
//! and the backup then fails with [`DataError::BackupWithoutKey`], which
//! says where the copy is and what it lacks.
//!
//! # Restoring
//!
//! 1. Stop the server.
//! 2. Move `parties.db`, `parties.db-wal` and `parties.db-shm` aside.
//! 3. Copy the backup's `.db` file to `parties.db` in the data directory.
//! 4. Where `identity.key` is missing (a new disk, a new host), copy the
//!    backup's `.key` file to `identity.key`. Without it the server does
//!    not start: it makes a new key only when told to (`--new-identity`),
//!    and every member needs a new join code then.
//! 5. Start the server. A backup made by an older build is migrated as any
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

use crate::data_dir::{DataDir, DataError, KEY_COPY_EXTENSION};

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

/// Where the copy of the identity key of the backup `database` is.
#[must_use]
pub fn key_of(database: &Path) -> PathBuf {
    database.with_extension(KEY_COPY_EXTENSION)
}

/// Copies the database of `dir` into `backups/` under `prefix`, and the
/// identity key beside it ([`key_of`]); the path of the database's copy.
/// The server may be running: the copy is made with SQLite's online
/// backup, as of one transaction.
///
/// # Errors
///
/// [`DataError::NoDatabase`] when there is no database,
/// [`DataError::Database`] when the copy fails, [`DataError::Io`] when a
/// file cannot be written or renamed into place, and
/// [`DataError::BackupWithoutKey`] when the data directory has no identity
/// key: the database was copied then, and the error says where to.
pub fn backup_now(dir: &DataDir, prefix: &str, now_ms: u64) -> Result<PathBuf, DataError> {
    let source = dir.database();
    if !source.is_file() {
        return Err(DataError::NoDatabase(dir.root().to_path_buf()));
    }
    let backups = dir.backups();
    fs::create_dir_all(&backups).map_err(|source| DataError::Io {
        path: backups.clone(),
        source,
    })?;
    let target = backups.join(backup_name(prefix, now_ms));
    if target.exists() {
        return Err(DataError::Io {
            path: target,
            source: std::io::ErrorKind::AlreadyExists.into(),
        });
    }
    // The key first: a database with its final name has its key beside
    // it. A directory that lost its key has none to copy; its database is
    // copied all the same, and the caller is told what the backup lacks.
    let key = key_of(&target);
    let with_key = match dir.copy_key(&key) {
        Ok(()) => true,
        Err(DataError::NoIdentityKey(_)) => false,
        Err(error) => return Err(error),
    };
    let unmade = |error: DataError| {
        if with_key {
            let _ = fs::remove_file(&key);
        }
        error
    };
    let partial = target.with_extension("db.partial");
    // A partial copy left by a crash is not a backup.
    let _ = fs::remove_file(&partial);
    if let Err(source) = Storage::backup_file(&source, &partial) {
        let _ = fs::remove_file(&partial);
        return Err(unmade(DataError::Database {
            path: dir.database(),
            source,
        }));
    }
    fs::rename(&partial, &target).map_err(|source| {
        unmade(DataError::Io {
            path: target.clone(),
            source,
        })
    })?;
    if !with_key {
        return Err(DataError::BackupWithoutKey {
            backup: target,
            key: dir.key_file(),
        });
    }
    Ok(target)
}

/// Removes the oldest scheduled backups of `backups` beyond `keep`, each
/// with its copy of the key; how many backups were removed. Other files
/// are left alone.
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
        // The key of a backup goes with it; a backup made before backups
        // held one has none.
        let key = key_of(path);
        match fs::remove_file(&key) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(source) => return Err(DataError::Io { path: key, source }),
        }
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
        // Some with the copy of the key, as backups have it now, and some
        // without, as older ones were made.
        for ms in [1, 2, 5] {
            fs::write(
                key_of(&temp.0.join(backup_name(SCHEDULED_PREFIX, ms))),
                b"k",
            )
            .expect("written");
        }
        fs::write(temp.0.join(backup_name(MANUAL_PREFIX, 0)), b"x").expect("written");
        fs::write(key_of(&temp.0.join(backup_name(MANUAL_PREFIX, 0))), b"k").expect("written");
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
                "manual-00000000000000000000.key".to_owned(),
                "parties-v1-0.db".to_owned(),
                backup_name(SCHEDULED_PREFIX, 4),
                backup_name(SCHEDULED_PREFIX, 5),
                "scheduled-00000000000000000005.key".to_owned(),
            ],
            "the key of a removed backup went with it, and no other"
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
        let _ = dir.identity(false).expect("the key of the server");
        // A database held open by a writer, as a running server holds it.
        let storage = dir.open_database(1).expect("opened");
        let path = backup_now(&dir, MANUAL_PREFIX, 2).expect("copied");
        assert!(path.ends_with(backup_name(MANUAL_PREFIX, 2)));
        assert_eq!(
            fs::read(key_of(&path)).expect("the key of the backup"),
            fs::read(dir.key_file()).expect("the key"),
            "the backup holds the identity key"
        );
        let copy = Storage::open(&path).expect("the copy opens");
        assert_eq!(
            copy.schema_version().expect("readable"),
            storage.schema_version().expect("readable")
        );
        assert!(copy.pending_migrations().expect("readable").is_empty());
        // The same name twice is refused rather than overwritten.
        assert!(backup_now(&dir, MANUAL_PREFIX, 2).is_err());
    }

    /// What C-7 is about: the backup alone brings the server back as the
    /// server its members know. The database and the key of a backup, put
    /// into an empty directory as the restore steps say, start with the
    /// key the server had.
    #[test]
    fn a_backup_restores_the_server_with_its_identity() {
        let temp = Temp::new("restore");
        let dir = DataDir::new(temp.0.join("old"));
        dir.prepare().expect("made");
        let (key, _) = dir.identity(false).expect("the key of the server");
        drop(dir.open_database(1).expect("opened"));
        let backup = backup_now(&dir, MANUAL_PREFIX, 2).expect("copied");

        let restored = DataDir::new(temp.0.join("new"));
        restored.prepare().expect("made");
        fs::copy(&backup, restored.database()).expect("the database is put back");
        // The database alone: the server does not start as another server.
        assert!(matches!(
            restored.identity(false),
            Err(DataError::NoIdentityKey(_))
        ));
        fs::copy(key_of(&backup), restored.key_file()).expect("the key is put back");
        let (again, made) = restored.identity(false).expect("the key of the backup");
        assert!(!made);
        assert_eq!(again.public_key(), key.public_key());
    }

    /// A directory that lost its key: the database is still copied, and
    /// the backup says what it lacks instead of passing for a whole one.
    #[test]
    fn a_backup_without_a_key_says_so_and_keeps_the_database() {
        let temp = Temp::new("keyless");
        let dir = DataDir::new(temp.0.clone());
        dir.prepare().expect("made");
        drop(dir.open_database(1).expect("opened"));
        let error = backup_now(&dir, MANUAL_PREFIX, 3).expect_err("no key to copy");
        let DataError::BackupWithoutKey { backup, .. } = &error else {
            panic!("{error}");
        };
        assert!(backup.is_file());
        assert!(!key_of(backup).exists());
        assert!(error.to_string().contains("identity.key"), "{error}");
    }
}
