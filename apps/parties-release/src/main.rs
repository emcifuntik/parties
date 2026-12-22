//! `parties-release`: see the library.

use std::process::ExitCode;

use parties_release::cli;

fn main() -> ExitCode {
    let args = std::env::args_os().skip(1);
    let command = match cli::parse(args) {
        Ok(command) => command,
        Err(error) => {
            eprintln!("parties-release: {error}\n\n{}", cli::HELP);
            return ExitCode::from(2);
        }
    };
    match cli::run(&command) {
        Ok(said) => {
            println!("{said}");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("parties-release: {error}");
            ExitCode::FAILURE
        }
    }
}
