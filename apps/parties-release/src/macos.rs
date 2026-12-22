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
//! The image holds the bundle beside a link to the Applications folder, for
//! the user to pull the one onto the other. With an identity it is signed as
//! well, and with a profile of `notarytool` Apple looks at it and its ticket
//! is put into it, so that a Mac without the internet opens it too.

use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::licences::{self, NOTICES_FILE, Papers, Product};
use crate::{ReleaseError, file, source_root};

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

/// The kind of Mac an executable is built for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Processor {
    /// Apple's own.
    Arm64,
    /// Intel's.
    X86_64,
}

impl Processor {
    /// Reads it from the start of a Mach-O file for one processor.
    fn of(binary: &[u8]) -> Option<Self> {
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

    const fn target(self) -> &'static str {
        match self {
            Self::Arm64 => "aarch64-apple-darwin",
            Self::X86_64 => "x86_64-apple-darwin",
        }
    }

    /// The name of the disk image of the version in the workspace.
    fn image_name(self) -> String {
        let processor = match self {
            Self::Arm64 => "arm64",
            Self::X86_64 => "x86_64",
        };
        format!(
            "parties-{}-macos-{processor}.dmg",
            env!("CARGO_PKG_VERSION")
        )
    }
}

/// Makes the bundle, and returns where it is.
///
/// # Errors
///
/// A [`ReleaseError`]: not on macOS, a file, an executable that is not one
/// for a Mac, a crate without the text of its licence, or what `codesign`
/// said no to.
pub fn bundle(order: &Order) -> Result<PathBuf, ReleaseError> {
    make(order).map(|made| made.app)
}

