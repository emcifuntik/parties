//! The arguments of the test harness, for the programs that test a window:
//! they run on the main thread, where the harness runs nothing, and have a
//! `main` of their own.

/// The options of the harness that are followed by a value.
const WITH_A_VALUE: [&str; 5] = ["--test-threads", "--color", "--format", "--logfile", "-Z"];

/// What the arguments of the program ask for, as the harness reads them.
#[derive(Default)]
pub struct Asked {
    pub list: bool,
    exact: bool,
    names: Vec<String>,
    skipped: Vec<String>,
}

impl Asked {
    pub fn of(mut arguments: impl Iterator<Item = String>) -> Self {
        let mut asked = Self::default();
        while let Some(argument) = arguments.next() {
            match argument.as_str() {
                "--list" => asked.list = true,
                "--exact" => asked.exact = true,
                "--skip" => asked.skipped.extend(arguments.next()),
                option if WITH_A_VALUE.contains(&option) => drop(arguments.next()),
                option if option.starts_with('-') => {}
                name => asked.names.push(name.to_owned()),
            }
        }
        asked
    }

    pub fn wants(&self, name: &str) -> bool {
        let fits = |part: &String| {
            if self.exact {
                name == part
            } else {
                name.contains(part.as_str())
            }
        };
        (self.names.is_empty() || self.names.iter().any(fits)) && !self.skipped.iter().any(fits)
    }
}
