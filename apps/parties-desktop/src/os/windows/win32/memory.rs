//! The memory of the process, as Windows counts it.

use windows_sys::Win32::System::ProcessStatus::{
    K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX2,
};
use windows_sys::Win32::System::Threading::GetCurrentProcess;

/// The private working set of this process, in bytes: the pages that are
/// its own and in physical memory right now. It is the figure the task
/// manager shows as a program's memory, and the one the documents of the
/// rewrite count as "memory" (`docs/architecture/08-client-design.md`
/// section 9).
///
/// Not the working set, which adds the pages shared with other programs
/// (the system's libraries, the graphics driver's) and is nearly a
/// hundred megabytes for a bare window; and not the private bytes, which
/// count what was reserved and never touched, and what is paged out.
///
/// `None` when the system does not report it: it does from Windows 10
/// 22H2 on, and an older one refuses the size of the answer asked for.
#[must_use]
pub fn private_working_set() -> Option<u64> {
    let size = u32::try_from(size_of::<PROCESS_MEMORY_COUNTERS_EX2>()).ok()?;
    let mut counters = PROCESS_MEMORY_COUNTERS_EX2 {
        cb: size,
        PageFaultCount: 0,
        PeakWorkingSetSize: 0,
        WorkingSetSize: 0,
        QuotaPeakPagedPoolUsage: 0,
        QuotaPagedPoolUsage: 0,
        QuotaPeakNonPagedPoolUsage: 0,
        QuotaNonPagedPoolUsage: 0,
        PagefileUsage: 0,
        PeakPagefileUsage: 0,
        PrivateUsage: 0,
        PrivateWorkingSetSize: 0,
        SharedCommitUsage: 0,
    };
    // SAFETY: `GetCurrentProcess` has no precondition and returns the
    // pseudo-handle of this process, which is always valid, grants the
    // query and is not to be closed. `counters` is a live, writable
    // `PROCESS_MEMORY_COUNTERS_EX2` for the length of the call, and
    // `size` is its size in bytes: the call writes at most that many
    // bytes to it, and the three versions of the structure start alike,
    // so the pointer may be passed as one to the first of them, as the
    // function is declared. A system that does not know this version
    // fails the call and writes nothing.
    let known = unsafe {
        K32GetProcessMemoryInfo(GetCurrentProcess(), (&raw mut counters).cast(), size) != 0
    };
    if !known {
        return None;
    }
    u64::try_from(counters.PrivateWorkingSetSize).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The system says how much memory this process holds, and what it
    /// says is the memory of this process: it is more than a program can
    /// do with less, less than any machine has, and it follows what the
    /// process takes.
    #[test]
    fn the_private_working_set_is_this_processes_memory() {
        const MIB: u64 = 1024 * 1024;
        let before = private_working_set().expect("the system reports it");
        assert!(before > MIB, "{before} bytes is less than a process holds");
        assert!(before < 64 * 1024 * MIB, "{before} bytes is no test's");

        // 64 MiB of its own, every page written to: they are private and
        // in memory, so the figure goes up by most of them. (Other tests
        // run beside this one and take and give back memory of their own:
        // half of it is asked for.)
        let mut block = vec![0_u8; 64 * 1024 * 1024];
        for (index, byte) in block.iter_mut().enumerate().step_by(1024) {
            *byte = (index % 251) as u8 | 1;
        }
        let with_block = private_working_set().expect("the system reports it");
        assert!(
            std::hint::black_box(&block)
                .iter()
                .step_by(4096)
                .all(|byte| *byte != 0)
        );
        assert!(
            with_block >= before + 32 * MIB,
            "64 MiB were written to, and the figure went from {before} to {with_block}"
        );
    }
}