/// Makes the bundle and the disk image with it, and returns where the image
/// is. The bills of materials are put beside it. `notarise_with` is a
/// profile of the keychain that `notarytool store-credentials` made.
///
/// # Errors
///
/// As [`bundle`]; also what `hdiutil` or Apple said no to.
pub fn image(order: &Order, notarise_with: Option<&str>) -> Result<PathBuf, ReleaseError> {
    if notarise_with.is_some() && order.sign_with.is_none() {
        return Err(ReleaseError::refused(
            "Apple looks only at what is signed with a Developer ID: name it with --sign-with",
        ));
    }
    let made = make(order)?;
    let image = order.out.join(made.processor.image_name());
    let shown = order.out.join("image");
    remove(&shown)?;
    fs::create_dir_all(&shown).map_err(file(&shown))?;
    let written = write_image(&made.app, &shown, &image);
    remove(&shown)?;
    written?;
    if let Some(identity) = &order.sign_with {
        run(Command::new("/usr/bin/codesign")
            .args(["--force", "--timestamp", "--sign", identity])
            .arg(&image))?;
    }
    if let Some(profile) = notarise_with {
        // It also ends well when Apple refused: its last words say which.
        let said = run(Command::new("/usr/bin/xcrun")
            .args(["notarytool", "submit"])
            .arg(&image)
            .args(["--keychain-profile", profile, "--wait"]))?;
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
    for (name, bill) in &made.papers.boms {
        let path = order.out.join(name);
        fs::write(&path, bill).map_err(file(&path))?;
    }
    Ok(image)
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
    run(Command::new("/usr/bin/hdiutil")
        .args(["create", "-ov", "-volname", "Parties", "-fs", "HFS+"])
        .args(["-format", "ULMO", "-srcfolder"])
        .arg(shown)
        .arg(image))?;
    Ok(())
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
    let papers = licences::papers(Product::Client, processor.target())?;
    let licence = source_root()?.join("LICENSE");
    let licence = fs::read(&licence).map_err(file(&licence))?;
    let app = lay_out(&order.out, &binary, &licence, &papers.notices)?;
    sign(&app, order.sign_with.as_deref())?;
    Ok(Made {
        app,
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
    let signed = run(command.arg(app));
    fs::remove_file(&entitlements).map_err(file(&entitlements))?;
    signed.map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bundle_has_the_client_where_its_plist_says() {
        let temp = tempfile::tempdir().expect("a directory");
        let out = temp.path().join("out");
        // What an older bundle had is gone.
        let old = out.join(APP).join("Contents").join("old");
        fs::create_dir_all(&old).expect("made");
        let app = lay_out(&out, b"new", b"ours", "theirs").expect("laid out");
        assert!(!old.exists());
        let contents = app.join("Contents");
        assert_eq!(
            fs::read(contents.join("MacOS").join(EXECUTABLE)).expect("there"),
            b"new"
        );
        let resource = |name: &str| fs::read(contents.join("Resources").join(name));
        assert_eq!(resource("AppIcon.icns").expect("there"), ICON);
        assert_eq!(resource("LICENSE.txt").expect("there"), b"ours");
        assert_eq!(resource(NOTICES_FILE).expect("there"), b"theirs");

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

    #[test]
    fn an_executable_says_which_mac_it_is_for() {
        let of = |words: [u32; 2]| Processor::of(&words.map(u32::to_le_bytes).concat());
        assert_eq!(of([0xfeed_facf, 0x0100_000c]), Some(Processor::Arm64));
        assert_eq!(of([0xfeed_facf, 0x0100_0007]), Some(Processor::X86_64));
        // For both at once, for a telephone's 32 bits, and no executable.
        assert_eq!(of([0xbeba_feca, 2]), None);
        assert_eq!(of([0xfeed_face, 0x0c]), None);
        assert_eq!(Processor::of(b"MZ"), None);
        assert_eq!(
            Processor::Arm64.image_name(),
            format!("parties-{}-macos-arm64.dmg", env!("CARGO_PKG_VERSION"))
        );
    }

    #[test]
    fn apple_accepts_with_its_last_word() {
        let said = |last: &str| {
            format!(
                "Conducting pre-submission checks\nCurrent status: In Progress...\n\
                 Processing complete\n  id: 1\n  status: {last}\n"
            )
        };
        assert!(accepted(&said("Accepted")));
        assert!(!accepted(&said("Invalid")));
        assert!(!accepted("status: Accepted\nstatus: Invalid"));
        assert!(!accepted(""));
    }

    #[test]
    fn apple_is_not_asked_about_an_image_without_a_signature() {
        let error = image(&Order::default(), Some("profile")).expect_err("refused");
        assert!(error.to_string().contains("--sign-with"), "{error}");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_system_takes_the_image_and_the_bundle_in_it() {
        let temp = tempfile::tempdir().expect("a directory");
        let out = temp.path().join("out");
        let image = image(
            &Order {
                // Any executable does.
                binary: std::env::current_exe().expect("this test"),
                out: out.clone(),
                sign_with: None,
            },
            None,
        )
        .expect("made and signed");
        let mut left: Vec<_> = fs::read_dir(&out)
            .expect("there")
            .map(|entry| {
                entry
                    .expect("read")
                    .file_name()
                    .into_string()
                    .expect("text")
            })
            .collect();
        left.sort();
        assert_eq!(left.len(), 3, "{left:?}");
        assert_eq!(left[0], APP);
        // Which of the two comes first depends on the name of the processor.
        for ending in [".cdx.json", ".dmg"] {
            assert!(
                left[1..].iter().any(|name| name.ends_with(ending)),
                "{left:?}"
            );
        }

        // Opened where nobody sees it: in no list of volumes.
        let volume = temp.path().join("volume");
        run(Command::new("/usr/bin/hdiutil")
            .args([
                "attach",
                "-readonly",
                "-nobrowse",
                "-noautoopen",
                "-mountpoint",
            ])
            .arg(&volume)
            .arg(&image))
        .expect("opened");
        let app = volume.join(APP);
        let looked = [
            run(Command::new("/usr/bin/plutil")
                .arg("-lint")
                .arg(app.join("Contents/Info.plist"))),
            run(Command::new("/usr/bin/codesign")
                .args(["--verify", "--strict"])
                .arg(&app)),
        ];
        let notices = fs::read_to_string(app.join("Contents/Resources").join(NOTICES_FILE));
        let link = fs::read_link(volume.join("Applications"));
        run(Command::new("/usr/bin/hdiutil")
            .args(["detach", "-force"])
            .arg(&volume))
        .expect("closed");
        for look in looked {
            look.expect("the system takes it");
        }
        assert!(notices.expect("there").contains("lurq 0."));
        assert_eq!(link.expect("a link"), Path::new("/Applications"));
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn it_is_made_on_macos_only() {
        let error = bundle(&Order::default()).expect_err("refused").to_string();
        assert!(error.contains("on macOS"), "{error}");
    }
}
