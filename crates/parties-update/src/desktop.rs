//! What the client and its installer must agree on.
//!
//! Both write the same registry values, so the texts are here once. The
//! installer also has to know how to reach a client that runs: the name of
//! its pipe, and the message that asks it to close.

use std::io::{self, Read as _, Write as _};
use std::path::Path;
use std::time::Duration;

use semver::Version;

use crate::{names, parse_version};

/// The folder of the client, in the folder of the user's programs and in
/// the one of their data.
pub const APP_DIR_NAME: &str = "Parties";
/// The executable of the client.
pub const CLIENT_EXE: &str = "parties.exe";
/// The executable that removes the client: the installer without a package.
pub const UNINSTALL_EXE: &str = "uninstall.exe";
/// The icon of the shortcut and of the "Installed apps" entry.
pub const ICON_FILE: &str = "parties.ico";
/// The shortcut in the start menu.
pub const SHORTCUT_FILE: &str = "Parties.lnk";
/// The folder of the downloads, in the data directory.
pub const UPDATES_DIR: &str = "updates";
/// The file in which the installer writes down what it installed.
pub const RECORD_FILE: &str = "installed";

/// The key of the programs that start at sign-in, under
/// `HKEY_CURRENT_USER` like every key here.
pub const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
/// The client's value in it.
pub const RUN_VALUE: &str = "Parties";
/// The key of the `parties:` scheme.
pub const SCHEME_KEY: &str = r"Software\Classes\parties";
/// The key of the command that opens a link of it.
pub const SCHEME_COMMAND_KEY: &str = r"Software\Classes\parties\shell\open\command";
/// The identifier notifications are shown under.
pub const APP_USER_MODEL_ID: &str = "Parties.Client";
/// The key of that identifier.
pub const APP_USER_MODEL_KEY: &str = r"Software\Classes\AppUserModelId\Parties.Client";
/// The client's entry of "Installed apps".
pub const UNINSTALL_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Parties";

/// The option the installer starts a client with whose user wants it to
/// start with the system: the client turns its own setting on.
pub const START_WITH_SYSTEM_OPTION: &str = "--start-with-system";
/// The option the client starts its update with when the user goes into a
/// feature or out of it, and that build is of an older version: only then
/// does the installer put an older version over a newer one.
pub const ALLOW_OLDER_OPTION: &str = "--allow-older";
/// The option that makes the client remove the identity of its data
/// directory from the credential store and end, without a window.
pub const FORGET_IDENTITY_OPTION: &str = "--forget-identity";

/// The command of the autostart entry: the executable, and the flag that
/// says the system started it.
#[must_use]
pub fn autostart_command(executable: &Path) -> String {
    format!("\"{}\" --autostart", executable.display())
}

/// The command of the link handler: the executable, and the link as the
/// one argument of `--open-link`.
#[must_use]
pub fn link_command(executable: &Path) -> String {
    format!("\"{}\" --open-link \"%1\"", executable.display())
}

/// The name of the pipe of the client whose data directory is `root`:
/// `\\.\pipe\parties-` and sixteen hexadecimal digits made of the
/// directory's path. Off Windows it is the path of a socket with such a
/// name in the user's temporary directory: the path of a socket has room
/// for about a hundred bytes, which a data directory may exceed. The same directory gives the same name in every
/// process and every version of the client and its installer.
#[must_use]
pub fn pipe_name(root: &Path) -> String {
    // The path as the file system resolves it, so that two spellings of
    // one directory are one client; as given when it does not exist yet.
    let path = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_owned());
    let mut text = path.to_string_lossy().into_owned();
    if cfg!(windows) {
        // Windows paths do not tell upper from lower case.
        text = text.to_lowercase();
    }
    let name = format!("parties-{:016x}", fnv1a(text.as_bytes()));
    if cfg!(windows) {
        format!(r"\\.\pipe\{name}")
    } else {
        std::env::temp_dir()
            .join(name + ".sock")
            .to_string_lossy()
            .into_owned()
    }
}

/// FNV-1a, 64 bits: a hash that is the same in every build, which the one
/// of the standard library does not promise.
fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

