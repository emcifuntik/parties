//! The pictures of the decoders of the phone in the window: lurq draws the
//! hardware buffer the decoder left a picture in, and nothing is copied.
//!
//! lurq takes a pointer to the buffer, which is why this is here and not in
//! `parties-ui`, which has no `unsafe`.

use std::sync::Arc;

use lurq::images::{
    CardCrop, CardFramesWay, HardwareBuffer, HardwareBufferFrame, HardwareBufferFrames, ImageData,
    NativeImageData, YuvColors, hardware_buffer_frames_drawn,
};
use parties_core::video::{DrawingCard, GpuFrame};
use parties_encdec::backends::media_codec::DecodedImage;
use parties_ui::live::video::{BufferFrames, CardOpener};

/// The graphics card of the phone, once the window has drawn with it and it
/// draws hardware buffers. There is only the one, so it has no number.
pub fn drawing_card() -> Option<DrawingCard> {
    hardware_buffer_frames_drawn().then(|| DrawingCard::new((0, 0), true))
}

/// Has the buffers of a stream drawn by lurq.
pub fn opener() -> CardOpener {
    CardOpener::of_buffers(|(width, height)| {
        let frames = HardwareBufferFrames::new();
        let image = NativeImageData::from_hardware_buffer_frames(width, height, frames.clone())
            .image_data();
        Arc::new(DrawnBuffers { frames, image })
    })
}

/// The pictures of one stream.
struct DrawnBuffers {
    frames: HardwareBufferFrames,
    image: ImageData,
}

impl BufferFrames for DrawnBuffers {
    #[expect(unsafe_code, reason = "lurq takes the buffer as a pointer")]
    fn show(&self, picture: &GpuFrame) -> bool {
        let Some(surface) = picture.as_hardware_buffer() else {
            return false;
        };
        let Some(image) = surface.image.downcast_ref::<DecodedImage>() else {
            return false;
        };
        // SAFETY: the pointer is that of an `AHardwareBuffer`, which `image`
        // keeps for as long as `picture` is borrowed here; the call acquires
        // a reference of its own.
        let buffer = unsafe { HardwareBuffer::retain(image.as_ptr()) };
        // The buffer alone would not do: the decoder writes it again once its
        // image was given back. lurq lets go of the image after the card has
        // read it.
        self.frames.show(
            HardwareBufferFrame::of(buffer)
                .crop(CardCrop {
                    left: surface.crop_x,
                    top: surface.crop_y,
                    width: picture.width,
                    height: picture.height,
                })
                .colors(YuvColors::BT709)
                .lease(surface.image.clone()),
        );
        true
    }

    fn image(&self) -> ImageData {
        self.image.clone()
    }

    fn are_drawn(&self) -> Option<bool> {
        self.frames.way().map(|way| way == CardFramesWay::Card)
    }
}
