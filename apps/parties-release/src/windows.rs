//! The Windows installer, from the source tree to one file.
//!
//! 1. The client is built, with the settings of its updater.
//! 2. The program that removes it is built: the installer without a
//!    package.
//! 3. Both are signed ([`authenticode`]).
//! 4. They are packed, with the icon, the licence and the notices of what
//!    other people wrote ([`crate::licences`]).
//! 5. The installer is built around the package, and signed.
//! 6. The bills of materials are put beside it.
//!
//! The executables carry the C runtime: a machine without the Visual C++
//! redistributable runs them.

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use parties_setup::install::check_contents;
use parties_update::bundle::{Bundle, pack};
use parties_update::config::{FEED_VARIABLE, KEY_VARIABLE, PUBLISHER_VARIABLE};
use parties_update::desktop::{CLIENT_EXE, ICON_FILE, UNINSTALL_EXE};
use parties_update::manifest::MAX_PACKAGE_LEN;
use parties_update::{UpdateConfig, Version};

use crate::feed::package_name;
use crate::licences::{self, NOTICES_FILE, Product};
use crate::{ReleaseError, cargo, file, source_root};

/// The target the client is built for.
pub const TARGET: &str = "x86_64-pc-windows-msvc";
const PLATFORM: &str = "windows-x86_64";
/// Names the package to the build script of the installer.
const PACKAGE_VARIABLE: &str = "PARTIES_SETUP_PACKAGE";

/// What the installer is made of.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Order {
    /// The folder the installer is put into.
    pub out: PathBuf,
    /// The address of the feed, as it was given.
    pub feed: Option<String>,
    /// The public release key, as it was given.
    pub key: Option<String>,
    /// The name in the certificate the executables are signed with, which
    /// the client then expects of every update.
    pub publisher: Option<String>,
    /// The program that signs an executable, called with its path.
    pub sign_with: Option<PathBuf>,
    /// A client without an updater was asked for in so many words.
    pub without_updates: bool,
}

/// Checks an order before hours of building.
///
/// # Errors
///
/// A [`ReleaseError`] with what is missing or does not go together.
pub fn check(order: &Order, version: &Version) -> Result<(), ReleaseError> {
    if *version == Version::new(0, 0, 0) {
        return Err(ReleaseError::refused(
            "the version is 0.0.0: set the version of the release in the Cargo.toml of the workspace",
        ));
    }
    let config = UpdateConfig::read(
        order.feed.as_deref(),
        order.key.as_deref(),
        order.publisher.as_deref(),
    )
    .map_err(|error| ReleaseError::refused(error.to_string()))?;
    match (&config, order.without_updates) {
        (None, false) => {
            return Err(ReleaseError::refused(
                "name the feed (--feed) and the public release key (--key), \
                 or ask for a client that does not update itself (--without-updates)",
            ));
        }
        (Some(_), true) => {
            return Err(ReleaseError::refused(
                "--without-updates and a feed do not go together",
            ));
        }
        _ => {}
    }
    if order.publisher.is_some() && order.sign_with.is_none() {
        return Err(ReleaseError::refused(
            "--publisher without --sign-with: such a client would refuse every update of yours",
        ));
    }
    Ok(())
}

/// Builds the installer, and returns where it is.
///
/// # Errors
///
/// A [`ReleaseError`].
pub fn build(order: &Order) -> Result<PathBuf, ReleaseError> {
    let version = parties_update::parse_version(env!("CARGO_PKG_VERSION"))
        .ok_or_else(|| ReleaseError::refused("the version of the workspace is not one"))?;
    check(order, &version)?;
    if !cfg!(windows) {
        return Err(ReleaseError::refused(
            "the Windows installer is built on Windows",
        ));
    }
    let root = source_root()?;
    let target =
        std::env::var_os("CARGO_TARGET_DIR").map_or_else(|| root.join("target"), PathBuf::from);
    let target = std::path::absolute(&target).map_err(file(&target))?;
    let built = |name: &str| target.join(TARGET).join("release").join(name);
    let work = target.join("parties-release");
    fs::create_dir_all(&work).map_err(file(&work))?;

    let given = |value: &Option<String>| value.as_deref().unwrap_or_default().trim().to_owned();
    let updater = [
        (FEED_VARIABLE, given(&order.feed)),
        (KEY_VARIABLE, given(&order.key)),
        (PUBLISHER_VARIABLE, given(&order.publisher)),
    ];
    let build = |package: &str, variables: &[(&str, OsString)]| -> Result<(), ReleaseError> {
        let mut command = cargo(&root);
        command
            .args(["build", "--locked", "--release", "--package", package])
            // With a target named, the flags below are not those of build
            // scripts and macros.
            .args(["--target", TARGET, "--target-dir"])
            .arg(&target)
            .env("RUSTFLAGS", "-C target-feature=+crt-static")
            .env_remove("CARGO_ENCODED_RUSTFLAGS")
            .env_remove(PACKAGE_VARIABLE);
        for (name, value) in variables {
            command.env(name, value);
        }
        run(&mut command)
    };

    // Before the hours of building: a crate without its licence text ends it.
    let papers = licences::papers(Product::Client, TARGET)?;

    build(
        "parties-desktop",
        &updater
            .iter()
            .map(|(name, value)| (*name, OsString::from(value)))
            .collect::<Vec<_>>(),
    )?;
    let client = work.join(CLIENT_EXE);
    copy(&built(CLIENT_EXE), &client)?;
    build("parties-setup", &[])?;
    let uninstall = work.join(UNINSTALL_EXE);
    copy(&built("parties-setup.exe"), &uninstall)?;
    authenticode(order, &client)?;
    authenticode(order, &uninstall)?;

    let read = |path: &Path| fs::read(path).map_err(file(path));
    let package = pack(
        &version,
        PLATFORM,
        &[
            (CLIENT_EXE, &read(&client)?),
            (UNINSTALL_EXE, &read(&uninstall)?),
            (
                ICON_FILE,
                &read(&root.join("apps/parties-setup/res/parties.ico"))?,
            ),
            ("LICENSE.txt", &read(&root.join("LICENSE"))?),
            (NOTICES_FILE, papers.notices.as_bytes()),
        ],
    )
    .map_err(|error| ReleaseError::refused(error.to_string()))?;
    Bundle::read(&package)
        .map_err(|error| ReleaseError::refused(error.to_string()))
        .and_then(|bundle| {
            check_contents(&bundle).map_err(|error| ReleaseError::refused(error.to_string()))
        })?;
    let package_file = work.join("package");
    fs::write(&package_file, package).map_err(file(&package_file))?;

    build(
        "parties-setup",
        &[(PACKAGE_VARIABLE, package_file.into_os_string())],
    )?;
    fs::create_dir_all(&order.out).map_err(file(&order.out))?;
    let name = package_name(&version, PLATFORM)
        .ok_or_else(|| ReleaseError::refused("there are no packages for this platform"))?;
    let setup = order.out.join(name);
    copy(&built("parties-setup.exe"), &setup)?;
    authenticode(order, &setup)?;
    let length = fs::metadata(&setup).map_err(file(&setup))?.len();
    if length > MAX_PACKAGE_LEN {
        return Err(ReleaseError::refused(format!(
            "the installer has {length} bytes: more than a client fetches"
        )));
    }
    for (name, bill) in &papers.boms {
        let path = order.out.join(name);
        fs::write(&path, bill).map_err(file(&path))?;
    }
    Ok(setup)
}

