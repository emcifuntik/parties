//! Windows.

use std::ptr;
use std::sync::OnceLock;

use crash_handler::CrashContext;
use windows_sys::Wdk::System::SystemServices::RtlGetVersion;
use windows_sys::Win32::System::Diagnostics::Debug::{
    CONTEXT, EXCEPTION_POINTERS, ReadProcessMemory, RtlCaptureStackBackTrace, RtlPcToFileHeader,
};
use windows_sys::Win32::System::LibraryLoader::{GetModuleFileNameW, GetModuleHandleW};
use windows_sys::Win32::System::SystemInformation::{GetSystemWindowsDirectoryW, OSVERSIONINFOW};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentThreadStackLimits, TerminateProcess,
};

use super::{file_name, pe};
use crate::cause::Cause;
use crate::trace::{Image, MAX_FRAMES, Owner, Short, Trace};

/// The name of the system in a report.
pub(crate) const SYSTEM: &str = "Windows";

/// The longest path of a module looked at.
const MAX_PATH_LEN: usize = 512;
/// The exception of a broken pointer, which says what was tried.
const ACCESS_VIOLATION: u32 = 0xC000_0005;

/// The folder of Windows, in lower case and with a separator at its end.
static SYSTEM_FOLDER: OnceLock<Vec<u16>> = OnceLock::new();

/// Learns where Windows is: a crash is no time to ask.
pub(crate) fn prepare() {
    SYSTEM_FOLDER.get_or_init(|| {
        let mut path = [0; MAX_PATH_LEN];
        #[allow(unsafe_code)]
        // SAFETY: the buffer is as long as stated.
        let length =
            unsafe { GetSystemWindowsDirectoryW(path.as_mut_ptr(), MAX_PATH_LEN as u32) } as usize;
        let mut folder = path.get(..length).unwrap_or_default().to_vec();
        folder.push(u16::from(b'\\'));
        folder.iter_mut().for_each(|unit| *unit = lower(*unit));
        folder
    });
}

const fn lower(unit: u16) -> u16 {
    if unit < 128 {
        (unit as u8).to_ascii_lowercase() as u16
    } else {
        unit
    }
}

/// The version and the build, past what a program without a manifest is told.
pub(crate) fn system_version() -> String {
    let mut version = OSVERSIONINFOW {
        dwOSVersionInfoSize: size_of::<OSVERSIONINFOW>() as u32,
        ..OSVERSIONINFOW::default()
    };
    #[allow(unsafe_code)]
    // SAFETY: the structure states its own length.
    unsafe {
        RtlGetVersion(&raw mut version);
    }
    format!(
        "{}.{}.{}",
        version.dwMajorVersion, version.dwMinorVersion, version.dwBuildNumber
    )
}

/// The calls of this thread and their modules.
pub(crate) fn trace_here(trace: &mut Trace) {
    let mut calls = [ptr::null_mut(); MAX_FRAMES];
    #[allow(unsafe_code)]
    // SAFETY: the buffer has room for as many addresses as are asked for.
    let count = unsafe {
        RtlCaptureStackBackTrace(0, MAX_FRAMES as u32, calls.as_mut_ptr(), ptr::null_mut())
    };
    for call in calls.iter().take(usize::from(count)) {
        trace.push_frame(call.addr() as u64);
    }
    find_images(trace);
}

/// Adds the modules the calls of `trace` lie in, and forgets the addresses
/// that lie in none.
pub(crate) fn find_images(trace: &mut Trace) {
    for index in 0..MAX_FRAMES {
        let Some(address) = trace.frames().get(index).copied() else {
            break;
        };
        if trace.module_of(address).is_some() {
            continue;
        }
        if let Some(image) = image_of(address)
            && !trace.push_image(image)
        {
            break;
        }
    }
    trace.keep_to_modules();
}

