//! Files and directories that only the account of this process may read:
//! the server's database (which holds its identity key) and its backups,
//! the first join code, the local token, and the key file
//! `partiesctl identity new` writes.
//!
//! | System | What "private" is |
//! |---|---|
//! | Unix | Mode `0600` for a file and `0700` for a directory |
//! | Windows | An access list of its own, without what the parent would pass down: full control for the account this process runs as, `SYSTEM` and `Administrators`, nobody else. It is set with the system's `icacls` (no foreign function call) |
//! | Anything else | Not known: [`restrict`] fails, and so does [`create`] |
//!
//! [`create`] makes a new file private before a byte is written to it, and
//! leaves no file behind when that fails: a caller that must not write a
//! secret to a file others can read uses it and writes to what it returns.
//!
//! # One source, two programs
//!
//! This file is compiled twice: as `parties_serverd::private_file`, and
//! into `partiesctl`, which includes it by path
//! (`#[path = "../../parties-serverd/src/private_file.rs"]`) so that the
//! key file of an identity gets the restriction of the server's secret
//! files from the same code. `partiesctl` is a client and must not depend on the
//! server's crates when it runs, and the crates both programs depend on
//! are not the place for it yet. For that reason this file uses the
//! standard library only and names nothing of either crate.

use core::fmt;
use std::fs;
use std::io;
use std::path::Path;

/// Why a private file could not be made.
#[derive(Debug)]
pub enum CreateError {
    /// The file could not be created: it exists already, or the directory
    /// cannot be written.
    Io(io::Error),
    /// The file was created and could not be restricted to this account.
    /// It was removed again: nothing was written to it.
    Restrict(String),
}

impl fmt::Display for CreateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => error.fmt(f),
            Self::Restrict(problem) => write!(
                f,
                "the file cannot be restricted to the account that runs this program ({problem}), so nothing was written to it"
            ),
        }
    }
}

impl std::error::Error for CreateError {}

/// Makes `path` private, as the module documentation says.
///
/// # Errors
///
/// What went wrong, as text. The file or directory is as it was, or
/// partly restricted; it is the caller's to remove.
#[cfg(unix)]
pub fn restrict(path: &Path, directory: bool) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt as _;
    let mode = if directory { 0o700 } else { 0o600 };
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).map_err(|error| error.to_string())
}

/// Makes `path` private, as the module documentation says.
///
/// # Errors
///
/// What went wrong, as text. The file or directory is as it was, or
/// partly restricted; it is the caller's to remove.
#[cfg(windows)]
pub fn restrict(path: &Path, directory: bool) -> Result<(), String> {
    windows_acl::restrict(path, directory)
}

/// Makes `path` private: this system has no way this program knows.
///
/// # Errors
///
/// Always.
#[cfg(not(any(unix, windows)))]
pub fn restrict(_: &Path, _: bool) -> Result<(), String> {
    Err("this system has no file permissions this program knows how to set".to_owned())
}

/// Whether others than the owner can read or write `file`, as far as this
/// program can tell: on Unix by its mode; elsewhere the access list is
/// what [`restrict`] made it, and is not read back.
#[cfg(unix)]
fn open_to_others(file: &fs::File) -> io::Result<bool> {
    use std::os::unix::fs::PermissionsExt as _;
    Ok(file.metadata()?.permissions().mode() & 0o077 != 0)
}

#[cfg(not(unix))]
#[expect(
    clippy::unnecessary_wraps,
    reason = "the same signature as on Unix, where reading the mode can fail"
)]
const fn open_to_others(_: &fs::File) -> io::Result<bool> {
    Ok(false)
}

/// Creates the new, empty file `path`, private before anything is written
/// to it. An existing file is an error, never replaced. When the file
/// cannot be made private it is removed again.
///
/// # Errors
///
/// A [`CreateError`].
pub fn create(path: &Path) -> Result<fs::File, CreateError> {
    // On Unix the file is private from the first instant, by the mode of
    // its creation; elsewhere it is restricted right after.
    #[cfg(unix)]
    let after_creation = |_: &Path| Ok(());
    #[cfg(not(unix))]
    let after_creation = |path: &Path| restrict(path, false);
    create_with(path, after_creation)
}

