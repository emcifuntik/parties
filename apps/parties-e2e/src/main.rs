//! The end-to-end runner of Parties: a real server, real clients, and
//! the clients' windows driven the way a person drives them.
//!
//! `cargo run --profile e2e -p parties-e2e -- [FILTER]...` builds the
//! client with its MCP endpoint and the server, starts them, runs the
//! scenarios of [`scenarios::ALL`] whose name contains a filter (all of
//! them without one), and writes a report: `report.md`, screenshots,
//! contact sheets of recorded frames, the logs of the programs. It ends
//! with 1 when a step failed. `README.md` of this crate says more.
//!
//! The windows of the clients open where no monitor is, never take the
//! keyboard focus, and get their input through MCP only: the pointer,
//! the keyboard and the clipboard of the machine are not touched.

mod audit;
mod client;
mod known;
mod mcp;
mod motion;
mod png;
mod press;
mod proc;
mod report;
mod scenarios;
mod screen;
mod timing;
mod tree;
mod world;

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use report::{Outcome, Report};
use world::{Programs, World};

const HELP: &str = "\
The end-to-end runner of Parties.

Usage: parties-e2e [OPTIONS] [FILTER]...

A scenario runs when its name contains one of the filters; a filter that
is the name of a scenario chooses that one alone. Without a filter all
run, in order.

Options:
  --list               Name the scenarios and end.
  --report-dir <DIR>   Where the report goes. Default: a folder named by
                       the time under target/e2e-reports of the workspace.
  --no-build           Do not build the client and the server first: use
                       the programs beside this one as they are.
  --position <X,Y>     Where the first window opens, in physical pixels
                       of the screen. Default: -30000,200, where no
                       monitor is. Never a place on the main monitor.
  --quick              Audit the layout at the smallest size only.
  -h, --help           This text.
";

/// Where the first window opens unless told otherwise: far to the left
/// of every monitor. A window there is drawn, pictured and recorded like
/// any other, and nobody sees it.
const DEFAULT_POSITION: (i32, i32) = (-30_000, 200);

/// The rightmost place a window may be asked to: a window at its home
/// size on a screen scaled to 150 % is 2160 pixels wide, and it must end
/// left of the main monitor, whose corner is at 0,0.
const MAX_POSITION_X: i32 = -2200;

#[derive(Debug, Default, PartialEq, Eq)]
struct Options {
    filters: Vec<String>,
    list: bool,
    help: bool,
    report_dir: Option<PathBuf>,
    no_build: bool,
    position: Option<(i32, i32)>,
    quick: bool,
}

fn parse(args: &[String]) -> Result<Options, String> {
    let mut options = Options::default();
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--list" => options.list = true,
            "-h" | "--help" => options.help = true,
            "--no-build" => options.no_build = true,
            "--quick" => options.quick = true,
            "--report-dir" => {
                options.report_dir = Some(PathBuf::from(
                    args.next().ok_or("--report-dir needs a folder")?,
                ));
            }
            "--position" => {
                let value = args.next().ok_or("--position needs X,Y")?;
                let (x, y) = value.split_once(',').ok_or("--position needs X,Y")?;
                let x: i32 = x
                    .trim()
                    .parse()
                    .map_err(|_| "--position needs two whole numbers")?;
                let y: i32 = y
                    .trim()
                    .parse()
                    .map_err(|_| "--position needs two whole numbers")?;
                // The main monitor has its corner at 0,0: nothing opens
                // on it or to its right, where its edge is not known.
                if x > MAX_POSITION_X {
                    return Err(format!(
                        "--position {x},{y} would put a window on or over the main monitor: give an x of {MAX_POSITION_X} or less"
                    ));
                }
                options.position = Some((x, y));
            }
            other if other.starts_with('-') => return Err(format!("unknown option {other}")),
            filter => options.filters.push(filter.to_owned()),
        }
    }
    Ok(options)
}

/// The date and time of `seconds` since 1970 in UTC, as a folder name.
fn stamp(seconds: u64) -> String {
    let days = (seconds / 86_400) as i64;
    let rest = seconds % 86_400;
    // The civil date of a day count (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let day_of_era = z.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 {
        month_index + 3
    } else {
        month_index - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}_{:02}-{:02}-{:02}",
        rest / 3600,
        rest % 3600 / 60,
        rest % 60
    )
}