/// **The one place where executables get their Authenticode signature.**
/// `--sign-with <PROGRAM>` names a script that signs the file it is called
/// with, with a time stamp, and `--publisher <NAME>` the name in the
/// certificate. The releases of 1.x are signed by a service that has the
/// certificate (`.github/workflows/release.yml`); those of 2.0 are not
/// connected to it yet, and without a program nothing is signed.
///
/// The name is checked here as the client will check it: a client that
/// expects a name no installer has could never be updated again.
fn authenticode(order: &Order, executable: &Path) -> Result<(), ReleaseError> {
    let Some(program) = &order.sign_with else {
        return Ok(());
    };
    run(Command::new(program).arg(executable))?;
    // The path goes in as a variable: it is data, not a part of the script.
    let answer = Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command"])
        .arg(
            "$s = Get-AuthenticodeSignature -LiteralPath $env:PARTIES_SIGNED; \
             [Console]::OutputEncoding = [Text.Encoding]::UTF8; \
             if ($s.Status -eq 'Valid') { $s.SignerCertificate.GetNameInfo('SimpleName', $false) }",
        )
        .env("PARTIES_SIGNED", executable)
        .output()
        .map_err(file(Path::new("powershell.exe")))?;
    let name = String::from_utf8_lossy(&answer.stdout).trim().to_owned();
    if name.is_empty() {
        return Err(ReleaseError::refused(format!(
            "{} has no valid signature after {}",
            executable.display(),
            program.display()
        )));
    }
    if let Some(publisher) = &order.publisher
        && name != publisher.trim()
    {
        return Err(ReleaseError::refused(format!(
            "the certificate names \"{name}\" and --publisher \"{publisher}\""
        )));
    }
    Ok(())
}

fn copy(from: &Path, to: &Path) -> Result<(), ReleaseError> {
    fs::copy(from, to).map(drop).map_err(file(from))
}

fn run(command: &mut Command) -> Result<(), ReleaseError> {
    let program = PathBuf::from(command.get_program());
    let status = command.status().map_err(file(&program))?;
    if status.success() {
        Ok(())
    } else {
        Err(ReleaseError::refused(format!(
            "{} failed: {status}",
            program.display()
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn order() -> Order {
        let key = parties_update::ReleaseSecret::generate()
            .expect("a key")
            .public()
            .to_string();
        Order {
            out: PathBuf::from("out"),
            feed: Some("https://updates.example.org/parties".to_owned()),
            key: Some(key),
            ..Order::default()
        }
    }

    fn refusal(order: &Order, version: Version) -> String {
        check(order, &version).expect_err("refused").to_string()
    }

    #[test]
    fn an_order_is_checked_before_anything_is_built() {
        let version = Version::new(2, 0, 1);
        check(&order(), &version).expect("right");
        assert!(refusal(&order(), Version::new(0, 0, 0)).contains("0.0.0"));

        let half = Order {
            key: None,
            ..order()
        };
        assert!(refusal(&half, version.clone()).contains("belong together"));
        let plain = Order {
            feed: Some("http://updates.example.org".to_owned()),
            ..order()
        };
        assert!(refusal(&plain, version.clone()).contains("https://"));
        let unsigned = Order {
            publisher: Some("Parties".to_owned()),
            ..order()
        };
        assert!(refusal(&unsigned, version.clone()).contains("--sign-with"));

        // No updater is a thing to ask for, not to forget.
        let mut without = Order {
            out: PathBuf::from("out"),
            ..Order::default()
        };
        assert!(refusal(&without, version.clone()).contains("--without-updates"));
        without.without_updates = true;
        check(&without, &version).expect("asked for");
        let both = Order {
            without_updates: true,
            ..order()
        };
        assert!(refusal(&both, version).contains("do not go together"));
    }
}
