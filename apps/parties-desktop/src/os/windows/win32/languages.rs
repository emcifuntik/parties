//! The languages the user reads, as Windows has them.

use core::ptr;

use windows_sys::Win32::Globalization::{GetUserPreferredUILanguages, MUI_LANGUAGE_NAME};

/// The languages the user set for the interface of Windows, as tags
/// ("de-AT"), best first. None when the system does not say.
#[must_use]
pub fn preferred_languages() -> Vec<String> {
    let mut count = 0_u32;
    let mut length = 0_u32;
    // SAFETY: without a buffer the call writes the two numbers and nothing
    // else, which is how it is asked for the length.
    let asked = unsafe {
        GetUserPreferredUILanguages(MUI_LANGUAGE_NAME, &mut count, ptr::null_mut(), &mut length)
    };
    if asked == 0 {
        return Vec::new();
    }
    let mut names = vec![0_u16; length as usize];
    // SAFETY: the buffer has the length that is given with it, in
    // characters, and the call fails when the list no longer fits.
    let given = unsafe {
        GetUserPreferredUILanguages(
            MUI_LANGUAGE_NAME,
            &mut count,
            names.as_mut_ptr(),
            &mut length,
        )
    };
    if given == 0 {
        return Vec::new();
    }
    // Names that end in a zero each, and one more at the end.
    names
        .split(|unit| *unit == 0)
        .filter(|name| !name.is_empty())
        .map(String::from_utf16_lossy)
        .collect()
}
