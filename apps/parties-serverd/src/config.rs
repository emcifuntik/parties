//! The bootstrap configuration: `server.toml` and its `PARTIES_*`
//! environment overrides (`docs/rust-rewrite/06-server-design.md`
//! section 8).
//!
//! The file is read into a TOML table and checked key by key, so every
//! error names the key it is about, and a key this build does not know is
//! an error rather than a silent no-op (finding F20). Pure: the
//! environment is a function argument.
//!
//! ```toml
//! [listen]
//! addresses = ["0.0.0.0", "::"]
//! port = 7800
//!
//! [storage]
//! data_dir = "/var/lib/parties"
//!
//! [log]
//! level = "info"
//! format = "text"          # or "json"
//!
//! [ceilings]
//! max_connections = 2000
//! max_unauthenticated = 200
//! max_file_storage_gb = 50
//!
//! [owner]
//! key = "<identity key>"
//!
//! [transport]
//! congestion = "cubic"     # "newreno", "bbr" or "media"
//!
//! [backup]
//! interval_hours = 24      # 0: no scheduled backup
//! keep = 7                 # scheduled backups kept in backups/
//!
//! [metrics]
//! listen = "127.0.0.1:9187"  # off unless set
//! allow_remote = false       # true to listen on an address that is not loopback
//! ```
//!
//! `[transport] congestion` is the congestion controller of what the server
//! sends, video toward viewers above all; each client chooses its own for
//! what it sends. "cubic" is the default, as decision D-02 keeps it; "media"
//! is the transport's controller for live media with the loss detection
//! measured with it.
//!
//! `[backup]` schedules copies of the database with SQLite's online backup
//! into `backups/` while the server runs; the oldest scheduled copies beyond
//! `keep` are removed. `parties-server backup` makes one copy on demand.
//!
//! `[metrics] listen` turns on a small HTTP listener with `/metrics` (the
//! text format of Prometheus) and `/health`. It is off unless set, and an
//! address that is not a loopback address is refused unless `allow_remote`
//! says otherwise: the metrics hold no name, no address and no secret, but
//! they tell how busy the server is. `PARTIES_METRICS_LISTEN` sets it from
//! the environment.
//!
//! `[tls]` (a CA-issued certificate) is refused by this build: the
//! transport serves only its self-signed certificate, which clients pin
//! through the server key of their join link.

use core::fmt;
use core::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};

use parties_identity::PublicKey;
use parties_transport::CongestionControl;
use thiserror::Error;
use toml::{Table, Value};

/// The most addresses `[listen] addresses` may name.
pub const MAX_LISTEN_ADDRESSES: usize = 16;

/// The range of `[ceilings] max_connections`.
pub const MAX_CONNECTIONS_RANGE: (i64, i64) = (1, 100_000);

/// The range of `[ceilings] max_unauthenticated`.
pub const MAX_UNAUTHENTICATED_RANGE: (i64, i64) = (1, 10_000);

/// The range of `[ceilings] max_file_storage_gb`; 0 is no ceiling. The top
/// is what fits the world's ceiling in MiB.
pub const MAX_FILE_STORAGE_GB_RANGE: (i64, i64) = (0, 4_000_000);

/// The defaults of `[ceilings]`.
pub const DEFAULT_MAX_CONNECTIONS: u32 = 2000;
/// See [`DEFAULT_MAX_CONNECTIONS`].
pub const DEFAULT_MAX_UNAUTHENTICATED: u32 = 200;
/// See [`DEFAULT_MAX_CONNECTIONS`].
pub const DEFAULT_MAX_FILE_STORAGE_GB: u32 = 50;

/// The range of `[backup] interval_hours`; 0 is no scheduled backup. The
/// top is a year.
pub const BACKUP_INTERVAL_HOURS_RANGE: (i64, i64) = (0, 8760);

/// The range of `[backup] keep`.
pub const BACKUP_KEEP_RANGE: (i64, i64) = (1, 1000);

