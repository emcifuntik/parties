//! Processor time and memory of a process this program started, or of
//! itself, and what the whole machine left idle.

use core::time::Duration;
use std::process::Child;

/// What a process has used.
#[derive(Clone, Copy, Debug, Default)]
pub struct Usage {
    /// Processor time in user and kernel mode since its start.
    pub processor: Duration,
    /// Memory it asked for and has (the private bytes on Windows, the
    /// resident set on Linux), in bytes.
    pub memory: u64,
}

/// Whose usage to read.
pub enum Process<'a> {
    #[cfg_attr(
        not(any(windows, target_os = "linux")),
        expect(dead_code, reason = "nothing is read on this system")
    )]
    Child(&'a Child),
    Myself,
}

#[cfg(windows)]
#[allow(unsafe_code)]
pub fn read(process: &Process<'_>) -> Option<Usage> {
    use std::os::windows::io::AsRawHandle as _;

    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::ProcessStatus::{
        K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};

    let handle = match process {
        Process::Child(child) => child.as_raw_handle(),
        // SAFETY: no precondition; a pseudo-handle that is not closed.
        Process::Myself => unsafe { GetCurrentProcess() },
    };
    let zero = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let (mut created, mut ended, mut kernel, mut user) = (zero, zero, zero, zero);
    // SAFETY: the handle is this process or a child whose `Child` is
    // borrowed for the call, so it is open and grants the query; the four
    // pointers are to live, writable values.
    let known =
        unsafe { GetProcessTimes(handle, &mut created, &mut ended, &mut kernel, &mut user) } != 0;
    if !known {
        return None;
    }
    let ticks =
        |time: FILETIME| u64::from(time.dwHighDateTime) << 32 | u64::from(time.dwLowDateTime);

    let size = u32::try_from(size_of::<PROCESS_MEMORY_COUNTERS>()).ok()?;
    let mut counters = PROCESS_MEMORY_COUNTERS {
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
    };
    // SAFETY: the handle as above; `counters` is a live, writable
    // structure of `size` bytes.
    let known = unsafe { K32GetProcessMemoryInfo(handle, &mut counters, size) } != 0;
    known.then(|| Usage {
        // In steps of 100 ns.
        processor: Duration::from_nanos((ticks(kernel) + ticks(user)) * 100),
        memory: counters.PagefileUsage as u64,
    })
}

#[cfg(target_os = "linux")]
pub fn read(process: &Process<'_>) -> Option<Usage> {
    let pid = match process {
        Process::Child(child) => child.id(),
        Process::Myself => std::process::id(),
    };
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // The name in parentheses may hold spaces.
    let fields: Vec<&str> = stat.rsplit_once(')')?.1.split_whitespace().collect();
    let ticks = fields.get(11)?.parse::<u64>().ok()? + fields.get(12)?.parse::<u64>().ok()?;
    let status = std::fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
    let kib = status
        .lines()
        .find_map(|line| line.strip_prefix("VmRSS:"))?
        .trim()
        .trim_end_matches(" kB")
        .parse::<u64>()
        .ok()?;
    Some(Usage {
        // A tick is 10 ms on every Linux this runs on.
        processor: Duration::from_millis(ticks * 10),
        memory: kib * 1024,
    })
}

/// The time all processors of the machine were idle since it started,
/// added up. While a test runs, what is idle is what neither it nor
/// anything else on the machine wanted.
#[cfg(windows)]
#[allow(unsafe_code)]
pub fn idle() -> Option<Duration> {
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::Threading::GetSystemTimes;

    let mut idle = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    // SAFETY: the first pointer is to a live, writable value, and the two
    // others may be null.
    let known =
        unsafe { GetSystemTimes(&mut idle, core::ptr::null_mut(), core::ptr::null_mut()) } != 0;
    let ticks = u64::from(idle.dwHighDateTime) << 32 | u64::from(idle.dwLowDateTime);
    known.then(|| Duration::from_nanos(ticks.saturating_mul(100)))
}

#[cfg(target_os = "linux")]
pub fn idle() -> Option<Duration> {
    let stat = std::fs::read_to_string("/proc/stat").ok()?;
    let ticks: u64 = stat
        .lines()
        .next()?
        .split_whitespace()
        .nth(4)?
        .parse()
        .ok()?;
    Some(Duration::from_millis(ticks * 10))
}

#[cfg(not(any(windows, target_os = "linux")))]
pub fn idle() -> Option<Duration> {
    None
}

#[cfg(not(any(windows, target_os = "linux")))]
pub fn read(_: &Process<'_>) -> Option<Usage> {
    None
}
