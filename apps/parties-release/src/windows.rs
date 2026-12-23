//! The Windows installer, from the source tree to one file.
//!
//! 1. The client is built, with the settings of its updater.
//! 2. The program that removes it is built: the installer without a
//!    package.
//! 3. Both are signed.
//! 4. They are packed, with the icon, the licence and the notices of what
//!    other people wrote ([`crate::licences`]).
//! 5. The installer is built around the package, and signed.
//! 6. The bills of materials are put beside it.
//!
//! [`build`] does all of it on one machine. Where the signature is made on
//! another one, on which nothing is compiled, [`programs`] is steps 1 and 2,
//! and [`installer`] is 4 to 6 without the signature.
//!
//! The executables carry the C runtime: a machine without the Visual C++
//! redistributable runs them.

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use parties_setup::install::check_contents;
use parties_update::bundle::{Bundle, pack};
use parties_update::config::{CHANNEL_VARIABLE, FEED_VARIABLE, KEY_VARIABLE, PUBLISHER_VARIABLE};
use parties_update::desktop::{CLIENT_EXE, ICON_FILE, UNINSTALL_EXE};
use parties_update::manifest::MAX_PACKAGE_LEN;
use parties_update::release_files::package_name;
use parties_update::{UpdateConfig, Version};

use crate::licences::{self, NOTICES_FILE, Product};
use crate::{ReleaseError, cargo, file, made_for, source_root};

mod signature;

/// The target the client is built for.
pub const TARGET: &str = "x86_64-pc-windows-msvc";
const PLATFORM: &str = "windows-x86_64";
/// What cargo calls the installer, and the program that removes the client.
const SETUP_EXE: &str = "parties-setup.exe";
/// What is signed before it is packed.
const PROGRAMS: [&str; 2] = [CLIENT_EXE, UNINSTALL_EXE];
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
    /// The channel the client is made for, as it was given.
    pub channel: Option<String>,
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
    check_updater(order, version)?;
    if order.publisher.is_some() && order.sign_with.is_none() {
        return Err(ReleaseError::refused(
            "--publisher without --sign-with: such a client would refuse every update of yours",
        ));
    }
    Ok(())
}

/// Checks the version and the updater the client is built with.
fn check_updater(order: &Order, version: &Version) -> Result<(), ReleaseError> {
    if *version == Version::new(0, 0, 0) {
        return Err(ReleaseError::refused(
            "the version is 0.0.0: set the version of the release in the Cargo.toml of the workspace",
        ));
    }
    let config = UpdateConfig::read(
        order.feed.as_deref(),
        order.key.as_deref(),
        order.channel.as_deref(),
        order.publisher.as_deref(),
    )
    .map_err(|error| ReleaseError::refused(error.to_string()))?;
    match (&config, order.without_updates) {
        (None, false) => Err(ReleaseError::refused(
            "name the feed (--feed) and the public release key (--key), \
             or ask for a client that does not update itself (--without-updates)",
        )),
        (Some(_), true) => Err(ReleaseError::refused(
            "--without-updates and a feed do not go together",
        )),
        _ => Ok(()),
    }
}

/// The version of the workspace, which is the one of the release.
fn version() -> Result<Version, ReleaseError> {
    parties_update::parse_version(env!("CARGO_PKG_VERSION"))
        .ok_or_else(|| ReleaseError::refused("the version of the workspace is not one"))
}

/// Builds the installer, and returns where it is: every step of it, for a
/// release by hand.
///
/// # Errors
///
/// A [`ReleaseError`].
pub fn build(order: &Order) -> Result<PathBuf, ReleaseError> {
    check(order, &version()?)?;
    let build = Build::here()?;
    let work = build.target.join("parties-release");
    write_programs(&build, order, &work)?;
    for program in PROGRAMS {
        authenticode(order, &work.join(program))?;
    }
    let setup = pack_programs(&build, &work, &order.out)?;
    authenticode(order, &setup)?;
    check_length(&setup)?;
    Ok(setup)
}

/// The first stage: builds the client and the program that removes it into
/// the folder of the order, with the notices and the bills of materials.
/// They are signed after it, whatever the order says.
///
/// # Errors
///
/// A [`ReleaseError`].
pub fn programs(order: &Order) -> Result<(), ReleaseError> {
    check_updater(order, &version()?)?;
    write_programs(&Build::here()?, order, &order.out)
}