/// The default of `[backup] interval_hours`.
pub const DEFAULT_BACKUP_INTERVAL_HOURS: u32 = 24;

/// The default of `[backup] keep`.
pub const DEFAULT_BACKUP_KEEP: u32 = 7;

/// How much the server logs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LogLevel {
    /// Only errors.
    Error,
    /// Errors and warnings.
    Warn,
    /// The default.
    Info,
    /// For debugging.
    Debug,
    /// Everything.
    Trace,
}

impl LogLevel {
    fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "error" => Self::Error,
            "warn" => Self::Warn,
            "info" => Self::Info,
            "debug" => Self::Debug,
            "trace" => Self::Trace,
            _ => return None,
        })
    }
}

/// How log lines are written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LogFormat {
    /// For people.
    Text,
    /// One JSON object per line, for log collectors.
    Json,
}

/// The checked configuration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    /// `[listen] addresses`.
    pub addresses: Vec<IpAddr>,
    /// `[listen] port`, `PARTIES_PORT`.
    pub port: u16,
    /// `[storage] data_dir`, `PARTIES_DATA_DIR`, `--data-dir`.
    pub data_dir: PathBuf,
    /// `[log] level`, `PARTIES_LOG_LEVEL`.
    pub log_level: LogLevel,
    /// `[log] format`.
    pub log_format: LogFormat,
    /// `[ceilings] max_connections`.
    pub max_connections: u32,
    /// `[ceilings] max_unauthenticated`.
    pub max_unauthenticated: u32,
    /// `[ceilings] max_file_storage_gb`; 0 for no ceiling.
    pub max_file_storage_gb: u32,
    /// `[owner] key`, `PARTIES_OWNER_KEY`.
    pub owner_key: Option<PublicKey>,
    /// `[transport] congestion`.
    pub congestion: CongestionControl,
    /// `[backup] interval_hours`; 0 for no scheduled backup.
    pub backup_interval_hours: u32,
    /// `[backup] keep`.
    pub backup_keep: u32,
    /// `[metrics] listen`, `PARTIES_METRICS_LISTEN`; `None` is off.
    pub metrics_listen: Option<SocketAddr>,
}

/// What is wrong with a value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Problem {
    /// The file is not TOML.
    Syntax(String),
    /// The key is not one this build knows.
    Unknown,
    /// The value has the wrong type.
    Type(&'static str),
    /// A number outside its range.
    Range(i64, i64),
    /// The value is not one of those allowed.
    Invalid(&'static str),
    /// The key names something this build does not support.
    Unsupported(&'static str),
    /// A list with nothing in it.
    Empty,
    /// A list with too many entries.
    TooMany(usize),
    /// The same entry twice.
    Duplicate(String),
    /// A value that has to be given here.
    Required,
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Syntax(message) => write!(f, "not valid TOML: {message}"),
            Self::Unknown => f.write_str("unknown key"),
            Self::Type(expected) => write!(f, "must be {expected}"),
            Self::Range(min, max) => write!(f, "must be between {min} and {max}"),
            Self::Invalid(allowed) => write!(f, "must be {allowed}"),
            Self::Unsupported(why) => write!(f, "not supported: {why}"),
            Self::Empty => f.write_str("must not be empty"),
            Self::TooMany(max) => write!(f, "has more than {max} entries"),
            Self::Duplicate(entry) => write!(f, "names {entry} twice"),
            Self::Required => f.write_str("is required"),
        }
    }
}

/// A configuration error: the key (or environment variable) and what is
/// wrong with it.
#[derive(Clone, Debug, Error, PartialEq, Eq)]
#[error("{key}: {problem}")]
pub struct ConfigError {
    /// `section.key`, or the name of the environment variable.
    pub key: String,
    /// What is wrong.
    pub problem: Problem,
}

fn error(key: impl Into<String>, problem: Problem) -> ConfigError {
    ConfigError {
        key: key.into(),
        problem,
    }
}

