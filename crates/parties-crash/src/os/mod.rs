//! What only the operating system knows: its version, the stack of a thread,
//! the modules in memory, and whether a file is what it seems.
//!
//! What runs inside a crash takes no memory from the heap and waits for no
//! lock of the program.

#[cfg(any(test, target_vendor = "apple"))]
mod macho;
#[cfg(any(test, windows))]
mod pe;

#[cfg(target_vendor = "apple")]
#[path = "apple.rs"]
mod here;
#[cfg(all(unix, not(target_vendor = "apple")))]
#[path = "linux.rs"]
mod here;
#[cfg(windows)]
#[path = "windows.rs"]
mod here;

#[cfg_attr(unix, path = "files_unix.rs")]
#[cfg_attr(windows, path = "files_windows.rs")]
mod files;
#[cfg(unix)]
mod unwind;

pub(crate) use files::{is_real_folder, open_own};

#[cfg(any(windows, target_os = "linux"))]
pub(crate) use here::end_program;
#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
pub(crate) use here::{Room, cause, find_images, trace_crash};
pub(crate) use here::{SYSTEM, prepare, system_version, trace_here};

use crate::trace::{MAX_NAME, Short};

/// The file name at the end of a path, without anything a line of a record
/// could stumble over. Takes no memory: it runs inside a crash.
fn file_name(path: impl ExactSizeIterator<Item = u8> + Clone) -> Short<MAX_NAME> {
    let is_separator = |byte: u8| matches!(byte, b'/' | b'\\');
    let folders = path
        .clone()
        .enumerate()
        .filter(|(_, byte)| is_separator(*byte));
    let begin = folders.last().map_or(0, |(index, _)| index + 1);
    Short::of(path.skip(begin).map(|byte| match byte {
        b'0'..=b'9' | b'a'..=b'z' | b'A'..=b'Z' | b'.' | b'_' | b'-' | b'+' => byte,
        _ => b'_',
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::trace::{Owner, Trace};

    #[test]
    fn a_name_is_the_end_of_a_path() {
        let name = |path: &str| {
            let name = file_name(path.bytes());
            String::from_utf8(name.as_slice().to_vec()).expect("plain")
        };
        assert_eq!(name(r"C:\Windows\System32\ntdll.dll"), "ntdll.dll");
        assert_eq!(name("/usr/lib/libc.so.6"), "libc.so.6");
        assert_eq!(name("a name\n.dll"), "a_name_.dll");
        assert_eq!(name(&"x".repeat(100)).len(), MAX_NAME);
        assert_eq!(name(""), "");
    }

    /// The stack of this very test: the program is on it, and what the
    /// system adds below the first function of a thread.
    #[test]
    fn a_trace_has_the_program_with_its_identity() {
        prepare();
        let mut trace = Trace::default();
        trace_here(&mut trace);
        assert!(trace.frames().len() > 3, "{trace:?}");
        let own = trace
            .images()
            .iter()
            .find(|image| image.owner == Owner::Own)
            .expect("the program itself");
        let here = a_trace_has_the_program_with_its_identity as *const () as usize as u64;
        assert!((own.base..own.base + own.size).contains(&here));
        assert!(!own.id.as_slice().is_empty(), "{own:?}");
        assert!(own.name.as_slice().is_empty(), "its name is a constant");
        // Every call lies in a module that was found.
        for frame in trace.frames() {
            assert!(trace.module_of(*frame).is_some(), "{frame:#x} of {trace:?}");
        }
        if cfg!(any(windows, target_os = "macos")) {
            let named = |image: &&crate::trace::Image| {
                image.owner == Owner::System && !image.name.as_slice().is_empty()
            };
            assert!(trace.images().iter().any(|image| named(&image)));
        }
    }

    #[test]
    fn the_system_has_a_version() {
        let version = system_version();
        assert!(version.contains('.'), "{version}");
        assert!(!SYSTEM.is_empty());
    }
}