/// Where the module of `address` begins.
fn base_of(address: u64) -> Option<*mut std::ffi::c_void> {
    let mut base = ptr::null_mut();
    #[allow(unsafe_code)]
    // SAFETY: any address may be asked for; one of no module gives null.
    unsafe {
        RtlPcToFileHeader(ptr::without_provenance(address as usize), &raw mut base);
    }
    (!base.is_null()).then_some(base)
}

/// Copies memory of this process, or says that it cannot be read: the kernel
/// copies, so a page that is protected or gone is an answer and no crash.
fn read(address: *const std::ffi::c_void, into: &mut [u8]) -> bool {
    #[allow(unsafe_code)]
    // SAFETY: the buffer has room for as many bytes as are asked for, and
    // any address may be asked for.
    let done = unsafe {
        ReadProcessMemory(
            GetCurrentProcess(),
            address,
            into.as_mut_ptr().cast(),
            into.len(),
            ptr::null_mut(),
        )
    };
    done != 0
}

fn image_of(address: u64) -> Option<Image> {
    let base = base_of(address)?;
    let identity = pe::identity(|offset, into| {
        read(base.wrapping_byte_add(offset as usize).cast_const(), into)
    })?;
    let size = u64::from(identity.size);
    #[allow(unsafe_code)]
    // SAFETY: without a name it answers with the module of the program.
    let program = unsafe { GetModuleHandleW(ptr::null()) };
    let (owner, name) = if base == program {
        (Owner::Own, Short::default())
    } else {
        named(base)
    };
    if owner == Owner::Other {
        return Some(Image::of_others(base.addr() as u64, size));
    }
    Some(Image {
        base: base.addr() as u64,
        size,
        owner,
        id: identity.id,
        age: identity.age,
        stamp: identity.stamp,
        name,
    })
}

/// Whose the module at `base` is, and its file name if it is the system's.
fn named(base: *mut std::ffi::c_void) -> (Owner, Short<{ crate::trace::MAX_NAME }>) {
    let mut path = [0; MAX_PATH_LEN];
    #[allow(unsafe_code)]
    // SAFETY: the buffer is as long as stated, `base` is a loaded module.
    let length =
        unsafe { GetModuleFileNameW(base, path.as_mut_ptr(), MAX_PATH_LEN as u32) } as usize;
    let path = path.get(..length).unwrap_or_default();
    let is_system = SYSTEM_FOLDER.get().is_some_and(|folder| {
        path.len() > folder.len() && path.iter().zip(folder).all(|(a, b)| lower(*a) == *b)
    });
    if !is_system {
        return (Owner::Other, Short::default());
    }
    let plain = |unit: &u16| u8::try_from(*unit).unwrap_or(b'_');
    (Owner::System, file_name(path.iter().map(plain)))
}

/// The registers while the stack is walked: too large for a stack that may
/// just have overflowed.
#[derive(Default)]
pub(crate) struct Room(CONTEXT);

/// The exception.
pub(crate) fn cause(context: &CrashContext) -> Cause {
    let code = context.exception_code.cast_unsigned();
    let detail = record_of(context)
        .filter(|record| code == ACCESS_VIOLATION && record.NumberParameters > 0)
        .and_then(|record| record.ExceptionInformation.first().copied());
    Cause {
        code,
        detail: detail
            .and_then(|detail| u32::try_from(detail).ok())
            .unwrap_or_default(),
    }
}

fn pointers(context: &CrashContext) -> Option<&EXCEPTION_POINTERS> {
    #[allow(unsafe_code)]
    // SAFETY: null or what Windows hands the handler for the time it runs.
    // The type is that of the header in both crates.
    unsafe {
        context
            .exception_pointers
            .cast::<EXCEPTION_POINTERS>()
            .as_ref()
    }
}

fn record_of(
    context: &CrashContext,
) -> Option<&windows_sys::Win32::System::Diagnostics::Debug::EXCEPTION_RECORD> {
    #[allow(unsafe_code)]
    // SAFETY: as `pointers`.
    unsafe {
        pointers(context)?.ExceptionRecord.as_ref()
    }
}