/// The sections and their keys.
const SECTIONS: &[(&str, &[&str])] = &[
    ("listen", &["addresses", "port"]),
    ("storage", &["data_dir"]),
    ("log", &["level", "format"]),
    (
        "ceilings",
        &[
            "max_connections",
            "max_unauthenticated",
            "max_file_storage_gb",
        ],
    ),
    ("owner", &["key"]),
    ("transport", &["congestion"]),
    ("backup", &["interval_hours", "keep"]),
    ("metrics", &["listen", "allow_remote"]),
];

/// Reads `text`, the content of the configuration file (empty for none),
/// then the environment, then the command line's data directory.
///
/// `base` is the directory of the configuration file: a relative
/// `data_dir` in the file is relative to it. `default_data_dir` is used
/// when nothing names one.
///
/// # Errors
///
/// The first [`ConfigError`] found.
pub fn parse(
    text: &str,
    base: Option<&Path>,
    env: impl Fn(&str) -> Option<String>,
    data_dir_flag: Option<PathBuf>,
    default_data_dir: Option<PathBuf>,
) -> Result<Config, ConfigError> {
    let table: Table = text.parse().map_err(|syntax: toml::de::Error| {
        error("server.toml", Problem::Syntax(syntax.to_string()))
    })?;
    for (name, value) in &table {
        if name == "tls" {
            return Err(error(
                "tls",
                Problem::Unsupported("the server serves its self-signed certificate only"),
            ));
        }
        let Some((_, keys)) = SECTIONS.iter().find(|(section, _)| section == name) else {
            return Err(error(name.as_str(), Problem::Unknown));
        };
        let Value::Table(section) = value else {
            return Err(error(name.as_str(), Problem::Type("a table")));
        };
        if let Some(key) = section.keys().find(|key| !keys.contains(&key.as_str())) {
            return Err(error(format!("{name}.{key}"), Problem::Unknown));
        }
    }
    let get = |section: &str, key: &str| -> Option<&Value> {
        table
            .get(section)
            .and_then(Value::as_table)
            .and_then(|section| section.get(key))
    };

    let addresses = match get("listen", "addresses") {
        None => vec![
            IpAddr::from([0, 0, 0, 0]),
            IpAddr::from([0_u16, 0, 0, 0, 0, 0, 0, 0]),
        ],
        Some(value) => addresses(value)?,
    };
    let mut port = match get("listen", "port") {
        None => parties_proto::version::DEFAULT_PORT,
        Some(value) => int_in(value, "listen.port", (1, 65_535))?,
    };
    let mut data_dir = match get("storage", "data_dir") {
        None => None,
        Some(value) => {
            let text = string(value, "storage.data_dir")?;
            if text.is_empty() {
                return Err(error("storage.data_dir", Problem::Empty));
            }
            let path = PathBuf::from(text);
            Some(match base {
                Some(base) if path.is_relative() => base.join(path),
                _ => path,
            })
        }
    };
    let mut log_level = match get("log", "level") {
        None => LogLevel::Info,
        Some(value) => level(string(value, "log.level")?, "log.level")?,
    };
    let log_format = match get("log", "format") {
        None => LogFormat::Text,
        Some(value) => match string(value, "log.format")? {
            "text" => LogFormat::Text,
            "json" => LogFormat::Json,
            _ => {
                return Err(error(
                    "log.format",
                    Problem::Invalid("\"text\" or \"json\""),
                ));
            }
        },
    };
    let max_connections = match get("ceilings", "max_connections") {
        None => DEFAULT_MAX_CONNECTIONS,
        Some(value) => int_in(value, "ceilings.max_connections", MAX_CONNECTIONS_RANGE)?,
    };
    let max_unauthenticated = match get("ceilings", "max_unauthenticated") {
        None => DEFAULT_MAX_UNAUTHENTICATED,
        Some(value) => int_in(
            value,
            "ceilings.max_unauthenticated",
            MAX_UNAUTHENTICATED_RANGE,
        )?,
    };
    let max_file_storage_gb = match get("ceilings", "max_file_storage_gb") {
        None => DEFAULT_MAX_FILE_STORAGE_GB,
        Some(value) => int_in(
            value,
            "ceilings.max_file_storage_gb",
            MAX_FILE_STORAGE_GB_RANGE,
        )?,
    };
    let mut owner_key = match get("owner", "key") {
        None => None,
        Some(value) => Some(owner(string(value, "owner.key")?, "owner.key")?),
    };
    let congestion = match get("transport", "congestion") {
        None => CongestionControl::default(),
        Some(value) => CongestionControl::from_name(string(value, "transport.congestion")?)
            .ok_or_else(|| {
                error(
                    "transport.congestion",
                    Problem::Invalid("one of \"cubic\", \"newreno\", \"bbr\", \"media\""),
                )
            })?,
    };

    let backup_interval_hours = match get("backup", "interval_hours") {
        None => DEFAULT_BACKUP_INTERVAL_HOURS,
        Some(value) => int_in(value, "backup.interval_hours", BACKUP_INTERVAL_HOURS_RANGE)?,
    };
    let backup_keep = match get("backup", "keep") {
        None => DEFAULT_BACKUP_KEEP,
        Some(value) => int_in(value, "backup.keep", BACKUP_KEEP_RANGE)?,
    };
    let allow_remote = match get("metrics", "allow_remote") {
        None => false,
        Some(value) => value
            .as_bool()
            .ok_or_else(|| error("metrics.allow_remote", Problem::Type("true or false")))?,
    };
    let mut metrics_listen = match get("metrics", "listen") {
        None => None,
        Some(value) => Some(socket_address(
            string(value, "metrics.listen")?,
            "metrics.listen",
        )?),
    };

    // The environment, for containers.
    let env = |name: &str| env(name).filter(|value| !value.is_empty());
    if let Some(text) = env("PARTIES_PORT") {
        port = text
            .parse::<u16>()
            .ok()
            .filter(|&port| port != 0)
            .ok_or_else(|| error("PARTIES_PORT", Problem::Range(1, 65_535)))?;
    }
    if let Some(text) = env("PARTIES_DATA_DIR") {
        data_dir = Some(PathBuf::from(text));
    }
    if let Some(text) = env("PARTIES_OWNER_KEY") {
        owner_key = Some(owner(&text, "PARTIES_OWNER_KEY")?);
    }
    if let Some(text) = env("PARTIES_LOG_LEVEL") {
        log_level = level(&text, "PARTIES_LOG_LEVEL")?;
    }
    if let Some(text) = env("PARTIES_METRICS_LISTEN") {
        metrics_listen = Some(socket_address(&text, "PARTIES_METRICS_LISTEN")?);
    }
    if let Some(address) = metrics_listen
        && !allow_remote
        && !address.ip().is_loopback()
    {
        return Err(error(
            "metrics.listen",
            Problem::Invalid("a loopback address, unless metrics.allow_remote = true"),
        ));
    }
    if let Some(flag) = data_dir_flag {
        data_dir = Some(flag);
    }
    let data_dir = data_dir
        .or(default_data_dir)
        .ok_or_else(|| error("storage.data_dir", Problem::Required))?;

    Ok(Config {
        addresses,
        port,
        data_dir,
        log_level,
        log_format,
        max_connections,
        max_unauthenticated,
        max_file_storage_gb,
        owner_key,
        congestion,
        backup_interval_hours,
        backup_keep,
        metrics_listen,
    })
}

