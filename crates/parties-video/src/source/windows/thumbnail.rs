//! Small pictures of displays and windows for the share picker, and the
//! icons of the windows' applications, taken with GDI.
//!
//! # Why GDI
//!
//! A thumbnail is one small picture of each of a few dozen targets, about
//! once a second, while the picker is open. Three ways to take it were
//! weighed:
//!
//! | Way | Verdict |
//! |---|---|
//! | The desktop's picture for a display (`StretchBlt` from the screen's device context) and `PrintWindow` with `PW_RENDERFULLCONTENT` for a window | **Chosen.** One call per picture, no device, no session, nothing that stays open between pictures. The desktop's picture is what the compositor shows; `PrintWindow` with that flag asks the compositor for the window's own picture, so it is right for a window that draws with Direct3D, and for one that is covered by another or partly off the screen. Nothing is drawn on the screen: there is no capture border |
//! | Windows Graphics Capture, as a share uses | Rejected: a capture session, a frame pool and a Direct3D device per target, each started and torn down for one picture, and a yellow border flashing around every target on systems that draw one (before Windows 11, and whenever borderless capture is not granted) |
//! | DWM thumbnails (`DwmRegisterThumbnail`) | Rejected: the compositor draws them straight into a top-level window of the caller; their pixels cannot be read, and the picker draws its tiles itself |
//!
//! # What is not pictured
//!
//! See [`crate::source::thumbnail`]: a minimised window draws nothing, a
//! window that keeps its content out of captures comes back black, a
//! window that does not answer is not asked. A display's picture is the
//! desktop as it is, with every window on it, the client's own included:
//! what a share of that display would send.
//!
//! # Cost and bounds
//!
//! A display is scaled straight from the desktop into a bitmap of the
//! thumbnail's size. A window is first printed at its own size (the call
//! cannot scale), so a picture of it holds its size times four bytes for
//! the length of the call: at most [`MAX_WINDOW_PIXELS`] pixels, 127 MiB;
//! a larger window has no thumbnail. Every call is synchronous and may
//! take tens of milliseconds: the caller runs it on a thread that may
//! block, one at a time.
//!
//! Every `unsafe` block calls into the operating system and states, in
//! its `SAFETY:` comment, why its arguments are valid. The GDI path is
//! tested on a bitmap in memory; the pictures of the real screen and of
//! real windows are `#[ignore]`d tests. The one of the screen ran once
//! (Windows 11, 2026-12-20); the one of the windows was not run.

use core::ffi::c_void;

use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS,
    DeleteDC, DeleteObject, GdiFlush, GetDC, GetMonitorInfoW, HALFTONE, HBITMAP, HDC, HGDIOBJ,
    HMONITOR, MONITORINFO, PatBlt, ReleaseDC, SRCCOPY, SelectObject, SetBrushOrgEx,
    SetStretchBltMode, StretchBlt, WHITENESS,
};
use windows::Win32::Storage::Xps::{PRINT_WINDOW_FLAGS, PrintWindow};
use windows::Win32::UI::WindowsAndMessaging::{
    DI_NORMAL, DrawIconEx, GCLP_HICON, GCLP_HICONSM, GetClassLongPtrW, GetWindowRect, HICON,
    ICON_BIG, ICON_SMALL2, IsHungAppWindow, IsIconic, IsWindow, PW_RENDERFULLCONTENT,
    SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_GETICON,
};

use crate::source::thumbnail::{
    ICON_SIDE, MAX_THUMBNAIL_SOURCE_SIDE, Thumbnail, ThumbnailError, icon_from_two_drawings,
    is_blank, opaque_rgba_from_bgrx, thumbnail_size,
};

/// The name of this way of taking pictures, for a log.
pub const BACKEND: &str = "GDI (desktop picture, PrintWindow)";

/// The most pixels of a window that is printed for its thumbnail: an 8K
/// picture. See the [module documentation](self).
pub const MAX_WINDOW_PIXELS: u64 = 7680 * 4320;

/// How long a window is waited for when it is asked for its icon, in
/// milliseconds. A window that does not answer in time has the icon of
/// its class.
const ICON_WAIT_MS: u32 = 50;

/// A failed call as a [`ThumbnailError`].
fn failed(operation: &'static str, error: &windows::core::Error) -> ThumbnailError {
    ThumbnailError::Platform {
        operation,
        code: i64::from(error.code().0),
    }
}

