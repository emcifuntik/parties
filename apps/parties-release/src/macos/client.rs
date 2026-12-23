//! The executable of the client as it was built: which kind of Mac it is
//! for, and which version it says it is.

use std::path::Path;
use std::process::{Command, Stdio};

use parties_update::manifest::PLATFORM;
use parties_update::release_files::package_name;

use super::VERSION;
use crate::{ReleaseError, file};

/// Whether a client was asked for its version before it was packed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VersionCheck {
    /// It was, and it is the one of the workspace.
    Passed,
    /// It is for another kind of Mac, and does not run on this one.
    DoesNotRun,
    /// The order was not to start it.
    NotStarted,
}

/// The kind of Mac an executable is built for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Processor {
    /// Apple's own.
    Arm64,
    /// Intel's.
    X86_64,
}

impl Processor {
    /// Reads it from the start of a Mach-O file for one processor.
    pub fn of(binary: &[u8]) -> Option<Self> {
        const MAGIC_64: u32 = 0xfeed_facf;
        let word = |at: usize| {
            let bytes = binary.get(at..at + 4)?.try_into().ok()?;
            Some(u32::from_le_bytes(bytes))
        };
        match (word(0)?, word(4)?) {
            (MAGIC_64, 0x0100_000c) => Some(Self::Arm64),
            (MAGIC_64, 0x0100_0007) => Some(Self::X86_64),
            _ => None,
        }
    }

    pub const fn target(self) -> &'static str {
        match self {
            Self::Arm64 => "aarch64-apple-darwin",
            Self::X86_64 => "x86_64-apple-darwin",
        }
    }

    /// The platform, as a manifest names it.
    pub const fn platform(self) -> &'static str {
        match self {
            Self::Arm64 => "macos-arm64",
            Self::X86_64 => "macos-x86_64",
        }
    }

    /// The name of the disk image of the version in the workspace.
    pub fn image_name(self) -> Result<String, ReleaseError> {
        parties_update::parse_version(VERSION)
            .and_then(|version| package_name(&version, self.platform()))
            .ok_or_else(|| ReleaseError::refused("the version of the workspace is not one"))
    }
}

/// Asks the executable `client` for its version, which has to be the one of
/// the workspace.
pub fn ask_version(client: &Path, processor: Processor) -> Result<VersionCheck, ReleaseError> {
    // Never one of that name somewhere else.
    let client = client.canonicalize().map_err(file(client))?;
    let answer = Command::new(&client)
        .arg("--version")
        .stdin(Stdio::null())
        .output();
    let output = match answer {
        Ok(output) => output,
        Err(_) if processor.platform() != PLATFORM => return Ok(VersionCheck::DoesNotRun),
        Err(error) => return Err(file(&client)(error)),
    };
    let said = String::from_utf8_lossy(&output.stdout);
    let wanted = format!("Parties {VERSION}");
    if said.trim() == wanted {
        return Ok(VersionCheck::Passed);
    }
    Err(ReleaseError::refused(format!(
        "{} is not the client of this version: asked for it, it says \"{}\" and not \"{wanted}\"",
        client.display(),
        said.trim()
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_executable_says_which_mac_it_is_for() {
        let of = |words: [u32; 2]| Processor::of(&words.map(u32::to_le_bytes).concat());
        assert_eq!(of([0xfeed_facf, 0x0100_000c]), Some(Processor::Arm64));
        assert_eq!(of([0xfeed_facf, 0x0100_0007]), Some(Processor::X86_64));
        // For both at once, for a telephone's 32 bits, and no executable.
        assert_eq!(of([0xbeba_feca, 2]), None);
        assert_eq!(of([0xfeed_face, 0x0c]), None);
        assert_eq!(Processor::of(b"MZ"), None);
    }

    #[test]
    fn the_image_is_named_like_a_package_of_the_feed() {
        use parties_update::release_files::read_package_name;
        for processor in [Processor::Arm64, Processor::X86_64] {
            let name = processor.image_name().expect("a name");
            assert_eq!(
                read_package_name(&name),
                Some((
                    parties_update::parse_version(env!("CARGO_PKG_VERSION")).expect("a version"),
                    processor.platform().to_owned()
                )),
                "{name}"
            );
        }
        assert_eq!(
            Processor::X86_64.image_name().expect("a name"),
            format!("Parties-{}-macos-x86_64.dmg", env!("CARGO_PKG_VERSION"))
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_client_of_this_mac_asks_for_the_image_that_is_made_on_it() {
        let binary = std::fs::read(std::env::current_exe().expect("this test")).expect("read");
        let processor = Processor::of(&binary).expect("a kind of Mac");
        assert_eq!(processor.platform(), PLATFORM);
    }
}
