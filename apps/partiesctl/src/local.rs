//! `--local`: the server on this host, found through its data directory
//! (`docs/architecture/07-server-management.md` section 7).
//!
//! A running server keeps `local-token.txt` in its data directory, a file
//! only the server's account can read. It says where the server listens on
//! loopback, which key it presents, and what the local token of this run
//! is:
//!
//! ```text
//! # comment
//! address = 127.0.0.1:7800
//! server_key = <the server's identity key>
//! token = <64 hexadecimal digits>
//! ```
//!
//! | Which directory | |
//! |---|---|
//! | `--server-data DIR` | That one |
//! | Otherwise, `PARTIES_DATA_DIR` | That one: the variable the server reads |
//! | Otherwise | The server's default: `%ProgramData%\Parties` on Windows, `/var/lib/parties` elsewhere |
//!
//! A server whose `server.toml` names another directory is found with
//! `--server-data`: this program does not read the server's configuration.
//!
//! The token is a secret, and this module is the only place it comes from:
//! no argument and no environment variable carries it. [`LocalToken`] is
//! wiped when dropped and prints nothing in `Debug`; no error here quotes
//! anything the file holds. On Unix a file that others than its owner can
//! read or write is refused, as a key file is. The address must be a
//! loopback address: the token is for a connection that never leaves this
//! host, and a file that says otherwise is refused before anything is
//! sent.
//!
//! The server writes the file (`parties_server::local::file_text`); the
//! tests of this crate read what that function writes, so the two cannot
//! drift apart unnoticed.

use core::fmt;
use core::net::SocketAddr;
use std::fs;
use std::io::Read as _;
use std::path::{Path, PathBuf};

use parties_identity::{PublicKey, Zeroizing};

use crate::error::CtlError;
use crate::values;

/// The name of the file in the server's data directory.
pub const FILE_NAME: &str = "local-token.txt";

/// The environment variable that names the server's data directory: the
/// one the server reads.
pub const ENV_DATA_DIR: &str = "PARTIES_DATA_DIR";

/// The length of a local token, in bytes.
pub const TOKEN_LEN: usize = parties_proto::limits::LOCAL_TOKEN_LEN;

/// The longest file that is read: the server writes a few hundred bytes.
pub const MAX_FILE_LEN: usize = 4096;

/// The local token of a running server. Wiped when dropped; `Debug` prints
/// nothing of it.
pub struct LocalToken(Zeroizing<[u8; TOKEN_LEN]>);

impl LocalToken {
    /// Reads a token as the server writes it: 64 hexadecimal digits.
    fn parse(text: &str) -> Option<Self> {
        if text.len() != TOKEN_LEN * 2 || !text.is_ascii() {
            return None;
        }
        let mut bytes = Zeroizing::new([0_u8; TOKEN_LEN]);
        for (byte, pair) in bytes.iter_mut().zip(text.as_bytes().chunks_exact(2)) {
            let high = char::from(pair[0]).to_digit(16)?;
            let low = char::from(pair[1]).to_digit(16)?;
            *byte = u8::try_from(high * 16 + low).ok()?;
        }
        Some(Self(bytes))
    }

    /// The bytes of the token: what the handshake presents.
    #[must_use]
    pub fn expose(&self) -> &[u8; TOKEN_LEN] {
        &self.0
    }
}

impl fmt::Debug for LocalToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("LocalToken(..)")
    }
}

/// What the data directory of a running server says about it.
#[derive(Debug)]
pub struct LocalServer {
    /// Where the server listens, on loopback.
    pub address: SocketAddr,
    /// The key the server must present before the token is sent to it.
    pub key: PublicKey,
    /// The local token of this run of the server.
    pub token: LocalToken,
}

/// The server's data directory when nothing names one: what the server's
/// executable uses.
#[must_use]
pub fn default_data_dir(env: &dyn Fn(&str) -> Option<String>) -> Option<PathBuf> {
    if cfg!(windows) {
        env("ProgramData")
            .filter(|base| !base.is_empty())
            .map(|base| PathBuf::from(base).join("Parties"))
    } else {
        Some(PathBuf::from("/var/lib/parties"))
    }
}

