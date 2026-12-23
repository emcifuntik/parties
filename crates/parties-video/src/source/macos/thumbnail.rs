//! Small pictures of the displays and the windows, and the icons of the
//! applications, for the picker.
//!
//! The pictures are taken by `SCScreenshotManager`, which came with
//! macOS 14, at the size they are shown at. Before it there are none, and
//! the picker shows names and icons.

use core::ffi::c_void;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use objc2::rc::Retained;
use objc2::runtime::AnyClass;
use objc2_app_kit::NSRunningApplication;
use objc2_core_foundation::{CFRetained, CGPoint, CGRect, CGSize};
use objc2_core_graphics::{
    CGBitmapContextCreate, CGColorSpace, CGContext, CGImage, CGImageAlphaInfo,
    CGInterpolationQuality, kCGColorSpaceSRGB,
};
use objc2_screen_capture_kit::{SCContentFilter, SCScreenshotManager, SCStreamConfiguration};

use super::screen::size_of;
use super::{CaptureTarget, Content, answer};
use crate::source::SourceError;
use crate::source::thumbnail::{ICON_SIDE, Thumbnail, ThumbnailError, is_blank, thumbnail_size};

/// How the pictures are taken, for the log.
pub const BACKEND: &str = "ScreenCaptureKit";

/// For how long a list of the windows serves: the pictures of a picker are
/// taken one after the other, and each is looked up in it.
const LIST_SERVES: Duration = Duration::from_secs(1);

/// The list the last pictures were looked up in.
static LIST: Mutex<Option<(Instant, Content)>> = Mutex::new(None);

/// The picture of display `id`.
///
/// # Errors
///
/// Why there is none.
pub fn of_screen(id: u64) -> Result<Thumbnail, ThumbnailError> {
    of(CaptureTarget::Display(id))
}

/// The picture of window `id`.
///
/// # Errors
///
/// Why there is none.
pub fn of_window(id: u64) -> Result<Thumbnail, ThumbnailError> {
    of(CaptureTarget::Window(id))
}

fn of(target: CaptureTarget) -> Result<Thumbnail, ThumbnailError> {
    if AnyClass::get(c"SCScreenshotManager").is_none() {
        return Err(ThumbnailError::Unavailable(
            "macOS takes pictures of windows since version 14",
        ));
    }
    let (width, height) = size_of(target).ok_or(ThumbnailError::Gone)?;
    let (width, height) = thumbnail_size(width, height).ok_or(ThumbnailError::Unavailable(
        "what is to be pictured has no size",
    ))?;
    let filter = filter(target)?;
    // SAFETY: setters that take plain values.
    #[allow(unsafe_code)]
    let wanted = unsafe {
        let wanted = SCStreamConfiguration::new();
        wanted.setWidth(width as usize);
        wanted.setHeight(height as usize);
        wanted.setShowsCursor(false);
        wanted.setIgnoreShadowsSingleWindow(true);
        wanted
    };
    let picture = answer("captureImage", |block| {
        // SAFETY: live objects; the system keeps its own reference to the
        // block until it has called it.
        #[allow(unsafe_code)]
        unsafe {
            SCScreenshotManager::captureImageWithFilter_configuration_completionHandler(
                &filter,
                &wanted,
                Some(block),
            );
        }
    })
    .map_err(refused)?;
    let pixels = drawn(&picture, width, height)
        .ok_or(ThumbnailError::Unavailable("the picture cannot be read"))?;
    if is_blank(&pixels) {
        return Err(ThumbnailError::Blank);
    }
    Thumbnail::new(width, height, pixels).ok_or(ThumbnailError::Blank)
}

