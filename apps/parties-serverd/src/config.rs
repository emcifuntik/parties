//! The bootstrap configuration: `server.toml` and its `PARTIES_*`
//! environment overrides (`docs/architecture/06-server-design.md`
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
//! [public]
//! address = "voice.example.org"  # where people reach the server
//! port = 7800                    # only when it differs from [listen] port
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
//! max_new_identities_per_address = 100  # a day, without a join code; 0: no limit
//!
//! [owner]
//! key = "<identity key>"
//!
//! [transport]
//! congestion = "cubic"     # "newreno", "bbr" or "media"
//! always_retry = false     # true: every connection proves its address first
//!
//! [backup]
//! interval_hours = 24      # 0: no scheduled backup
//! keep = 7                 # scheduled backups kept in backups/
//!
//! [metrics]
//! listen = "127.0.0.1:9187"  # off unless set
//! allow_remote = false       # true to listen on an address that is not loopback
//!
//! [crash_reports]
//! send = false             # true: a crash is reported to the makers of Parties
//! ```
//!
//! `[public] address` is the address every join code of the server carries
//! (`docs/architecture/13-profiles-access-and-hardware-keys.md` section
//! 5.2): an IPv4 address, an IPv6 address (with or without square
//! brackets) or a host name, as people outside reach the server. The server
//! cannot find it out: what it listens on is seldom what others connect
//! to. `[public] port` is for a server behind a port forward whose outside
//! port is not `[listen] port`. Without `[public] address` the server makes
//! no join codes, for its first owner or for anyone else, and says so at
//! its start. `PARTIES_PUBLIC_ADDRESS` and `PARTIES_PUBLIC_PORT` set them
//! from the environment.
//!
//! `[transport] congestion` is the congestion controller of what the server
//! sends, video toward viewers above all; each client chooses its own for
//! what it sends. "cubic" is the default, as decision D-02 keeps it; "media"
//! is the transport's controller for live media with the loss detection
//! measured with it.
//!
//! `[transport] always_retry` makes every client prove with one more round
//! trip that its address is its own before the server spends anything on
//! it. Without it the server asks for that only when it is under load, and
//! of an address with an attempt that has not proved itself yet.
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
//! `[crash_reports] send` ([`crate::crash_reports`]) is off unless the
//! operator turns it on, here or with `PARTIES_CRASH_REPORTS=true`.
//!
//! `[tls]` (a CA-issued certificate) is refused by this build: the
//! transport serves only its self-signed certificate, which clients pin
//! through the server key of their join link.

use core::fmt;
use core::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};

use parties_identity::{Host, PublicKey};
use parties_server::net::limits::MAX_NEW_IDENTITIES_PER_ADDRESS;
use parties_transport::CongestionControl;
use thiserror::Error;
use toml::{Table, Value};

mod log;

pub use log::{LogFormat, LogLevel};
use log::{format, level};

/// The most addresses `[listen] addresses` may name.
pub const MAX_LISTEN_ADDRESSES: usize = 16;

/// The range of `[ceilings] max_connections`.
pub const MAX_CONNECTIONS_RANGE: (i64, i64) = (1, 100_000);

/// The range of `[ceilings] max_unauthenticated`.
pub const MAX_UNAUTHENTICATED_RANGE: (i64, i64) = (1, 10_000);

/// The range of `[ceilings] max_file_storage_gb`; 0 is no ceiling. The top
/// is what fits the world's ceiling in MiB.
pub const MAX_FILE_STORAGE_GB_RANGE: (i64, i64) = (0, 4_000_000);

/// The range of `[ceilings] max_new_identities_per_address`; 0 is no limit.
pub const MAX_NEW_IDENTITIES_RANGE: (i64, i64) = (0, 1_000_000);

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

