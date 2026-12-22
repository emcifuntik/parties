//! A load test of the Parties server.
//!
//! Real clients of `parties-transport` (without devices, decoders and
//! windows) against a real `parties-server` process, everything on the
//! loopback interface of one machine:
//!
//! ```text
//! cargo build --release -p parties-serverd -p parties-load
//! target/release/parties-load steady --size small
//! target/release/parties-load beyond
//! ```
//!
//! The clients and the server share the processors of the machine, and the
//! loopback interface has no loss, no delay and no bandwidth to speak of.
//! The numbers say what the server costs and whether it copes; they are not
//! the capacity of a server on the internet.
//!
//! Both processes run at below-normal priority on Windows. On Linux start
//! it with `nice -n 10`. The clients use the addresses 127.0.1.1 and up,
//! which macOS does not answer without configuration.
//!
//! | Module | What it holds |
//! |---|---|
//! | `server` | The server process, its files, its counters |
//! | `usage` | Processor time and memory of a process |
//! | `client` | One client, and what it measures |
//! | `party` | A server with channels, and a group of members at work |
//! | `steady` | The steady run and its sizes |
//! | `beyond` | More than the server takes |
//! | `held` | Viewers who keep a publisher's frames at the server |

mod beyond;
mod client;
mod held;
mod histogram;
mod party;
mod server;
mod steady;
mod usage;

use core::time::Duration;
use std::path::PathBuf;
use std::process::{Command as Program, ExitCode};

use clap::{Arg, ArgMatches, Command, value_parser};

use server::Options;

/// Set for the copy of this program that runs at below-normal priority.
const LOWERED: &str = "PARTIES_LOAD_LOWERED";

fn command() -> Command {
    let number = |name: &'static str, help: &'static str| {
        Arg::new(name)
            .long(name)
            .value_name("N")
            .value_parser(value_parser!(u32))
            .help(help)
    };
    let rate = |name: &'static str, help: &'static str| {
        Arg::new(name)
            .long(name)
            .value_name("PER SECOND")
            .value_parser(value_parser!(f64))
            .help(help)
    };
    let common = [
        Arg::new("server")
            .long("server")
            .value_name("FILE")
            .value_parser(value_parser!(PathBuf))
            .help("The parties-server executable; by default the one next to this program"),
        number("port", "UDP port of the server and TCP port of its metrics")
            .default_value("32100")
            .value_parser(value_parser!(u32).range(1024..=65_535)),
        number("server-threads", "Worker threads of the server").default_value("4"),
        number("client-threads", "Worker threads of the clients").default_value("8"),
    ];
    Command::new("parties-load")
        .about("Load test of the Parties server on loopback")
        .subcommand_required(true)
        .subcommand(
            Command::new("steady")
                .about("Members who sign in, speak, share, watch, chat, come and go")
                .arg(
                    Arg::new("size")
                        .long("size")
                        .value_parser(["small", "medium", "large"])
                        .default_value("small")
                        .help("The numbers to start from; the others change them"),
                )
                .arg(number("members", "Members who stay"))
                .arg(number("channels", "Voice channels"))
                .arg(number("speakers", "Members who speak in each channel"))
                .arg(number("shares", "Screens shared, all together"))
                .arg(number("viewers", "Viewers of each screen"))
                .arg(number("kbits", "Bitrate of a screen in kbit/s"))
                .arg(number("fps", "Frames of a screen a second"))
                .arg(rate("chat", "Chat messages, all together"))
                .arg(rate("visits", "Members who come, stay 5 s and leave"))
                .arg(number("seconds", "How long is measured"))
                .args(common.clone()),
        )
        .subcommand(
            Command::new("beyond")
                .about("More than the server takes, while a group of members speaks and shares")
                .arg(
                    number("connections", "The ceiling of connections of the server")
                        .default_value("300"),
                )
                .args(common.clone()),
        )
        .subcommand(
            Command::new("held")
                .about("Viewers who take a share and read nothing of it")
                .arg(number("viewers", "How many of them").default_value("20"))
                .arg(number("kbits", "Bitrate of the share in kbit/s").default_value("36000"))
                .arg(number("turn", "How long each keeps the stream, in ms").default_value("1000"))
                .args(common),
        )
}