/// Ends the program without asking anything of it.
pub(crate) fn end_program() {
    #[allow(unsafe_code)]
    // SAFETY: the handle is the one of this process.
    unsafe {
        TerminateProcess(GetCurrentProcess(), ACCESS_VIOLATION);
    }
}

/// The calls of the thread that crashed, from the registers it had.
pub(crate) fn trace_crash(context: &CrashContext, room: &mut Room, trace: &mut Trace) {
    #[allow(unsafe_code)]
    // SAFETY: as `pointers`.
    let registers =
        pointers(context).and_then(|pointers| unsafe { pointers.ContextRecord.as_ref() });
    let Some(registers) = registers else {
        return;
    };
    room.0 = *registers;
    walk(&mut room.0, trace);
}

#[cfg(target_arch = "x86_64")]
fn walk(registers: &mut CONTEXT, trace: &mut Trace) {
    use windows_sys::Win32::System::Diagnostics::Debug::{
        RtlLookupFunctionEntry, RtlVirtualUnwind, UNW_FLAG_NHANDLER,
    };

    let (mut low, mut high) = (0, 0);
    #[allow(unsafe_code)]
    // SAFETY: it writes the two numbers.
    unsafe {
        GetCurrentThreadStackLimits(&raw mut low, &raw mut high);
    }
    let on_the_stack = |address: u64| {
        let address = address as usize;
        address >= low && address.saturating_add(8) <= high && address.is_multiple_of(8)
    };
    // Only the place of the crash itself may lie in no module: the program
    // called or jumped through a broken pointer, and what called it is on
    // top of the stack. After that such an address is no return address but
    // whatever else lay on the stack.
    let mut is_innermost = true;
    while (is_innermost || base_of(registers.Rip).is_some()) && trace.push_frame(registers.Rip) {
        is_innermost = false;
        let before = registers.Rsp;
        if !on_the_stack(before) {
            break;
        }
        let mut base = 0;
        #[allow(unsafe_code)]
        // SAFETY: any address may be asked for; one of no function, or of
        // one that calls nothing, gives null.
        let function =
            unsafe { RtlLookupFunctionEntry(registers.Rip, &raw mut base, ptr::null_mut()) };
        if function.is_null() {
            #[allow(unsafe_code)]
            // SAFETY: a function without an entry has not moved the stack:
            // the address it returns to is on top. The address is one of
            // the stack of this thread, checked above.
            let returns_to = unsafe { ptr::with_exposed_provenance::<u64>(before as usize).read() };
            registers.Rip = returns_to;
            registers.Rsp = before + 8;
        } else {
            let (mut handler, mut establisher) = (ptr::null_mut(), 0);
            #[allow(unsafe_code)]
            // SAFETY: the entry is the one of the address, the registers are
            // a copy, and the stack pointer among them is on this stack.
            unsafe {
                RtlVirtualUnwind(
                    UNW_FLAG_NHANDLER,
                    base,
                    registers.Rip,
                    function,
                    registers,
                    &raw mut handler,
                    &raw mut establisher,
                    ptr::null_mut(),
                );
            }
        }
        // The outermost function returns to nowhere, and every other one to
        // a place further up.
        if registers.Rip == 0 || registers.Rsp <= before {
            break;
        }
    }
}

#[cfg(not(target_arch = "x86_64"))]
fn walk(registers: &mut CONTEXT, trace: &mut Trace) {
    trace.push_frame(registers.Pc);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Read directly it would end this test, as it would end a program that
    /// goes on after an error.
    #[test]
    fn memory_that_cannot_be_read_is_an_answer() {
        let mut bytes = [0; 2];
        assert!(!read(ptr::without_provenance(16), &mut bytes));
        let here = memory_that_cannot_be_read_is_an_answer as *const () as usize as u64;
        let base = base_of(here).expect("this program");
        assert!(read(base.cast_const(), &mut bytes));
        assert_eq!(&bytes, b"MZ");
    }
}