/// The first line of a message to a running client: what this is, and its
/// version.
pub const HANDOVER_MAGIC: &str = "PARTIES-HANDOVER 1";
/// The body of the message that asks a client to close.
pub const CLOSE_MESSAGE: &str = "close";
/// The answer of a client that took a message.
pub const ANSWER_TAKEN: u8 = b'+';
/// The answer of a client that is ending already.
pub const ANSWER_LEAVING: u8 = b'-';
/// The answer of a client whose user is in a call: it does not close.
pub const ANSWER_BUSY: u8 = b'=';

/// What became of the request to close.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Asked {
    /// No client of the data directory runs, or none that answers.
    Nobody,
    /// It closes.
    Closing,
    /// Its user is in a call: it stays until they leave.
    InCall,
}

/// Asks the client that serves `pipe` to close, and waits for its answer
/// for `limit` at most. A client is never made to end: one that stays,
/// stays.
///
/// The message holds nothing secret, so it does not matter who serves the
/// pipe: another account that made it first learns that somebody installs
/// Parties, and its answer decides nothing but what the installer says.
/// Whether the files are free is asked of the file system.
#[must_use]
pub fn ask_to_close(pipe: &str, limit: Duration) -> Asked {
    let (answered, answer) = std::sync::mpsc::channel();
    let pipe = pipe.to_owned();
    // A thread of its own: reading from a pipe has no time limit. One that
    // is never answered ends with the process.
    std::thread::spawn(move || {
        let _ = answered.send(close_over(&pipe));
    });
    match answer.recv_timeout(limit) {
        Ok(Ok(ANSWER_TAKEN | ANSWER_LEAVING)) => Asked::Closing,
        Ok(Ok(ANSWER_BUSY)) => Asked::InCall,
        _ => Asked::Nobody,
    }
}

fn close_over(pipe: &str) -> io::Result<u8> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true).write(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt as _;
        /// `SECURITY_IDENTIFICATION`: the server of the pipe may ask who
        /// this is and may not act as them.
        const IDENTIFICATION: u32 = 0x0001_0000;
        options.security_qos_flags(IDENTIFICATION);
    }
    let mut pipe = options.open(pipe)?;
    pipe.write_all(format!("{HANDOVER_MAGIC}\n{CLOSE_MESSAGE}\n").as_bytes())?;
    let mut answer = [0_u8; 1];
    pipe.read_exact(&mut answer)?;
    Ok(answer[0])
}

/// What the installer wrote down: the version, and the files it put into
/// the folder of the client. The one that removes the client removes
/// these and nothing else.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Record {
    /// The version that is installed.
    pub version: Version,
    /// Its files.
    pub files: Vec<String>,
}

/// The first line of a record.
const RECORD_MAGIC: &str = "PARTIES-INSTALLED 1";
/// The longest record that is read.
const MAX_RECORD_LEN: u64 = 16 * 1024;

impl Record {
    /// The text of the record.
    #[must_use]
    pub fn text(&self) -> String {
        let mut text = format!("{RECORD_MAGIC}\nversion {}\n", self.version);
        for file in &self.files {
            text.push_str(&format!("file {file}\n"));
        }
        text
    }

    /// Reads the text of a record. The names in it are held to the rule of
    /// every name: the files are going to be removed.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let mut lines = text.lines();
        if lines.next()? != RECORD_MAGIC {
            return None;
        }
        let version = parse_version(lines.next()?.strip_prefix("version ")?)?;
        let files = lines
            .map(|line| {
                line.strip_prefix("file ")
                    .filter(|name| names::is_file_name(name))
                    .map(str::to_owned)
            })
            .collect::<Option<Vec<_>>>()?;
        Some(Self { version, files })
    }

    /// The record of the client in `folder`, if an installer put one there.
    #[must_use]
    pub fn of(folder: &Path) -> Option<Self> {
        let mut text = String::new();
        std::fs::File::open(folder.join(RECORD_FILE))
            .ok()?
            .take(MAX_RECORD_LEN)
            .read_to_string(&mut text)
            .ok()?;
        Self::parse(&text)
    }
}

