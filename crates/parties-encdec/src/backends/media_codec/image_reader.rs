//! The pictures of a codec in hardware buffers: an `AImageReader`, whose
//! surface the codec renders into, and the images that come out of it.
//!
//! A codec renders beside the caller, so an image is there a moment after its
//! buffer was given back, and it may come with a fence: the graphics card
//! still writes it. Both are waited for here, up to one deadline. An image is
//! told by the time its access unit was given, so that one that came too late
//! is never taken for the next.

use std::ffi::c_void;
use std::os::fd::{AsRawFd, OwnedFd};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::Instant;

use ndk::hardware_buffer::HardwareBufferUsage;
use ndk::media::image_reader::{AcquireResult, Image, ImageFormat, ImageReader};
use ndk::native_window::NativeWindow;

use super::codec::Failure;
use super::image_rules::{ImageCrop, Slot, Slots, visible_part};
use crate::frame::{GpuFrame, HardwareBuffer, NativeHandle, Surface};
use crate::limits::HARDWARE_BUFFER_IMAGES;

/// Counts the images that came, on the thread of the reader.
#[derive(Debug, Default)]
struct Arrivals {
    count: Mutex<u64>,
    changed: Condvar,
}

impl Arrivals {
    fn one_came(&self) {
        let mut count = self.count.lock().unwrap_or_else(PoisonError::into_inner);
        *count += 1;
        drop(count);
        self.changed.notify_all();
    }

    fn count(&self) -> u64 {
        *self.count.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Waits until more than `seen` images came. `false` when none did by
    /// `deadline`.
    fn wait_for_more(&self, seen: u64, deadline: Instant) -> bool {
        let left = deadline.saturating_duration_since(Instant::now());
        let count = self.count.lock().unwrap_or_else(PoisonError::into_inner);
        let (count, _) = self
            .changed
            .wait_timeout_while(count, left, |count| *count == seen)
            .unwrap_or_else(PoisonError::into_inner);
        *count != seen
    }
}

/// The reader of the system. It is deleted when nobody holds it any more: an
/// image of a reader that is gone is none.
#[derive(Debug)]
struct Reader(ImageReader);

// SAFETY: the functions of a reader may be called from any thread: each takes
// the lock the reader has for itself (`NdkImageReader.cpp`). What it calls by
// itself is `Send` and is not changed after it was made.
#[allow(unsafe_code)]
unsafe impl Send for Reader {}
// SAFETY: as above.
#[allow(unsafe_code)]
unsafe impl Sync for Reader {}

/// A picture in a hardware buffer: what a [`HardwareBuffer`] holds in its
/// handle. The codec does not write the buffer again for as long as this
/// lives.
#[derive(Debug)]
pub struct DecodedImage {
    // Dropped in this order: the image goes back to its reader before its
    // place is free, and the reader is there until then.
    _image: Image,
    buffer: *mut c_void,
    size: (u32, u32),
    _slot: Slot,
    _reader: Arc<Reader>,
}

// SAFETY: an image belongs to no thread: it is read here once, before anybody
// has it, and closed once, which its reader does under its lock. The buffer is
// counted atomically and is not changed through the pointer here.
#[allow(unsafe_code)]
unsafe impl Send for DecodedImage {}
// SAFETY: as above; a shared reference only gives the pointer and the size.
#[allow(unsafe_code)]
unsafe impl Sync for DecodedImage {}

impl DecodedImage {
    /// The `AHardwareBuffer`, for a renderer that acquires it. Valid for as
    /// long as this value lives, and written.
    #[must_use]
    pub const fn as_ptr(&self) -> *mut c_void {
        self.buffer
    }

    /// The width and the height of the buffer, which is at least as large as
    /// the picture in it.
    #[must_use]
    pub const fn size(&self) -> (u32, u32) {
        self.size
    }
}

/// Waits until `fence` says that the image is written. `false` when it does
/// not by `deadline`.
#[allow(unsafe_code)]
fn is_written(fence: &OwnedFd, deadline: Instant) -> bool {
    let mut wanted = libc::pollfd {
        fd: fence.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        // Up to a millisecond too long rather than a loop without a wait.
        let left = i32::try_from(left.as_millis() + 1).unwrap_or(i32::MAX);
        // SAFETY: `wanted` is one descriptor, which is open as long as
        // `fence` is and is written by this call alone.
        let answered = unsafe { libc::poll(&raw mut wanted, 1, left) };
        let interrupted = answered < 0
            && std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted;
        if !interrupted {
            return answered == 1 && wanted.revents & libc::POLLIN != 0;
        }
    }
}

/// The images a codec renders its pictures into.
#[derive(Debug)]
pub(super) struct PictureReader {
    reader: Arc<Reader>,
    arrivals: Arc<Arrivals>,
    slots: Arc<Slots>,
}

impl PictureReader {
    /// Of [`HARDWARE_BUFFER_IMAGES`] images a graphics card reads, in the
    /// layout the codec likes best. The codec says how large they are; `size`
    /// is what the system has until then.
    pub(super) fn new(size: (u32, u32)) -> Result<Self, Failure> {
        let side = |length: u32| i32::try_from(length).unwrap_or(i32::MAX);
        let images = i32::try_from(HARDWARE_BUFFER_IMAGES).unwrap_or(i32::MAX);
        let mut reader = ImageReader::new_with_usage(
            side(size.0),
            side(size.1),
            ImageFormat::PRIVATE,
            HardwareBufferUsage::GPU_SAMPLED_IMAGE,
            images,
        )
        .map_err(Failure::of("AImageReader_newWithUsage"))?;
        let arrivals = Arc::<Arrivals>::default();
        let told = Arc::clone(&arrivals);
        reader
            .set_image_listener(Box::new(move |_| told.one_came()))
            .map_err(Failure::of("AImageReader_setImageListener"))?;
        Ok(Self {
            reader: Arc::new(Reader(reader)),
            arrivals,
            slots: Arc::default(),
        })
    }

