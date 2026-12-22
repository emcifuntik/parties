//! Makes the functions of the module `texts` from the Fluent files, puts
//! the package of a release into the installer, with the version, the icon
//! and the manifest every Windows program with a task dialog needs.
//!
//! `PARTIES_SETUP_PACKAGE` names the file of the package
//! (`parties_update::bundle`). Without it the executable carries none: that
//! is the program that removes the client. The release command
//! (`apps/parties-release`) builds both.

use std::path::Path;
use std::{env, fs};

use parties_resources_build::Program;

const PACKAGE: &str = "PARTIES_SETUP_PACKAGE";

fn main() {
    parties_l10n_build::generate("setup");
    parties_resources_build::embed(&Program {
        file: "parties-setup.exe",
        description: "Parties Setup",
        icon: Some("res/parties.ico"),
    });
    println!("cargo:rerun-if-env-changed={PACKAGE}");
    println!("cargo:rerun-if-changed=res/setup.manifest");
    let out = env::var_os("OUT_DIR").expect("cargo names the directory");
    let package = match env::var_os(PACKAGE).filter(|path| !path.is_empty()) {
        Some(path) => {
            println!("cargo:rerun-if-changed={}", Path::new(&path).display());
            fs::read(&path).expect("PARTIES_SETUP_PACKAGE names a file that can be read")
        }
        None => Vec::new(),
    };
    fs::write(Path::new(&out).join("package"), package).expect("the build directory is writable");

    let target = |name: &str| env::var(name).unwrap_or_default();
    if target("CARGO_CFG_TARGET_OS") == "windows" && target("CARGO_CFG_TARGET_ENV") == "msvc" {
        let manifest = Path::new(&env::var_os("CARGO_MANIFEST_DIR").expect("cargo names it"))
            .join("res")
            .join("setup.manifest");
        println!("cargo:rustc-link-arg-bins=/MANIFEST:EMBED");
        println!(
            "cargo:rustc-link-arg-bins=/MANIFESTINPUT:{}",
            manifest.display()
        );
        // The manifest of this crate says who runs it: the linker adds
        // nothing of its own.
        println!("cargo:rustc-link-arg-bins=/MANIFESTUAC:NO");
        // The libraries this program names are looked for in the system's
        // folder alone. An installer is started from the downloads folder,
        // where a web page may have put a library of the same name.
        println!("cargo:rustc-link-arg-bins=/DEPENDENTLOADFLAG:0x800");
    }
}
