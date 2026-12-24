//! The identity of a module of Windows, out of its headers in memory. The
//! format: <https://learn.microsoft.com/windows/win32/debug/pe-format>.

use crate::trace::{MAX_ID, Short};

/// The first page of a module: its headers lie in it.
const HEADERS_LEN: u32 = 4096;
/// Entries of the debug directory looked at.
const MAX_DEBUG_ENTRIES: u32 = 16;
/// The length of one.
const DEBUG_ENTRY_LEN: u32 = 28;
/// The entry that names the PDB.
const CODEVIEW: u32 = 2;

/// What finds the PDB of a module, and the module itself.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Identity {
    pub(super) size: u32,
    pub(super) stamp: u32,
    /// The GUID of the PDB, in the order it is written out.
    pub(super) id: Short<MAX_ID>,
    pub(super) age: u32,
}

/// Reads the headers through `read`, which fills a buffer from an offset into
/// the module, or says that it cannot. It is asked for nothing outside the
/// module: up to the length of it is known, for nothing outside its first
/// page.
pub(super) fn identity(read: impl Fn(u32, &mut [u8]) -> bool) -> Option<Identity> {
    let read_below = |limit: u32, offset: u32, into: &mut [u8]| {
        let end = u64::from(offset) + into.len() as u64;
        end <= u64::from(limit) && read(offset, into)
    };
    let word_below = |limit: u32, offset: u32| {
        let mut bytes = [0; 4];
        read_below(limit, offset, &mut bytes).then(|| u32::from_le_bytes(bytes))
    };
    let word = |offset: u32| word_below(HEADERS_LEN, offset);
    if word(0)? & 0xffff != u32::from(u16::from_le_bytes(*b"MZ")) {
        return None;
    }
    let headers = word(0x3c)?;
    if word(headers)? != u32::from_le_bytes(*b"PE\0\0") {
        return None;
    }
    let optional = headers.checked_add(24)?;
    // The 64-bit form, the only one there are builds for.
    if word(optional)? & 0xffff != 0x20b {
        return None;
    }
    let mut identity = Identity {
        size: word(optional.checked_add(56)?)?,
        stamp: word(headers.checked_add(8)?)?,
        ..Identity::default()
    };
    let directory = word(optional.checked_add(160)?)?;
    let entries = word(optional.checked_add(164)?)? / DEBUG_ENTRY_LEN;
    for entry in 0..entries.min(MAX_DEBUG_ENTRIES) {
        let at = directory.checked_add(entry * DEBUG_ENTRY_LEN)?;
        if word_below(identity.size, at.checked_add(12)?)? != CODEVIEW {
            continue;
        }
        let data = word_below(identity.size, at.checked_add(20)?)?;
        let mut codeview = [0; 24];
        if !read_below(identity.size, data, &mut codeview) || !codeview.starts_with(b"RSDS") {
            continue;
        }
        let byte = |index: usize| codeview.get(index).copied().unwrap_or_default();
        // The first three fields of a GUID are numbers.
        let order = [7, 6, 5, 4, 9, 8, 11, 10, 12, 13, 14, 15, 16, 17, 18, 19];
        identity.id = Short::of(order.map(byte));
        identity.age = u32::from_le_bytes([20, 21, 22, 23].map(byte));
        break;
    }
    Some(identity)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn module() -> Vec<u8> {
        let mut bytes = vec![0; 0x400];
        let mut put = |at: usize, what: &[u8]| bytes[at..at + what.len()].copy_from_slice(what);
        put(0, b"MZ");
        put(0x3c, &0x80_u32.to_le_bytes());
        put(0x80, b"PE\0\0");
        put(0x88, &0x1234_5678_u32.to_le_bytes());
        put(0x98, &0x20b_u16.to_le_bytes());
        put(0x98 + 56, &0x5000_u32.to_le_bytes());
        put(0x98 + 160, &0x200_u32.to_le_bytes());
        put(0x98 + 164, &56_u32.to_le_bytes());
        put(0x200 + 12, &12_u32.to_le_bytes());
        put(0x21c + 12, &CODEVIEW.to_le_bytes());
        put(0x21c + 20, &0x300_u32.to_le_bytes());
        put(0x300, b"RSDS");
        put(0x304, &(0..16).collect::<Vec<u8>>());
        put(0x314, &3_u32.to_le_bytes());
        put(0x318, b"C:\\Users\\Oksana\\parties.pdb");
        bytes
    }

    fn read(bytes: &[u8]) -> Option<Identity> {
        identity(|offset, into| {
            let from = offset as usize;
            let found = bytes.get(from..from.saturating_add(into.len()));
            found.is_some_and(|found| {
                into.copy_from_slice(found);
                true
            })
        })
    }

    #[test]
    fn a_module_is_known_by_its_debug_information() {
        let identity = read(&module()).expect("a module");
        assert_eq!((identity.size, identity.stamp), (0x5000, 0x1234_5678));
        assert_eq!(identity.age, 3);
        assert_eq!(
            identity.id.as_slice(),
            [3, 2, 1, 0, 5, 4, 7, 6, 8, 9, 10, 11, 12, 13, 14, 15]
        );
    }

    #[test]
    fn a_broken_header_is_no_module() {
        let whole = module();
        for length in 0..whole.len() {
            // Nothing to assert but that it ends: without the headers there
            // is no identity, without the debug data a shorter one.
            let _ = read(&whole[..length]);
        }
        assert_eq!(read(&whole[..0x90]), None);
        for at in 0..whole.len() {
            let mut broken = whole.clone();
            broken[at] = 0xff;
            let _ = read(&broken);
        }
        // The headers name a place behind the end of the module.
        let mut outside = whole.clone();
        outside[0x98 + 56..][..4].copy_from_slice(&0x240_u32.to_le_bytes());
        let identity = read(&outside).expect("a module without debug data");
        assert!(identity.id.as_slice().is_empty());
        let mut other = whole;
        other[0] = b'E';
        assert_eq!(read(&other), None);
    }
}
