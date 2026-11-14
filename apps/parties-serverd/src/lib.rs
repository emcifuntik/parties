//! The library half of the `parties-server` executable, so that its tests
//! can drive the same code paths as the command line.
//!
//! | Module | What it holds |
//! |---|---|
//! | [`cli`] | The command line |
//! | [`config`] | `server.toml` and its environment overrides, checked key by key |
//! | [`data_dir`] | The data directory: identity key, database with backups, claim file |
//! | [`serve`] | Running the server and stopping it gracefully |
//! | [`import`] | `import-v1`: the 1.x configuration, the importer, its report |

pub mod cli;
pub mod config;
pub mod data_dir;
pub mod import;
pub mod serve;
