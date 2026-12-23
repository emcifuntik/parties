//! The servers trusted on first use.
//!
//! With a key file this program keeps no client database between runs, so
//! the keys it was told to trust (`--trust-on-first-use`) are kept in a
//! text file, one server per line, as SSH keeps its known hosts:
//!
//! ```text
//! # host:port <server key>
//! voice.example.org:7800 3q2-7w...
//! ```
//!
//! A line is added, never changed: a server that later presents another
//! key is refused, and the way on is to delete its line by hand. The file
//! holds no secret, but whoever can write it decides which servers are
//! trusted, so it lives in the user's own configuration directory.
//!
//! With `--client-data` the pins are those of the desktop client's
//! database, and this file is not used.

use std::fs;
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};

use parties_identity::{Host, PublicKey};

use crate::values;

/// The most servers that are read from the file: what the client database
/// holds as parties.
pub const MAX_KNOWN_SERVERS: usize = 256;

/// The longest file that is read.
pub const MAX_FILE_LEN: usize = 256 * 1024;

/// The name of the file in the configuration directory.
pub const FILE_NAME: &str = "known_servers";

/// One trusted server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Known {
    /// The host.
    pub host: Host,
    /// The UDP port.
    pub port: u16,
    /// The key the server must present.
    pub key: PublicKey,
}

/// Reads the text of the file. Returns the servers, at most
/// [`MAX_KNOWN_SERVERS`] of them, and the numbers of the lines that are
/// neither a server, a comment nor empty (the first line is 1).
#[must_use]
pub fn parse(text: &str) -> (Vec<Known>, Vec<usize>) {
    let mut known = Vec::new();
    let mut bad = Vec::new();
    for (index, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut fields = line.split_whitespace();
        let entry = match (fields.next(), fields.next(), fields.next()) {
            (Some(address), Some(key), None) => values::authority_of(address)
                .ok()
                .zip(values::public_key(key).ok())
                .map(|((host, port), key)| Known { host, port, key }),
            _ => None,
        };
        match entry {
            Some(entry) if known.len() < MAX_KNOWN_SERVERS => known.push(entry),
            Some(_) => {}
            None => bad.push(index + 1),
        }
    }
    (known, bad)
}

/// The line of one server, with its line end.
#[must_use]
pub fn line(known: &Known) -> String {
    format!("{}:{} {}\n", known.host, known.port, known.key)
}

/// Where the file is when no option names it: in the user's configuration
/// directory, which the environment names. `None` when the environment
/// names none; nothing is recorded then.
///
/// | Platform | Path |
/// |---|---|
/// | Windows | `%APPDATA%\Parties\partiesctl\known_servers` |
/// | Others | `$XDG_CONFIG_HOME/parties/partiesctl/known_servers`, or `$HOME/.config/parties/partiesctl/known_servers` |
#[must_use]
pub fn default_path(env: &dyn Fn(&str) -> Option<String>) -> Option<PathBuf> {
    let set = |name: &str| env(name).filter(|value| !value.is_empty());
    if cfg!(windows) {
        let base = PathBuf::from(set("APPDATA")?);
        Some(base.join("Parties").join("partiesctl").join(FILE_NAME))
    } else {
        let base = match set("XDG_CONFIG_HOME") {
            Some(base) => PathBuf::from(base),
            None => PathBuf::from(set("HOME")?).join(".config"),
        };
        Some(base.join("parties").join("partiesctl").join(FILE_NAME))
    }
}

/// Reads the file. A file that is not there holds no server.
///
/// # Errors
///
/// A sentence for the user when the file is there and cannot be read, or
/// is longer than [`MAX_FILE_LEN`].
pub fn load(path: &Path) -> Result<(Vec<Known>, Vec<usize>), String> {
    let failed = |error: std::io::Error| format!("{}: {error}", path.display());
    let file = match fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok((Vec::new(), Vec::new()));
        }
        Err(error) => return Err(failed(error)),
    };
    let mut text = String::new();
    file.take(u64::try_from(MAX_FILE_LEN + 1).unwrap_or(u64::MAX))
        .read_to_string(&mut text)
        .map_err(failed)?;
    if text.len() > MAX_FILE_LEN {
        return Err(format!(
            "{}: too long for a list of servers",
            path.display()
        ));
    }
    Ok(parse(&text))
}

