//! `check-config` in words.

use crate::config::Config;
use crate::crash_reports;

/// What a configuration amounts to, for `check-config`. Holds nothing
/// secret: the owner key is a public key.
#[must_use]
pub fn describe(config: &Config) -> String {
    let addresses: Vec<String> = config.addresses.iter().map(ToString::to_string).collect();
    format!(
        "configuration file: {}
listen: {} port {}
public address: {}
data directory: {}
log: {:?} as {:?}
ceilings: {} connections, {} unauthenticated, {} GB of files{}
new members a day from one address without a join code: {}
owner: {}
congestion control of what the server sends: {}
retry: {}
crash reports: {}",
        config.file.as_ref().map_or_else(
            || "none: the defaults and the environment (server.toml in the data directory is read when there is one)".to_owned(),
            |file| file.display().to_string(),
        ),
        addresses.join(", "),
        config.port,
        config.public_address.as_ref().map_or_else(
            || "none: the server makes no join codes ([public] address)".to_owned(),
            |host| format!("{host} port {}", config.public_port.unwrap_or(config.port)),
        ),
        config.data_dir.display(),
        config.log_level,
        config.log_format,
        config.max_connections,
        config.max_unauthenticated,
        config.max_file_storage_gb,
        if config.max_file_storage_gb == 0 {
            " (no ceiling)"
        } else {
            ""
        },
        match config.max_new_identities_per_address {
            0 => "no limit".to_owned(),
            max => max.to_string(),
        },
        config.owner_key.as_ref().map_or_else(
            || "whoever joins with the first join code, once; the recorded owner from then on".to_owned(),
            |key| format!("{key}, while the server has no owner; the recorded owner from then on"),
        ),
        config.congestion.name(),
        if config.always_retry {
            "every connection proves its address first"
        } else {
            "under load, and for an address with an unproven attempt"
        },
        crash_reports::said(config),
    )
}