/// A bitmap in memory that GDI draws into, with the device context it is
/// selected into: 32 bits a pixel (blue, green, red and a byte that means
/// nothing), rows from the top, black when it is made.
struct Canvas {
    dc: HDC,
    bitmap: HBITMAP,
    /// What the device context held before the bitmap: put back before
    /// either is deleted.
    previous: HGDIOBJ,
    /// The bitmap's pixels, owned by the bitmap: `width * height * 4`
    /// bytes, valid until the bitmap is deleted.
    bits: *mut u8,
    width: u32,
    height: u32,
}

impl Canvas {
    fn new(width: u32, height: u32) -> Result<Self, ThumbnailError> {
        if width == 0
            || height == 0
            || width > MAX_THUMBNAIL_SOURCE_SIDE
            || height > MAX_THUMBNAIL_SOURCE_SIDE
        {
            return Err(ThumbnailError::Unavailable("a picture of no size"));
        }
        // SAFETY: no arguments but the absent device context, which asks
        // for one compatible with the screen. The result is checked.
        #[allow(unsafe_code)]
        let dc = unsafe { CreateCompatibleDC(None) };
        if dc.is_invalid() {
            return Err(ThumbnailError::Platform {
                operation: "CreateCompatibleDC",
                code: 0,
            });
        }
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: core::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width as i32,
                // Negative: the first row is the top one.
                biHeight: -(height as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..BITMAPINFOHEADER::default()
            },
            ..BITMAPINFO::default()
        };
        let mut bits: *mut c_void = core::ptr::null_mut();
        // SAFETY: `info` is a complete header of a 32-bit bitmap without a
        // colour table; `bits` is valid to write the address of the
        // pixels to; no file mapping is passed.
        #[allow(unsafe_code)]
        let bitmap =
            unsafe { CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0) };
        let bitmap = match bitmap {
            Ok(bitmap) if !bits.is_null() => bitmap,
            result => {
                // SAFETY: the device context was made above and holds
                // nothing of ours; a bitmap that was made without pixels
                // is deleted with it.
                #[allow(unsafe_code)]
                unsafe {
                    if let Ok(bitmap) = &result {
                        let _ = DeleteObject(HGDIOBJ(bitmap.0));
                    }
                    let _ = DeleteDC(dc);
                }
                return Err(match result {
                    Err(error) => failed("CreateDIBSection", &error),
                    Ok(_) => ThumbnailError::Platform {
                        operation: "CreateDIBSection",
                        code: 0,
                    },
                });
            }
        };
        // SAFETY: both handles were made above and are alive.
        #[allow(unsafe_code)]
        let previous = unsafe { SelectObject(dc, HGDIOBJ(bitmap.0)) };
        Ok(Self {
            dc,
            bitmap,
            previous,
            bits: bits.cast(),
            width,
            height,
        })
    }

    /// Makes every pixel white.
    fn whiten(&self) {
        // SAFETY: a live device context with a bitmap of this size.
        #[allow(unsafe_code)]
        unsafe {
            let _ = PatBlt(
                self.dc,
                0,
                0,
                self.width as i32,
                self.height as i32,
                WHITENESS,
            );
        }
    }

    /// A copy of the pixels as GDI wrote them: blue, green, red and a
    /// fourth byte.
    fn pixels(&self) -> Vec<u8> {
        let len = self.width as usize * self.height as usize * 4;
        // SAFETY: GdiFlush takes no arguments; it finishes the drawing
        // that is still queued for this thread. `bits` points at `len`
        // bytes the bitmap owns, which lives as long as `self`, and
        // nothing writes to them during the copy: all drawing into the
        // bitmap happens on this thread, through `self`.
        #[allow(unsafe_code)]
        unsafe {
            let _ = GdiFlush();
            core::slice::from_raw_parts(self.bits, len).to_vec()
        }
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        // SAFETY: the handles were made by `new` and are deleted here
        // once; the bitmap is taken out of the device context first, as
        // GDI asks.
        #[allow(unsafe_code)]
        unsafe {
            SelectObject(self.dc, self.previous);
            let _ = DeleteObject(HGDIOBJ(self.bitmap.0));
            let _ = DeleteDC(self.dc);
        }
    }
}