/// Whether `executable` is a client an installer put where it is: on
/// Windows only such a client updates itself (on a Mac there is no
/// installer: [`crate::mac::app_of`]). A copy started from a build
/// directory or from an archive does not.
#[must_use]
pub fn is_installed(executable: &Path) -> bool {
    let is_client = executable
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.eq_ignore_ascii_case(CLIENT_EXE));
    is_client
        && executable
            .parent()
            .and_then(Record::of)
            .is_some_and(|record| record.files.iter().any(|file| file == CLIENT_EXE))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_commands_quote_the_executable_and_the_link() {
        let executable = Path::new(r"C:\Program Files\Parties\parties.exe");
        assert_eq!(
            autostart_command(executable),
            r#""C:\Program Files\Parties\parties.exe" --autostart"#
        );
        assert_eq!(
            link_command(executable),
            r#""C:\Program Files\Parties\parties.exe" --open-link "%1""#
        );
    }

    #[test]
    fn a_directory_has_one_name_and_two_have_two() {
        let temp = tempfile::tempdir().expect("a directory");
        let one = temp.path().join("one");
        let two = temp.path().join("two");
        std::fs::create_dir_all(&one).expect("made");
        std::fs::create_dir_all(&two).expect("made");
        let name = pipe_name(&one);
        if cfg!(windows) {
            assert!(name.starts_with(r"\\.\pipe\parties-"), "{name}");
            assert_eq!(name.len(), r"\\.\pipe\parties-".len() + 16);
        } else {
            // What the path of a socket has room for on macOS.
            assert!(name.ends_with(".sock") && name.len() < 104, "{name}");
        }
        assert_eq!(name, pipe_name(&one));
        assert_eq!(name, pipe_name(&one.join("..").join("one")));
        assert_ne!(name, pipe_name(&two));
        if cfg!(windows) {
            let shouting = one.to_string_lossy().to_uppercase();
            assert_eq!(name, pipe_name(Path::new(&shouting)));
        }
    }

    #[test]
    fn the_hash_is_the_published_one() {
        // Test vectors of FNV-1a 64.
        assert_eq!(fnv1a(b""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(fnv1a(b"a"), 0xaf63_dc4c_8601_ec8c);
        assert_eq!(fnv1a(b"foobar"), 0x8594_4171_f739_67e8);
    }

    #[test]
    fn a_record_reads_back_and_names_only_plain_files() {
        let record = Record {
            version: Version::new(2, 0, 1),
            files: vec![CLIENT_EXE.to_owned(), UNINSTALL_EXE.to_owned()],
        };
        assert_eq!(Record::parse(&record.text()), Some(record.clone()));
        for text in [
            "",
            "PARTIES-INSTALLED 2\nversion 2.0.1\n",
            "PARTIES-INSTALLED 1\nversion x\n",
            "PARTIES-INSTALLED 1\nversion 2.0.1\nfile ../../secrets\n",
            "PARTIES-INSTALLED 1\nversion 2.0.1\nfile C:\\x\n",
            "PARTIES-INSTALLED 1\nversion 2.0.1\nparties.exe\n",
        ] {
            assert_eq!(Record::parse(text), None, "{text:?}");
        }
    }

    #[test]
    fn only_a_client_with_a_record_is_installed() {
        let temp = tempfile::tempdir().expect("a directory");
        let client = temp.path().join(CLIENT_EXE);
        assert!(!is_installed(&client));
        let record = Record {
            version: Version::new(2, 0, 1),
            files: vec![CLIENT_EXE.to_owned()],
        };
        std::fs::write(temp.path().join(RECORD_FILE), record.text()).expect("written");
        assert!(is_installed(&client));
        assert!(!is_installed(&temp.path().join("other.exe")));
        assert!(!is_installed(Path::new(CLIENT_EXE)));
    }

    #[test]
    fn nobody_answers_on_a_pipe_nobody_serves() {
        let temp = tempfile::tempdir().expect("a directory");
        assert_eq!(
            ask_to_close(&pipe_name(temp.path()), Duration::from_secs(5)),
            Asked::Nobody
        );
    }
}
