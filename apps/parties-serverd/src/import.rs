//! `parties-server import-v1`: the data of a 1.x server into a new 2.0
//! data directory (`docs/rust-rewrite/10-migration-plan.md` section 5).
//!
//! The 1.x configuration is read as `server/src/config.cpp` reads it: the
//! file `server.toml`, then the `PARTIES_*` environment variables, which
//! win. A missing file is the defaults, as for 1.x. Where 1.x would have
//! fallen back to a default silently (a value of the wrong type), the
//! import does the same and says so; where 1.x would not have started (a
//! file that is not TOML, an environment variable that is not a number,
//! `root_fingerprints` that is not a list of strings), the import stops.
//!
//! `[database] path` and `[chat] file_storage_path` are relative to the
//! working directory of the 1.x server, which is taken to be the directory
//! given with `--from`, or the directory of the `server.toml` given with
//! it.
//!
//! The 1.x password is read into the configuration the importer hashes and
//! is never printed or logged.
//!
//! Two things the 1.x data cannot say are the host's to say on the command
//! line ([`Choices`]): who the owner is, where the rows leave it open
//! (`--owner`), and how much the file store of the new server may hold
//! (`--max-file-storage-gb`, as `max_file_storage_gb` under `[ceilings]`
//! of its `server.toml`). The import stops with a question for the first
//! and a refusal for the second instead of guessing or of making a server
//! that is over its ceiling.
//!
//! The import makes the identity key of the new server, where the server
//! would otherwise make it at its first start: a data directory with a
//! database and no key is, to the server, one that lost its key, and it
//! does not start there ([`DataError::NoIdentityKey`]).

use core::fmt;
use std::path::{Path, PathBuf};

use parties_server::import_v1::{self, ImportError, Options, Report, Source, v1};

use crate::config::DEFAULT_MAX_FILE_STORAGE_GB;
use crate::data_dir::{DataDir, DataError};
use parties_server::net::files::attachment_path_in_data_dir;
use parties_server::net::wall_clock;
use thiserror::Error;
use toml::{Table, Value};

/// The largest 1.x configuration file read.
const MAX_V1_CONFIG_LEN: u64 = 1024 * 1024;

/// Why the import could not be carried out.
#[derive(Debug, Error)]
pub enum ImportCommandError {
    /// The 1.x configuration file could not be read.
    #[error("{path}: {source}")]
    Read {
        /// The file.
        path: PathBuf,
        /// Why.
        source: std::io::Error,
    },
    /// The 1.x configuration is one 1.x would not have started with.
    #[error("{path}: {key}: {problem}")]
    Config {
        /// The file, or "environment".
        path: String,
        /// The key or the environment variable.
        key: String,
        /// What is wrong.
        problem: String,
    },
    /// The import itself.
    #[error(transparent)]
    Import(#[from] ImportError),
    /// The data was imported, and the identity key of the new server
    /// could not be made.
    #[error(
        "the data was imported, but the identity key of the new server could not be made \
         ({0}). Start the server once with --new-identity to make it"
    )]
    Identity(DataError),
}

/// What the host decides for an import on the command line.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Choices {
    /// `--owner`: the 1.x id of the user who owns the server. `None` where
    /// the 1.x data is to say.
    pub owner: Option<i64>,
    /// `--max-file-storage-gb`: the ceiling of the new server's file
    /// store, in GiB; 0 for none. `None` for the default of `server.toml`.
    pub max_file_storage_gb: Option<u32>,
}

impl Choices {
    /// The ceiling in bytes; `None` for no ceiling.
    fn max_file_storage(self) -> Option<u64> {
        const GIB: u64 = 1024 * 1024 * 1024;
        match self
            .max_file_storage_gb
            .unwrap_or(DEFAULT_MAX_FILE_STORAGE_GB)
        {
            0 => None,
            gb => Some(u64::from(gb).saturating_mul(GIB)),
        }
    }
}

/// A value 1.x would have ignored for its default.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fallback {
    /// `section.key`.
    pub key: String,
    /// The type it needed.
    pub expected: &'static str,
}

impl fmt::Display for Fallback {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} is not {}: 1.x used its default, and so does the import",
            self.key, self.expected
        )
    }
}

/// The 1.x server as read from its directory.
#[derive(Debug)]
pub struct V1Server {
    /// What the importer reads.
    pub source: Source,
    /// The values 1.x ignored.
    pub fallbacks: Vec<Fallback>,
}

