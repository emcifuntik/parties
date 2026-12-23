//! The system of the installer on Windows.
//!
//! Safe wrappers do most of it (`windows-registry`, the standard library).
//! Four things have none, and are the `unsafe` of this module: writing a
//! shortcut, which is a COM object; asking where the start menu is, which
//! an organisation may have moved; telling the loader where to look for
//! libraries; and asking for the languages of the user.

#![allow(unsafe_code)]

use std::io;
use std::os::windows::ffi::OsStringExt as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use parties_update::desktop::{APP_DIR_NAME, Asked, ask_to_close, pipe_name};
use windows::Win32::Globalization::{GetUserPreferredUILanguages, MUI_LANGUAGE_NAME};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    CoTaskMemFree, CoUninitialize, IPersistFile,
};
use windows::Win32::System::LibraryLoader::{
    LOAD_LIBRARY_SEARCH_SYSTEM32, SetDefaultDllDirectories,
};
use windows::Win32::UI::Shell::{
    FOLDERID_Programs, IShellLinkW, KF_FLAG_DEFAULT, SHGetKnownFolderPath, ShellLink,
};
use windows::core::{HSTRING, Interface as _, PWSTR};
use windows_registry::CURRENT_USER;

use crate::system::{Folders, Programs, Registry, Shortcuts};
use crate::texts::msg;

/// How long the client gets to answer. It answers from a task of its own,
/// whatever its window is doing.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(5);

/// Libraries that are loaded while this runs come from the folder of the
/// system, never from the one this executable is in: that is the downloads
/// folder.
pub fn load_from_the_system_only() {
    // SAFETY: the function takes flags and changes where this process
    // looks for libraries; it has no precondition. A system that refuses
    // is as it was before.
    let _ = unsafe { SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32) };
}

/// The languages the user set for the interface of Windows, as tags
/// ("de-AT"), best first. None when the system does not say.
#[must_use]
pub fn languages() -> Vec<String> {
    let mut count = 0;
    let mut length = 0;
    // SAFETY: without a buffer the call writes the two numbers and nothing
    // else, which is how it is asked for the length.
    let asked = unsafe {
        GetUserPreferredUILanguages(MUI_LANGUAGE_NAME, &raw mut count, None, &raw mut length)
    };
    if asked.is_err() {
        return Vec::new();
    }
    let mut names = vec![0_u16; length as usize];
    // SAFETY: the buffer has the length that is given with it, in
    // characters, and the call fails when the list no longer fits.
    let given = unsafe {
        GetUserPreferredUILanguages(
            MUI_LANGUAGE_NAME,
            &raw mut count,
            Some(PWSTR(names.as_mut_ptr())),
            &raw mut length,
        )
    };
    if given.is_err() {
        return Vec::new();
    }
    // Names that end in a zero each, and one more at the end.
    names
        .split(|unit| *unit == 0)
        .filter(|name| !name.is_empty())
        .map(String::from_utf16_lossy)
        .collect()
}

/// The folders of the current user.
///
/// # Errors
///
/// When the system does not name one.
pub fn folders() -> io::Result<Folders> {
    // The variable the client finds its data by (`paths::default_root`):
    // both must mean the same folder.
    let local = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .ok_or_else(|| io::Error::other(msg::error_no_app_folder()))?;
    Ok(Folders {
        install: local.join("Programs").join(APP_DIR_NAME),
        start_menu: start_menu()?,
        data: local.join(APP_DIR_NAME),
        temp: std::env::temp_dir(),
    })
}

fn start_menu() -> io::Result<PathBuf> {
    // SAFETY: the identifier is a constant of the system and lives for the
    // whole program; no token is the documented way to say "the current
    // user".
    let text = unsafe { SHGetKnownFolderPath(&FOLDERID_Programs, KF_FLAG_DEFAULT, None) }?;
    // SAFETY: a call that succeeded returns a NUL-terminated text that is
    // ours until it is freed below.
    let path = std::ffi::OsString::from_wide(unsafe { text.as_wide() });
    // SAFETY: the text was allocated by the call above with the allocator
    // this frees with, and is not used after it.
    unsafe { CoTaskMemFree(Some(text.as_ptr().cast_const().cast())) };
    Ok(PathBuf::from(path))
}

/// The registry of the current user.
#[derive(Clone, Copy, Debug)]
pub struct UserRegistry;

/// A key or a value that was not there needs no removal.
fn unless_missing(done: windows_registry::Result<()>) -> io::Result<()> {
    /// `ERROR_FILE_NOT_FOUND`, as a result code.
    const NOT_FOUND: i32 = 0x8007_0002_u32.cast_signed();
    match done {
        Err(error) if error.code().0 != NOT_FOUND => Err(error.into()),
        _ => Ok(()),
    }
}

impl Registry for UserRegistry {
    fn text(&self, key: &str, name: &str) -> Option<String> {
        CURRENT_USER.open(key).ok()?.get_string(name).ok()
    }