    /// The surface the codec renders into.
    pub(super) fn window(&self) -> Result<NativeWindow, Failure> {
        let window = self.reader.0.window();
        window.map_err(Failure::of("AImageReader_getWindow"))
    }

    /// A place for one more picture; `None` when every image is out.
    pub(super) fn slot(&self) -> Option<Slot> {
        self.slots.take()
    }

    /// The picture that was rendered with the time `time_ns`, as a frame of
    /// `timestamp`. Images of other times came too late for the call that
    /// wanted them, and go back. `None` when it is not there, or not
    /// written, by `deadline`.
    pub(super) fn picture(
        &self,
        time_ns: i64,
        timestamp: i64,
        slot: Slot,
        deadline: Instant,
    ) -> Result<Option<GpuFrame>, Failure> {
        loop {
            let seen = self.arrivals.count();
            while let Some((image, fence)) = self.next_image()? {
                let time = image.timestamp();
                if time.map_err(Failure::of("AImage_getTimestamp"))? != time_ns {
                    give_back(image, fence);
                    continue;
                }
                if fence
                    .as_ref()
                    .is_some_and(|fence| !is_written(fence, deadline))
                {
                    give_back(image, fence);
                    return Ok(None);
                }
                return self.frame(image, timestamp, slot).map(Some);
            }
            if !self.arrivals.wait_for_more(seen, deadline) {
                return Ok(None);
            }
        }
    }

    /// The oldest image nobody took, with the fence that says when it is
    /// written.
    #[allow(unsafe_code)]
    fn next_image(&self) -> Result<Option<(Image, Option<OwnedFd>)>, Failure> {
        // SAFETY: the fence is waited for before the image is handed on
        // (`picture`), or goes back with it (`give_back`).
        let next = unsafe { self.reader.0.acquire_next_image_async() };
        match next.map_err(Failure::of("AImageReader_acquireNextImageAsync"))? {
            AcquireResult::Image(image) => Ok(Some(image)),
            AcquireResult::NoBufferAvailable => Ok(None),
            // One slot is free for the image that is looked for, and the
            // others are looked at one after the other.
            AcquireResult::MaxImagesAcquired => {
                Err(Failure::misbehaved("a reader without the images it has"))
            }
        }
    }

    fn frame(&self, image: Image, timestamp: i64, slot: Slot) -> Result<GpuFrame, Failure> {
        let buffer = image
            .hardware_buffer()
            .map_err(Failure::of("AImage_getHardwareBuffer"))?;
        let crop = image
            .crop_rect()
            .map_err(Failure::of("AImage_getCropRect"))?;
        let described = buffer.describe();
        let size = (described.width, described.height);
        let crop = ImageCrop {
            left: crop.left,
            top: crop.top,
            right: crop.right,
            bottom: crop.bottom,
        };
        let part =
            visible_part(crop, size).ok_or(Failure::misbehaved("a picture outside its buffer"))?;
        let image = DecodedImage {
            buffer: buffer.as_ptr().cast(),
            _image: image,
            size,
            _slot: slot,
            _reader: Arc::clone(&self.reader),
        };
        Ok(GpuFrame {
            timestamp,
            width: part.width,
            height: part.height,
            surface: Surface::HardwareBuffer(HardwareBuffer {
                image: NativeHandle::new(image),
                crop_x: part.x,
                crop_y: part.y,
            }),
        })
    }
}

/// Gives an image back that nobody read. The codec writes it again only after
/// `fence`, when there is one.
fn give_back(image: Image, fence: Option<OwnedFd>) {
    if let Some(fence) = fence {
        image.delete_async(fence);
    }
}

#[cfg(test)]
mod tests {
    use core::time::Duration;
    use std::io::Write;

    use super::*;

    /// A fence is a descriptor that can be read once it was reached, as the
    /// end of a pipe is once something was written.
    #[test]
    fn an_image_is_written_when_its_fence_says_so_and_not_waited_for_longer() {
        let (fence, mut card) = std::io::pipe().expect("a pipe");
        let fence = OwnedFd::from(fence);
        let started = Instant::now();
        assert!(!is_written(&fence, started + Duration::from_millis(20)));
        assert!(started.elapsed() >= Duration::from_millis(20));
        assert!(started.elapsed() < Duration::from_secs(2));

        let writes = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(20));
            card.write_all(&[1]).expect("the pipe is open");
            card
        });
        assert!(is_written(&fence, Instant::now() + Duration::from_secs(5)));
        // A deadline that is over is no reason to drop what is there.
        assert!(is_written(&fence, Instant::now()));
        writes.join().expect("the thread of the card");
    }

    #[test]
    fn an_arrival_before_the_wait_is_not_missed() {
        let arrivals = Arrivals::default();
        let seen = arrivals.count();
        arrivals.one_came();
        assert!(arrivals.wait_for_more(seen, Instant::now()));
        let deadline = Instant::now() + Duration::from_millis(10);
        assert!(!arrivals.wait_for_more(arrivals.count(), deadline));
        assert!(Instant::now() >= deadline);
    }
}