/// The picture of a rectangle of a device context, scaled into a
/// thumbnail ([`thumbnail_size`]).
fn scaled(
    source: HDC,
    x: i32,
    y: i32,
    width: u32,
    height: u32,
) -> Result<Thumbnail, ThumbnailError> {
    let (out_width, out_height) = thumbnail_size(width, height).ok_or(
        ThumbnailError::Unavailable("what is pictured has no size, or is too large"),
    )?;
    let canvas = Canvas::new(out_width, out_height)?;
    // SAFETY: both device contexts are alive for the calls; the
    // rectangles are in the coordinates of each. HALFTONE averages the
    // pixels it leaves out, and asks for the brush origin to be set.
    #[allow(unsafe_code)]
    let drawn = unsafe {
        SetStretchBltMode(canvas.dc, HALFTONE);
        let _ = SetBrushOrgEx(canvas.dc, 0, 0, None);
        StretchBlt(
            canvas.dc,
            0,
            0,
            out_width as i32,
            out_height as i32,
            Some(source),
            x,
            y,
            width as i32,
            height as i32,
            SRCCOPY,
        )
    };
    drawn.ok().map_err(|error| failed("StretchBlt", &error))?;
    let mut rgba = canvas.pixels();
    opaque_rgba_from_bgrx(&mut rgba);
    Thumbnail::new(out_width, out_height, rgba).ok_or(ThumbnailError::Unavailable(
        "the picture that was read is not of its size",
    ))
}

/// The sides of a rectangle, when it has an area.
fn sides(rect: &RECT) -> Option<(u32, u32)> {
    let width = u32::try_from(rect.right.checked_sub(rect.left)?).ok()?;
    let height = u32::try_from(rect.bottom.checked_sub(rect.top)?).ok()?;
    (width > 0 && height > 0).then_some((width, height))
}

/// A small picture of a display, by
/// [`ScreenTarget::id`](crate::source::targets::ScreenTarget::id): the
/// desktop as it is shown there now.
///
/// # Errors
///
/// [`ThumbnailError::Gone`] when there is no such display any more;
/// [`ThumbnailError::Unavailable`] and [`ThumbnailError::Platform`] when
/// its picture cannot be read.
pub fn of_screen(id: u64) -> Result<Thumbnail, ThumbnailError> {
    let monitor = HMONITOR(id as usize as *mut c_void);
    let mut info = MONITORINFO {
        cbSize: core::mem::size_of::<MONITORINFO>() as u32,
        ..MONITORINFO::default()
    };
    // SAFETY: `info` has its size set and is valid to write to; a handle
    // that is no display makes the call fail.
    #[allow(unsafe_code)]
    let known = unsafe { GetMonitorInfoW(monitor, &mut info) };
    if !known.as_bool() {
        return Err(ThumbnailError::Gone);
    }
    let rect = info.rcMonitor;
    let (width, height) = sides(&rect).ok_or(ThumbnailError::Gone)?;
    // SAFETY: no window: the device context of the whole desktop. It is
    // released below, on every path.
    #[allow(unsafe_code)]
    let desktop = unsafe { GetDC(None) };
    if desktop.is_invalid() {
        return Err(ThumbnailError::Platform {
            operation: "GetDC",
            code: 0,
        });
    }
    let picture = scaled(desktop, rect.left, rect.top, width, height);
    // SAFETY: the device context taken above, released once.
    #[allow(unsafe_code)]
    unsafe {
        ReleaseDC(None, desktop);
    }
    picture
}