/// The server's data directory: the one the command line names, or the one
/// of [`ENV_DATA_DIR`], or the default. `None` when none of them says.
#[must_use]
pub fn data_dir(given: Option<&Path>, env: &dyn Fn(&str) -> Option<String>) -> Option<PathBuf> {
    given
        .map(Path::to_path_buf)
        .or_else(|| {
            env(ENV_DATA_DIR)
                .filter(|directory| !directory.is_empty())
                .map(PathBuf::from)
        })
        .or_else(|| default_data_dir(env))
}

/// Reads the text of the file.
///
/// # Errors
///
/// What is wrong with it, without anything the file holds.
pub fn parse(text: &str) -> Result<LocalServer, &'static str> {
    const TWICE: &str = "a line is in it twice";
    let mut address = None;
    let mut key = None;
    let mut token = None;
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (name, value) = line
            .split_once('=')
            .map(|(name, value)| (name.trim(), value.trim()))
            .ok_or("a line in it is not `name = value`")?;
        match name {
            "address" => {
                let read = value
                    .parse::<SocketAddr>()
                    .map_err(|_| "its address is not an address with a port")?;
                if address.replace(read).is_some() {
                    return Err(TWICE);
                }
            }
            "server_key" => {
                let read =
                    values::public_key(value).map_err(|_| "its server key is not a public key")?;
                if key.replace(read).is_some() {
                    return Err(TWICE);
                }
            }
            "token" => {
                let read =
                    LocalToken::parse(value).ok_or("its token is not 64 hexadecimal digits")?;
                if token.replace(read).is_some() {
                    return Err(TWICE);
                }
            }
            // A line a later server adds.
            _ => {}
        }
    }
    let address = address.ok_or("it names no address")?;
    let key = key.ok_or("it names no server key")?;
    let token = token.ok_or("it holds no token")?;
    if !address.ip().is_loopback() {
        return Err(
            "its address is not a loopback address, and the local token is sent over loopback only",
        );
    }
    Ok(LocalServer {
        address,
        key,
        token,
    })
}

/// Refuses a file that others than its owner can read or write.
#[cfg(unix)]
fn check_private(path: &Path, file: &fs::File) -> Result<(), CtlError> {
    use std::os::unix::fs::PermissionsExt as _;

    let metadata = file
        .metadata()
        .map_err(|error| CtlError::Local(format!("{}: {error}", path.display())))?;
    let mode = metadata.permissions().mode() & 0o777;
    if mode & 0o077 != 0 {
        return Err(CtlError::Local(format!(
            "{}: others can read or write the file of the local token (mode {mode:03o}); it is not used. The server writes it for its own account only: stop the server, find out who changed it, and start the server again for a new token",
            path.display()
        )));
    }
    Ok(())
}

/// Windows protects a file by its access-control list, which is not
/// inspected here: the server sets it when it writes the file.
#[cfg(not(unix))]
#[expect(
    clippy::unnecessary_wraps,
    reason = "the same signature as on Unix, where the mode is checked"
)]
const fn check_private(_: &Path, _: &fs::File) -> Result<(), CtlError> {
    Ok(())
}

