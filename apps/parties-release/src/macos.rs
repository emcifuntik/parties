//! `Parties.app`: the client as a bundle, which is what macOS gives the
//! microphone, the notifications and the links of `parties://` to.
//!
//! The executable is built before (`cargo build --package parties-desktop`)
//! and put into the bundle here, with the `Info.plist` and the icon; then
//! all of it is signed. Without an identity the signature is an ad hoc one:
//! good for the machine it was made on, and refused by every other one that
//! gets the bundle from the internet. The disk image, the notices of what
//! other people wrote and Apple's notarisation belong to the release
//! (`docs/rust-rewrite/11-quality-and-release.md`) and are not made here
//! yet.

use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::{ReleaseError, file};

/// The bundle.
pub const APP: &str = "Parties.app";
/// The executable in it, as `CFBundleExecutable` names it.
const EXECUTABLE: &str = "parties";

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
}

/// Makes the bundle, and returns where it is.
///
/// # Errors
///
/// A [`ReleaseError`]: not on macOS, a file, or what `codesign` said no to.
pub fn bundle(order: &Order) -> Result<PathBuf, ReleaseError> {
    if !cfg!(target_os = "macos") {
        return Err(ReleaseError::refused(
            "the macOS bundle is made on macOS: only there it can be signed",
        ));
    }
    let app = lay_out(order)?;
    sign(&app, order.sign_with.as_deref())?;
    Ok(app)
}

/// Puts the files of the bundle in their places, in place of an older one.
fn lay_out(order: &Order) -> Result<PathBuf, ReleaseError> {
    let binary = fs::read(&order.binary).map_err(file(&order.binary))?;
    let app = order.out.join(APP);
    match fs::remove_dir_all(&app) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
            return Err(file(&app)(error));
        }
        _ => {}
    }
    let contents = app.join("Contents");
    let write = |path: PathBuf, content: &[u8]| -> Result<PathBuf, ReleaseError> {
        if let Some(folder) = path.parent() {
            fs::create_dir_all(folder).map_err(file(folder))?;
        }
        fs::write(&path, content).map_err(file(&path))?;
        Ok(path)
    };
    write(contents.join("Info.plist"), info().as_bytes())?;
    write(contents.join("Resources").join("AppIcon.icns"), ICON)?;
    let executable = write(contents.join("MacOS").join(EXECUTABLE), &binary)?;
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
    INFO.replace("@VERSION@", env!("CARGO_PKG_VERSION"))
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
    let signed = command.arg(app).output();
    fs::remove_file(&entitlements).map_err(file(&entitlements))?;
    let signed = signed.map_err(file(Path::new("/usr/bin/codesign")))?;
    if signed.status.success() {
        Ok(())
    } else {
        Err(ReleaseError::refused(format!(
            "codesign: {}",
            String::from_utf8_lossy(&signed.stderr).trim()
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bundle_has_the_client_where_its_plist_says() {
        let temp = tempfile::tempdir().expect("a directory");
        let binary = temp.path().join("built");
        fs::write(&binary, b"new").expect("written");
        let order = Order {
            binary,
            out: temp.path().join("out"),
            sign_with: None,
        };
        // What an older bundle had is gone.
        let old = order.out.join(APP).join("Contents").join("old");
        fs::create_dir_all(&old).expect("made");
        let app = lay_out(&order).expect("laid out");
        assert!(!old.exists());
        let contents = app.join("Contents");
        assert_eq!(
            fs::read(contents.join("MacOS").join(EXECUTABLE)).expect("there"),
            b"new"
        );
        assert!(contents.join("Resources").join("AppIcon.icns").is_file());

        let info = fs::read_to_string(contents.join("Info.plist")).expect("there");
        let value = |key: &str| {
            let after = info.split(&format!("<key>{key}</key>")).nth(1)?;
            let text = after.split("<string>").nth(1)?;
            Some(text.split("</string>").next()?.to_owned())
        };
        assert_eq!(value("CFBundleExecutable").as_deref(), Some(EXECUTABLE));
        assert_eq!(value("CFBundleIconFile").as_deref(), Some("AppIcon"));
        assert_eq!(
            value("CFBundleShortVersionString").as_deref(),
            Some(env!("CARGO_PKG_VERSION"))
        );
        assert!(!info.contains('@'));
        // Without these the system ends a client that asks for a device.
        for device in ["Microphone", "Camera"] {
            let why = value(&format!("NS{device}UsageDescription")).expect("said why");
            assert!(!why.is_empty());
        }
        assert!(info.contains("<string>parties</string>\n            </array>"));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_system_takes_the_bundle() {
        let temp = tempfile::tempdir().expect("a directory");
        let app = bundle(&Order {
            // Any executable does.
            binary: std::env::current_exe().expect("this test"),
            out: temp.path().to_owned(),
            sign_with: None,
        })
        .expect("made and signed");
        let checked = |program: &str, args: &[&str], path: &Path| {
            let output = Command::new(program)
                .args(args)
                .arg(path)
                .output()
                .expect("runs");
            assert!(output.status.success(), "{program}: {output:?}");
        };
        checked(
            "/usr/bin/plutil",
            &["-lint"],
            &app.join("Contents/Info.plist"),
        );
        checked("/usr/bin/codesign", &["--verify", "--strict"], &app);
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn it_is_made_on_macos_only() {
        let error = bundle(&Order::default()).expect_err("refused").to_string();
        assert!(error.contains("on macOS"), "{error}");
    }
}