/// Adds one server to the file, making the file and its directory when
/// they are not there.
///
/// # Errors
///
/// A sentence for the user that names the file.
pub fn append(path: &Path, known: &Known) -> Result<(), String> {
    let failed = |error: std::io::Error| format!("{}: {error}", path.display());
    if let Some(directory) = path.parent()
        && !directory.as_os_str().is_empty()
    {
        fs::create_dir_all(directory).map_err(failed)?;
    }
    let mut file = fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open(path)
        .map_err(failed)?;
    // One write, so that two runs at once do not interleave their lines.
    file.write_all(line(known).as_bytes()).map_err(failed)
}

#[cfg(test)]
mod tests {
    use parties_identity::SigningKey;

    use super::*;

    fn known(name: &str, port: u16, seed: u8) -> Known {
        Known {
            host: Host::parse(name).expect("a host"),
            port,
            key: SigningKey::from_seed(&[seed; 32]).public_key(),
        }
    }

    #[test]
    fn lines_are_read_back() {
        let servers = [
            known("voice.example.org", 7800, 1),
            known("127.0.0.1", 7900, 2),
            known("[::1]", 1, 3),
        ];
        let text: String = servers.iter().map(line).collect();
        assert_eq!(parse(&text), (servers.to_vec(), Vec::new()));
    }

    #[test]
    fn comments_and_empty_lines_are_skipped_and_bad_lines_are_named() {
        let good = known("voice.example.org", 7800, 1);
        let text = format!(
            "# host:port <server key>\n\n  {}\nnot a line\nvoice.example.org:7800 notakey\n{} extra\n:7800 {}\n",
            line(&good).trim_end(),
            line(&good).trim_end(),
            good.key
        );
        let (servers, bad) = parse(&text);
        assert_eq!(servers, [good]);
        assert_eq!(bad, [4, 5, 6, 7]);
    }

    #[test]
    fn no_more_servers_are_read_than_the_bound() {
        let entry = line(&known("voice.example.org", 7800, 1));
        let text = entry.repeat(MAX_KNOWN_SERVERS + 10);
        let (servers, bad) = parse(&text);
        assert_eq!(servers.len(), MAX_KNOWN_SERVERS);
        assert!(bad.is_empty());
    }

    #[test]
    fn the_default_path_comes_from_the_environment() {
        let nothing = |_: &str| None;
        assert_eq!(default_path(&nothing), None);
        let empty = |_: &str| Some(String::new());
        assert_eq!(default_path(&empty), None);
        let env = |name: &str| match name {
            "APPDATA" => Some("base".to_owned()),
            "XDG_CONFIG_HOME" => Some("base".to_owned()),
            _ => None,
        };
        let path = default_path(&env).expect("a path");
        assert!(path.starts_with("base"));
        assert!(path.ends_with(Path::new("partiesctl").join(FILE_NAME)));
    }

    #[test]
    fn a_file_is_made_appended_to_and_read() {
        let directory =
            std::env::temp_dir().join(format!("partiesctl-known-{}", std::process::id()));
        let _ = fs::remove_dir_all(&directory);
        let path = directory.join("nested").join(FILE_NAME);

        assert_eq!(load(&path), Ok((Vec::new(), Vec::new())));
        let first = known("voice.example.org", 7800, 1);
        let second = known("other.example.org", 7801, 2);
        append(&path, &first).expect("appended");
        append(&path, &second).expect("appended");
        assert_eq!(load(&path), Ok((vec![first, second], Vec::new())));

        fs::write(&path, vec![b'#'; MAX_FILE_LEN + 1]).expect("written");
        assert!(load(&path).expect_err("refused").contains("too long"));
        let _ = fs::remove_dir_all(&directory);
    }
}
