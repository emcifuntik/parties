//! The clipboard of the phone: `UIPasteboard`, the general one, which every
//! application shares. The edit menu of iOS over a text field uses the same
//! one, without coming by here (lurq's text view).
//!
//! iOS tells the user when an application reads what another one copied and
//! they did not ask for it by the system's own means; it may ask them first,
//! and the reading thread would wait for that. So it is read when they paste
//! and at no other time. What is on it is never logged.

#![allow(unsafe_code)]

use core::ptr::NonNull;

use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::AnyObject;
use objc2::{class, msg_send};
use objc2_foundation::{NSRange, NSString};
use parties_phone::clipboard::{self, ClipboardOfPhone};
use parties_ui::window::Clipboard;

use crate::paste::{most_units, text};

/// The general pasteboard. `UIPasteboard.h` marks the class as one that any
/// thread may use (`NS_SWIFT_SENDABLE`), which a copy from the engine's needs.
pub(super) struct Pasteboard;

fn general() -> Option<Retained<AnyObject>> {
    // SAFETY: it takes nothing and returns an object, on any thread.
    unsafe { msg_send![class!(UIPasteboard), generalPasteboard] }
}

impl ClipboardOfPhone for Pasteboard {
    fn put(&self, text: &str) -> bool {
        autoreleasepool(|_| {
            let Some(board) = general() else {
                tracing::warn!("there is no clipboard, and a text was not copied");
                return false;
            };
            let text = NSString::from_str(text);
            // SAFETY: the property takes a string, and copies it.
            let () = unsafe { msg_send![&board, setString: &*text] };
            true
        })
    }

    fn take(&self, most: usize) -> Option<String> {
        autoreleasepool(|_| {
            let board = general()?;
            // SAFETY: by its header the property is a string or nil.
            let held: Option<Retained<NSString>> = unsafe { msg_send![&board, string] };
            let held = held?;
            let mut units = vec![0_u16; held.length().min(most_units(most))];
            let read = NSRange::new(0, units.len());
            let buffer = NonNull::from(units.as_mut_slice()).cast();
            // SAFETY: the buffer has room for the range, which is not longer
            // than the string.
            unsafe { held.getCharacters_range(buffer, read) };
            Some(text(&units))
        })
    }
}

/// For the text fields of the window.
impl Clipboard for Pasteboard {
    fn write(&self, text: &str) -> bool {
        self.put(text)
    }

    fn read(&self) -> Option<String> {
        clipboard::read(self)
    }
}
