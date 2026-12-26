//! Makes the functions of the module `l10n` from the Fluent files, and gives
//! a program for the simulator what the keychain there asks of it.

use std::path::PathBuf;
use std::{env, fs};

/// What the simulator reads of the entitlements: without an identifier its
/// keychain keeps nothing (`docs/spikes/008-ios-connection.md`). `@ID@` is the
/// identifier of the application, without the prefix of a team, which nobody
/// asks for there.
const ENTITLEMENTS: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>application-identifier</key>
    <string>@ID@</string>
    <key>keychain-access-groups</key>
    <array>
        <string>@ID@</string>
    </array>
</dict>
</plist>
"#;

const INFO: &str = "res/Info.plist";

fn main() {
    parties_l10n_build::generate("ios");
    let is = |name: &str, value: &str| env::var(name).as_deref() == Ok(value);
    if is("CARGO_CFG_TARGET_OS", "ios") && is("CARGO_CFG_TARGET_ABI", "sim") {
        entitle_for_the_simulator();
    }
}

/// Puts the entitlements into the section of the program that the simulator
/// reads them from. A phone takes them from the signature, and from nowhere
/// else.
fn entitle_for_the_simulator() {
    println!("cargo:rerun-if-changed={INFO}");
    let info = fs::read_to_string(INFO).expect("the Info.plist is beside this script");
    let id = info
        .split_once("<key>CFBundleIdentifier</key>")
        .and_then(|(_, rest)| rest.split_once("<string>"))
        .and_then(|(_, rest)| rest.split_once("</string>"))
        .map(|(id, _)| id)
        .expect("the Info.plist names the identifier of the application");
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("cargo names the directory"));
    let file = out.join("simulator.entitlements");
    fs::write(&file, ENTITLEMENTS.replace("@ID@", id)).expect("the directory is ours to write");
    println!(
        "cargo:rustc-link-arg-bins=-Wl,-sectcreate,__TEXT,__entitlements,{}",
        file.display()
    );
}
