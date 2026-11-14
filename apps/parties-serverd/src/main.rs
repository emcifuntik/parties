//! `parties-server`: the Parties 2.0 server.
//!
//! ```text
//! parties-server [--config <server.toml>] [--data-dir <dir>]
//! parties-server check-config [--config <server.toml>] [--data-dir <dir>]
//! parties-server import-v1 --from <1.x dir or server.toml> --data-dir <dir> [--dry-run]
//! ```
//!
//! Reads the bootstrap configuration (`docs/rust-rewrite/06-server-design.md`
//! section 8), prepares the data directory (section 7.3), and serves until
//! Ctrl-C (or `SIGTERM`), when every session is closed with
//! `SERVER_SHUTDOWN` and the database is closed cleanly.
//!
//! At the first start, and at every start while the server has no owner and
//! the configuration names none, it prints the server's fingerprint, a join
//! link without a code, and a one-time ownership claim token; the token is
//! also written to `owner-claim.txt` and admits its bearer once, as the
//! owner (Q22 of `docs/rust-rewrite/12-decisions.md`). The claim goes to the
//! console, never to the logs.

use std::process::ExitCode;

use parties_serverd::{cli, import, serve};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let command = match cli::parse(&args) {
        Ok(command) => command,
        Err(error) => {
            eprintln!("parties-server: {error}");
            eprintln!("{}", cli::USAGE);
            return ExitCode::from(2);
        }
    };
    match command {
        cli::Command::Help => {
            println!("{}", cli::USAGE);
            ExitCode::SUCCESS
        }
        cli::Command::Version => {
            println!("parties-server {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        cli::Command::CheckConfig(options) => match cli::load(&options) {
            Ok(config) => {
                println!("The configuration is valid.");
                println!("{}", cli::describe(&config));
                ExitCode::SUCCESS
            }
            Err(error) => {
                eprintln!("parties-server: {error}");
                ExitCode::FAILURE
            }
        },
        cli::Command::ImportV1 {
            from,
            data_dir,
            dry_run,
        } => match import::import(&from, &data_dir, dry_run, |name| std::env::var(name).ok()) {
            Ok((server, report)) => {
                for fallback in &server.fallbacks {
                    println!("note: {fallback}");
                }
                println!("{report}");
                ExitCode::SUCCESS
            }
            Err(error) => {
                eprintln!("parties-server: {error}");
                ExitCode::FAILURE
            }
        },
        cli::Command::Run(options) => {
            let config = match cli::load(&options) {
                Ok(config) => config,
                Err(error) => {
                    eprintln!("parties-server: {error}");
                    return ExitCode::FAILURE;
                }
            };
            serve::init_logging(&config);
            match serve::run(&config) {
                Ok(()) => ExitCode::SUCCESS,
                Err(error) => {
                    tracing::error!(%error, "the server stopped");
                    eprintln!("parties-server: {error}");
                    ExitCode::FAILURE
                }
            }
        }
    }
}
