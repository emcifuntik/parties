//! The library half of the `parties-server` executable, so that its tests
//! can drive the same code paths as the command line.
//!
//! | Module | What it holds |
//! |---|---|
//! | [`cli`] | The command line |
//! | [`backup`] | Online backups of the database, which holds the identity key: on a schedule, on demand, pruning; how to restore |
//! | [`config`] | `server.toml` and its environment overrides, checked key by key |
//! | [`data_dir`] | The data directory: the database (with the identity key) and its backups, the file of the first join code, the file of the local token, the lock |
//! | [`private_file`] | Files only the server's account may read: modes on Unix, access lists on Windows. The same source is compiled into `partiesctl` |
//! | [`http`] | The metrics listener: `/metrics`, `/health`, and the client of `healthcheck` |
//! | [`owner`] | `owner show` and `owner reset`, against a data directory no server uses |
//! | [`serve`] | Running the server and stopping it gracefully |

pub mod backup;
pub mod cli;
pub mod config;
pub mod data_dir;
pub mod http;
pub mod owner;
pub mod private_file;
pub mod serve;