/// The second stage: builds the installer around what the first one put into
/// the folder `programs`, and returns where it is. With a `publisher` both
/// programs have to be signed in that name. The installer is signed after it.
///
/// # Errors
///
/// A [`ReleaseError`].
pub fn installer(
    programs: &Path,
    out: &Path,
    publisher: Option<&str>,
) -> Result<PathBuf, ReleaseError> {
    let build = Build::here()?;
    if let Some(publisher) = publisher {
        for program in PROGRAMS {
            signature::check(&programs.join(program), Some(publisher))?;
        }
    }
    let setup = pack_programs(&build, programs, out)?;
    check_length(&setup)?;
    Ok(setup)
}

/// The source tree, and where cargo puts what it builds of it.
struct Build {
    root: PathBuf,
    target: PathBuf,
}

impl Build {
    fn here() -> Result<Self, ReleaseError> {
        if !cfg!(windows) {
            return Err(ReleaseError::refused(
                "the Windows installer is built on Windows",
            ));
        }
        let root = source_root()?;
        let target =
            std::env::var_os("CARGO_TARGET_DIR").map_or_else(|| root.join("target"), PathBuf::from);
        let target = std::path::absolute(&target).map_err(file(&target))?;
        Ok(Self { root, target })
    }

    /// Builds the `package`, with `variables` in its environment, and
    /// returns where its program `name` is.
    fn program(
        &self,
        package: &str,
        name: &str,
        variables: &[(&str, OsString)],
    ) -> Result<PathBuf, ReleaseError> {
        let mut command = cargo(&self.root);
        command
            .args(["build", "--locked", "--release", "--package", package])
            // With a target named, the flags below are not those of build
            // scripts and macros.
            .args(["--target", TARGET, "--target-dir"])
            .arg(&self.target)
            .env("RUSTFLAGS", "-C target-feature=+crt-static")
            .env_remove("CARGO_ENCODED_RUSTFLAGS")
            .env_remove(PACKAGE_VARIABLE)
            .envs(variables.iter().map(|(name, value)| (name, value)));
        run(&mut command)?;
        Ok(self.target.join(TARGET).join("release").join(name))
    }
}

