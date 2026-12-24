//! The identity of a module of macOS and iOS, out of its header in memory.
//! The format: `mach-o/loader.h`.

use crate::trace::{MAX_ID, Short};

/// The 64-bit form, the only one there are builds for.
const MAGIC: u32 = 0xfeed_facf;
/// The type of the program itself.
const EXECUTE: u32 = 2;
/// Load commands looked at.
const MAX_COMMANDS: u32 = 256;
const SEGMENT: u32 = 0x19;
const UUID: u32 = 0x1b;

/// What finds the debug information of a module.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Identity {
    /// The length of the segment with the code, which begins the module.
    pub(super) size: u64,
    pub(super) id: Short<MAX_ID>,
    /// It is the program and not a library.
    pub(super) is_program: bool,
}

/// Reads the header through `read`, which fills a buffer from an offset into
/// the module, or says that it cannot.
pub(super) fn identity(read: impl Fn(u32, &mut [u8]) -> bool) -> Option<Identity> {
    let word = |offset: u32| {
        let mut bytes = [0; 4];
        read(offset, &mut bytes).then(|| u32::from_le_bytes(bytes))
    };
    if word(0)? != MAGIC {
        return None;
    }
    let mut identity = Identity {
        is_program: word(12)? == EXECUTE,
        ..Identity::default()
    };
    let mut at = 32_u32;
    for _ in 0..word(16)?.min(MAX_COMMANDS) {
        let mut head = [0; 16];
        match word(at)? {
            SEGMENT => {
                let mut size = [0; 8];
                let is_code = read(at.checked_add(8)?, &mut head) && head.starts_with(b"__TEXT\0");
                if is_code && read(at.checked_add(32)?, &mut size) {
                    identity.size = u64::from_le_bytes(size);
                }
            }
            UUID if read(at.checked_add(8)?, &mut head) => identity.id = Short::of(head),
            _ => {}
        }
        at = at.checked_add(word(at.checked_add(4)?)?.max(8))?;
    }
    Some(identity)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn module() -> Vec<u8> {
        let words = |words: &[u32]| {
            let bytes = words.iter().flat_map(|word| word.to_le_bytes());
            bytes.collect::<Vec<u8>>()
        };
        let mut bytes = words(&[MAGIC, 0x0100_000c, 0, EXECUTE, 3, 0, 0, 0]);
        for (name, size) in [
            (*b"__PAGEZERO\0\0\0\0\0\0", 9_u64),
            (*b"__TEXT\0\0\0\0\0\0\0\0\0\0", 0x4000),
        ] {
            bytes.extend(words(&[SEGMENT, 72]));
            bytes.extend(name);
            bytes.extend(0x1_0000_0000_u64.to_le_bytes());
            bytes.extend(size.to_le_bytes());
            bytes.extend([0; 32]);
        }
        bytes.extend(words(&[UUID, 24]));
        bytes.extend(1..=16);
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
    fn a_module_is_known_by_its_uuid() {
        let identity = read(&module()).expect("a module");
        assert!(identity.is_program);
        assert_eq!(identity.size, 0x4000);
        assert_eq!(identity.id.as_slice(), (1..=16).collect::<Vec<u8>>());
    }

    #[test]
    fn a_broken_header_is_no_module() {
        let whole = module();
        for length in 0..whole.len() {
            // The identity comes last.
            let identity = read(&whole[..length]).unwrap_or_default();
            assert!(identity.id.as_slice().is_empty(), "{length}");
        }
        for at in 0..whole.len() {
            let mut broken = whole.clone();
            broken[at] = 0xff;
            // Nothing to assert but that it ends.
            let _ = read(&broken);
        }
    }
}
