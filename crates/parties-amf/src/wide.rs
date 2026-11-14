//! Wide strings: AMF names its components and properties with `wchar_t`
//! text.
//!
//! The names this crate knows are ASCII and are encoded at compile time, so
//! that setting a property allocates nothing. Text that comes from the caller
//! or from the runtime at run time (paths, trace messages) is converted when
//! it is used.

use crate::ffi::WChar;

/// The longest run-time string [`from_wide_ptr`] reads. A string without a
/// terminator inside this bound is cut, never followed.
pub(crate) const MAX_WIDE_STRING_UNITS: usize = 8 * 1024;

/// Encodes ASCII text as a terminated wide string, at compile time.
///
/// `N` is the length of the text plus one for the terminator. Use
/// [`wide_name!`](macro@crate::wide_name) instead of calling this directly.
///
/// # Panics
///
/// At compile time, when the text is not ASCII, contains a NUL, or `N` is not
/// its length plus one.
#[must_use]
pub const fn encode<const N: usize>(text: &str) -> [WChar; N] {
    let bytes = text.as_bytes();
    assert!(
        bytes.len() + 1 == N,
        "the array holds the text and its terminator"
    );
    let mut out = [0; N];
    let mut index = 0;
    while index < bytes.len() {
        assert!(
            bytes[index].is_ascii() && bytes[index] != 0,
            "AMF names are ASCII without NUL"
        );
        out[index] = bytes[index] as WChar;
        index += 1;
    }
    out
}

/// A name in the two forms the crate needs: text for messages, and the
/// terminated wide string AMF takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct WideName {
    text: &'static str,
    wide: &'static [WChar],
}

impl WideName {
    /// Pairs a text with its wide encoding. Use
    /// [`wide_name!`](macro@crate::wide_name), which guarantees that the two match.
    ///
    /// # Panics
    ///
    /// When `wide` is not `text` followed by one terminator.
    #[doc(hidden)]
    #[must_use]
    pub const fn from_parts(text: &'static str, wide: &'static [WChar]) -> Self {
        let bytes = text.as_bytes();
        assert!(
            wide.len() == bytes.len() + 1,
            "the wide form holds the text and its terminator"
        );
        let mut index = 0;
        while index < bytes.len() {
            assert!(
                wide[index] == bytes[index] as WChar,
                "the wide form spells the text"
            );
            assert!(wide[index] != 0, "no terminator inside the name");
            index += 1;
        }
        assert!(
            wide[bytes.len()] == 0,
            "the wide form ends with a terminator"
        );
        Self { text, wide }
    }

    /// The name as text.
    #[must_use]
    pub const fn as_str(&self) -> &'static str {
        self.text
    }

    /// The name as a terminated wide string.
    #[must_use]
    pub const fn as_wide(&self) -> &'static [WChar] {
        self.wide
    }

    /// Pointer to the terminated wide string. It is valid for the whole
    /// program.
    pub(crate) const fn as_ptr(&self) -> *const WChar {
        self.wide.as_ptr()
    }
}

impl core::fmt::Display for WideName {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(self.text)
    }
}

/// Builds a [`WideName`] from an ASCII string literal at compile time.
///
/// ```
/// let name = parties_amf::wide_name!("TargetBitrate");
/// assert_eq!(name.as_str(), "TargetBitrate");
/// assert_eq!(name.as_wide().len(), "TargetBitrate".len() + 1);
/// ```
#[macro_export]
macro_rules! wide_name {
    ($text:literal) => {{
        const WIDE: &[$crate::ffi::WChar] = &$crate::wide::encode::<{ $text.len() + 1 }>($text);
        $crate::WideName::from_parts($text, WIDE)
    }};
}

/// Converts run-time text to a terminated wide string. A NUL inside the text
/// ends it there, as it would for the C API.
pub(crate) fn to_wide(text: &str) -> Vec<WChar> {
    let text = text.split('\0').next().unwrap_or("");
    #[cfg(windows)]
    let mut wide: Vec<WChar> = text.encode_utf16().collect();
    #[cfg(not(windows))]
    let mut wide: Vec<WChar> = text.chars().map(u32::from).collect();
    wide.push(0);
    wide
}

/// Converts wide code units to text, replacing what is not valid.
pub(crate) fn from_wide_units(units: &[WChar]) -> String {
    #[cfg(windows)]
    {
        String::from_utf16_lossy(units)
    }
    #[cfg(not(windows))]
    {
        units
            .iter()
            .map(|&unit| char::from_u32(unit).unwrap_or(char::REPLACEMENT_CHARACTER))
            .collect()
    }
}

/// Reads a terminated wide string the runtime handed out.
///
/// # Safety
///
/// `text` is null, or points to wide code units that stay readable up to and
/// including a terminator for the duration of the call.
pub(crate) unsafe fn from_wide_ptr(text: *const WChar) -> String {
    if text.is_null() {
        return String::new();
    }
    let mut length = 0;
    // SAFETY: the caller guarantees a terminated string; the loop stops at the
    // terminator and never reads past it. The bound only protects against a
    // runtime that breaks that promise with a very long string.
    while length < MAX_WIDE_STRING_UNITS && unsafe { *text.add(length) } != 0 {
        length += 1;
    }
    // SAFETY: the `length` units before the terminator were just read.
    let units = unsafe { core::slice::from_raw_parts(text, length) };
    from_wide_units(units)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_encoded_with_its_terminator() {
        let name = crate::wide_name!("Usage");
        assert_eq!(name.as_str(), "Usage");
        let expected: Vec<WChar> = "Usage".bytes().map(WChar::from).chain([0]).collect();
        assert_eq!(name.as_wide(), expected.as_slice());
        assert_eq!(name.to_string(), "Usage");
    }

    #[test]
    fn run_time_text_round_trips() {
        let wide = to_wide("C:\\cache\\\u{e9}t\u{e9}");
        assert_eq!(wide.last(), Some(&0));
        // SAFETY: `wide` is a terminated string that lives across the call.
        let back = unsafe { from_wide_ptr(wide.as_ptr()) };
        assert_eq!(back, "C:\\cache\\\u{e9}t\u{e9}");
    }

    #[test]
    fn a_nul_inside_run_time_text_ends_it() {
        assert_eq!(to_wide("ab\0cd"), to_wide("ab"));
    }

    #[test]
    fn a_null_pointer_reads_as_empty_text() {
        // SAFETY: null is allowed.
        assert_eq!(unsafe { from_wide_ptr(core::ptr::null()) }, "");
    }
}