/// Reads what the data directory of a server says about the server that
/// runs on it.
///
/// # Errors
///
/// [`CtlError::Connect`] (exit code 3) when there is no file: no server
/// runs on that directory, or it runs without local access.
/// [`CtlError::Local`] (exit code 1) when the file cannot be read, is open
/// to others, or does not hold what the server writes. No error quotes the
/// file.
pub fn read(data_dir: &Path) -> Result<LocalServer, CtlError> {
    let path = data_dir.join(FILE_NAME);
    let failed = |error: std::io::Error| CtlError::Local(format!("{}: {error}", path.display()));
    let file = match fs::File::open(&path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(CtlError::Connect {
                kind: "local_unavailable",
                message: format!(
                    "no server offers local access in {}: there is no {FILE_NAME}. Either no server runs on that data directory (name another with --server-data DIR), or it runs without local access, which its log says at the start",
                    data_dir.display()
                ),
                refusal: None,
            });
        }
        Err(error) => return Err(failed(error)),
    };
    check_private(&path, &file)?;
    // The buffer has its final size from the start, so no copy of the
    // secret is left behind by a reallocation.
    let mut content = Zeroizing::new(Vec::with_capacity(MAX_FILE_LEN + 1));
    file.take(u64::try_from(MAX_FILE_LEN + 1).unwrap_or(u64::MAX))
        .read_to_end(&mut content)
        .map_err(failed)?;
    let not_the_file = |problem: &str| {
        CtlError::Local(format!(
            "{}: not the file of a server's local token: {problem}",
            path.display()
        ))
    };
    if content.len() > MAX_FILE_LEN {
        return Err(not_the_file("it is too long"));
    }
    let text = core::str::from_utf8(&content).map_err(|_| not_the_file("it is not text"))?;
    parse(text).map_err(not_the_file)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::{EXIT_CONNECT, EXIT_FAILED};

    const TOKEN_HEX: &str = "5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a";

    fn key() -> PublicKey {
        parties_identity::SigningKey::from_seed(&[3; 32]).public_key()
    }

    fn file(address: &str, token: &str) -> String {
        format!(
            "# a comment\n\naddress = {address}\nserver_key = {}\ntoken = {token}\n",
            key()
        )
    }

    #[test]
    fn the_file_of_a_server_is_read() {
        let server = parse(&file("127.0.0.1:7800", TOKEN_HEX)).expect("read");
        assert_eq!(
            server.address,
            "127.0.0.1:7800".parse().expect("an address")
        );
        assert_eq!(server.key, key());
        assert_eq!(server.token.expose(), &[0x5a; TOKEN_LEN]);
        let v6 = parse(&file("[::1]:4321", &TOKEN_HEX.to_uppercase())).expect("read");
        assert_eq!(v6.address, "[::1]:4321".parse().expect("an address"));
        // Windows line ends, and a line of a later version.
        let later = file("127.0.0.1:1", TOKEN_HEX).replace('\n', "\r\n") + "expires = never\r\n";
        assert!(parse(&later).is_ok());
    }

    #[test]
    fn what_the_server_writes_is_what_this_reads() {
        let address: SocketAddr = "127.0.0.1:7800".parse().expect("an address");
        let token = parties_server::local::LocalToken::from_bytes([0xC3; 32]);
        let text = parties_server::local::file_text(address, &key(), &token);
        let read = parse(&text).expect("read");
        assert_eq!(read.address, address);
        assert_eq!(read.key, key());
        assert_eq!(read.token.expose(), token.expose());
        assert_eq!(FILE_NAME, parties_server::local::LOCAL_TOKEN_FILE);
        assert_eq!(TOKEN_LEN, parties_server::local::LOCAL_TOKEN_LEN);
    }

    #[test]
    fn the_default_directory_is_the_servers() {
        let real = |name: &str| std::env::var(name).ok();
        assert_eq!(
            default_data_dir(&real),
            parties_serverd::cli::default_data_dir()
        );
        // The command line wins over the variable, the variable over the
        // default.
        let env = |name: &str| match name {
            ENV_DATA_DIR => Some("from-env".to_owned()),
            "ProgramData" => Some("program-data".to_owned()),
            _ => None,
        };
        assert_eq!(
            data_dir(Some(Path::new("given")), &env),
            Some(PathBuf::from("given"))
        );
        assert_eq!(data_dir(None, &env), Some(PathBuf::from("from-env")));
        let no_variable = |name: &str| match name {
            "ProgramData" => Some("program-data".to_owned()),
            _ => None,
        };
        let expected = if cfg!(windows) {
            Path::new("program-data").join("Parties")
        } else {
            PathBuf::from("/var/lib/parties")
        };
        assert_eq!(data_dir(None, &no_variable), Some(expected));
        let empty = |_: &str| Some(String::new());
        assert_eq!(data_dir(None, &empty), default_data_dir(&|_| None));
    }

    #[test]
    fn a_file_that_is_not_the_servers_is_refused_without_quoting_it() {
        let good = file("127.0.0.1:7800", TOKEN_HEX);
        let cases = [
            String::new(),
            "hunter2".to_owned(),
            good.replace("address", "adress"),
            good.replace("127.0.0.1:7800", "127.0.0.1"),
            good.replace("127.0.0.1:7800", "localhost:7800"),
            good.replace(TOKEN_HEX, &TOKEN_HEX[2..]),
            good.replace(TOKEN_HEX, &format!("{}zz", &TOKEN_HEX[2..])),
            good.replace("server_key = ", "server_key = x"),
            format!("{good}token = {TOKEN_HEX}\n"),
            format!("{good}address = 127.0.0.1:1\n"),
        ];
        for text in &cases {
            let error = parse(text).expect_err("refused");
            assert!(!error.contains("5a5a"), "{error}");
            assert!(!error.contains("hunter2"), "{error}");
        }
    }

    #[test]
    fn an_address_that_leaves_this_host_is_refused() {
        for address in [
            "192.0.2.7:7800",
            "0.0.0.0:7800",
            "[2001:db8::1]:7800",
            "[::]:7800",
            "10.0.0.1:7800",
        ] {
            let error = parse(&file(address, TOKEN_HEX)).expect_err("refused");
            assert!(error.contains("loopback"), "{address}: {error}");
        }
    }

    #[test]
    fn nothing_of_the_token_is_printed() {
        let server = parse(&file("127.0.0.1:7800", TOKEN_HEX)).expect("read");
        let printed = format!("{server:?}");
        assert!(printed.contains("LocalToken(..)"), "{printed}");
        assert!(!printed.contains("5a5a"), "{printed}");
        assert!(!printed.contains("90, 90"), "{printed}");
    }

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir()
                .join(format!("partiesctl-local-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).expect("a temporary directory");
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// Writes the file the way the server does: private.
    fn write(dir: &TempDir, text: &str) -> PathBuf {
        use std::io::Write as _;
        let path = dir.0.join(FILE_NAME);
        let mut file = crate::private_file::create(&path).expect("created");
        file.write_all(text.as_bytes()).expect("written");
        path
    }

    #[test]
    fn a_directory_without_the_file_is_no_server_to_connect_to() {
        let dir = TempDir::new("empty");
        let error = read(&dir.0).expect_err("refused");
        assert_eq!(error.exit_code(), EXIT_CONNECT);
        assert!(error.to_string().contains("--server-data"), "{error}");
        let nowhere = read(&dir.0.join("missing")).expect_err("refused");
        assert_eq!(nowhere.exit_code(), EXIT_CONNECT);
    }

    #[test]
    fn the_file_is_read_from_the_directory_and_its_errors_quote_nothing() {
        let dir = TempDir::new("read");
        let path = write(&dir, &file("127.0.0.1:7800", TOKEN_HEX));
        let server = read(&dir.0).expect("read");
        assert_eq!(server.token.expose(), &[0x5a; TOKEN_LEN]);
        fs::remove_file(&path).expect("removed");

        write(&dir, &file("192.0.2.7:7800", TOKEN_HEX));
        let error = read(&dir.0).expect_err("refused");
        assert_eq!(error.exit_code(), EXIT_FAILED);
        let said = format!("{error} {error:?} {} {}", error.human(), error.json());
        assert!(said.contains(FILE_NAME), "{said}");
        assert!(said.contains("loopback"), "{said}");
        assert!(!said.contains("5a5a"), "{said}");
        fs::remove_file(&path).expect("removed");

        write(&dir, &"x".repeat(MAX_FILE_LEN + 1));
        assert!(
            read(&dir.0)
                .expect_err("refused")
                .to_string()
                .contains("too long")
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_file_others_can_read_is_not_used() {
        use std::os::unix::fs::PermissionsExt as _;

        let dir = TempDir::new("mode");
        let path = write(&dir, &file("127.0.0.1:7800", TOKEN_HEX));
        assert!(read(&dir.0).is_ok());
        for open in [0o640, 0o604, 0o660, 0o644] {
            fs::set_permissions(&path, fs::Permissions::from_mode(open)).expect("chmod");
            let error = read(&dir.0).expect_err("refused");
            assert_eq!(error.exit_code(), EXIT_FAILED);
            assert!(error.to_string().contains("others can read"), "{open:o}");
        }
    }
}
