//! Who signed an executable: the signature inside it (Authenticode), as
//! Windows judges it (`WinVerifyTrust`).
//!
//! The updater asks this of an installer it is about to start, in a build
//! that names the publisher it expects. It is the second check: the first
//! is the signature of the manifest, which does not depend on a
//! certificate anybody else issued.
//!
//! Two questions. [`publisher`] asks who signed, and stays on this
//! machine. [`is_revoked`] asks the authority that issued the certificate
//! whether it took it back; Windows fetches that over the network, or has
//! it from the last time. An authority that does not answer stops no
//! update: a stolen certificate alone does not make one. Neither opens a
//! dialog.

use core::ptr;
use std::fs::File;
use std::os::windows::ffi::OsStrExt as _;
use std::os::windows::io::AsRawHandle as _;
use std::path::Path;

use windows_sys::Win32::Foundation::{CERT_E_REVOKED, HWND, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Security::Cryptography::{
    CERT_NAME_SIMPLE_DISPLAY_TYPE, CertGetNameStringW,
};
use windows_sys::Win32::Security::WinTrust::{
    WINTRUST_ACTION_GENERIC_VERIFY_V2, WINTRUST_DATA, WINTRUST_DATA_0, WINTRUST_FILE_INFO,
    WTD_CACHE_ONLY_URL_RETRIEVAL, WTD_CHOICE_FILE, WTD_REVOCATION_CHECK_CHAIN_EXCLUDE_ROOT,
    WTD_REVOCATION_CHECK_NONE, WTD_REVOKE_NONE, WTD_REVOKE_WHOLECHAIN, WTD_STATEACTION_CLOSE,
    WTD_STATEACTION_VERIFY, WTD_UI_NONE, WTHelperGetProvCertFromChain,
    WTHelperGetProvSignerFromChain, WTHelperProvDataFromStateData, WinVerifyTrust,
};

/// The longest name of a publisher that is read, in UTF-16 units.
const MAX_NAME: usize = 256;

/// The name in the certificate an executable is signed with, when the
/// signature is whole and Windows trusts the certificate. `file` is the
/// executable, open; `path` is where it is, for the kind of the file.
#[must_use]
pub fn publisher(file: &File, path: &Path) -> Option<String> {
    verify(file, path, false, |verdict, data| {
        (verdict == 0).then(|| signer(data)).flatten()
    })
}

/// Whether the authority took back a certificate the executable is signed
/// with. May take as long as the network does: not on the window's thread.
#[must_use]
pub fn is_revoked(file: &File, path: &Path) -> bool {
    verify(file, path, true, |verdict, _| verdict == CERT_E_REVOKED)
}

/// Has Windows verify the signature of an executable, and hands the
/// verdict and the state behind it to `read`.
fn verify<T>(
    file: &File,
    path: &Path,
    ask_the_authority: bool,
    read: impl FnOnce(i32, &WINTRUST_DATA) -> T,
) -> T {
    let path: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut info = WINTRUST_FILE_INFO {
        cbStruct: size_of::<WINTRUST_FILE_INFO>() as u32,
        pcwszFilePath: path.as_ptr(),
        hFile: file.as_raw_handle(),
        pgKnownSubject: ptr::null_mut(),
    };
    let (revocation, flags) = if ask_the_authority {
        (
            WTD_REVOKE_WHOLECHAIN,
            WTD_REVOCATION_CHECK_CHAIN_EXCLUDE_ROOT,
        )
    } else {
        (
            WTD_REVOKE_NONE,
            WTD_REVOCATION_CHECK_NONE | WTD_CACHE_ONLY_URL_RETRIEVAL,
        )
    };
    let mut data = WINTRUST_DATA {
        cbStruct: size_of::<WINTRUST_DATA>() as u32,
        dwUIChoice: WTD_UI_NONE,
        fdwRevocationChecks: revocation,
        dwUnionChoice: WTD_CHOICE_FILE,
        Anonymous: WINTRUST_DATA_0 {
            pFile: &raw mut info,
        },
        dwStateAction: WTD_STATEACTION_VERIFY,
        dwProvFlags: flags,
        ..WINTRUST_DATA::default()
    };
    // The documented value for "no window, and no dialog either".
    let nobody: HWND = INVALID_HANDLE_VALUE;
    let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
    // SAFETY: `data` and `info` have their sizes and the choice of the
    // union that is filled in; what they point to (the path,
    // NUL-terminated, and the open file) outlives the call. The state the
    // call allocates is released below, on every way out.
    let verdict = unsafe { WinVerifyTrust(nobody, &raw mut action, (&raw mut data).cast()) };
    let answer = read(verdict, &data);
    data.dwStateAction = WTD_STATEACTION_CLOSE;
    // SAFETY: the same structure, with the state the call above put into
    // it, which nothing uses after this.
    unsafe { WinVerifyTrust(nobody, &raw mut action, (&raw mut data).cast()) };
    answer
}

/// The name in the certificate of the first signature. `data` is what a
/// verification that succeeded left, its state not released yet.
fn signer(data: &WINTRUST_DATA) -> Option<String> {
    // SAFETY: the state belongs to a verification that succeeded and was
    // not closed. Each call returns null or a pointer into that state,
    // which lives until it is closed; each is checked before it is used.
    let certificate = unsafe {
        let provider = WTHelperProvDataFromStateData(data.hWVTStateData);
        if provider.is_null() {
            return None;
        }
        let signer = WTHelperGetProvSignerFromChain(provider, 0, 0, 0);
        if signer.is_null() {
            return None;
        }
        let certificate = WTHelperGetProvCertFromChain(signer, 0);
        if certificate.is_null() {
            return None;
        }
        (*certificate).pCert
    };
    if certificate.is_null() {
        return None;
    }
    let mut name = [0_u16; MAX_NAME];
    // SAFETY: `certificate` is a certificate of the state above; the
    // buffer is as long as the call is told, and it writes no more than
    // that, with a NUL at the end.
    let length = unsafe {
        CertGetNameStringW(
            certificate,
            CERT_NAME_SIMPLE_DISPLAY_TYPE,
            0,
            ptr::null(),
            name.as_mut_ptr(),
            MAX_NAME as u32,
        )
    };
    // The count includes the NUL; 1 is "no name".
    let length = usize::try_from(length).ok()?.checked_sub(1)?;
    (length > 0).then(|| String::from_utf16_lossy(&name[..length.min(MAX_NAME)]))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Reads two files and asks the system about them. [`is_revoked`] is
    /// not run by a test: it goes to the network.
    #[test]
    fn a_signature_names_its_publisher_and_an_unsigned_file_has_none() {
        let own = std::env::current_exe().expect("known");
        let open = |path: &Path| File::open(path).expect("readable");
        assert_eq!(publisher(&open(&own), &own), None, "a test is not signed");

        // Part of every Windows, with a signature of its own inside.
        let windows = std::env::var_os("SystemRoot").expect("a Windows");
        let explorer = Path::new(&windows).join("explorer.exe");
        if let Ok(file) = File::open(&explorer) {
            assert_eq!(
                publisher(&file, &explorer).as_deref(),
                Some("Microsoft Windows")
            );
            // The same bytes with one changed are signed by nobody.
            let temp = tempfile::tempdir().expect("a directory");
            let copy = temp.path().join("explorer.exe");
            let mut bytes = std::fs::read(&explorer).expect("read");
            let middle = bytes.len() / 2;
            bytes[middle] ^= 1;
            std::fs::write(&copy, bytes).expect("written");
            assert_eq!(publisher(&open(&copy), &copy), None);
        }
    }
}