/// Reads the 1.x server at `from`: a directory (its `server.toml`, if there
/// is one) or a `server.toml`.
///
/// # Errors
///
/// [`ImportCommandError::Read`] or [`ImportCommandError::Config`].
pub fn read_v1(
    from: &Path,
    env: impl Fn(&str) -> Option<String>,
) -> Result<V1Server, ImportCommandError> {
    let (dir, file) = if from.is_dir() {
        (from.to_path_buf(), from.join("server.toml"))
    } else {
        (
            from.parent().map_or_else(PathBuf::new, Path::to_path_buf),
            from.to_path_buf(),
        )
    };
    let text = match std::fs::metadata(&file) {
        Ok(metadata) if metadata.len() > MAX_V1_CONFIG_LEN => {
            return Err(ImportCommandError::Config {
                path: file.display().to_string(),
                key: "server.toml".to_owned(),
                problem: format!("larger than {MAX_V1_CONFIG_LEN} bytes"),
            });
        }
        Ok(_) => std::fs::read_to_string(&file).map_err(|source| ImportCommandError::Read {
            path: file.clone(),
            source,
        })?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound && from.is_dir() => {
            String::new()
        }
        Err(source) => return Err(ImportCommandError::Read { path: file, source }),
    };
    let label = file.display().to_string();
    parse_v1(&text, &dir, env).map_err(|(key, problem)| ImportCommandError::Config {
        path: if key.starts_with("PARTIES_") {
            "environment".to_owned()
        } else {
            label
        },
        key,
        problem,
    })
}

/// Reads the text of a 1.x `server.toml` and the environment, as 1.x did.
///
/// # Errors
///
/// The key and the problem, where 1.x would not have started.
pub fn parse_v1(
    text: &str,
    working_dir: &Path,
    env: impl Fn(&str) -> Option<String>,
) -> Result<V1Server, (String, String)> {
    let table: Table = text.parse().map_err(|error: toml::de::Error| {
        ("server.toml".to_owned(), format!("not valid TOML: {error}"))
    })?;
    let mut config = v1::Config::default();
    let mut fallbacks = Vec::new();
    let mut db_path = "parties.db".to_owned();
    let mut file_storage_path = "files".to_owned();

    let mut reader = Reader {
        table: &table,
        fallbacks: &mut fallbacks,
    };
    reader.string("server", "name", &mut config.server_name);
    reader.int32("server", "max_clients", &mut config.max_clients);
    reader.string("server", "password", &mut config.server_password);
    reader.string("database", "path", &mut db_path);
    if let Some(value) = reader.get("identity", "root_fingerprints") {
        config.root_fingerprints = value
            .as_array()
            .and_then(|list| {
                list.iter()
                    .map(|entry| entry.as_str().map(str::to_owned))
                    .collect::<Option<Vec<_>>>()
            })
            .ok_or_else(|| {
                (
                    "identity.root_fingerprints".to_owned(),
                    "must be a list of strings (1.x did not start with it)".to_owned(),
                )
            })?;
    }
    reader.int32(
        "voice",
        "max_users_per_channel",
        &mut config.max_users_per_channel,
    );
    reader.int32(
        "chat",
        "max_message_length",
        &mut config.chat.max_message_length,
    );
    reader.int64("chat", "max_file_size", &mut config.chat.max_file_size);
    reader.int64(
        "chat",
        "max_total_file_storage",
        &mut config.chat.max_total_file_storage,
    );
    reader.string("chat", "file_retention", &mut config.chat.file_retention);
    reader.int32(
        "chat",
        "file_retention_days",
        &mut config.chat.file_retention_days,
    );
    reader.string("chat", "file_storage_path", &mut file_storage_path);
    reader.int32(
        "chat",
        "message_retention_days",
        &mut config.chat.message_retention_days,
    );

    // The environment, as 1.x: a variable that is set and not empty wins.
    let env = |name: &str| env(name).filter(|value| !value.is_empty());
    if let Some(name) = env("PARTIES_SERVER_NAME") {
        config.server_name = name;
    }
    if let Some(value) = env("PARTIES_MAX_CLIENTS") {
        config.max_clients = stoi(&value, "PARTIES_MAX_CLIENTS")?;
    }
    if let Some(password) = env("PARTIES_PASSWORD") {
        config.server_password = password;
    }
    if let Some(path) = env("PARTIES_DB_PATH") {
        db_path = path;
    }
    if let Some(list) = env("PARTIES_ROOT_FINGERPRINTS") {
        config.root_fingerprints = list
            .split(',')
            .filter(|entry| !entry.is_empty())
            .map(str::to_owned)
            .collect();
    }
    if let Some(value) = env("PARTIES_MAX_USERS_PER_CHANNEL") {
        config.max_users_per_channel = stoi(&value, "PARTIES_MAX_USERS_PER_CHANNEL")?;
    }
    // PARTIES_PORT, PARTIES_DEFAULT_BITRATE and the others say nothing the
    // import keeps, but 1.x did not start when they were not numbers.
    for name in ["PARTIES_PORT", "PARTIES_DEFAULT_BITRATE"] {
        if let Some(value) = env(name) {
            stoi(&value, name)?;
        }
    }

    Ok(V1Server {
        source: Source {
            database: working_dir.join(db_path),
            files: working_dir.join(file_storage_path),
            config,
            // The host's, not the 1.x server's: `import` sets them.
            owner: None,
            max_file_storage: None,
        },
        fallbacks,
    })
}

