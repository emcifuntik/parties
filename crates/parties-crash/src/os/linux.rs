//! Linux and Android.

use std::ffi::{CStr, c_int, c_void};

use super::{file_name, unwind};
use crate::trace::{Image, MAX_ID, Owner, Short, Trace};

/// The name of the system in a report.
pub(crate) const SYSTEM: &str = if cfg!(target_os = "android") {
    "Android"
} else {
    "Linux"
};

/// The folders of the libraries of the system.
const SYSTEM_FOLDERS: [&[u8]; 4] = [b"/lib/", b"/lib64/", b"/usr/lib/", b"/usr/lib64/"];
/// The type of the note with the build id (`NT_GNU_BUILD_ID`).
const BUILD_ID: u32 = 3;
/// Notes looked at in one segment.
const MAX_NOTES: usize = 16;

/// Nothing to learn beforehand.
pub(crate) fn prepare() {}

/// The version of the kernel. Asked of the kernel and not of `/proc`: the
/// unit of the server hides most of that (`ProcSubset=pid`).
pub(crate) fn system_version() -> String {
    #[allow(unsafe_code)]
    // SAFETY: a structure of nothing but bytes, for which zeros are valid.
    let mut names: libc::utsname = unsafe { std::mem::zeroed() };
    #[allow(unsafe_code)]
    // SAFETY: the structure is the one the call fills.
    let result = unsafe { libc::uname(&raw mut names) };
    if result != 0 {
        return String::new();
    }
    // Bytes with a sign on some processors.
    let release = names.release.iter().map(|byte| byte.to_ne_bytes()[0]);
    let release: Vec<u8> = release.take_while(|byte| *byte != 0).collect();
    String::from_utf8_lossy(&release).into_owned()
}

/// The calls of this thread and their modules.
pub(crate) fn trace_here(trace: &mut Trace) {
    unwind::calls(trace);
    find_images(trace);
}

/// Adds the modules the calls of `trace` lie in, and forgets the addresses
/// that lie in none.
pub(crate) fn find_images(trace: &mut Trace) {
    #[allow(unsafe_code)]
    // SAFETY: `each_module` is called during this call alone, and with the
    // pointer to the trace that nothing else touches meanwhile.
    unsafe {
        libc::dl_iterate_phdr(Some(each_module), std::ptr::from_mut(trace).cast());
    }
    trace.keep_to_modules();
}

#[allow(unsafe_code)]
// SAFETY: called by the loader alone, for `find_images`: it passes what it was
// given and the description of a module.
unsafe extern "C" fn each_module(
    info: *mut libc::dl_phdr_info,
    _size: libc::size_t,
    trace: *mut c_void,
) -> c_int {
    #[allow(unsafe_code)]
    // SAFETY: `info` describes a loaded module for the time of this call,
    // `trace` is what `find_images` gave the loader.
    let (info, trace) = unsafe { (&*info, &mut *trace.cast::<Trace>()) };
    if info.dlpi_phdr.is_null() {
        return 0;
    }
    #[allow(unsafe_code)]
    // SAFETY: the loader states where the headers are and how many.
    let headers =
        unsafe { std::slice::from_raw_parts(info.dlpi_phdr, usize::from(info.dlpi_phnum)) };
    // The types of the fields differ between 32 and 64 bits.
    let start = |header: &libc::Elf64_Phdr| info.dlpi_addr.wrapping_add(header.p_vaddr);
    let loaded = headers
        .iter()
        .filter(|header| header.p_type == libc::PT_LOAD);
    let base = loaded.clone().map(start).min().unwrap_or_default();
    let end = loaded
        .map(|header| start(header).saturating_add(header.p_memsz))
        .max()
        .unwrap_or_default();
    if !trace.touches(base, end) {
        return 0;
    }
    let path = if info.dlpi_name.is_null() {
        &[][..]
    } else {
        #[allow(unsafe_code)]
        // SAFETY: the loader keeps the name of a module as a C string.
        unsafe { CStr::from_ptr(info.dlpi_name) }.to_bytes()
    };
    // The loader leaves the name of the program itself empty.
    let owner = if path.is_empty() {
        Owner::Own
    } else if SYSTEM_FOLDERS.iter().any(|folder| path.starts_with(folder)) {
        Owner::System
    } else {
        return c_int::from(!trace.push_image(Image::of_others(base, end - base)));
    };
    let mut id = Short::default();
    for header in headers
        .iter()
        .filter(|header| header.p_type == libc::PT_NOTE)
    {
        #[allow(unsafe_code)]
        // SAFETY: a segment of notes of a loaded module is mapped for
        // reading, as long as its header says.
        let notes = unsafe {
            std::slice::from_raw_parts(start(header) as *const u8, header.p_memsz as usize)
        };
        if let Some(found) = build_id(notes, header.p_align as usize) {
            id = found;
        }
    }
    let is_named = owner == Owner::System;
    let room = trace.push_image(Image {
        base,
        size: end - base,
        owner,
        id,
        name: if is_named {
            file_name(path.iter().copied())
        } else {
            Short::default()
        },
        ..Image::default()
    });
    c_int::from(!room)
}