/// A small picture of a window, by
/// [`WindowTarget::id`](crate::source::targets::WindowTarget::id): what
/// the compositor has of it, also where another window covers it.
///
/// # Errors
///
/// [`ThumbnailError::Gone`] for a window that was closed,
/// [`ThumbnailError::Minimised`] and [`ThumbnailError::Unresponsive`] for
/// one that is not asked, [`ThumbnailError::Blank`] for one whose picture
/// the system blacks out, [`ThumbnailError::Unavailable`] for one larger
/// than [`MAX_WINDOW_PIXELS`], [`ThumbnailError::Platform`] when a call
/// fails.
pub fn of_window(id: u64) -> Result<Thumbnail, ThumbnailError> {
    let window = HWND(id as usize as *mut c_void);
    // SAFETY: the three calls take any value as a window handle and only
    // read.
    #[allow(unsafe_code)]
    let (exists, minimised, hung) = unsafe {
        (
            IsWindow(Some(window)).as_bool(),
            IsIconic(window).as_bool(),
            IsHungAppWindow(window).as_bool(),
        )
    };
    if !exists {
        return Err(ThumbnailError::Gone);
    }
    if minimised {
        return Err(ThumbnailError::Minimised);
    }
    if hung {
        return Err(ThumbnailError::Unresponsive);
    }
    let mut outer = RECT::default();
    // SAFETY: `outer` is valid to write to.
    #[allow(unsafe_code)]
    unsafe { GetWindowRect(window, &mut outer) }.map_err(|_| ThumbnailError::Gone)?;
    let (width, height) =
        sides(&outer).ok_or(ThumbnailError::Unavailable("a window of no size"))?;
    if u64::from(width) * u64::from(height) > MAX_WINDOW_PIXELS {
        return Err(ThumbnailError::Unavailable("the window is too large"));
    }
    let canvas = Canvas::new(width, height)?;
    // SAFETY: a live window handle (a window closed meanwhile makes the
    // call fail) and a live device context with a bitmap of the window's
    // size.
    #[allow(unsafe_code)]
    let printed =
        unsafe { PrintWindow(window, canvas.dc, PRINT_WINDOW_FLAGS(PW_RENDERFULLCONTENT)) };
    if !printed.as_bool() {
        return Err(ThumbnailError::Platform {
            operation: "PrintWindow",
            code: 0,
        });
    }
    // A window's rectangle includes the borders it is resized by, which
    // are not drawn: the part the compositor shows is cut out.
    let (x, y, width, height) = visible_part(window, &outer).unwrap_or((0, 0, width, height));
    let picture = scaled(canvas.dc, x, y, width, height)?;
    if is_blank(picture.rgba()) {
        return Err(ThumbnailError::Blank);
    }
    Ok(picture)
}

/// The part of a window's rectangle the compositor shows, relative to
/// the rectangle: left, top, width, height. `None` when the compositor
/// does not say, or says something outside the rectangle (a process that
/// is not aware of the display's scale is told its rectangle in other
/// units).
fn visible_part(window: HWND, outer: &RECT) -> Option<(i32, i32, u32, u32)> {
    let mut frame = RECT::default();
    // SAFETY: the attribute is a RECT, and `frame` is one, valid to
    // write to, of the size passed.
    #[allow(unsafe_code)]
    unsafe {
        DwmGetWindowAttribute(
            window,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            (&raw mut frame).cast(),
            core::mem::size_of::<RECT>() as u32,
        )
    }
    .ok()?;
    let inside = frame.left >= outer.left
        && frame.top >= outer.top
        && frame.right <= outer.right
        && frame.bottom <= outer.bottom;
    let (width, height) = sides(&frame)?;
    inside.then_some((
        frame.left - outer.left,
        frame.top - outer.top,
        width,
        height,
    ))
}

/// The icon of a window's application, [`ICON_SIDE`] pixels square, with
/// its transparency: the one the window answers with, or the one of its
/// class. `None` when it has neither, and when it cannot be drawn.
#[must_use]
pub fn icon_of_window(id: u64) -> Option<Thumbnail> {
    let window = HWND(id as usize as *mut c_void);
    draw_icon(window_icon(window)?)
}

/// The icon a window names. It belongs to the window: it is not ours to
/// destroy, and may be gone at any moment.
fn window_icon(window: HWND) -> Option<HICON> {
    // SAFETY: the calls take any value as a window handle and only read.
    #[allow(unsafe_code)]
    let alive = unsafe { IsWindow(Some(window)).as_bool() && !IsHungAppWindow(window).as_bool() };
    if !alive {
        return None;
    }
    for kind in [ICON_BIG, ICON_SMALL2] {
        let mut answer = 0_usize;
        // SAFETY: a message without pointers, to a window that is given
        // a bounded time to answer; `answer` is valid to write to.
        #[allow(unsafe_code)]
        let sent = unsafe {
            SendMessageTimeoutW(
                window,
                WM_GETICON,
                WPARAM(kind as usize),
                LPARAM(0),
                SMTO_ABORTIFHUNG,
                ICON_WAIT_MS,
                Some(&mut answer),
            )
        };
        if sent.0 != 0 && answer != 0 {
            return Some(HICON(answer as *mut c_void));
        }
    }
    for index in [GCLP_HICON, GCLP_HICONSM] {
        // SAFETY: reads one value of the window's class.
        #[allow(unsafe_code)]
        let icon = unsafe { GetClassLongPtrW(window, index) };
        if icon != 0 {
            return Some(HICON(icon as *mut c_void));
        }
    }
    None
}

