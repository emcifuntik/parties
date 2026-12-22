//! The Authenticode signature of an executable, as Windows sees it.

use std::path::Path;
use std::process::Command;

use crate::{ReleaseError, file};

/// Prints who signed the file that [`SIGNED_VARIABLE`] names, or fails.
const SIGNER: &str = include_str!("../../res/signer.ps1");
const SIGNED_VARIABLE: &str = "PARTIES_SIGNED";

/// Checks that `executable` has a valid signature with a time stamp, and by
/// `publisher` when one is named: the name as the client reads it from the
/// certificate.
pub fn check(executable: &Path, publisher: Option<&str>) -> Result<(), ReleaseError> {
    let powershell = Path::new("powershell.exe");
    let answer = Command::new(powershell)
        .args(["-NoProfile", "-NonInteractive", "-Command", SIGNER])
        .env(SIGNED_VARIABLE, executable)
        // The modules of a PowerShell 7 that started this are not for the
        // one of Windows, which then has no `Get-AuthenticodeSignature`.
        .env_remove("PSModulePath")
        .output()
        .map_err(file(powershell))?;
    if !answer.status.success() {
        let said = String::from_utf8_lossy(&answer.stderr);
        return Err(ReleaseError::refused(format!(
            "{}: {}",
            executable.display(),
            said.lines().next().unwrap_or_default().trim()
        )));
    }
    let name = String::from_utf8_lossy(&answer.stdout).trim().to_owned();
    match publisher.map(str::trim) {
        Some(publisher) if name != publisher => Err(ReleaseError::refused(format!(
            "{}: the certificate names \"{name}\" and --publisher \"{publisher}\"",
            executable.display()
        ))),
        _ => Ok(()),
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    /// A program of Windows, which every Windows has with a signature.
    fn signed() -> std::path::PathBuf {
        let windows = std::env::var_os("SystemRoot").expect("a Windows");
        Path::new(&windows).join("explorer.exe")
    }

    fn refusal(executable: &Path, publisher: Option<&str>) -> String {
        let refused = check(executable, publisher).expect_err("refused");
        refused.to_string()
    }

    #[test]
    fn a_signature_counts_with_its_time_and_its_name() {
        check(&signed(), None).expect("Windows is signed");
        check(&signed(), Some("Microsoft Windows")).expect("by its publisher");
        for other in ["Microsoft", "Parties", ""] {
            let said = refusal(&signed(), Some(other));
            assert!(said.contains("the certificate names"), "{said}");
        }
    }

    #[test]
    fn what_is_not_signed_is_refused_whoever_is_named() {
        let temp = tempfile::tempdir().expect("a directory");
        // One byte of a signed program is another one now.
        let changed = temp.path().join("changed.exe");
        let mut bytes = std::fs::read(signed()).expect("read");
        let middle = bytes.len() / 2;
        bytes[middle] ^= 1;
        std::fs::write(&changed, bytes).expect("written");
        let text = temp.path().join("text.exe");
        std::fs::write(&text, "<html>").expect("written");
        let own = std::env::current_exe().expect("this test");
        for file in [&changed, &text, &own] {
            for publisher in [None, Some("Microsoft Windows")] {
                let said = refusal(file, publisher);
                assert!(said.contains("no valid signature"), "{said}");
            }
        }
        let said = refusal(&temp.path().join("missing.exe"), None);
        assert!(said.contains("missing.exe"), "{said}");
    }
}