/// [`create`], with what restricts the new file as an argument.
///
/// # Errors
///
/// A [`CreateError`].
pub fn create_with(
    path: &Path,
    restrict_new: impl FnOnce(&Path) -> Result<(), String>,
) -> Result<fs::File, CreateError> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        // The mode of the creation, which the process's mask can only
        // narrow.
        options.mode(0o600);
    }
    let file = options.open(path).map_err(CreateError::Io)?;
    let checked = restrict_new(path).and_then(|()| match open_to_others(&file) {
        Ok(false) => Ok(()),
        Ok(true) => Err("others can still read it".to_owned()),
        Err(error) => Err(error.to_string()),
    });
    match checked {
        Ok(()) => Ok(file),
        Err(problem) => {
            drop(file);
            let _ = fs::remove_file(path);
            Err(CreateError::Restrict(problem))
        }
    }
}

/// The access lists of Windows, through the system's own tools.
#[cfg(windows)]
pub mod windows_acl {
    use std::os::windows::process::CommandExt as _;
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};

    /// `CREATE_NO_WINDOW`: the tools run without a console window.
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    /// The well-known identifiers of `SYSTEM` and `Administrators`.
    const SYSTEM: &str = "S-1-5-18";
    const ADMINISTRATORS: &str = "S-1-5-32-544";

    /// The longest output of a tool read.
    const MAX_OUTPUT: usize = 64 * 1024;

    fn tool(name: &str) -> PathBuf {
        // The system directory by its absolute path, never a search of
        // PATH or of the current directory.
        let root = std::env::var_os("SystemRoot")
            .map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from);
        root.join("System32").join(name)
    }

    fn run(name: &str, args: &[&std::ffi::OsStr]) -> Result<String, String> {
        let output = Command::new(tool(name))
            .args(args)
            .stdin(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .map_err(|error| format!("{name}: {error}"))?;
        if !output.status.success() {
            return Err(format!("{name} failed: {}", output.status));
        }
        let mut text = output.stdout;
        text.truncate(MAX_OUTPUT);
        Ok(String::from_utf8_lossy(&text).into_owned())
    }

    /// The security identifier of the account this process runs as, from
    /// `whoami /user /fo csv /nh` (`"DOMAIN\name","S-1-5-..."`).
    ///
    /// # Errors
    ///
    /// What went wrong, as text.
    pub fn current_sid() -> Result<String, String> {
        let text = run(
            "whoami.exe",
            &[
                "/user".as_ref(),
                "/fo".as_ref(),
                "csv".as_ref(),
                "/nh".as_ref(),
            ],
        )?;
        let sid = text
            .trim()
            .rsplit(',')
            .next()
            .map(|field| field.trim().trim_matches('"'))
            .filter(|sid| {
                sid.starts_with("S-1-")
                    && sid.len() <= 184
                    && sid
                        .chars()
                        .all(|c| c.is_ascii_digit() || c == '-' || c == 'S')
            })
            .ok_or_else(|| "whoami gave no security identifier".to_owned())?;
        Ok(sid.to_owned())
    }

    /// Replaces the access list of `path`, as the module says.
    ///
    /// # Errors
    ///
    /// What went wrong, as text.
    pub fn restrict(path: &Path, directory: bool) -> Result<(), String> {
        restrict_and_share(path, directory, None)
    }

    /// [`restrict`], with full control for one more account, by its name:
    /// the account of a service whose file somebody else makes.
    ///
    /// # Errors
    ///
    /// What went wrong, as text.
    pub fn restrict_and_share(
        path: &Path,
        directory: bool,
        account: Option<&str>,
    ) -> Result<(), String> {
        let sid = format!("*{}", current_sid()?);
        let mut accounts = vec![sid.as_str()];
        accounts.extend(account);
        grant_only(path, directory, &accounts)
    }

    /// The access list of `path` is full control for `accounts` (names, or
    /// identifiers after a `*`), `SYSTEM` and `Administrators`, and nothing
    /// inherited. What is granted to others on `path` itself stays: a new
    /// file has no such entries.
    fn grant_only(path: &Path, directory: bool, accounts: &[&str]) -> Result<(), String> {
        let inherit = if directory { "(OI)(CI)F" } else { "F" };
        let grants: Vec<String> = accounts
            .iter()
            .map(|account| (*account).to_owned())
            .chain([SYSTEM, ADMINISTRATORS].map(|sid| format!("*{sid}")))
            .map(|account| format!("{account}:{inherit}"))
            .collect();
        let mut args: Vec<&std::ffi::OsStr> = vec![
            path.as_os_str(),
            "/inheritance:r".as_ref(),
            "/grant:r".as_ref(),
        ];
        args.extend(grants.iter().map(std::ffi::OsStr::new));
        args.push("/q".as_ref());
        run("icacls.exe", &args).map(drop)
    }

    /// Makes the directory `dir` where it is missing and gives it, with
    /// everything in it, to `account` (a name, or an identifier after a
    /// `*`), `SYSTEM` and `Administrators`, whoever made it: the
    /// administrators own all of it, `dir` has an access list of its own,
    /// and what is in it has the one it inherits from there.
    ///
    /// The directory may have been made by anybody, with anything in it, so
    /// the order is: first nobody else gets into it any more, then what is
    /// in it is looked at. A link in it is refused: what it leads to is not
    /// the directory's.
    ///
    /// Needs the rights of an administrator.
    ///
    /// # Errors
    ///
    /// What went wrong, as text.
    pub fn give_directory(dir: &Path, account: &str) -> Result<(), String> {
        std::fs::create_dir_all(dir).map_err(|error| error.to_string())?;
        give(dir, account, true)
    }

    /// [`give_directory`], of a directory that is there; without the
    /// change of the owner, which only an administrator can make, when
    /// `own` is false.
    pub(super) fn give(dir: &Path, account: &str, own: bool) -> Result<(), String> {
        let administrators = format!("*{ADMINISTRATORS}");
        let set_owner = |path: &Path, below: bool| {
            if !own {
                return Ok(());
            }
            let mut args = vec![
                path.as_os_str(),
                "/setowner".as_ref(),
                administrators.as_ref(),
            ];
            if below {
                args.push("/t".as_ref());
            }
            args.push("/q".as_ref());
            run("icacls.exe", &args).map(drop)
        };
        // An owner can always change the access list back: the owner first.
        set_owner(dir, false)?;
        // Only what is inherited is left, and then not that either.
        run(
            "icacls.exe",
            &[dir.as_os_str(), "/reset".as_ref(), "/q".as_ref()],
        )?;
        grant_only(dir, true, &[account])?;
        refuse_links(dir)?;
        for entry in std::fs::read_dir(dir).map_err(|error| error.to_string())? {
            let path = entry.map_err(|error| error.to_string())?.path();
            set_owner(&path, true)?;
            run(
                "icacls.exe",
                &[
                    path.as_os_str(),
                    "/reset".as_ref(),
                    "/t".as_ref(),
                    "/q".as_ref(),
                ],
            )?;
        }
        Ok(())
    }

    /// Fails when anything below `dir` is a link of any kind (a junction
    /// is one).
    fn refuse_links(dir: &Path) -> Result<(), String> {
        let mut directories = vec![dir.to_path_buf()];
        while let Some(directory) = directories.pop() {
            for entry in std::fs::read_dir(&directory).map_err(|error| error.to_string())? {
                let entry = entry.map_err(|error| error.to_string())?;
                let kind = entry.file_type().map_err(|error| error.to_string())?;
                if kind.is_symlink() {
                    return Err(format!("{} is a link", entry.path().display()));
                }
                if kind.is_dir() {
                    directories.push(entry.path());
                }
            }
        }
        Ok(())
    }

    /// Whether the access list of `path` names `account`.
    #[must_use]
    pub fn names(path: &Path, account: &str) -> bool {
        show(path).is_ok_and(|list| list.contains(&format!("{account}:(")))
    }

    /// The access list of `path` as `icacls` prints it, for tests and
    /// diagnostics.
    ///
    /// # Errors
    ///
    /// What went wrong, as text.
    pub fn show(path: &Path) -> Result<String, String> {
        run("icacls.exe", &[path.as_os_str()])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write as _;

    fn temp_dir(name: &str) -> std::path::PathBuf {
        let path =
            std::env::temp_dir().join(format!("parties-private-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("a temporary directory");
        path
    }

    #[test]
    fn a_new_file_is_private_and_an_existing_one_is_not_replaced() {
        let dir = temp_dir("create");
        let path = dir.join("secret");
        let mut file = create(&path).expect("created");
        file.write_all(b"secret").expect("written");
        drop(file);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = fs::metadata(&path).expect("there").permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        #[cfg(windows)]
        {
            let list = windows_acl::show(&path).expect("icacls runs");
            // "(I)" marks an inherited entry; none is left.
            assert!(!list.contains("(I)"), "{list}");
            for broad in ["Everyone", "BUILTIN\\Users", "Authenticated Users"] {
                assert!(!list.contains(broad), "{broad} in {list}");
            }
        }
        assert!(matches!(create(&path), Err(CreateError::Io(_))));
        assert_eq!(fs::read(&path).expect("readable"), b"secret");
        let _ = fs::remove_dir_all(&dir);
    }

    /// Every service of Windows has an account of this kind, and this one
    /// is on every Windows.
    #[cfg(windows)]
    const A_SERVICE_ACCOUNT: &str = "NT SERVICE\\TrustedInstaller";

    #[cfg(windows)]
    #[test]
    fn a_private_file_can_be_shared_with_the_account_of_a_service() {
        let dir = temp_dir("shared");
        let path = dir.join("secret");
        let file = create_with(&path, |path| {
            windows_acl::restrict_and_share(path, false, Some(A_SERVICE_ACCOUNT))
        })
        .expect("created");
        drop(file);
        assert!(windows_acl::names(&path, A_SERVICE_ACCOUNT));
        assert!(!windows_acl::names(&path, "NT SERVICE\\PartiesServer"));
        let list = windows_acl::show(&path).expect("icacls runs");
        assert!(!list.contains("(I)"), "{list}");
        // Still this account's, too.
        fs::write(&path, b"secret").expect("writable");
        let _ = fs::remove_dir_all(&dir);
    }

    /// What `service install` does to a data directory, but for the owner,
    /// which only an administrator can change.
    #[cfg(windows)]
    #[test]
    fn a_directory_that_is_given_away_has_no_other_access_left() {
        let dir = temp_dir("given");
        let below = dir.join("backups");
        fs::create_dir(&below).expect("made");
        let open = dir.join("parties.db");
        fs::write(&open, b"").expect("written");
        let restricted = below.join("manual-1.db");
        drop(create(&restricted).expect("created"));
        // Open to everybody, as whoever made the directory liked it.
        for path in [&dir, &open] {
            let done = std::process::Command::new("icacls.exe")
                .arg(path)
                .args(["/grant", "*S-1-1-0:F", "/q"])
                .output()
                .expect("icacls runs");
            assert!(done.status.success());
        }
        let me = format!("*{}", windows_acl::current_sid().expect("an account"));
        windows_acl::give(&dir, &me, false).expect("given");
        let list = windows_acl::show(&dir).expect("icacls runs");
        assert_eq!(list.matches(":(OI)(CI)(F)").count(), 3, "{list}");
        assert!(!list.contains("(I)"), "{list}");
        for path in [&below, &open, &restricted] {
            let list = windows_acl::show(path).expect("icacls runs");
            // Three entries, all from the directory.
            assert_eq!(list.matches("(I)").count(), 3, "{list}");
            assert_eq!(list.matches("(F)").count(), 3, "{list}");
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_file_that_cannot_be_restricted_is_removed_again_unwritten() {
        let dir = temp_dir("unrestricted");
        let path = dir.join("secret");
        // What the system's tool answers when it cannot do it.
        let error = create_with(&path, |_| Err("icacls.exe failed: exit code: 5".to_owned()))
            .expect_err("refused");
        let CreateError::Restrict(problem) = &error else {
            panic!("the restriction failed, not the creation: {error}");
        };
        assert!(problem.contains("icacls.exe failed"), "{problem}");
        assert!(!path.exists(), "no file is left for a secret to go into");
        // The name is free again: the next attempt is a new file.
        let file = create_with(&path, |_| Ok(())).expect("created");
        assert_eq!(file.metadata().expect("there").len(), 0);
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn a_file_others_can_still_read_is_not_handed_out() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = temp_dir("opened");
        let path = dir.join("secret");
        // Something widened the mode between the creation and the check.
        let error = create_with(&path, |path| {
            fs::set_permissions(path, fs::Permissions::from_mode(0o644))
                .map_err(|error| error.to_string())
        })
        .expect_err("refused");
        assert!(matches!(error, CreateError::Restrict(_)), "{error}");
        assert!(!path.exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_file_that_cannot_be_created_is_an_error_that_names_no_content() {
        let dir = temp_dir("missing");
        let error = create(&dir.join("no-such-directory").join("secret")).expect_err("refused");
        assert!(matches!(error, CreateError::Io(_)));
        let said = CreateError::Restrict("icacls failed".to_owned()).to_string();
        assert!(said.contains("nothing was written"), "{said}");
        let _ = fs::remove_dir_all(&dir);
    }
}