    fn set_text(&self, key: &str, name: &str, value: &str) -> io::Result<()> {
        Ok(CURRENT_USER.create(key)?.set_string(name, value)?)
    }

    fn set_number(&self, key: &str, name: &str, value: u32) -> io::Result<()> {
        Ok(CURRENT_USER.create(key)?.set_u32(name, value)?)
    }

    fn remove_value(&self, key: &str, name: &str) -> io::Result<()> {
        unless_missing(
            CURRENT_USER
                .options()
                .read()
                .write()
                .open(key)
                .and_then(|key| key.remove_value(name)),
        )
    }

    fn remove_key(&self, key: &str) -> io::Result<()> {
        unless_missing(CURRENT_USER.remove_tree(key))
    }
}

/// The client, reached over the pipe of its data directory.
#[derive(Clone, Debug)]
pub struct ClientPrograms {
    /// The data directory.
    pub data: PathBuf,
}

impl ClientPrograms {
    fn command(executable: &Path, args: &[&str]) -> Command {
        let mut command = Command::new(executable);
        command.args(args);
        // Not the folder this was started from, which would then be in use
        // for as long as the client runs.
        if let Some(folder) = executable.parent() {
            command.current_dir(folder);
        }
        command
    }
}

impl Programs for ClientPrograms {
    fn ask_to_close(&self) -> Asked {
        ask_to_close(&pipe_name(&self.data), ANSWER_TIMEOUT)
    }

    fn start(&self, executable: &Path, args: &[&str]) -> io::Result<()> {
        Self::command(executable, args).spawn().map(drop)
    }

    fn run(&self, executable: &Path, args: &[&str]) -> io::Result<bool> {
        Self::command(executable, args)
            .status()
            .map(|status| status.success())
    }

    fn pause(&self, time: Duration) {
        std::thread::sleep(time);
    }
}

/// Shortcuts of the shell.
#[derive(Clone, Copy, Debug)]
pub struct ShellShortcuts;

impl Shortcuts for ShellShortcuts {
    fn create(&self, at: &Path, target: &Path, icon: &Path) -> io::Result<()> {
        // A thread of its own: COM is set up per thread, and what this
        // process does with it elsewhere (the dialog) is not touched.
        std::thread::scope(|scope| {
            scope
                .spawn(|| write_shortcut(at, target, icon))
                .join()
                .unwrap_or_else(|_| Err(io::Error::other(msg::error_no_shortcut())))
        })
    }
}

/// COM on this thread, for as long as this lives.
struct Com;

impl Com {
    fn start() -> io::Result<Self> {
        // SAFETY: called on a thread this module made, which has not set
        // COM up before; `drop` undoes it on the same thread (the value
        // does not leave `write_shortcut`).
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.ok()?;
        Ok(Self)
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        // SAFETY: there is one successful `CoInitializeEx` per value, on
        // this thread, and the interfaces of `write_shortcut` were released
        // before (they are declared after it).
        unsafe { CoUninitialize() };
    }
}

fn write_shortcut(at: &Path, target: &Path, icon: &Path) -> io::Result<()> {
    let _com = Com::start()?;
    // SAFETY: COM runs on this thread; class and interface belong together.
    let link: IShellLinkW = unsafe { CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER) }?;
    let folder = target.parent().unwrap_or(target);
    // SAFETY: `link` is a live interface of this thread, and each text is
    // NUL-terminated (`HSTRING`) and lives until its call returns; the
    // methods copy them.
    unsafe {
        link.SetPath(&HSTRING::from(target))?;
        link.SetWorkingDirectory(&HSTRING::from(folder))?;
        link.SetIconLocation(&HSTRING::from(icon), 0)?;
        link.SetDescription(&HSTRING::from(msg::shortcut_description()))?;
    }
    let file: IPersistFile = link.cast()?;
    // SAFETY: as above.
    unsafe { file.Save(&HSTRING::from(at), true) }?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The one test here that calls the system, in a temporary folder: a
    /// shortcut is a file like any other.
    #[test]
    fn a_shortcut_is_written_and_leads_to_its_target() {
        let temp = tempfile::tempdir().expect("a directory");
        let target = temp.path().join("parties.exe");
        let icon = temp.path().join("parties.ico");
        std::fs::write(&target, b"no program").expect("written");
        std::fs::write(&icon, b"no icon").expect("written");
        let at = temp.path().join("Parties.lnk");
        for _ in 0..2 {
            ShellShortcuts.create(&at, &target, &icon).expect("made");
        }
        let bytes = std::fs::read(&at).expect("there");
        // The header of a shortcut, and the name of the target in it.
        assert_eq!(bytes[..4], [0x4c, 0, 0, 0]);
        let name: Vec<u8> = "parties.exe"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        assert!(bytes.windows(name.len()).any(|part| part == name));
        assert!(
            ShellShortcuts
                .create(&temp.path().join("missing").join("x.lnk"), &target, &icon)
                .is_err()
        );
    }
}
