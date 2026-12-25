//! macOS and iOS.

use std::ffi::c_int;

use mach2::kern_return::KERN_SUCCESS;
use mach2::task::task_info;
use mach2::task_info::{TASK_DYLD_INFO, TASK_DYLD_INFO_COUNT, task_dyld_info};
use mach2::traps::mach_task_self;
use mach2::vm::mach_vm_read_overwrite;

use super::{file_name, macho, unwind};
use crate::trace::{Image, Owner, Short, Trace};

/// The name of the system in a report.
pub(crate) const SYSTEM: &str = if cfg!(target_os = "macos") {
    "macOS"
} else {
    "iOS"
};

/// The folders of the libraries of the system.
const SYSTEM_FOLDERS: [&[u8]; 2] = [b"/System/", b"/usr/lib/"];
/// Modules looked at: a program with a window has some hundred of them.
const MAX_MODULES: u32 = 4096;
/// The longest path of a module looked at.
const MAX_PATH_LEN: usize = 256;

/// Nothing to learn beforehand.
pub(crate) fn prepare() {}

/// The version, as the menu "About This Mac" has it.
pub(crate) fn system_version() -> String {
    let mut version = [0_u8; 32];
    let mut length = version.len();
    #[allow(unsafe_code)]
    // SAFETY: the name is a C string, the buffer as long as stated.
    let result: c_int = unsafe {
        libc::sysctlbyname(
            c"kern.osproductversion".as_ptr(),
            version.as_mut_ptr().cast(),
            &raw mut length,
            std::ptr::null_mut(),
            0,
        )
    };
    let read = version.split(|byte| *byte == 0).next().unwrap_or_default();
    if result == 0 {
        String::from_utf8_lossy(read).into_owned()
    } else {
        String::new()
    }
}

/// The calls of this thread and their modules.
pub(crate) fn trace_here(trace: &mut Trace) {
    unwind::calls(trace);
    find_images(trace);
}

/// Copies memory of this process, or says that there is none at `address`:
/// the kernel copies, so a wrong address is an answer and no crash.
fn read(address: u64, into: &mut [u8]) -> bool {
    let mut copied = 0;
    #[allow(unsafe_code)]
    // SAFETY: the buffer has room for as many bytes as are asked for.
    let result = unsafe {
        mach_vm_read_overwrite(
            mach_task_self(),
            address,
            into.len() as u64,
            into.as_mut_ptr().expose_provenance() as u64,
            &raw mut copied,
        )
    };
    result == KERN_SUCCESS && copied == into.len() as u64
}

fn read_word(address: u64) -> Option<u64> {
    let mut bytes = [0; 8];
    read(address, &mut bytes).then(|| u64::from_ne_bytes(bytes))
}

/// Where the loader keeps its list of modules (`dyld_all_image_infos` of
/// `mach-o/dyld_images.h`).
fn module_list() -> Option<u64> {
    let mut info = task_dyld_info::default();
    let mut count = TASK_DYLD_INFO_COUNT;
    #[allow(unsafe_code)]
    // SAFETY: the structure is the one of this flavour, as long as stated.
    let result = unsafe {
        task_info(
            mach_task_self(),
            TASK_DYLD_INFO,
            (&raw mut info).cast(),
            &raw mut count,
        )
    };
    (result == KERN_SUCCESS).then_some(info.all_image_info_addr)
}

/// Adds the modules the calls of `trace` lie in, and forgets the addresses
/// that lie in none. The list is read from memory
/// and not asked of the loader: the thread that holds its lock may be one of
/// those that stand still while a crash is looked at.
pub(crate) fn find_images(trace: &mut Trace) {
    add_images(trace);
    trace.keep_to_modules();
}

