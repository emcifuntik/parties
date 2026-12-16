//! `parties-server`: the Parties 2.0 server.
//!
//! ```text
//! parties-server [--config <server.toml>] [--data-dir <dir>] [--new-identity]
//! parties-server check-config [--config <server.toml>] [--data-dir <dir>]
//! parties-server import-v1 --from <1.x dir or server.toml> --data-dir <dir> [--dry-run]
//!                          [--owner <1.x user id>] [--max-file-storage-gb <GiB>]
//! parties-server backup [--config <server.toml>] [--data-dir <dir>]
//! parties-server owner show|reset [--config <server.toml>] [--data-dir <dir>]
//! parties-server ban list [--config <server.toml>] [--data-dir <dir>]
//! parties-server ban remove <id> [--config <server.toml>] [--data-dir <dir>]
//! parties-server healthcheck [--config <server.toml>] [--data-dir <dir>]
//! ```
//!
//! Without `--config`, `server.toml` in the data directory is read when
//! there is one.
//!
//! Reads the bootstrap configuration (`docs/rust-rewrite/06-server-design.md`
//! section 8), prepares the data directory (section 7.3), and serves until
//! Ctrl-C (or `SIGTERM`), when every session is closed with
//! `SERVER_SHUTDOWN` and the database is closed cleanly.
//!
//! At the first start, and at every start while the server has no owner and
//! the configuration names none, it prints a join code to the console:
//! whoever joins with it becomes the owner (decision D-34 of
//! `docs/rust-rewrite/12-decisions.md`). The log gets one line that says
//! where the code is, and never the code. The code holds the public
//! address of the configuration (`[public] address`); without one, no join
//! code can be made, and the server says so instead. An unused code is kept
//! in `first-join-code.txt`, which only the account of the server reads,
//! so that the next start prints the same code; the file goes once the
//! server has an owner.
//!
//! While it runs, `local-token.txt` in the data directory holds the local
//! token of this run, with the loopback address and the key of the server:
//! what `partiesctl --local` reads (`docs/rust-rewrite/07-server-management.md`
//! section 7). The file is made at every start, readable by the server's
//! account only, and removed at a clean stop; when it cannot be restricted
//! it is not written, and the log says that there is no local access. The
//! token is never printed and never logged.
//!
//! Exit codes: 0 done, 1 failed, 2 a command line that cannot be followed.

use std::process::ExitCode;

use parties_serverd::{backup, ban, cli, http, import, owner, serve};

/// How long `healthcheck` waits for the server.
const HEALTHCHECK_TIMEOUT: core::time::Duration = core::time::Duration::from_secs(5);

fn failed(error: &dyn std::fmt::Display) -> ExitCode {
    eprintln!("parties-server: {error}");
    ExitCode::FAILURE
}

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
        cli::Command::Backup(options) => {
            let config = match cli::load(&options) {
                Ok(config) => config,
                Err(error) => return failed(&error),
            };
            let dir = parties_serverd::data_dir::DataDir::new(config.data_dir);
            match backup::backup_now(
                &dir,
                backup::MANUAL_PREFIX,
                parties_server::net::wall_clock().0,
            ) {
                Ok(path) => {
                    println!("{}", path.display());
                    ExitCode::SUCCESS
                }
                Err(error) => failed(&error),
            }
        }
        cli::Command::Owner(action, options) => {
            let config = match cli::load(&options) {
                Ok(config) => config,
                Err(error) => return failed(&error),
            };
            match action {
                cli::OwnerAction::Show => match owner::show(&config) {
                    Ok(text) => {
                        print!("{text}");
                        ExitCode::SUCCESS
                    }
                    Err(error) => failed(&error),
                },
                cli::OwnerAction::Reset => match owner::reset(&config) {
                    Ok(reset) => {
                        match reset.previous {
                            Some(previous) => {
                                println!("The ownership of member {previous} was taken away.");
                            }
                            None => println!("The server had no owner."),
                        }
                        println!("{}", reset.shown.as_str());
                        ExitCode::SUCCESS
                    }
                    Err(error) => failed(&error),
                },
            }
        }
        cli::Command::Healthcheck(options) => {
            let config = match cli::load(&options) {
                Ok(config) => config,
                Err(error) => return failed(&error),
            };
            let Some(address) = config.metrics_listen else {
                return failed(&http::HealthError::NotConfigured);
            };
            match http::healthcheck(address, HEALTHCHECK_TIMEOUT) {
                Ok(()) => {
                    println!("healthy");
                    ExitCode::SUCCESS
                }
                Err(error) => failed(&error),
            }
        }
        cli::Command::Ban(action, options) => {
            let config = match cli::load(&options) {
                Ok(config) => config,
                Err(error) => return failed(&error),
            };
            match action {
                cli::BanAction::List => match ban::list(&config) {
                    Ok(text) => {
                        print!("{text}");
                        ExitCode::SUCCESS
                    }
                    Err(error) => failed(&error),
                },
                cli::BanAction::Remove(id) => match ban::remove(&config, id) {
                    Ok(removed) => {
                        println!("The ban was removed: {removed}");
                        ExitCode::SUCCESS
                    }
                    Err(error) => failed(&error),
                },
            }
        }
        cli::Command::ImportV1 {
            from,
            data_dir,
            dry_run,
            owner,
            max_file_storage_gb,
        } => match import::import(
            &from,
            &data_dir,
            dry_run,
            import::Choices {
                owner,
                max_file_storage_gb,
            },
            |name| std::env::var(name).ok(),
        ) {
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
