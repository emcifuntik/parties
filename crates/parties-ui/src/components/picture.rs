//! The pictures the window draws as pixels and nothing else: a party's
//! picture, an avatar, a picture in a message, a still of a stream, the
//! windows and screens the share dialog lists.
//!
//! lurq draws a picture as `ui::Picture`, a component of its design system
//! that keeps the load of its pixels and, unless told, draws a box with a
//! fill, corners and a line around it, a skeleton while it decodes, a bar
//! over it under the pointer, and takes the focus. The client's pictures
//! are none of that: the shape is the place's (a rounded tile, a round
//! avatar), drawn by what holds the picture, and while a picture decodes
//! its place shows what is under it. [`picture`] and [`pixels`] make such a
//! picture; the caller says its size and how it fills its box.

use lurq::{
    images::ImageData,
    ui::{Picture as Pictured, PicturePlaceholder},
};

use crate::model::Picture;

/// `picture`, decoded off the window's thread and kept under its key: the
/// same picture elsewhere in the window is the same pixels.
pub(crate) fn picture(picture: &Picture) -> Pictured {
    bare(Pictured::from_bytes(picture.bytes.clone()).cache_key(picture.key))
}

/// Pixels the window has already.
pub(crate) fn pixels(data: ImageData) -> Pictured {
    bare(Pictured::new(data))
}

/// `picture` without the box of the design system, made anew with what it
/// is in.
///
/// lurq does not make a component that has not changed again: it moves the
/// nodes of the old one to the new place. A row or a card that leaves keeps
/// its nodes until it has faded, so there was nothing to move for the row
/// of a member who went to another room, and the place of their picture
/// stayed empty for good. A picture with a listener is never taken for an
/// unchanged one; its pixels come from the cache, so nothing is loaded
/// again and nothing flashes.
fn bare(picture: Pictured) -> Pictured {
    picture
        .on_load(|| {})
        .bare(true)
        .bar(false)
        .focusable(false)
        .placeholder(PicturePlaceholder::None)
}