fn add_images(trace: &mut Trace) {
    let Some(list) = module_list() else {
        return;
    };
    let mut count = [0; 4];
    if !read(list + 4, &mut count) {
        return;
    }
    let Some(entries) = read_word(list + 8) else {
        return;
    };
    for index in 0..u32::from_ne_bytes(count).min(MAX_MODULES) {
        // An entry: where the module is, its path, the time of its file.
        let entry = entries + u64::from(index) * 24;
        let (Some(base), Some(path)) = (read_word(entry), read_word(entry + 8)) else {
            continue;
        };
        let identity = macho::identity(|offset, into| read(base + u64::from(offset), into));
        let Some(identity) = identity else {
            continue;
        };
        if !trace.touches(base, base.saturating_add(identity.size)) {
            continue;
        }
        let (owner, name) = if identity.is_program {
            (Owner::Own, Short::default())
        } else {
            named(path)
        };
        let room = trace.push_image(if owner == Owner::Other {
            Image::of_others(base, identity.size)
        } else {
            Image {
                base,
                size: identity.size,
                owner,
                id: identity.id,
                name,
                ..Image::default()
            }
        });
        if !room {
            return;
        }
    }
}

/// Whose the module with the path at `address` is, and its file name if it
/// is the system's.
fn named(address: u64) -> (Owner, Short<{ crate::trace::MAX_NAME }>) {
    let mut path = [0; MAX_PATH_LEN];
    let mut length = 0;
    // Piece by piece: behind the path may be no memory.
    for piece in path.chunks_mut(16) {
        if !read(address + length as u64, piece) {
            break;
        }
        length += piece.iter().take_while(|byte| **byte != 0).count();
        if piece.contains(&0) {
            break;
        }
    }
    let path = path.get(..length).unwrap_or_default();
    if SYSTEM_FOLDERS.iter().any(|folder| path.starts_with(folder)) {
        (Owner::System, file_name(path.iter().copied()))
    } else {
        (Owner::Other, Short::default())
    }
}

#[cfg(target_os = "macos")]
pub(crate) use crash::{Room, cause, trace_crash};

#[cfg(target_os = "macos")]
mod crash {
    use crash_handler::CrashContext;
    use mach2::kern_return::KERN_SUCCESS;
    use mach2::thread_act::thread_get_state;

    use super::read_word;
    use crate::cause::Cause;
    use crate::trace::Trace;

    /// The bits of an address: the rest of a return address on Apple silicon
    /// may hold its signature.
    const ADDRESS: u64 = 0x0000_7fff_ffff_ffff;

    /// Nothing more than the trace is needed.
    #[derive(Default)]
    pub(crate) struct Room;

    /// The exception. An `abort` comes without one: it is a signal.
    pub(crate) fn cause(context: &CrashContext) -> Cause {
        context.exception.map_or(
            Cause {
                code: mach2::exception_types::EXC_CRASH,
                detail: 0,
            },
            |exception| Cause {
                code: exception.kind,
                // The upper half of a code is no use to anybody here.
                detail: exception.code as u32,
            },
        )
    }

    /// Where the thread that crashed was, and the frame it was in.
    fn registers(context: &CrashContext) -> Option<(u64, u64)> {
        #[cfg(target_arch = "aarch64")]
        use mach2::{
            structs::arm_thread_state64_t as State, thread_status::ARM_THREAD_STATE64 as FLAVOUR,
        };
        #[cfg(target_arch = "x86_64")]
        use mach2::{
            structs::x86_thread_state64_t as State, thread_status::x86_THREAD_STATE64 as FLAVOUR,
        };
        let mut state = State::new();
        let mut count = State::count();
        #[allow(unsafe_code)]
        // SAFETY: the structure is the one of this flavour, as long as
        // stated; the thread stands still while its crash is looked at.
        let result = unsafe {
            thread_get_state(
                context.thread,
                FLAVOUR,
                (&raw mut state).cast(),
                &raw mut count,
            )
        };
        #[cfg(target_arch = "aarch64")]
        let place = (state.__pc, state.__fp);
        #[cfg(target_arch = "x86_64")]
        let place = (state.__rip, state.__rbp);
        (result == KERN_SUCCESS).then_some(place)
    }

    /// The calls of the thread that crashed: every frame begins with the
    /// address of the one before it and the place it returns to.
    pub(crate) fn trace_crash(context: &CrashContext, _room: &mut Room, trace: &mut Trace) {
        let Some((address, mut frame)) = registers(context) else {
            return;
        };
        trace.push_frame(address & ADDRESS);
        while let (Some(outer), Some(returns_to)) = (read_word(frame), read_word(frame + 8)) {
            let returns_to = returns_to & ADDRESS;
            if returns_to == 0 || !trace.push_frame(returns_to) || outer <= frame {
                break;
            }
            frame = outer;
        }
    }
}