fn socket_address(text: &str, key: &str) -> Result<SocketAddr, ConfigError> {
    text.trim().parse().map_err(|_| {
        error(
            key,
            Problem::Invalid("an address and a port, as 127.0.0.1:9187"),
        )
    })
}

fn string<'a>(value: &'a Value, key: &str) -> Result<&'a str, ConfigError> {
    value
        .as_str()
        .ok_or_else(|| error(key, Problem::Type("a string")))
}

fn int_in<T: TryFrom<i64>>(value: &Value, key: &str, range: (i64, i64)) -> Result<T, ConfigError> {
    let number = value
        .as_integer()
        .ok_or_else(|| error(key, Problem::Type("an integer")))?;
    if number < range.0 || number > range.1 {
        return Err(error(key, Problem::Range(range.0, range.1)));
    }
    T::try_from(number).map_err(|_| error(key, Problem::Range(range.0, range.1)))
}

fn level(text: &str, key: &str) -> Result<LogLevel, ConfigError> {
    LogLevel::parse(text).ok_or_else(|| {
        error(
            key,
            Problem::Invalid("one of \"error\", \"warn\", \"info\", \"debug\", \"trace\""),
        )
    })
}

fn owner(text: &str, key: &str) -> Result<PublicKey, ConfigError> {
    text.trim().parse().map_err(|_| {
        error(
            key,
            Problem::Invalid("an identity key (43 characters of base64url)"),
        )
    })
}

