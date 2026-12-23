//! The stand-in for the client, and the folders it is installed in.

use std::os::unix::fs::PermissionsExt as _;

use super::*;

/// What a stand-in runs that is never started.
const NOTHING: &[u8] = b"#!/bin/sh\n";

/// A stand-in for the client.
#[derive(Clone, Copy)]
pub struct StandIn<'a> {
    pub identifier: &'a str,
    pub version: &'a str,
    /// The oldest macOS it starts on; `None` when it does not say.
    pub system: Option<&'a str>,
    pub runs: &'a [u8],
    pub signed: bool,
}

impl StandIn<'_> {
    pub const fn of(version: &str) -> StandIn<'_> {
        StandIn {
            identifier: mac::IDENTIFIER,
            version,
            system: Some("13.0"),
            runs: NOTHING,
            signed: true,
        }
    }

    pub fn info(&self) -> String {
        let keys = [
            ("CFBundleExecutable", mac::EXECUTABLE),
            ("CFBundleIdentifier", self.identifier),
            ("CFBundlePackageType", "APPL"),
            ("CFBundleShortVersionString", self.version),
        ];
        let system = self.system.map(|system| ("LSMinimumSystemVersion", system));
        let keys: String = keys
            .into_iter()
            .chain(system)
            .map(|(key, value)| format!("<key>{key}</key><string>{value}</string>"))
            .collect();
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>{keys}<key>LSUIElement</key><true/></dict></plist>
"#
        )
    }

    /// Makes the bundle `app`.
    pub fn put(&self, app: &Path) {
        let executable = executable_of(app);
        let folder = executable.parent().expect("a folder");
        fs::create_dir_all(folder).expect("made");
        fs::write(app.join("Contents/Info.plist"), self.info()).expect("written");
        fs::write(&executable, self.runs).expect("written");
        fs::set_permissions(&executable, fs::Permissions::from_mode(0o755)).expect("set");
        if self.signed {
            sign(app);
        }
    }
}

pub fn executable_of(app: &Path) -> PathBuf {
    app.join("Contents/MacOS").join(mac::EXECUTABLE)
}

pub fn tool(command: &mut Command) {
    run(command, LONG).expect("the system does it");
}

/// Signs for this machine only: a test has no certificate.
pub fn sign(path: &Path) {
    tool(
        Command::new("/usr/bin/codesign")
            .args(["--sign", "-"])
            .arg(path),
    );
}

/// A client in its folder, and a folder of downloads.
pub struct World {
    pub temp: tempfile::TempDir,
    pub app: PathBuf,
    pub downloads: PathBuf,
}

impl World {
    /// Version 2.0.0 of the client, under a name its user gave it.
    pub fn new() -> Self {
        let temp = tempfile::tempdir().expect("a directory");
        let root = temp.path().canonicalize().expect("there");
        let app = root.join("apps").join("Our voices.app");
        StandIn::of("2.0.0").put(&app);
        let downloads = root.join("updates");
        fs::create_dir(&downloads).expect("made");
        Self {
            temp,
            app,
            downloads,
        }
    }

    pub fn installer(&self) -> SystemInstaller {
        SystemInstaller::new(&executable_of(&self.app))
    }

    /// An image with what `fill` puts into it, as `parties-release
    /// macos-image` makes the one of a release.
    pub fn image(&self, fill: impl FnOnce(&Path)) -> PathBuf {
        let shown = tempfile::tempdir_in(self.temp.path()).expect("a directory");
        fill(shown.path());
        std::os::unix::fs::symlink("/Applications", shown.path().join("Applications"))
            .expect("linked");
        let image = shown.path().with_extension("dmg");
        tool(
            Command::new(disk_image::HDIUTIL)
                .args(["create", "-volname", "Parties", "-fs", "HFS+"])
                .args(["-format", "ULMO", "-srcfolder"])
                .arg(shown.path())
                .arg(&image),
        );
        image
    }

    pub fn image_of(&self, client: &StandIn<'_>) -> PathBuf {
        self.image(|shown| client.put(&shown.join(mac::APP)))
    }

    /// The update to version 2.0.1 in `image`.
    pub fn update<'a>(&'a self, image: &'a Path) -> Update<'a> {
        Update {
            package: image,
            version: &NEW,
            allow_older: false,
            publisher: None,
            downloads: &self.downloads,
        }
    }

    /// Installs `image` as version 2.0.1.
    pub fn install(&self, image: &Path, publisher: Option<&str>) -> Result<(), StartError> {
        let update = Update {
            publisher,
            ..self.update(image)
        };
        self.installer().start(&update, ANY_TIME)
    }

    pub fn work(&self) -> PathBuf {
        work_folder(&self.app).expect("a folder")
    }

    pub fn holds(&self, version: &str) -> bool {
        info_of(&self.app).is_ok_and(|info| info == StandIn::of(version).info())
    }

    /// Nothing of an attempt is left, and the old client is.
    pub fn is_untouched(&self) {
        assert!(self.holds("2.0.0"));
        let apps = fs::read_dir(self.app.parent().expect("a folder")).expect("read");
        assert_eq!(apps.count(), 1, "nothing is left beside the client");
        let downloads = fs::read_dir(&self.downloads).expect("read");
        assert_eq!(downloads.count(), 0, "the image is closed");
    }
}

pub fn info_of(app: &Path) -> io::Result<String> {
    fs::read_to_string(app.join("Contents/Info.plist"))
}

/// The line a stand-in writes when it is started.
pub const LINE: &str = "new starts";

/// The executable of a stand-in that writes [`LINE`] into `diary` and ends.
pub fn writes_into(diary: &Path) -> Vec<u8> {
    let temp = tempfile::tempdir().expect("a directory");
    let (source, built) = (temp.path().join("new.c"), temp.path().join("new"));
    let code = format!(
        "#include <stdio.h>\nint main(void) {{ FILE *diary = fopen({:?}, \"a\"); \
         if (!diary) return 1; fputs(\"{LINE}\\n\", diary); return fclose(diary); }}\n",
        diary.to_str().expect("text")
    );
    fs::write(&source, code).expect("written");
    tool(
        Command::new("/usr/bin/cc")
            .arg("-o")
            .arg(&built)
            .arg(&source),
    );
    fs::read(&built).expect("built")
}