/// The pixels of an icon. It is drawn twice, on black and on white: the
/// two drawings say how transparent each pixel is, whichever way the
/// icon stores that ([`icon_from_two_drawings`]).
fn draw_icon(icon: HICON) -> Option<Thumbnail> {
    let draw = |white: bool| -> Option<Vec<u8>> {
        let canvas = Canvas::new(ICON_SIDE, ICON_SIDE).ok()?;
        if white {
            canvas.whiten();
        }
        // SAFETY: a live device context; an icon handle that was
        // destroyed meanwhile makes the call fail, which is checked.
        #[allow(unsafe_code)]
        unsafe {
            DrawIconEx(
                canvas.dc,
                0,
                0,
                icon,
                ICON_SIDE as i32,
                ICON_SIDE as i32,
                0,
                None,
                DI_NORMAL,
            )
        }
        .ok()?;
        Some(canvas.pixels())
    };
    let rgba = icon_from_two_drawings(&draw(false)?, &draw(true)?)?;
    // An icon that draws nothing is no icon.
    if rgba.chunks_exact(4).all(|pixel| pixel[3] == 0) {
        return None;
    }
    Thumbnail::new(ICON_SIDE, ICON_SIDE, rgba)
}

#[cfg(test)]
mod tests {
    use windows::Win32::Foundation::COLORREF;
    use windows::Win32::Graphics::Gdi::{CreateSolidBrush, FillRect};
    use windows::Win32::UI::WindowsAndMessaging::{IDI_APPLICATION, LoadIconW};

    use super::*;
    use crate::source::thumbnail::{THUMBNAIL_MAX_HEIGHT, THUMBNAIL_MAX_WIDTH};

    /// Fills a rectangle of a canvas with a colour (red, green, blue).
    fn fill(canvas: &Canvas, rect: RECT, colour: (u8, u8, u8)) {
        let colour =
            COLORREF(u32::from(colour.0) | u32::from(colour.1) << 8 | u32::from(colour.2) << 16);
        // SAFETY: a brush made here, used on a live device context with a
        // rectangle on the stack, and deleted.
        #[allow(unsafe_code)]
        unsafe {
            let brush = CreateSolidBrush(colour);
            FillRect(canvas.dc, &rect, brush);
            let _ = DeleteObject(HGDIOBJ(brush.0));
        }
    }

    /// A picture in memory in four coloured quarters: what stands in for
    /// a screen. Nothing of the real screen is read.
    fn quarters(width: u32, height: u32) -> Canvas {
        let canvas = Canvas::new(width, height).expect("a bitmap in memory");
        let (w, h) = (width as i32, height as i32);
        let quarter = |left, top| RECT {
            left,
            top,
            right: left + w / 2,
            bottom: top + h / 2,
        };
        fill(&canvas, quarter(0, 0), (255, 0, 0));
        fill(&canvas, quarter(w / 2, 0), (0, 255, 0));
        fill(&canvas, quarter(0, h / 2), (0, 0, 255));
        fill(&canvas, quarter(w / 2, h / 2), (200, 200, 200));
        canvas
    }

    #[test]
    fn a_picture_is_scaled_into_the_box_with_its_colours_and_its_aspect() {
        let source = quarters(1920, 1080);
        let picture = scaled(source.dc, 0, 0, 1920, 1080).expect("a thumbnail");
        assert_eq!((picture.width(), picture.height()), (432, 243));
        assert!(picture.width() <= THUMBNAIL_MAX_WIDTH && picture.height() <= THUMBNAIL_MAX_HEIGHT);
        assert_eq!(picture.pixel(100, 60), Some([255, 0, 0, 255]), "top left");
        assert_eq!(picture.pixel(330, 60), Some([0, 255, 0, 255]), "top right");
        assert_eq!(
            picture.pixel(100, 180),
            Some([0, 0, 255, 255]),
            "bottom left"
        );
        assert_eq!(
            picture.pixel(330, 180),
            Some([200, 200, 200, 255]),
            "bottom right"
        );
        assert!(!is_blank(picture.rgba()));
    }