/// The checked configuration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    /// `[listen] addresses`.
    pub addresses: Vec<IpAddr>,
    /// `[listen] port`, `PARTIES_PORT`.
    pub port: u16,
    /// `[public] address`, `PARTIES_PUBLIC_ADDRESS`: where people reach the
    /// server. `None`: the server makes no join codes.
    pub public_address: Option<Host>,
    /// `[public] port`, `PARTIES_PUBLIC_PORT`; `None` for `port`.
    pub public_port: Option<u16>,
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
    /// `[ceilings] max_new_identities_per_address`; 0 for no limit.
    pub max_new_identities_per_address: u32,
    /// `[owner] key`, `PARTIES_OWNER_KEY`.
    pub owner_key: Option<PublicKey>,
    /// `[transport] congestion`.
    pub congestion: CongestionControl,
    /// `[transport] always_retry`.
    pub always_retry: bool,
    /// `[backup] interval_hours`; 0 for no scheduled backup.
    pub backup_interval_hours: u32,
    /// `[backup] keep`.
    pub backup_keep: u32,
    /// `[metrics] listen`, `PARTIES_METRICS_LISTEN`; `None` is off.
    pub metrics_listen: Option<SocketAddr>,
    /// `[crash_reports] send`, `PARTIES_CRASH_REPORTS`.
    pub crash_reports: bool,
    /// The file the configuration was read from: the one `--config` names,
    /// or `server.toml` in the data directory. `None` when no file was
    /// read. Not a key of the file: the command line sets it.
    pub file: Option<PathBuf>,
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
    ("public", &["address", "port"]),
    ("storage", &["data_dir"]),
    ("log", &["level", "format"]),
    (
        "ceilings",
        &[
            "max_connections",
            "max_unauthenticated",
            "max_file_storage_gb",
            "max_new_identities_per_address",
        ],
    ),
    ("owner", &["key"]),
    ("transport", &["congestion", "always_retry"]),
    ("backup", &["interval_hours", "keep"]),
    ("metrics", &["listen", "allow_remote"]),
    ("crash_reports", &["send"]),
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
    let mut public_address = match get("public", "address") {
        None => None,
        Some(value) => Some(public_host(
            string(value, "public.address")?,
            "public.address",
        )?),
    };
    let mut public_port = match get("public", "port") {
        None => None,
        Some(value) => Some(int_in(value, "public.port", (1, 65_535))?),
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
        Some(value) => format(string(value, "log.format")?, "log.format")?,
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
    let max_new_identities_per_address = match get("ceilings", "max_new_identities_per_address") {
        None => MAX_NEW_IDENTITIES_PER_ADDRESS,
        Some(value) => int_in(
            value,
            "ceilings.max_new_identities_per_address",
            MAX_NEW_IDENTITIES_RANGE,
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
    let always_retry = switch(get("transport", "always_retry"), "transport.always_retry")?;

    let backup_interval_hours = match get("backup", "interval_hours") {
        None => DEFAULT_BACKUP_INTERVAL_HOURS,
        Some(value) => int_in(value, "backup.interval_hours", BACKUP_INTERVAL_HOURS_RANGE)?,
    };
    let backup_keep = match get("backup", "keep") {
        None => DEFAULT_BACKUP_KEEP,
        Some(value) => int_in(value, "backup.keep", BACKUP_KEEP_RANGE)?,
    };
    let allow_remote = switch(get("metrics", "allow_remote"), "metrics.allow_remote")?;
    let mut metrics_listen = match get("metrics", "listen") {
        None => None,
        Some(value) => Some(socket_address(
            string(value, "metrics.listen")?,
            "metrics.listen",
        )?),
    };
    let mut crash_reports = switch(get("crash_reports", "send"), "crash_reports.send")?;

    // The environment, for containers.
    let env = |name: &str| env(name).filter(|value| !value.is_empty());
    if let Some(text) = env("PARTIES_PORT") {
        port = text
            .parse::<u16>()
            .ok()
            .filter(|&port| port != 0)
            .ok_or_else(|| error("PARTIES_PORT", Problem::Range(1, 65_535)))?;
    }
    if let Some(text) = env("PARTIES_PUBLIC_ADDRESS") {
        public_address = Some(public_host(&text, "PARTIES_PUBLIC_ADDRESS")?);
    }
    if let Some(text) = env("PARTIES_PUBLIC_PORT") {
        public_port = Some(
            text.parse::<u16>()
                .ok()
                .filter(|&port| port != 0)
                .ok_or_else(|| error("PARTIES_PUBLIC_PORT", Problem::Range(1, 65_535)))?,
        );
    }
    // A port alone names no place.
    if public_port.is_some() && public_address.is_none() {
        return Err(error("public.address", Problem::Required));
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
    if let Some(text) = env("PARTIES_CRASH_REPORTS") {
        crash_reports = text
            .parse()
            .map_err(|_| error("PARTIES_CRASH_REPORTS", Problem::Type("true or false")))?;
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
        public_address,
        public_port,
        data_dir,
        log_level,
        log_format,
        max_connections,
        max_unauthenticated,
        max_file_storage_gb,
        max_new_identities_per_address,
        owner_key,
        congestion,
        always_retry,
        backup_interval_hours,
        backup_keep,
        metrics_listen,
        crash_reports,
        file: None,
    })
}

/// The public address: an IPv4 address, an IPv6 address with or without
/// square brackets, or a host name. Not an address that is the address of
/// no single host (`0.0.0.0`, a multicast address), and no port: that is a
/// key of its own.
fn public_host(text: &str, key: &str) -> Result<Host, ConfigError> {
    const ALLOWED: &str = "an IPv4 address, an IPv6 address or a host name that people reach the server \
                           at, without a port";
    let text = text.trim();
    let host = match text.parse::<IpAddr>() {
        Ok(address) => Host::from_ip(address),
        Err(_) => Host::parse(text),
    };
    host.map_err(|_| error(key, Problem::Invalid(ALLOWED)))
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

/// A key that is off unless the file says otherwise.
fn switch(value: Option<&Value>, key: &str) -> Result<bool, ConfigError> {
    value.map_or(Ok(false), |value| {
        value
            .as_bool()
            .ok_or_else(|| error(key, Problem::Type("true or false")))
    })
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
        assert_eq!(config.max_new_identities_per_address, 100);
        assert!(!config.always_retry);
        assert_eq!(config.owner_key, None);
        // The server cannot know where it is reached: nothing stands in.
        assert_eq!(config.public_address, None);
        assert_eq!(config.public_port, None);
    }

    /// The file the packages install (`packaging/server/server.toml`): as
    /// it is, it is the defaults; and every key it offers is one this build
    /// takes, with the default it names.
    #[test]
    fn the_sample_configuration_is_the_defaults_and_its_keys_exist() {
        let sample = include_str!("../../../packaging/server/server.toml");
        let defaults = read("").expect("valid");
        assert_eq!(read(sample), Ok(defaults.clone()));

        // "#key = value" and "#[section]" are offers, "# text" is text.
        let offered = |line: &str| {
            line.strip_prefix('#')
                .filter(|rest| rest.starts_with(|first: char| first == '[' || first.is_lowercase()))
                .map(ToOwned::to_owned)
        };
        let all: Vec<String> = sample
            .lines()
            .map(|line| offered(line).unwrap_or_else(|| line.to_owned()))
            .map(|line| {
                if line.starts_with("key = ") {
                    format!("key = \"{}\"", owner_key())
                } else {
                    line
                }
            })
            .collect();
        let config = read(&all.join("\n")).expect("every key is known");
        let known: usize = SECTIONS.iter().map(|(_, keys)| keys.len()).sum();
        let named = all.iter().filter(|line| line.contains(" = ")).count();
        // Left out: the data directory, which this file lies in, the
        // congestion control and the metrics for the whole network.
        assert_eq!(named, known - 3);
        assert_eq!(
            config,
            Config {
                public_address: config.public_address.clone(),
                public_port: Some(defaults.port),
                owner_key: Some(owner_key()),
                metrics_listen: Some(SocketAddr::from(([127, 0, 0, 1], 9187))),
                ..defaults
            }
        );
        assert!(config.public_address.is_some());
    }

    #[test]
    fn the_public_address_is_an_address_or_a_name_and_the_port_is_its_own_key() {
        let shown = |text: &str| {
            let config = read(&format!("[public]\naddress = \"{text}\"")).expect(text);
            assert_eq!(config.public_port, None, "{text}");
            config.public_address.expect("an address").to_string()
        };
        assert_eq!(shown("voice.example.org"), "voice.example.org");
        assert_eq!(shown("Voice.Example.ORG"), "voice.example.org");
        assert_eq!(shown(" 192.0.2.7 "), "192.0.2.7");
        assert_eq!(shown("2001:db8::7"), "[2001:db8::7]");
        assert_eq!(shown("[2001:db8::7]"), "[2001:db8::7]");
        assert_eq!(shown("localhost"), "localhost");

        let config = read("[public]\naddress = \"voice.example.org\"\nport = 7801").expect("valid");
        assert_eq!(config.public_port, Some(7801));
        assert_eq!(
            config.port, 7800,
            "the port it listens on is another matter"
        );

        for bad in [
            "",
            "voice.example.org:7800",
            "[2001:db8::7]:7800",
            "0.0.0.0",
            "::",
            "224.0.0.1",
            "255.255.255.255",
            "not a host",
            "parties://voice.example.org:7800",
            "-a.example",
        ] {
            let error = read(&format!("[public]\naddress = \"{bad}\"")).expect_err(bad);
            assert_eq!(error.key, "public.address", "{bad}");
            assert!(matches!(error.problem, Problem::Invalid(_)), "{bad}");
        }
        for (text, key, problem) in [
            (
                "[public]\naddress = 7",
                "public.address",
                Problem::Type("a string"),
            ),
            (
                "[public]\naddress = \"a.example\"\nport = 0",
                "public.port",
                Problem::Range(1, 65_535),
            ),
            (
                "[public]\naddress = \"a.example\"\nport = 70000",
                "public.port",
                Problem::Range(1, 65_535),
            ),
            // A port alone names no place.
            ("[public]\nport = 7801", "public.address", Problem::Required),
            (
                "[public]\nhost = \"a.example\"",
                "public.host",
                Problem::Unknown,
            ),
        ] {
            let error = read(text).expect_err(text);
            assert_eq!(error.key, key, "{text}");
            assert_eq!(error.problem, problem, "{text}");
        }

        // The environment, for containers: it overrides the file.
        let env = |name: &str| match name {
            "PARTIES_PUBLIC_ADDRESS" => Some("2001:db8::9".to_owned()),
            "PARTIES_PUBLIC_PORT" => Some("7900".to_owned()),
            _ => None,
        };
        let config = parse(
            "[public]\naddress = \"a.example\"\nport = 1",
            None,
            env,
            None,
            Some(PathBuf::from("d")),
        )
        .expect("valid");
        assert_eq!(
            config.public_address.map(|host| host.to_string()),
            Some("[2001:db8::9]".to_owned())
        );
        assert_eq!(config.public_port, Some(7900));
        let bad = |name: &'static str, value: &'static str| {
            move |asked: &str| (asked == name).then(|| value.to_owned())
        };
        for (name, value, key) in [
            ("PARTIES_PUBLIC_ADDRESS", "a b", "PARTIES_PUBLIC_ADDRESS"),
            ("PARTIES_PUBLIC_PORT", "0", "PARTIES_PUBLIC_PORT"),
            ("PARTIES_PUBLIC_PORT", "7800", "public.address"),
        ] {
            let error =
                parse("", None, bad(name, value), None, Some(PathBuf::from("d"))).expect_err(value);
            assert_eq!(error.key, key);
        }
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
max_new_identities_per_address = 0

[transport]
always_retry = true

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
        assert_eq!(config.max_new_identities_per_address, 0);
        assert!(config.always_retry);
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
            (
                "[ceilings]\nmax_new_identities_per_address = -1",
                "ceilings.max_new_identities_per_address",
                Problem::Range(0, 1_000_000),
            ),
            (
                "[transport]\nalways_retry = 1",
                "transport.always_retry",
                Problem::Type("true or false"),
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
    fn crashes_are_reported_only_when_the_operator_says_so() {
        assert!(!read("").expect("valid").crash_reports);
        assert!(
            read("[crash_reports]\nsend = true")
                .expect("valid")
                .crash_reports
        );
        let bad = read("[crash_reports]\nsend = 1").expect_err("bad");
        assert_eq!(bad.key, "crash_reports.send");

        let with = |text: &str, value: &'static str| {
            let env = |name: &str| (name == "PARTIES_CRASH_REPORTS").then(|| value.to_owned());
            parse(text, None, env, None, Some(PathBuf::from("d")))
        };
        assert!(with("", "true").expect("valid").crash_reports);
        let off = with("[crash_reports]\nsend = true", "false").expect("valid");
        assert!(!off.crash_reports, "the environment counts");
        let bad = with("", "yes").expect_err("bad");
        assert_eq!(bad.key, "PARTIES_CRASH_REPORTS");
    }

    #[test]
    fn a_data_directory_is_required_somewhere() {
        let error = parse("", None, no_env, None, None).expect_err("none");
        assert_eq!(error.key, "storage.data_dir");
        assert_eq!(error.problem, Problem::Required);
    }
}
