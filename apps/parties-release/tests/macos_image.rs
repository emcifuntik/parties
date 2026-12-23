//! What `macos-image` says while there is still time to stop it.

#![cfg(target_os = "macos")]

use std::fs;
use std::process::Command;

use parties_update::made_for::mark;

/// The start of an executable for Apple's own processor, which is all that
/// is looked at before the client is signed.
const ARM64: [u8; 8] = [0xcf, 0xfa, 0xed, 0xfe, 0x0c, 0, 0, 0x01];

#[test]
fn it_says_what_the_client_was_made_for_before_it_signs() {
    let temp = tempfile::tempdir().expect("a directory");
    let binary = temp.path().join("parties");
    for (made_for, said) in [
        ("video", "was made for video."),
        ("-", "WARNING: the client in"),
    ] {
        fs::write(&binary, [&ARM64[..], &mark(made_for)].concat()).expect("written");
        let output = Command::new(env!("CARGO_BIN_EXE_parties-release"))
            .args(["macos-image", "--do-not-start", "--sign-with"])
            .arg("nobody has this identity")
            .arg("--binary")
            .arg(&binary)
            .arg("--out")
            .arg(temp.path().join("out"))
            .output()
            .expect("started");
        assert!(!output.status.success());
        let printed = String::from_utf8(output.stderr).expect("text");
        let at = printed.find(said).unwrap_or_else(|| panic!("{printed}"));
        let failed = printed
            .find("codesign")
            .unwrap_or_else(|| panic!("{printed}"));
        assert!(at < failed, "{printed}");
    }
}