/// `std::stoi`: optional white space, a sign, digits, anything after them
/// ignored; no digits, or a number that does not fit an `int`, and 1.x
/// did not start.
fn stoi(text: &str, name: &str) -> Result<i64, (String, String)> {
    let trimmed = text.trim_start();
    let (sign, digits) = match trimmed.as_bytes().first() {
        Some(b'-') => (-1, &trimmed[1..]),
        Some(b'+') => (1, &trimmed[1..]),
        _ => (1, trimmed),
    };
    let end = digits
        .bytes()
        .position(|byte| !byte.is_ascii_digit())
        .unwrap_or(digits.len());
    let fail = || {
        (
            name.to_owned(),
            "must be a number (1.x did not start with it)".to_owned(),
        )
    };
    let magnitude: i64 = digits[..end].parse().map_err(|_| fail())?;
    let value = magnitude.checked_mul(sign).ok_or_else(fail)?;
    if i32::try_from(value).is_err() {
        return Err(fail());
    }
    Ok(value)
}

struct Reader<'a> {
    table: &'a Table,
    fallbacks: &'a mut Vec<Fallback>,
}

impl Reader<'_> {
    fn get(&self, section: &str, key: &str) -> Option<&Value> {
        self.table
            .get(section)
            .and_then(Value::as_table)
            .and_then(|section| section.get(key))
    }

    fn fallback(&mut self, section: &str, key: &str, expected: &'static str) {
        self.fallbacks.push(Fallback {
            key: format!("{section}.{key}"),
            expected,
        });
    }

    fn string(&mut self, section: &str, key: &str, slot: &mut String) {
        match self.get(section, key).map(Value::as_str) {
            None => {}
            Some(Some(text)) => *slot = text.to_owned(),
            Some(None) => self.fallback(section, key, "a string"),
        }
    }

    fn int32(&mut self, section: &str, key: &str, slot: &mut i64) {
        match self.get(section, key).map(Value::as_integer) {
            None => {}
            Some(Some(number)) if i32::try_from(number).is_ok() => *slot = number,
            Some(_) => self.fallback(section, key, "a 32-bit integer"),
        }
    }

    fn int64(&mut self, section: &str, key: &str, slot: &mut i64) {
        match self.get(section, key).map(Value::as_integer) {
            None => {}
            Some(Some(number)) => *slot = number,
            Some(None) => self.fallback(section, key, "an integer"),
        }
    }
}