/// The icon of the application with process `id`.
#[must_use]
pub fn icon_of_process(id: u32) -> Option<Thumbnail> {
    let application =
        NSRunningApplication::runningApplicationWithProcessIdentifier(i32::try_from(id).ok()?)?;
    let icon = application.icon()?;
    let side = f64::from(ICON_SIDE);
    let mut place = CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(side, side));
    // SAFETY: the place is valid, and no hints are given.
    #[allow(unsafe_code)]
    let picture = unsafe { icon.CGImageForProposedRect_context_hints(&raw mut place, None, None) }?;
    Thumbnail::new(ICON_SIDE, ICON_SIDE, drawn(&picture, ICON_SIDE, ICON_SIDE)?)
}

fn refused(error: SourceError) -> ThumbnailError {
    match error {
        SourceError::Closed(_) => ThumbnailError::Gone,
        SourceError::NotAllowed(_) => {
            ThumbnailError::Unavailable("the user does not let the program record the screen")
        }
        SourceError::Platform { operation, code } => ThumbnailError::Platform { operation, code },
        _ => ThumbnailError::Unavailable("the system did not answer"),
    }
}

/// `target` as ScreenCaptureKit names it.
fn filter(target: CaptureTarget) -> Result<Retained<SCContentFilter>, ThumbnailError> {
    let mut list = LIST.lock().unwrap_or_else(PoisonError::into_inner);
    if list
        .as_ref()
        .is_none_or(|(made, _)| made.elapsed() > LIST_SERVES)
    {
        *list = Some((Instant::now(), Content::now().map_err(refused)?));
    }
    let content = &list.as_ref().ok_or(ThumbnailError::Gone)?.1;
    content.filter(target).ok_or(ThumbnailError::Gone)
}

/// The pixels of `picture` at `width` by `height`: red, green, blue and an
/// alpha that is not multiplied in, from the top.
fn drawn(picture: &CGImage, width: u32, height: u32) -> Option<Vec<u8>> {
    let row = width as usize * 4;
    let mut pixels = vec![0_u8; row * height as usize];
    // SAFETY: a constant of the system.
    #[allow(unsafe_code)]
    let space = CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB }))?;
    // SAFETY: the memory holds `height` rows of `row` bytes and outlives
    // the context, which is dropped below before the memory is read.
    #[allow(unsafe_code)]
    let context: CFRetained<CGContext> = unsafe {
        CGBitmapContextCreate(
            pixels.as_mut_ptr().cast::<c_void>(),
            width as usize,
            height as usize,
            8,
            row,
            Some(&space),
            CGImageAlphaInfo::PremultipliedLast.0,
        )
    }?;
    CGContext::set_interpolation_quality(Some(&context), CGInterpolationQuality::High);
    let place = CGRect::new(
        CGPoint::new(0.0, 0.0),
        CGSize::new(f64::from(width), f64::from(height)),
    );
    CGContext::draw_image(Some(&context), place, Some(picture));
    drop(context);
    divide_out_alpha(&mut pixels);
    Some(pixels)
}

/// Takes the alpha out of the colours of pixels it was multiplied into.
fn divide_out_alpha(pixels: &mut [u8]) {
    for pixel in pixels.chunks_exact_mut(4) {
        let alpha = u32::from(pixel[3]);
        if alpha == 0 || alpha == 255 {
            continue;
        }
        for colour in &mut pixel[..3] {
            *colour = u8::try_from((u32::from(*colour) * 255 + alpha / 2) / alpha).unwrap_or(255);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_alpha_is_taken_out_of_the_colours() {
        let mut pixels = [
            64, 128, 0, 128, // half seen
            9, 8, 7, 255, // solid
            0, 0, 0, 0, // clear
            200, 10, 10, 100, // more colour than its alpha allows
        ];
        divide_out_alpha(&mut pixels);
        assert_eq!(
            pixels,
            [128, 255, 0, 128, 9, 8, 7, 255, 0, 0, 0, 0, 255, 26, 26, 100]
        );
    }

    #[test]
    fn this_program_has_an_icon_or_none() {
        // A test has no bundle; the system gives it the icon of a tool.
        if let Some(icon) = icon_of_process(std::process::id()) {
            assert_eq!((icon.width(), icon.height()), (ICON_SIDE, ICON_SIDE));
        }
    }
}