/// The build id among the notes of a segment.
fn build_id(notes: &[u8], alignment: usize) -> Option<Short<MAX_ID>> {
    // Notes are aligned to four bytes, or to eight in a segment that says so.
    let alignment = if alignment == 8 { 8 } else { 4 };
    let mut at = 0_usize;
    for _ in 0..MAX_NOTES {
        let head = notes.get(at..at.checked_add(12)?)?;
        let word = |index: usize| {
            let bytes = head.get(index..index + 4)?.try_into().ok()?;
            Some(u32::from_ne_bytes(bytes))
        };
        let (name_len, len, kind) = (word(0)? as usize, word(4)? as usize, word(8)?);
        let name = at + 12;
        let content = name
            .checked_add(name_len)?
            .checked_next_multiple_of(alignment)?;
        let end = content.checked_add(len)?;
        if kind == BUILD_ID && notes.get(name..name.checked_add(name_len)?)? == b"GNU\0" {
            return Some(Short::of(notes.get(content..end)?.iter().copied()));
        }
        at = end.checked_next_multiple_of(alignment)?;
    }
    None
}

#[cfg(target_os = "linux")]
pub(crate) use crash::{Room, cause, end_program, trace_crash};

#[cfg(target_os = "linux")]
mod crash {
    use crash_handler::CrashContext;

    use super::unwind;
    use crate::cause::Cause;
    use crate::trace::Trace;

    /// Nothing more than the trace is needed.
    #[derive(Default)]
    pub(crate) struct Room;

    /// Ends the program without asking anything of it.
    pub(crate) fn end_program() {
        #[allow(unsafe_code)]
        // SAFETY: a signal to this process, which nothing in it can catch.
        unsafe {
            libc::kill(libc::getpid(), libc::SIGKILL);
        }
    }

    /// The signal.
    pub(crate) fn cause(context: &CrashContext) -> Cause {
        Cause {
            code: context.siginfo.ssi_signo,
            detail: context.siginfo.ssi_code.cast_unsigned(),
        }
    }

    /// The calls of the thread that crashed. The handler runs on that very
    /// thread, above the call that crashed.
    pub(crate) fn trace_crash(context: &CrashContext, _room: &mut Room, trace: &mut Trace) {
        let registers = &context.context.uc_mcontext;
        #[cfg(target_arch = "x86_64")]
        let address = registers.gregs[libc::REG_RIP as usize].cast_unsigned();
        #[cfg(target_arch = "aarch64")]
        let address = registers.pc;
        trace.push_frame(address);
        super::find_images(trace);
        let is_in_a_module = trace.module_of(address).is_some();
        trace.clear();
        if is_in_a_module {
            unwind::calls(trace);
            trace.begin_at(address);
            return;
        }
        // The program called through a broken pointer. The unwinder would
        // read what is there and crash itself; what is known is the caller.
        #[cfg(target_arch = "x86_64")]
        let caller = read_word(registers.gregs[libc::REG_RSP as usize].cast_unsigned());
        #[cfg(target_arch = "aarch64")]
        let caller = Some(registers.regs[30]);
        trace.push_frame(address);
        if let Some(caller) = caller {
            trace.push_frame(caller);
        }
    }

    /// A word of this process's memory. `None` if there is none at `address`:
    /// the kernel copies, so a wrong address is an answer and no crash.
    #[cfg(target_arch = "x86_64")]
    fn read_word(address: u64) -> Option<u64> {
        let mut word = [0_u8; 8];
        let into = libc::iovec {
            iov_base: word.as_mut_ptr().cast(),
            iov_len: word.len(),
        };
        let from = libc::iovec {
            iov_base: std::ptr::with_exposed_provenance_mut(address as usize),
            iov_len: word.len(),
        };
        #[allow(unsafe_code)]
        // SAFETY: one piece each, and the buffer is as long as stated.
        let copied = unsafe {
            libc::process_vm_readv(libc::getpid(), &raw const into, 1, &raw const from, 1, 0)
        };
        (copied == word.len() as isize).then(|| u64::from_ne_bytes(word))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(name: &[u8], kind: u32, content: &[u8]) -> Vec<u8> {
        let mut note = Vec::new();
        for word in [name.len() as u32, content.len() as u32, kind] {
            note.extend(word.to_ne_bytes());
        }
        for part in [name, content] {
            note.extend(part);
            note.resize(note.len().next_multiple_of(4), 0);
        }
        note
    }

    #[test]
    fn the_build_id_is_found_among_the_notes() {
        let mut notes = note(b"GNU\0", 1, &[9; 16]);
        notes.extend(note(b"stapsdt\0", BUILD_ID, &[8; 5]));
        notes.extend(note(b"GNU\0", BUILD_ID, &[7; 20]));
        let found = build_id(&notes, 4).expect("the build id");
        assert_eq!(found.as_slice(), [7; 20]);
        for length in 0..notes.len() {
            assert_eq!(build_id(&notes[..length], 4), None, "{length}");
        }
        assert_eq!(build_id(&[0xff; 64], 4), None);
    }
}