fn main() -> ExitCode {
    let matches = command().get_matches();
    if let Some(ended) = lowered() {
        return ended;
    }
    match run(&matches) {
        Ok(report) => {
            println!("| | |\n|---|---|");
            for (name, value) in report {
                println!("| {name} | {value} |");
            }
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

fn run(matches: &ArgMatches) -> Result<Vec<(String, String)>, String> {
    let (name, matches) = matches.subcommand().ok_or("no subcommand")?;
    let number = |name: &str| matches.get_one::<u32>(name).copied();
    let executable = match matches.get_one::<PathBuf>("server") {
        Some(file) => file.clone(),
        None => std::env::current_exe()
            .map_err(|error| error.to_string())?
            .with_file_name(format!("parties-server{}", std::env::consts::EXE_SUFFIX)),
    };
    let mut options = Options {
        executable,
        port: number("port")
            .and_then(|port| u16::try_from(port).ok())
            .ok_or("no port")?,
        threads: number("server-threads").unwrap_or(4).max(1) as usize,
        max_connections: 2000,
    };
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(number("client-threads").unwrap_or(8).max(1) as usize)
        .enable_all()
        .build()
        .map_err(|error| error.to_string())?;
    if name == "beyond" {
        options.max_connections = number("connections").unwrap_or(300);
        return runtime.block_on(beyond::run(&options));
    }
    if name == "held" {
        return runtime.block_on(held::run(
            &options,
            number("viewers").unwrap_or(20),
            number("kbits").unwrap_or(36_000),
            Duration::from_millis(number("turn").unwrap_or(1000).into()),
        ));
    }

    let size = matches.get_one::<String>("size").ok_or("no size")?;
    let mut size = steady::preset(size).ok_or("no such size")?;
    let set = |value: &mut u32, name: &str| {
        if let Some(given) = number(name) {
            *value = given;
        }
    };
    set(&mut size.members, "members");
    set(&mut size.channels, "channels");
    set(&mut size.shape.video.kbits, "kbits");
    set(&mut size.shape.video.frames, "fps");
    for (value, name) in [
        (&mut size.shape.speakers, "speakers"),
        (&mut size.shape.shares, "shares"),
        (&mut size.shape.viewers, "viewers"),
    ] {
        if let Some(given) = number(name) {
            *value = given as usize;
        }
    }
    if let Some(seconds) = number("seconds") {
        size.seconds = seconds.into();
    }
    for (value, name) in [(&mut size.chat, "chat"), (&mut size.visits, "visits")] {
        if let Some(given) = matches.get_one::<f64>(name) {
            *value = *given;
        }
    }
    if size.members < 2 || size.channels == 0 || size.shape.video.frames == 0 || size.seconds == 0 {
        return Err("there must be two members, a channel, a frame and a second".to_owned());
    }
    runtime.block_on(steady::run(&options, size))
}

/// On Windows, runs this program again at below-normal priority and gives
/// its exit code: a process cannot be started lower from a shell, and its
/// server inherits the class. `None` in the copy, and elsewhere.
fn lowered() -> Option<ExitCode> {
    if !cfg!(windows) || std::env::var_os(LOWERED).is_some() {
        return None;
    }
    let mut again = Program::new(std::env::current_exe().ok()?);
    again.args(std::env::args_os().skip(1)).env(LOWERED, "1");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        const BELOW_NORMAL_PRIORITY_CLASS: u32 = 0x4000;
        again.creation_flags(BELOW_NORMAL_PRIORITY_CLASS);
    }
    let status = again.status().ok()?;
    Some(if status.success() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}
