//! `Parties.app`: the client as a bundle, which is what macOS gives the
//! microphone, the notifications and the links of `parties://` to; and the
//! disk image people download it in.
//!
//! The executable is built before (`cargo build --package parties-desktop`)
//! and put into the bundle here, with the `Info.plist`, the icon, the
//! licence and the notices of what other people wrote; then all of it is
//! signed. Without an identity the signature is an ad hoc one: good for the
//! machine it was made on, and refused by every other one that gets the
//! bundle from the internet.
//!
//! The client is asked for its version first (`--version`, which it answers
//! before it opens anything), and one of another version than the workspace
//! is refused: the `Info.plist` would promise what the client is not, and a
//! client that updated to it would be offered the same update for ever. On a
//! machine with the key of the signature it can be left out: the client is
//! the code of hundreds of crates, and `codesign` signs for whoever runs
//! there. Then the client has to be asked where it is built.
//!
//! The image holds the bundle beside a link to the Applications folder, for
//! the user to pull the one onto the other. It is also the package of the
//! feed: a client takes the bundle out of it to update itself. It is signed
//! like the bundle, and the identifier in its signature says which channel the
//! client was made for ([`parties_update::made_for`]). With a profile of
//! `notarytool` Apple looks at it and its ticket is put into it, so that a Mac
//! without the internet opens it too.

use std::ffi::OsStr;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use parties_update::MadeFor;
use parties_update::mac::{APP, EXECUTABLE, image_identifier};

use crate::licences::{self, NOTICES_FILE, Papers, Product};
use crate::{ReleaseError, file, made_for, source_root};

mod busy;
mod client;
mod signature;

pub use client::VersionCheck;
use client::{Processor, ask_version};
pub(crate) use signature::identifier;

/// The version of the workspace.
const VERSION: &str = env!("CARGO_PKG_VERSION");

const INFO: &str = include_str!("../res/Info.plist");
const ICON: &[u8] = include_bytes!("../res/AppIcon.icns");
const ENTITLEMENTS: &str = include_str!("../res/Parties.entitlements");

/// What the bundle is made of.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Order {
    /// The executable of the client.
    pub binary: PathBuf,
    /// The folder the bundle is put into.
    pub out: PathBuf,
    /// The identity in the keychain to sign with; an ad hoc signature
    /// without one.
    pub sign_with: Option<String>,
    /// Do not start the client to ask for its version.
    pub do_not_start: bool,
}

/// Where `notarytool` finds the credentials for Apple: the profile that its
/// `store-credentials` made.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Notary {
    /// The name of the profile.
    pub profile: String,
    /// The file of the keychain with it; where `notarytool` looks by itself
    /// without one.
    pub keychain: Option<PathBuf>,
}

/// A bundle or an image that was made. Printed, it says where it is, and
/// what was not looked at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Outcome {
    /// Where it is.
    pub path: PathBuf,
    /// Whether the client in it was asked for its version.
    pub version: VersionCheck,
}

impl fmt::Display for Outcome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.path.display())?;
        let why = match self.version {
            VersionCheck::Passed => return Ok(()),
            VersionCheck::DoesNotRun => "it does not run on this Mac",
            VersionCheck::NotStarted => "it was not started, as ordered",
        };
        write!(
            f,
            "\nThe version of the client was not checked: {why}. It has to be {VERSION}."
        )
    }
}

/// Makes the bundle, and returns where it is.
///
/// # Errors
///
/// A [`ReleaseError`]: not on macOS, a file, an executable that is not one
/// for a Mac or not the client of this version, a crate without the text of
/// its licence, or what `codesign` said no to.
pub fn bundle(order: &Order) -> Result<Outcome, ReleaseError> {
    make(order).map(|made| Outcome {
        path: made.app,
        version: made.version,
    })
}

