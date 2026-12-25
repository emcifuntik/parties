//! What ended the program when it was not a panic: the numbers of the
//! operating system, and the names it gives them.

/// The numbers of a crash.
///
/// | System | `code` | `detail` |
/// |---|---|---|
/// | Windows | The exception code | Of an access violation: 0 read, 1 write, 8 execute |
/// | Linux | The signal | `si_code` |
/// | macOS | The Mach exception | Its first code |
///
/// The address that was accessed is not among them: a broken pointer is made
/// of whatever lay in memory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Cause {
    pub(crate) code: u32,
    pub(crate) detail: u32,
}

/// The names of the exceptions of Windows that end a program.
#[cfg(windows)]
const NAMES: [(u32, &str); 16] = [
    (0xC000_0005, "EXCEPTION_ACCESS_VIOLATION"),
    (0xC000_0006, "EXCEPTION_IN_PAGE_ERROR"),
    (0xC000_000D, "STATUS_INVALID_PARAMETER"),
    (0xC000_001D, "EXCEPTION_ILLEGAL_INSTRUCTION"),
    (0xC000_0025, "EXCEPTION_NONCONTINUABLE_EXCEPTION"),
    (0xC000_0094, "EXCEPTION_INT_DIVIDE_BY_ZERO"),
    (0xC000_0096, "EXCEPTION_PRIV_INSTRUCTION"),
    (0xC000_00FD, "EXCEPTION_STACK_OVERFLOW"),
    (0xC000_0374, "STATUS_HEAP_CORRUPTION"),
    (0xC000_0409, "STATUS_STACK_BUFFER_OVERRUN"),
    (0x8000_0002, "EXCEPTION_DATATYPE_MISALIGNMENT"),
    (0x8000_0003, "EXCEPTION_BREAKPOINT"),
    (0xC06D_007E, "a missing library"),
    (0xC06D_007F, "a missing function of a library"),
    (0xE06D_7363, "C++ exception"),
    (0x4000_0015, "STATUS_FATAL_APP_EXIT"),
];

/// The names of the signals that end a program.
#[cfg(all(unix, not(target_vendor = "apple")))]
const NAMES: [(u32, &str); 6] = [
    (libc::SIGABRT.unsigned_abs(), "SIGABRT"),
    (libc::SIGBUS.unsigned_abs(), "SIGBUS"),
    (libc::SIGFPE.unsigned_abs(), "SIGFPE"),
    (libc::SIGILL.unsigned_abs(), "SIGILL"),
    (libc::SIGSEGV.unsigned_abs(), "SIGSEGV"),
    (libc::SIGTRAP.unsigned_abs(), "SIGTRAP"),
];

/// The names of the Mach exceptions that end a program.
#[cfg(target_vendor = "apple")]
const NAMES: [(u32, &str); 8] = [
    (1, "EXC_BAD_ACCESS"),
    (2, "EXC_BAD_INSTRUCTION"),
    (3, "EXC_ARITHMETIC"),
    (5, "EXC_SOFTWARE"),
    (6, "EXC_BREAKPOINT"),
    (10, "EXC_CRASH"),
    (11, "EXC_RESOURCE"),
    (12, "EXC_GUARD"),
];

/// Whether a code can be one of the system's own: of Windows a status without
/// a facility, elsewhere a small number. Any program may raise any other
/// number, and a broken one whatever it had at hand.
const fn is_of_the_system(code: u32) -> bool {
    if cfg!(windows) {
        code & 0x0fff_0000 == 0
    } else {
        code <= 0xff
    }
}

/// Whether a detail is one the system gives: see [`Cause`].
const fn is_a_detail(detail: u32) -> bool {
    if cfg!(windows) {
        matches!(detail, 0 | 1 | 8)
    } else if cfg!(target_vendor = "apple") {
        // The largest is that of a signal, `EXC_SOFT_SIGNAL`.
        detail <= 0x1_0003
    } else {
        // Negative ones say that a program sent the signal.
        matches!(detail.cast_signed(), -60..=0x80)
    }
}

impl Cause {
    fn known_name(self) -> Option<&'static str> {
        let known = NAMES.iter().find(|(code, _)| *code == self.code);
        known.map(|(_, name)| *name)
    }

    /// The name the system gives the crash, or its number if it is one of the
    /// system.
    pub(crate) fn name(self) -> String {
        match self.known_name() {
            Some(name) => name.to_owned(),
            None if is_of_the_system(self.code) => format!("{:#010x}", self.code),
            None => "another exception".to_owned(),
        }
    }

    /// The numbers, in words that are the same on every machine. One that no
    /// system gives is left out: it may be made of whatever lay in memory.
    pub(crate) fn numbers(self) -> String {
        let told = |number: u32, is_told: bool| {
            if is_told {
                format!("{number:#x}")
            } else {
                "unknown".to_owned()
            }
        };
        let is_code = self.known_name().is_some() || is_of_the_system(self.code);
        let code = told(self.code, is_code);
        let detail = told(self.detail, is_a_detail(self.detail));
        format!("code {code}, detail {detail}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_numbers_of_the_system_are_told() {
        let (code, name) = NAMES[0];
        let known = Cause { code, detail: 1 };
        assert_eq!(known.name(), name);
        assert_eq!(known.numbers(), format!("code {code:#x}, detail 0x1"));
        let word = u32::from_ne_bytes(*b"Oksa");
        let made_up = Cause {
            code: word,
            detail: word,
        };
        assert_eq!(made_up.name(), "another exception");
        assert_eq!(made_up.numbers(), "code unknown, detail unknown");
        let nameless = if cfg!(windows) { 0xC000_0194 } else { 31 };
        let nameless = Cause {
            code: nameless,
            detail: 0,
        };
        assert!(nameless.name().starts_with("0x"), "{}", nameless.name());
    }
}
