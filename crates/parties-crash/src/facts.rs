//! The program and the machine a report is about.

use serde_json::{Value, json};

use crate::os;

/// Which program reports.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Program {
    /// The desktop client.
    Client,
    /// The server.
    Server,
}

impl Program {
    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::Client => "parties-client",
            Self::Server => "parties-server",
        }
    }

    fn of_name(name: &str) -> Option<Self> {
        [Self::Client, Self::Server]
            .into_iter()
            .find(|program| program.name() == name)
    }
}

/// The graphics card the window draws with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Gpu {
    pub(crate) name: String,
    pub(crate) driver: String,
}

/// What a report says about the program and the machine, as it was found:
/// [`crate::report`] decides what of it is sent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Facts {
    pub(crate) program: Program,
    pub(crate) version: String,
    pub(crate) channel: String,
    /// The version of the operating system. Its name and the kind of
    /// processor are those of the build.
    pub(crate) system: String,
    pub(crate) gpu: Option<Gpu>,
}

impl Facts {
    pub(crate) fn of_this_machine(program: Program, version: &str, channel: &str) -> Self {
        Self {
            program,
            version: version.to_owned(),
            channel: channel.to_owned(),
            system: os::system_version(),
            gpu: None,
        }
    }

    /// The facts as one line, for the record of a crash: the next start
    /// reports what this one ran, not what it runs itself.
    pub(crate) fn to_line(&self) -> String {
        json!({
            "program": self.program.name(),
            "version": self.version,
            "channel": self.channel,
            "system": self.system,
            "gpu": self.gpu.as_ref().map(|gpu| json!([gpu.name, gpu.driver])),
        })
        .to_string()
    }

    pub(crate) fn from_line(line: &str) -> Option<Self> {
        let read: Value = serde_json::from_str(line).ok()?;
        let text = |name: &str| Some(read.get(name)?.as_str()?.to_owned());
        let of_gpu = |index: usize| Some(read.get("gpu")?.get(index)?.as_str()?.to_owned());
        Some(Self {
            program: Program::of_name(&text("program")?)?,
            version: text("version")?,
            channel: text("channel")?,
            system: text("system")?,
            gpu: of_gpu(0)
                .zip(of_gpu(1))
                .map(|(name, driver)| Gpu { name, driver }),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_next_start_reads_what_this_one_ran() {
        let mut facts = Facts::of_this_machine(Program::Server, "2.0.1", "stable");
        assert!(
            facts
                .system
                .starts_with(|first: char| first.is_ascii_digit())
        );
        assert_eq!(Facts::from_line(&facts.to_line()), Some(facts.clone()));
        facts.gpu = Some(Gpu {
            name: "NVIDIA GeForce RTX 4070".to_owned(),
            driver: "32.0.15.7688".to_owned(),
        });
        let line = facts.to_line();
        assert!(!line.contains('\n'));
        assert_eq!(Facts::from_line(&line), Some(facts));
        for broken in ["", "{}", "[1]", "{\"program\":\"other\"}", &line[..40]] {
            assert_eq!(Facts::from_line(broken), None, "{broken}");
        }
    }
}