/// Makes the bundle and the disk image with it, and returns where the image
/// is. The bills of materials are put beside it.
///
/// # Errors
///
/// As [`bundle`]; also what `hdiutil` or Apple said no to.
pub fn image(order: &Order, notarise_with: Option<&Notary>) -> Result<Outcome, ReleaseError> {
    if notarise_with.is_some() && order.sign_with.is_none() {
        return Err(ReleaseError::refused(
            "Apple looks only at what is signed with a Developer ID: name it with --sign-with",
        ));
    }
    let made = make(order)?;
    let image = order.out.join(made.processor.image_name()?);
    let shown = order.out.join("image");
    remove(&shown)?;
    fs::create_dir_all(&shown).map_err(file(&shown))?;
    let written = write_image(&made.app, &shown, &image);
    remove(&shown)?;
    written?;
    let says = image_identifier(&made.made_for);
    run(&mut image_signature(
        &image,
        &says,
        order.sign_with.as_deref(),
    ))?;
    if let Some(notary) = notarise_with {
        // It also ends well when Apple refused: its last words say which.
        let said = run(&mut submission(&image, notary))?;
        if !accepted(&said) {
            return Err(ReleaseError::refused(format!(
                "Apple did not accept the image: {}",
                said.trim()
            )));
        }
        run(Command::new("/usr/bin/xcrun")
            .args(["stapler", "staple"])
            .arg(&image))?;
    }
    // Whoever signs the release goes by it, on any system.
    if identifier(&fs::read(&image).map_err(file(&image))?) != Some(&says) {
        return Err(ReleaseError::refused(format!(
            "the signature of {} cannot be read back",
            image.display()
        )));
    }
    for (name, bill) in &made.papers.boms {
        let path = order.out.join(name);
        fs::write(&path, bill).map_err(file(&path))?;
    }
    Ok(Outcome {
        path: image,
        version: made.version,
    })
}

/// Writes the disk image `image` with `app` in it, through the folder
/// `shown`, which becomes what the user sees.
fn write_image(app: &Path, shown: &Path, image: &Path) -> Result<(), ReleaseError> {
    // Copies a bundle with all that belongs to its signature.
    run(Command::new("/usr/bin/ditto").arg(app).arg(shown.join(APP)))?;
    #[cfg(unix)]
    {
        let link = shown.join("Applications");
        std::os::unix::fs::symlink("/Applications", &link).map_err(file(&link))?;
    }
    let mut create = Command::new("/usr/bin/hdiutil");
    create
        .args(["create", "-ov", "-volname", "Parties", "-fs", "HFS+"])
        .args(["-format", "ULMO", "-srcfolder"])
        .arg(shown)
        .arg(image);
    busy::patiently(|| run(&mut create), std::thread::sleep)?;
    Ok(())
}

/// What signs `image` under the name `identifier`: with an identity of the
/// keychain, or for this machine only.
fn image_signature(image: &Path, identifier: &str, identity: Option<&str>) -> Command {
    let mut command = Command::new("/usr/bin/codesign");
    command.args(["--force", "--identifier", identifier]);
    if identity.is_some() {
        command.arg("--timestamp");
    }
    command.args(["--sign", identity.unwrap_or("-")]).arg(image);
    command
}

/// What has Apple look at `image` and waits for the answer.
fn submission(image: &Path, notary: &Notary) -> Command {
    let mut command = Command::new("/usr/bin/xcrun");
    command.args(["notarytool", "submit"]).arg(image);
    command.args(["--wait", "--keychain-profile", &notary.profile]);
    if let Some(keychain) = &notary.keychain {
        command.arg("--keychain").arg(keychain);
    }
    command
}

/// Whether the last state `notarytool` told is that Apple accepted it.
fn accepted(said: &str) -> bool {
    said.lines()
        .filter_map(|line| line.trim().strip_prefix("status:"))
        .next_back()
        .is_some_and(|status| status.trim() == "Accepted")
}

/// A bundle, and what is known of it.
struct Made {
    app: PathBuf,
    version: VersionCheck,
    made_for: MadeFor,
    processor: Processor,
    papers: Papers,
}