/// Runs the import (or its dry run) of the 1.x server at `from` into
/// `data_dir`; the report. After an import the new data directory holds
/// the identity key of the new server as well.
///
/// # Errors
///
/// An [`ImportCommandError`]; nothing is left in `data_dir` then (the
/// importer's own guarantee), but for [`ImportCommandError::Identity`],
/// where the imported data is there and only the key is not.
pub fn import(
    from: &Path,
    data_dir: &Path,
    dry_run: bool,
    choices: Choices,
    env: impl Fn(&str) -> Option<String>,
) -> Result<(V1Server, Report), ImportCommandError> {
    let mut server = read_v1(from, env)?;
    server.source.owner = choices.owner;
    server.source.max_file_storage = choices.max_file_storage();
    let now = wall_clock();
    let report = if dry_run {
        import_v1::plan(&server.source, now)?
    } else {
        let report = import_v1::run(
            &server.source,
            data_dir,
            Options {
                file_path: attachment_path_in_data_dir,
                ..Options::new(now)
            },
        )?;
        // The key of the server the import made: there was none, so this
        // is no new identity for anybody.
        DataDir::new(data_dir.to_path_buf())
            .identity(true)
            .map_err(ImportCommandError::Identity)?;
        report
    };
    Ok((server, report))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn none(_: &str) -> Option<String> {
        None
    }

    /// The ceiling the import checks the imported files against is the
    /// one the new server starts with: the default of `server.toml` unless
    /// the host names another, and none at all for 0.
    #[test]
    fn the_ceiling_of_the_import_is_the_default_unless_the_host_names_one() {
        const GIB: u64 = 1024 * 1024 * 1024;
        let default = Choices::default();
        assert_eq!(
            default.max_file_storage(),
            Some(u64::from(DEFAULT_MAX_FILE_STORAGE_GB) * GIB)
        );
        let named = Choices {
            max_file_storage_gb: Some(3),
            ..default
        };
        assert_eq!(named.max_file_storage(), Some(3 * GIB));
        let none = Choices {
            max_file_storage_gb: Some(0),
            ..default
        };
        assert_eq!(none.max_file_storage(), None);
        let huge = Choices {
            max_file_storage_gb: Some(u32::MAX),
            ..default
        };
        assert_eq!(huge.max_file_storage(), Some(u64::from(u32::MAX) * GIB));
    }

    #[test]
    fn the_file_and_the_environment_are_read_as_1x_did() {
        let text = r#"
[server]
name = "The Den"
password = "secret"
max_clients = 10
port = 7801

[database]
path = "data/parties.db"

[identity]
root_fingerprints = ["aa:bb"]

[voice]
max_users_per_channel = 8

[chat]
max_file_size = 1000
file_storage_path = "uploads"
file_retention = "ring"
message_retention_days = 90
"#;
        let read = parse_v1(text, Path::new("old"), none).expect("valid");
        let config = &read.source.config;
        assert_eq!(config.server_name, "The Den");
        assert_eq!(config.server_password, "secret");
        assert_eq!(config.max_clients, 10);
        assert_eq!(config.root_fingerprints, ["aa:bb"]);
        assert_eq!(config.max_users_per_channel, 8);
        assert_eq!(config.chat.max_file_size, 1000);
        assert_eq!(config.chat.file_retention, "ring");
        assert_eq!(config.chat.message_retention_days, 90);
        assert_eq!(
            read.source.database,
            Path::new("old").join("data/parties.db")
        );
        assert_eq!(read.source.files, Path::new("old").join("uploads"));
        assert!(read.fallbacks.is_empty());
        assert!(!format!("{:?}", read.source).contains("secret"));

        let env = |name: &str| match name {
            "PARTIES_SERVER_NAME" => Some("From env".to_owned()),
            "PARTIES_MAX_CLIENTS" => Some(" 20abc".to_owned()),
            "PARTIES_DB_PATH" => Some("other.db".to_owned()),
            "PARTIES_ROOT_FINGERPRINTS" => Some("x,,y".to_owned()),
            "PARTIES_PASSWORD" => Some(String::new()),
            _ => None,
        };
        let read = parse_v1(text, Path::new("old"), env).expect("valid");
        assert_eq!(read.source.config.server_name, "From env");
        assert_eq!(read.source.config.max_clients, 20);
        assert_eq!(read.source.config.server_password, "secret");
        assert_eq!(read.source.config.root_fingerprints, ["x", "y"]);
        assert_eq!(read.source.database, Path::new("old").join("other.db"));
    }

    #[test]
    fn no_file_is_the_defaults_and_wrong_types_fall_back() {
        let read = parse_v1("", Path::new("d"), none).expect("valid");
        assert_eq!(read.source.config, v1::Config::default());
        assert_eq!(read.source.database, Path::new("d").join("parties.db"));
        assert_eq!(read.source.files, Path::new("d").join("files"));

        let read = parse_v1(
            "[server]\nmax_clients = \"many\"\n[chat]\nmax_message_length = 9999999999",
            Path::new("d"),
            none,
        )
        .expect("valid");
        assert_eq!(read.source.config.max_clients, 64);
        assert_eq!(read.source.config.chat.max_message_length, 4000);
        let keys: Vec<&str> = read
            .fallbacks
            .iter()
            .map(|fallback| fallback.key.as_str())
            .collect();
        assert_eq!(keys, ["server.max_clients", "chat.max_message_length"]);
    }

    #[test]
    fn what_1x_did_not_start_with_is_an_error() {
        assert_eq!(
            parse_v1("[server", Path::new("d"), none)
                .expect_err("syntax")
                .0,
            "server.toml"
        );
        assert_eq!(
            parse_v1("[identity]\nroot_fingerprints = [1]", Path::new("d"), none)
                .expect_err("not strings")
                .0,
            "identity.root_fingerprints"
        );
        for (name, value) in [
            ("PARTIES_MAX_CLIENTS", "many"),
            ("PARTIES_PORT", "99999999999"),
            ("PARTIES_MAX_USERS_PER_CHANNEL", "-"),
        ] {
            let env = move |asked: &str| (asked == name).then(|| value.to_owned());
            assert_eq!(parse_v1("", Path::new("d"), env).expect_err(value).0, name);
        }
    }

    #[test]
    fn stoi_reads_like_the_cpp() {
        assert_eq!(stoi("42", "X"), Ok(42));
        assert_eq!(stoi("  -7xyz", "X"), Ok(-7));
        assert_eq!(stoi("+3", "X"), Ok(3));
        assert!(stoi("", "X").is_err());
        assert!(stoi("x1", "X").is_err());
        assert!(stoi("2147483648", "X").is_err());
        assert_eq!(stoi("-2147483648", "X"), Ok(-2_147_483_648));
    }
}