/// Makes a folder for this run alone in `reports`: `name`, or `name` with
/// a number after it when another run took that one in the same second.
/// The folder is made here, and making it is what takes the name, so two
/// runs that start together never share one.
fn own_folder(reports: &Path, name: &str) -> std::io::Result<PathBuf> {
    let mut number = 1_u32;
    loop {
        let dir = if number == 1 {
            reports.join(name)
        } else {
            reports.join(format!("{name}_{number}"))
        };
        match std::fs::create_dir(&dir) {
            Ok(()) => return Ok(dir),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists && number < 1000 => {
                number += 1;
            }
            Err(error) => return Err(error),
        }
    }
}

/// The root of the workspace this program was built in.
fn workspace() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .map_or_else(|| PathBuf::from("."), Path::to_path_buf)
}

/// Builds the client with its MCP endpoint and the server into the
/// folder this program is in, with the profile it was built with.
fn build(folder: &Path) -> Result<(), String> {
    let profile = folder
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut args: Vec<String> = [
        "build",
        "-p",
        "parties-desktop",
        "--features",
        "parties-desktop/mcp",
        "-p",
        "parties-serverd",
    ]
    .map(str::to_owned)
    .to_vec();
    match profile.as_str() {
        "debug" => {}
        "release" => {
            return Err("the client does not build its MCP endpoint in release mode: build the runner with --profile e2e".to_owned());
        }
        other => args.extend(["--profile".to_owned(), other.to_owned()]),
    }
    // The folder above the profile's is the target directory.
    if let Some(target) = folder.parent() {
        args.extend(["--target-dir".to_owned(), target.display().to_string()]);
    }
    args.extend([
        "--manifest-path".to_owned(),
        workspace().join("Cargo.toml").display().to_string(),
    ]);
    println!(
        "building the client and the server (cargo {})",
        args[..7].join(" ")
    );
    proc::run(Path::new("cargo"), &args, Duration::from_secs(45 * 60))
        .map(|_| ())
        .map_err(|error| error.to_string())
}