fn make(order: &Order) -> Result<Made, ReleaseError> {
    if !cfg!(target_os = "macos") {
        return Err(ReleaseError::refused(
            "the macOS bundle is made on macOS: only there it can be signed",
        ));
    }
    let binary = fs::read(&order.binary).map_err(file(&order.binary))?;
    let processor = Processor::of(&binary).ok_or_else(|| {
        ReleaseError::refused(format!(
            "{} is not an executable for one kind of Mac",
            order.binary.display()
        ))
    })?;
    let made_for = made_for::of_client(&order.binary, &binary)?;
    // Now, and not with the result: Apple takes minutes to look at an image.
    eprintln!("{}", made_for::announcement(&order.binary, &made_for));
    let version = if order.do_not_start {
        VersionCheck::NotStarted
    } else {
        ask_version(&order.binary, processor)?
    };
    let papers = licences::papers(Product::Client, processor.target())?;
    let licence = source_root()?.join("LICENSE");
    let licence = fs::read(&licence).map_err(file(&licence))?;
    let app = lay_out(&order.out, &binary, &licence, &papers.notices)?;
    sign(&app, order.sign_with.as_deref())?;
    Ok(Made {
        app,
        version,
        made_for,
        processor,
        papers,
    })
}

/// Removes a folder of an earlier run, if there is one.
fn remove(folder: &Path) -> Result<(), ReleaseError> {
    match fs::remove_dir_all(folder) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(file(folder)(error)),
        _ => Ok(()),
    }
}

/// Runs a program of the system, and returns what it printed.
fn run(command: &mut Command) -> Result<String, ReleaseError> {
    let program = PathBuf::from(command.get_program());
    let output = command.output().map_err(file(&program))?;
    if output.status.success() {
        return Ok(String::from_utf8_lossy(&output.stdout).into_owned());
    }
    let (said, printed) = (
        String::from_utf8_lossy(&output.stderr),
        String::from_utf8_lossy(&output.stdout),
    );
    let name = program.file_name().unwrap_or_default().to_string_lossy();
    Err(ReleaseError::refused(format!(
        "{name}: {}",
        format!("{}\n{}", said.trim(), printed.trim()).trim()
    )))
}

/// Puts the files of the bundle in their places in `out`, in place of an
/// older one.
fn lay_out(
    out: &Path,
    binary: &[u8],
    licence: &[u8],
    notices: &str,
) -> Result<PathBuf, ReleaseError> {
    let app = out.join(APP);
    remove(&app)?;
    let contents = app.join("Contents");
    let write = |path: PathBuf, content: &[u8]| -> Result<PathBuf, ReleaseError> {
        if let Some(folder) = path.parent() {
            fs::create_dir_all(folder).map_err(file(folder))?;
        }
        fs::write(&path, content).map_err(file(&path))?;
        Ok(path)
    };
    write(contents.join("Info.plist"), info().as_bytes())?;
    let resources = contents.join("Resources");
    write(resources.join("AppIcon.icns"), ICON)?;
    write(resources.join("LICENSE.txt"), licence)?;
    write(resources.join(NOTICES_FILE), notices.as_bytes())?;
    let executable = write(contents.join("MacOS").join(EXECUTABLE), binary)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&executable, fs::Permissions::from_mode(0o755))
            .map_err(file(&executable))?;
    }
    #[cfg(not(unix))]
    let _ = executable;
    Ok(app)
}

/// The `Info.plist`, with the version of the workspace.
fn info() -> String {
    INFO.replace("@VERSION@", VERSION)
}

fn sign(app: &Path, identity: Option<&str>) -> Result<(), ReleaseError> {
    let entitlements = app.with_extension("entitlements");
    fs::write(&entitlements, ENTITLEMENTS).map_err(file(&entitlements))?;
    let mut command = Command::new("/usr/bin/codesign");
    command.args(["--force", "--options", "runtime", "--entitlements"]);
    command.arg(&entitlements);
    if identity.is_some() {
        command.arg("--timestamp");
    }
    command.args([OsStr::new("--sign"), OsStr::new(identity.unwrap_or("-"))]);
    let signed = run(command.arg(app));
    fs::remove_file(&entitlements).map_err(file(&entitlements))?;
    signed.map(drop)
}

#[cfg(test)]
mod tests;
