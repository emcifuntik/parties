//! The library half of the `parties-server` executable, so that its tests
//! can drive the same code paths as the command line.
//!
//! | Module | What it holds |
//! |---|---|
//! | [`cli`] | The command line |
//! | [`backup`] | Online backups of the database, which holds the identity key: on a schedule, on demand, pruning; how to restore |
//! | [`config`] | `server.toml` and its environment overrides, checked key by key |
//! | [`crash_reports`] | Whether and where crashes are reported: off unless the operator turns it on |
//! | [`data_dir`] | The data directory: the database (with the identity key) and its backups, the file of the first join code, the file of the local token, the lock |
//! | [`private_file`] | Files only the server's account may read: modes on Unix, access lists on Windows. The same source is compiled into `partiesctl` |
//! | [`http`] | The metrics listener: `/metrics`, `/health`, and the client of `healthcheck` |
//! | [`log_file`] | The log of a server without a console: files that are set aside when they are full |
//! | [`owner`] | `owner show` and `owner reset`, against a data directory no server uses |
//! | [`serve`] | Running the server and stopping it gracefully |
//! | [`service`] | The server as a Windows service: installing it, asking for it, running as it |

pub mod backup;
pub mod cli;
pub mod config;
pub mod crash_reports;
pub mod data_dir;
pub mod http;
pub mod log_file;
pub mod owner;
pub mod private_file;
pub mod serve;
pub mod service;