fn addresses(value: &Value) -> Result<Vec<IpAddr>, ConfigError> {
    const KEY: &str = "listen.addresses";
    let list = value
        .as_array()
        .ok_or_else(|| error(KEY, Problem::Type("a list of IP addresses")))?;
    if list.is_empty() {
        return Err(error(KEY, Problem::Empty));
    }
    if list.len() > MAX_LISTEN_ADDRESSES {
        return Err(error(KEY, Problem::TooMany(MAX_LISTEN_ADDRESSES)));
    }
    let mut addresses = Vec::with_capacity(list.len());
    for entry in list {
        let address: IpAddr = entry
            .as_str()
            .and_then(|text| text.parse().ok())
            .ok_or_else(|| error(KEY, Problem::Type("a list of IP addresses")))?;
        if addresses.contains(&address) {
            return Err(error(KEY, Problem::Duplicate(address.to_string())));
        }
        addresses.push(address);
    }
    Ok(addresses)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn no_env(_: &str) -> Option<String> {
        None
    }

    fn read(text: &str) -> Result<Config, ConfigError> {
        parse(text, None, no_env, None, Some(PathBuf::from("default")))
    }

    fn owner_key() -> PublicKey {
        parties_identity::SigningKey::from_seed(&[3; 32]).public_key()
    }

    #[test]
    fn an_empty_file_is_the_defaults() {
        let config = read("").expect("valid");
        assert_eq!(config.port, 7800);
        assert_eq!(config.addresses.len(), 2);
        assert_eq!(config.data_dir, PathBuf::from("default"));
        assert_eq!(config.log_level, LogLevel::Info);
        assert_eq!(config.log_format, LogFormat::Text);
        assert_eq!(config.max_connections, DEFAULT_MAX_CONNECTIONS);
        assert_eq!(config.owner_key, None);
    }

    #[test]
    fn a_full_file_is_read() {
        let text = format!(
            r#"
[listen]
addresses = ["127.0.0.1"]
port = 9000

[storage]
data_dir = "data"

[log]
level = "debug"
format = "json"

[ceilings]
max_connections = 50
max_unauthenticated = 10
max_file_storage_gb = 0

[owner]
key = "{}"
"#,
            owner_key()
        );
        let config = parse(&text, Some(Path::new("etc")), no_env, None, None).expect("valid");
        assert_eq!(config.addresses, vec![IpAddr::from([127, 0, 0, 1])]);
        assert_eq!(config.port, 9000);
        assert_eq!(config.data_dir, Path::new("etc").join("data"));
        assert_eq!(config.log_level, LogLevel::Debug);
        assert_eq!(config.log_format, LogFormat::Json);
        assert_eq!(config.max_connections, 50);
        assert_eq!(config.max_unauthenticated, 10);
        assert_eq!(config.max_file_storage_gb, 0);
        assert_eq!(config.owner_key, Some(owner_key()));
    }

    #[test]
    fn unknown_keys_and_sections_are_errors_that_name_them() {
        assert_eq!(
            read("[listen]\nprot = 1").expect_err("unknown").key,
            "listen.prot"
        );
        assert_eq!(
            read("[metrics]\nx = 1").expect_err("unknown").key,
            "metrics.x"
        );
        assert_eq!(read("[stats]\nx = 1").expect_err("unknown").key, "stats");
        assert_eq!(read("port = 1").expect_err("unknown").key, "port");
        let tls = read("[tls]\ncert_chain = \"a\"").expect_err("unsupported");
        assert_eq!(tls.key, "tls");
        assert!(matches!(tls.problem, Problem::Unsupported(_)));
    }

    #[test]
    fn bad_values_name_their_key() {
        let cases = [
            (
                "[listen]\nport = 0",
                "listen.port",
                Problem::Range(1, 65_535),
            ),
            (
                "[listen]\nport = 70000",
                "listen.port",
                Problem::Range(1, 65_535),
            ),
            (
                "[listen]\nport = \"80\"",
                "listen.port",
                Problem::Type("an integer"),
            ),
            (
                "[listen]\naddresses = []",
                "listen.addresses",
                Problem::Empty,
            ),
            (
                "[listen]\naddresses = [\"localhost\"]",
                "listen.addresses",
                Problem::Type("a list of IP addresses"),
            ),
            (
                "[listen]\naddresses = [\"::1\", \"::1\"]",
                "listen.addresses",
                Problem::Duplicate("::1".to_owned()),
            ),
            (
                "[storage]\ndata_dir = \"\"",
                "storage.data_dir",
                Problem::Empty,
            ),
            (
                "[ceilings]\nmax_connections = 0",
                "ceilings.max_connections",
                Problem::Range(1, 100_000),
            ),
            (
                "[ceilings]\nmax_unauthenticated = 20000",
                "ceilings.max_unauthenticated",
                Problem::Range(1, 10_000),
            ),
            (
                "[ceilings]\nmax_file_storage_gb = -1",
                "ceilings.max_file_storage_gb",
                Problem::Range(0, 4_000_000),
            ),
            ("listen = 1", "listen", Problem::Type("a table")),
        ];
        for (text, key, problem) in cases {
            let error = read(text).expect_err(text);
            assert_eq!(error.key, key, "{text}");
            assert_eq!(error.problem, problem, "{text}");
        }
        assert_eq!(
            read("[log]\nlevel = \"loud\"").expect_err("bad").key,
            "log.level"
        );
        assert_eq!(
            read("[log]\nformat = \"xml\"").expect_err("bad").key,
            "log.format"
        );
        assert_eq!(
            read("[owner]\nkey = \"abc\"").expect_err("bad").key,
            "owner.key"
        );
        let too_many = format!(
            "[listen]\naddresses = [{}]",
            (1..=17)
                .map(|n| format!("\"10.0.0.{n}\""))
                .collect::<Vec<_>>()
                .join(",")
        );
        assert_eq!(
            read(&too_many).expect_err("too many").problem,
            Problem::TooMany(MAX_LISTEN_ADDRESSES)
        );
        assert!(matches!(
            read("[listen").expect_err("syntax").problem,
            Problem::Syntax(_)
        ));
    }

    #[test]
    fn the_environment_overrides_the_file_and_the_flag_overrides_both() {
        let env = |name: &str| match name {
            "PARTIES_PORT" => Some("7900".to_owned()),
            "PARTIES_DATA_DIR" => Some("from-env".to_owned()),
            "PARTIES_LOG_LEVEL" => Some("warn".to_owned()),
            "PARTIES_OWNER_KEY" => Some(owner_key().to_string()),
            _ => None,
        };
        let config = parse(
            "[listen]\nport = 1\n[storage]\ndata_dir = \"file\"",
            None,
            env,
            None,
            None,
        )
        .expect("valid");
        assert_eq!(config.port, 7900);
        assert_eq!(config.data_dir, PathBuf::from("from-env"));
        assert_eq!(config.log_level, LogLevel::Warn);
        assert_eq!(config.owner_key, Some(owner_key()));

        let config = parse("", None, env, Some(PathBuf::from("flag")), None).expect("valid");
        assert_eq!(config.data_dir, PathBuf::from("flag"));

        let bad = |name: &'static str, value: &'static str| {
            move |asked: &str| (asked == name).then(|| value.to_owned())
        };
        for (name, value) in [
            ("PARTIES_PORT", "0"),
            ("PARTIES_PORT", "seventy"),
            ("PARTIES_OWNER_KEY", "nope"),
            ("PARTIES_LOG_LEVEL", "LOUD"),
        ] {
            let error =
                parse("", None, bad(name, value), None, Some(PathBuf::from("d"))).expect_err(value);
            assert_eq!(error.key, name);
        }
        // An empty variable is no variable.
        let config = parse(
            "",
            None,
            bad("PARTIES_PORT", ""),
            None,
            Some(PathBuf::from("d")),
        )
        .expect("valid");
        assert_eq!(config.port, 7800);
    }

    #[test]
    fn the_congestion_controller_is_chosen_by_name() {
        assert_eq!(
            read("").expect("valid").congestion,
            CongestionControl::Cubic
        );
        for (name, control) in [
            ("cubic", CongestionControl::Cubic),
            ("newreno", CongestionControl::NewReno),
            ("bbr", CongestionControl::LibraryBbr),
            ("media", CongestionControl::Media),
        ] {
            let config = read(&format!("[transport]\ncongestion = \"{name}\"")).expect(name);
            assert_eq!(config.congestion, control);
        }
        for text in [
            "[transport]\ncongestion = \"BBR\"",
            "[transport]\ncongestion = \"vegas\"",
            "[transport]\ncongestion = 1",
        ] {
            assert_eq!(read(text).expect_err(text).key, "transport.congestion");
        }
        assert_eq!(
            read("[transport]\nwindow = 1").expect_err("unknown").key,
            "transport.window"
        );
    }

    #[test]
    fn backups_and_metrics_are_read_and_checked() {
        let config = read("").expect("valid");
        assert_eq!(config.backup_interval_hours, DEFAULT_BACKUP_INTERVAL_HOURS);
        assert_eq!(config.backup_keep, DEFAULT_BACKUP_KEEP);
        assert_eq!(config.metrics_listen, None);

        let config =
            read("[backup]\ninterval_hours = 0\nkeep = 3\n[metrics]\nlisten = \"127.0.0.1:9187\"")
                .expect("valid");
        assert_eq!(config.backup_interval_hours, 0);
        assert_eq!(config.backup_keep, 3);
        assert_eq!(
            config.metrics_listen,
            Some("127.0.0.1:9187".parse().expect("an address"))
        );

        // Not loopback: refused unless allowed.
        let remote = read("[metrics]\nlisten = \"0.0.0.0:9187\"").expect_err("remote");
        assert_eq!(remote.key, "metrics.listen");
        let allowed =
            read("[metrics]\nlisten = \"0.0.0.0:9187\"\nallow_remote = true").expect("valid");
        assert!(allowed.metrics_listen.is_some());

        for (text, key) in [
            ("[backup]\nkeep = 0", "backup.keep"),
            ("[backup]\ninterval_hours = -1", "backup.interval_hours"),
            ("[metrics]\nlisten = \"localhost\"", "metrics.listen"),
            ("[metrics]\nallow_remote = 1", "metrics.allow_remote"),
        ] {
            assert_eq!(read(text).expect_err(text).key, key, "{text}");
        }
        let env = |name: &str| (name == "PARTIES_METRICS_LISTEN").then(|| "[::1]:9000".to_owned());
        let config = parse("", None, env, None, Some(PathBuf::from("d"))).expect("valid");
        assert_eq!(
            config.metrics_listen,
            Some("[::1]:9000".parse().expect("an address"))
        );
    }

    #[test]
    fn a_data_directory_is_required_somewhere() {
        let error = parse("", None, no_env, None, None).expect_err("none");
        assert_eq!(error.key, "storage.data_dir");
        assert_eq!(error.problem, Problem::Required);
    }
}