/// What the client is built with. What the order does not name is empty and
/// not left out: this program may have the variable itself.
fn updater_settings(order: &Order) -> [(&'static str, OsString); 4] {
    let given = |value: &Option<String>| value.as_deref().unwrap_or_default().trim().into();
    [
        (FEED_VARIABLE, given(&order.feed)),
        (KEY_VARIABLE, given(&order.key)),
        (CHANNEL_VARIABLE, given(&order.channel)),
        (PUBLISHER_VARIABLE, given(&order.publisher)),
    ]
}

/// Puts everything the installer is made of into `folder`, not signed yet.
fn write_programs(build: &Build, order: &Order, folder: &Path) -> Result<(), ReleaseError> {
    // Before the hours of building: a crate without its licence text ends it.
    let papers = licences::papers(Product::Client, TARGET)?;
    licences::write(&papers, folder)?;
    let client = build.program("parties-desktop", CLIENT_EXE, &updater_settings(order))?;
    copy(&client, &folder.join(CLIENT_EXE))?;
    let uninstall = build.program("parties-setup", SETUP_EXE, &[])?;
    copy(&uninstall, &folder.join(UNINSTALL_EXE))
}

/// Builds the installer around the content of `folder` into `out`, and puts
/// the bills of materials beside it.
fn pack_programs(build: &Build, folder: &Path, out: &Path) -> Result<PathBuf, ReleaseError> {
    let version = version()?;
    let read = |path: &Path| fs::read(path).map_err(file(path));
    // They have the version in their names: what was built of another one
    // ends it here.
    let bills = Product::Client
        .bill_names(env!("CARGO_PKG_VERSION"), TARGET)
        .into_iter()
        .map(|name| Ok((read(&folder.join(&name))?, name)))
        .collect::<Result<Vec<_>, ReleaseError>>()?;
    let client = folder.join(CLIENT_EXE);
    let client_bytes = read(&client)?;
    let package = pack(
        &version,
        PLATFORM,
        &made_for::of_client(&client, &client_bytes)?,
        &[
            (CLIENT_EXE, &client_bytes),
            (UNINSTALL_EXE, &read(&folder.join(UNINSTALL_EXE))?),
            (
                ICON_FILE,
                &read(&build.root.join("apps/parties-setup/res/parties.ico"))?,
            ),
            ("LICENSE.txt", &read(&build.root.join("LICENSE"))?),
            (NOTICES_FILE, &read(&folder.join(NOTICES_FILE))?),
        ],
    )
    .map_err(|error| ReleaseError::refused(error.to_string()))?;
    Bundle::read(&package)
        .map_err(|error| ReleaseError::refused(error.to_string()))
        .and_then(|bundle| {
            check_contents(&bundle).map_err(|error| ReleaseError::refused(error.to_string()))
        })?;
    let package_file = build.target.join("parties-release-package");
    fs::write(&package_file, package).map_err(file(&package_file))?;
    let built = build.program(
        "parties-setup",
        SETUP_EXE,
        &[(PACKAGE_VARIABLE, package_file.into_os_string())],
    )?;

    fs::create_dir_all(out).map_err(file(out))?;
    let name = package_name(&version, PLATFORM)
        .ok_or_else(|| ReleaseError::refused("there are no packages for this platform"))?;
    let setup = out.join(name);
    copy(&built, &setup)?;
    for (bill, name) in &bills {
        let path = out.join(name);
        fs::write(&path, bill).map_err(file(&path))?;
    }
    Ok(setup)
}

/// Refuses an installer no client would fetch.
fn check_length(setup: &Path) -> Result<(), ReleaseError> {
    let length = fs::metadata(setup).map_err(file(setup))?.len();
    if length > MAX_PACKAGE_LEN {
        return Err(ReleaseError::refused(format!(
            "the installer has {length} bytes: more than a client fetches"
        )));
    }
    Ok(())
}

/// Signs `executable` with the program of the order, if it names one:
/// `--sign-with <PROGRAM>` is a script that signs the file it is called
/// with, with a time stamp. In a workflow another job signs instead, between
/// the stages (`.github/scripts/sign-windows.ps1`).
///
/// The name in the certificate is checked here as the client will check it:
/// a client that expects a name no installer has could never be updated
/// again.
fn authenticode(order: &Order, executable: &Path) -> Result<(), ReleaseError> {
    let Some(program) = &order.sign_with else {
        return Ok(());
    };
    run(Command::new(program).arg(executable))?;
    signature::check(executable, order.publisher.as_deref())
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
        let no_channel = Order {
            channel: Some("a/b".to_owned()),
            ..order()
        };
        assert!(refusal(&no_channel, version.clone()).contains("PARTIES_UPDATE_CHANNEL"));
        let unsigned = Order {
            publisher: Some("Parties".to_owned()),
            ..order()
        };
        assert!(refusal(&unsigned, version.clone()).contains("--sign-with"));
        // Its programs are signed elsewhere, before the installer is built.
        check_updater(&unsigned, &version).expect("the first stage takes it");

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

    #[test]
    fn the_client_is_built_for_the_channel_of_the_order() {
        let channel = |channel: Option<&str>| {
            let order = Order {
                channel: channel.map(str::to_owned),
                ..order()
            };
            let settings = updater_settings(&order);
            let read = |name| {
                let (_, value) = settings.iter().find(|(known, _)| *known == name)?;
                value.to_str()
            };
            let config = UpdateConfig::read(
                read("PARTIES_UPDATE_FEED"),
                read("PARTIES_UPDATE_KEY"),
                read("PARTIES_UPDATE_CHANNEL"),
                read("PARTIES_UPDATE_PUBLISHER"),
            );
            let config = config.expect("complete").expect("settings");
            config.channel.to_string()
        };
        assert_eq!(channel(None), "stable");
        assert_eq!(channel(Some("beta")), "beta");
        assert_eq!(channel(Some("new-mixer")), "new-mixer");
    }

    #[cfg(windows)]
    #[test]
    fn the_second_stage_builds_nothing_of_what_the_first_did_not_make() {
        let temp = tempfile::tempdir().expect("a directory");
        let (folder, out) = (temp.path().join("programs"), temp.path().join("out"));
        fs::create_dir(&folder).expect("made");
        let refused = |publisher| {
            let error = installer(&folder, &out, publisher).expect_err("refused");
            assert!(!out.exists());
            error.to_string()
        };
        // The bills of materials are those of another version.
        for program in PROGRAMS {
            fs::write(folder.join(program), "MZ").expect("written");
        }
        for bill in Product::Client.bill_names("1.9.9", TARGET) {
            fs::write(folder.join(bill), "{}").expect("written");
        }
        let version = env!("CARGO_PKG_VERSION");
        assert!(refused(None).contains(&format!("parties-{version}-")));
        // Whoever forgets to sign in between hears of it.
        let said = refused(Some("Parties"));
        assert!(said.contains("no valid signature"), "{said}");
        // And of the program that is not signed when the other one is.
        let windows = std::env::var_os("SystemRoot").expect("a Windows");
        let signed = Path::new(&windows).join("explorer.exe");
        fs::copy(signed, folder.join(CLIENT_EXE)).expect("copied");
        let said = refused(Some("Microsoft Windows"));
        assert!(said.contains(UNINSTALL_EXE), "{said}");
    }
}