fn run(options: &Options) -> Result<bool, String> {
    let own = std::env::current_exe().map_err(|error| error.to_string())?;
    let folder = own
        .parent()
        .ok_or("this program is in no folder")?
        .to_path_buf();
    if !options.no_build {
        build(&folder)?;
    }
    let programs = Programs {
        client: folder.join(format!("parties{}", std::env::consts::EXE_SUFFIX)),
        server: folder.join(format!("parties-server{}", std::env::consts::EXE_SUFFIX)),
    };
    for program in [&programs.client, &programs.server] {
        if !program.is_file() {
            return Err(format!(
                "{} is not there: run without --no-build",
                program.display()
            ));
        }
    }
    let reports = workspace().join("target").join("e2e-reports");
    std::fs::create_dir_all(&reports).map_err(|error| error.to_string())?;
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs());
    let dir = match &options.report_dir {
        Some(dir) => {
            std::fs::create_dir_all(dir).map_err(|error| error.to_string())?;
            dir.clone()
        }
        None => own_folder(&reports, &stamp(seconds)).map_err(|error| error.to_string())?,
    };
    std::fs::create_dir_all(dir.join("shots")).map_err(|error| error.to_string())?;
    std::fs::create_dir_all(dir.join("sheets")).map_err(|error| error.to_string())?;
    // What a run that was cut off left behind.
    for line in proc::sweep(&reports) {
        println!("{line}");
    }
    let started = std::time::Instant::now();
    let mut world = World::new(
        Report::new(dir.clone()),
        programs,
        reports,
        options.position.unwrap_or(DEFAULT_POSITION),
        options.quick,
    );
    // Whatever happens below, the world ends its programs when it goes:
    // on a return, and on a panic, which unwinds through here.
    let ran = scenarios::run(&mut world, &options.filters);
    world.shut_down();
    if ran == 0 {
        return Err(format!(
            "no scenario matches {:?}; --list names them",
            options.filters
        ));
    }
    let entries = world.report.entries();
    let count = |outcome| {
        entries
            .iter()
            .filter(|entry| entry.outcome == outcome)
            .count()
    };
    let facts = vec![
        (
            "Scenarios".to_owned(),
            format!("{ran} of {}", scenarios::ALL.len()),
        ),
        (
            "Filters".to_owned(),
            if options.filters.is_empty() {
                "none".to_owned()
            } else {
                options.filters.join(", ")
            },
        ),
        (
            "Layout sizes".to_owned(),
            if options.quick {
                "the smallest only (--quick)".to_owned()
            } else {
                world::SIZES.map(world::Size::label).join(", ")
            },
        ),
        (
            "Took".to_owned(),
            format!("{} s", started.elapsed().as_secs()),
        ),
        ("Scenario times".to_owned(), timing::scenarios()),
        ("Time in the clients' tools".to_owned(), timing::tools()),
        ("Time the runner waited".to_owned(), timing::waits()),
    ];
    let text = world.report.markdown("Parties end-to-end run", &facts);
    std::fs::write(dir.join("report.md"), text).map_err(|error| error.to_string())?;
    // The scratch data of the run: the identities and the databases of
    // clients and server that exist for it alone.
    let _ = std::fs::remove_dir_all(&world.work);
    println!(
        "\n{} passed, {} failed ({} of them assigned already), {} skipped, in {} s\nreport: {}",
        count(Outcome::Pass),
        count(Outcome::Fail),
        entries
            .iter()
            .filter(|entry| entry.outcome == Outcome::Fail && entry.known.is_some())
            .count(),
        count(Outcome::Skip),
        started.elapsed().as_secs(),
        dir.join("report.md").display()
    );
    Ok(world.report.failures() == 0)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let options = match parse(&args) {
        Ok(options) => options,
        Err(error) => {
            eprintln!("parties-e2e: {error}\n\n{HELP}");
            return ExitCode::from(2);
        }
    };
    if options.help {
        print!("{HELP}");
        return ExitCode::SUCCESS;
    }
    if options.list {
        for scenario in scenarios::ALL {
            println!("{:<16} {}", scenario.name, scenario.about);
        }
        return ExitCode::SUCCESS;
    }
    match run(&options) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(error) => {
            eprintln!("parties-e2e: {error}");
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(line: &str) -> Vec<String> {
        line.split_whitespace().map(str::to_owned).collect()
    }

    #[test]
    fn filters_and_options_are_told_apart() {
        let options =
            parse(&args("chat voice --quick --no-build --report-dir out")).expect("options");
        assert_eq!(options.filters, ["chat", "voice"]);
        assert!(options.quick && options.no_build && !options.list);
        assert_eq!(options.report_dir, Some(PathBuf::from("out")));
        assert!(parse(&args("--nonsense")).is_err());
        assert!(parse(&args("--report-dir")).is_err());
    }

    #[test]
    fn a_window_is_never_asked_onto_the_main_monitor() {
        assert_eq!(
            parse(&args("--position -3000,100"))
                .expect("options")
                .position,
            Some((-3000, 100))
        );
        for place in ["0,0", "100,100", "-200,0", "-1700,0", "4000,0"] {
            assert!(
                parse(&args(&format!("--position {place}"))).is_err(),
                "{place}"
            );
        }
        assert!(parse(&args("--position left")).is_err());
        assert!(DEFAULT_POSITION.0 < -20_000);
    }

    #[test]
    fn two_runs_of_the_same_second_get_a_folder_each() {
        let reports =
            std::env::temp_dir().join(format!("parties-e2e-folders-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&reports);
        std::fs::create_dir_all(&reports).unwrap();
        let first = own_folder(&reports, "2026-12-20_12-00-00").unwrap();
        let second = own_folder(&reports, "2026-12-20_12-00-00").unwrap();
        let third = own_folder(&reports, "2026-12-20_12-00-00").unwrap();
        assert_eq!(first, reports.join("2026-12-20_12-00-00"));
        assert_eq!(second, reports.join("2026-12-20_12-00-00_2"));
        assert_eq!(third, reports.join("2026-12-20_12-00-00_3"));
        assert!(first.is_dir() && second.is_dir() && third.is_dir());
        std::fs::remove_dir_all(&reports).unwrap();
    }

    #[test]
    fn a_time_becomes_a_folder_name() {
        assert_eq!(stamp(0), "1970-01-01_00-00-00");
        assert_eq!(stamp(1_797_768_000), "2026-12-20_12-00-00");
        assert_eq!(stamp(951_782_399), "2000-02-28_23-59-59");
        assert_eq!(stamp(951_782_400), "2000-02-29_00-00-00");
    }
}