    #[test]
    fn a_part_of_a_picture_is_cut_out_and_a_small_one_is_not_enlarged() {
        let source = quarters(800, 600);
        // The top right quarter alone: green, at its own size.
        let part = scaled(source.dc, 400, 0, 400, 300).expect("a thumbnail");
        assert_eq!((part.width(), part.height()), (325, 244));
        assert_eq!(part.pixel(10, 10), Some([0, 255, 0, 255]));
        assert_eq!(part.pixel(320, 240), Some([0, 255, 0, 255]));
        let small = scaled(source.dc, 0, 0, 200, 100).expect("a thumbnail");
        assert_eq!((small.width(), small.height()), (200, 100));
        assert_eq!(small.pixel(199, 99), Some([255, 0, 0, 255]));
    }

    #[test]
    fn a_picture_nothing_was_drawn_into_is_blank() {
        let source = Canvas::new(640, 480).expect("a bitmap in memory");
        let picture = scaled(source.dc, 0, 0, 640, 480).expect("a thumbnail");
        assert!(is_blank(picture.rgba()));
    }

    #[test]
    fn nothing_is_pictured_of_nothing() {
        let source = quarters(64, 64);
        assert!(matches!(
            scaled(source.dc, 0, 0, 0, 64),
            Err(ThumbnailError::Unavailable(_))
        ));
        assert!(matches!(
            Canvas::new(MAX_THUMBNAIL_SOURCE_SIDE + 1, 4),
            Err(ThumbnailError::Unavailable(_))
        ));
    }

    #[test]
    fn a_window_or_a_display_that_does_not_exist_is_gone() {
        // No window and no display has the handle 0, nor this one.
        assert_eq!(of_window(0), Err(ThumbnailError::Gone));
        assert_eq!(of_window(0xFFFF_FFF0), Err(ThumbnailError::Gone));
        assert_eq!(of_screen(0xFFFF_FFF0), Err(ThumbnailError::Gone));
        assert!(icon_of_window(0).is_none());
    }

    #[test]
    fn a_stock_icon_is_drawn_with_its_transparency() {
        // SAFETY: the stock icon of the system: no module, a predefined
        // name. It is shared and never destroyed.
        #[allow(unsafe_code)]
        let icon = unsafe { LoadIconW(None, IDI_APPLICATION) }.expect("the stock icon");
        let picture = draw_icon(icon).expect("an icon");
        assert_eq!((picture.width(), picture.height()), (ICON_SIDE, ICON_SIDE));
        let opaque = picture
            .rgba()
            .chunks_exact(4)
            .filter(|pixel| pixel[3] == 255)
            .count();
        let clear = picture
            .rgba()
            .chunks_exact(4)
            .filter(|pixel| pixel[3] == 0)
            .count();
        assert!(opaque > 0, "something of the icon is solid");
        assert!(clear > 0, "an icon is not a full square");
    }

    /// Reads the real screen: run by hand, on a machine whose screen may
    /// be read.
    #[test]
    #[ignore = "reads the picture of the real screen"]
    fn the_first_display_has_a_picture() {
        let screens = crate::source::windows::enumerate::screens();
        let first = screens.first().expect("a display");
        let picture = of_screen(first.id).expect("its picture");
        assert_eq!(
            Some((picture.width(), picture.height())),
            thumbnail_size(first.width, first.height)
        );
    }

    /// Asks real windows for their pictures: run by hand.
    #[test]
    #[ignore = "reads the pictures of the windows that are open"]
    fn the_open_windows_have_pictures_or_say_why_not() {
        for window in crate::source::windows::enumerate::windows() {
            let picture = of_window(window.id);
            let icon = icon_of_window(window.id);
            eprintln!(
                "{:?} ({:?}): {:?}, icon {}",
                window.title,
                window.process_name,
                picture
                    .as_ref()
                    .map(|picture| (picture.width(), picture.height())),
                icon.is_some()
            );
        }
    }
}
