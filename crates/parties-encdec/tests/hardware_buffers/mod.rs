//! Pictures that stay in the hardware buffers the codec rendered them into:
//! the same pictures as those that are read into memory, each for its own
//! unit, and none of them written again while somebody holds it.
//!
//! The samples are read back by locking the buffer for the processor. Nobody
//! promises that for a buffer of a graphics card: the emulator does it, and
//! where a phone does not, these tests fail and say so.

use core::ptr::NonNull;

use ndk::hardware_buffer::{HardwareBuffer as SystemBuffer, HardwareBufferUsage, LockedPlaneInfo};
use parties_encdec::backends::media_codec::flight::RIGHT_AFTER;
use parties_encdec::backends::media_codec::{DecodedImage, HardwareDecoder, MediaCodecDecoder};
use parties_encdec::limits::HARDWARE_BUFFER_IMAGES;
use parties_encdec::{
    Codec, DecoderConfig, DrawingCard, EncodedFrame, GpuFrame, HardwareBuffer, I420Frame,
    SurfaceKind, VideoDecoder,
};

use super::streams::{assert_fields, av1, h264, h265_fields, software};
use super::{listed, same_pictures, samples};

/// The picture in `buffer`, read by the processor.
#[allow(unsafe_code)]
pub fn read_back(frame: &GpuFrame, buffer: &HardwareBuffer) -> I420Frame {
    let image = buffer
        .image
        .downcast_ref::<DecodedImage>()
        .expect("an image of this backend");
    let pointer = NonNull::new(image.as_ptr().cast()).expect("a buffer");
    // SAFETY: `image` keeps the buffer for the length of this function.
    let locked = unsafe { SystemBuffer::from_ptr(pointer) };
    let planes: Vec<LockedPlaneInfo> = locked
        .lock_planes(HardwareBufferUsage::CPU_READ_OFTEN, None, None)
        .expect("a buffer the processor may read")
        .collect();
    let [y, u, v] = planes[..] else {
        panic!("three planes, not {planes:?}");
    };
    let (width, height) = (frame.width as usize, frame.height as usize);
    let (left, top) = (buffer.crop_x as usize, buffer.crop_y as usize);
    let plane = |plane: LockedPlaneInfo, half: usize| -> Vec<u8> {
        let (columns, rows) = (width.div_ceil(half), height.div_ceil(half));
        let (stride, step) = (
            plane.bytes_per_stride as usize,
            plane.bytes_per_pixel as usize,
        );
        let mut samples = Vec::with_capacity(columns * rows);
        for row in 0..rows {
            for column in 0..columns {
                let at = (top / half + row) * stride + (left / half + column) * step;
                // SAFETY: the buffer is locked until the end of this
                // function, and the sample is within the crop, which is
                // within the buffer the strides describe.
                samples.push(unsafe { *plane.virtual_address.cast::<u8>().add(at) });
            }
        }
        samples
    };
    let (y, u, v) = (plane(y, 1), plane(u, 2), plane(v, 2));
    locked.unlock().expect("the lock of the processor");
    I420Frame::from_planes(
        frame.width,
        frame.height,
        &y,
        width,
        &u,
        &v,
        width.div_ceil(2),
    )
    .expect("a picture")
}

/// A decoder whose pictures stay in their buffers.
fn on_card(decoder: &HardwareDecoder, width: u32, height: u32) -> MediaCodecDecoder {
    let config = DecoderConfig {
        width,
        height,
        card: Some(DrawingCard::new((0, 0), true)),
        ..DecoderConfig::new(decoder.codec)
    };
    MediaCodecDecoder::new(decoder.clone(), &config).expect("the decoder is made")
}

fn of_the_phone(codec: Codec, width: u32, height: u32) -> Option<MediaCodecDecoder> {
    listed(codec, &[]).map(|decoder| on_card(&decoder, width, height))
}

/// Decodes `unit` as one of a stream that is not in a hurry: units that wait
/// may overlap in the codec, and a call returns the picture of an older one.
#[track_caller]
fn decoded(decoder: &mut MediaCodecDecoder, unit: &EncodedFrame) -> Option<GpuFrame> {
    std::thread::sleep(2 * RIGHT_AFTER);
    decoder.decode(unit).expect("a unit that is whole")
}

/// The pictures of `stream` until `count` came, all held.
#[track_caller]
fn held(decoder: &mut MediaCodecDecoder, stream: &[EncodedFrame], count: usize) -> Vec<GpuFrame> {
    let pictures: Vec<GpuFrame> = stream
        .iter()
        .filter_map(|unit| decoded(decoder, unit))
        .take(count)
        .collect();
    assert_eq!(pictures.len(), count);
    for picture in &pictures {
        assert_eq!(picture.surface.kind(), SurfaceKind::HardwareBuffer);
    }
    pictures
}

/// Every one of `pictures` is what the software made of its unit.
#[track_caller]
fn still_whole(pictures: &[GpuFrame], stream: &[EncodedFrame], what: &str) {
    let mut reference = software(stream[0].codec);
    let expected: Vec<GpuFrame> = stream
        .iter()
        .map(|unit| reference.decode(unit).unwrap().expect("a picture a unit"))
        .collect();
    for picture in pictures {
        let wanted = expected
            .iter()
            .find(|wanted| wanted.timestamp == picture.timestamp)
            .expect("a picture of the stream");
        assert!(
            samples(picture) == samples(wanted),
            "{what}: the picture of {} is another one",
            picture.timestamp
        );
    }
}

#[test]
#[ignore = "needs the codecs of a phone or an emulator"]
fn each_unit_has_its_picture_in_a_buffer_at_every_size() {
    for (codec, sizes) in [
        (
            Codec::H264,
            &[(320, 180), (854, 480), (1366, 768), (1920, 1080)][..],
        ),
        (Codec::Av1, &[(320, 180), (641, 361)][..]),
    ] {
        let make = if codec == Codec::H264 { h264 } else { av1 };
        for (width, height) in sizes {
            let Some(mut decoder) = of_the_phone(codec, *width, *height) else {
                continue;
            };
            let stream = make(*width, *height, 12);
            let what = format!("{codec} {width}x{height} in buffers");
            // It says of what kind the pictures were; none may be a copy.
            let kind = same_pictures(&mut decoder, &stream, &what);
            assert_eq!(kind, Some(SurfaceKind::HardwareBuffer), "{what}");
            assert_eq!(decoder.dropped_pictures(), 0, "{what}");
        }
    }
}

#[test]
#[ignore = "needs the codecs of a phone or an emulator"]
fn h265_in_a_buffer_has_the_colours_it_was_made_of() {
    let Some(mut decoder) = of_the_phone(Codec::H265, 320, 180) else {
        return;
    };
    let mut shown = 0;
    for (index, unit) in h265_fields().iter().enumerate() {
        if let Some(picture) = decoded(&mut decoder, unit) {
            assert_eq!((picture.width, picture.height), (320, 180));
            assert!(picture.as_hardware_buffer().is_some());
            assert_fields(&samples(&picture), &format!("unit {index}"));
            shown += 1;
        }
    }
    assert!(shown > 0, "no picture at all");
}

/// Whoever holds every image gets no further picture, and no error either:
/// the codec goes on, and with an image that comes back so do the pictures.
#[test]
#[ignore = "needs the codecs of a phone or an emulator"]
fn a_picture_is_dropped_while_every_image_is_held() {
    let Some(mut decoder) = of_the_phone(Codec::H264, 320, 180) else {
        return;
    };
    let stream = h264(320, 180, HARDWARE_BUFFER_IMAGES + 30);
    let mut pictures = held(&mut decoder, &stream, HARDWARE_BUFFER_IMAGES);
    let rest = &stream[HARDWARE_BUFFER_IMAGES..];
    let (refused, after) = rest.split_at(20);
    for unit in refused {
        let picture = decoded(&mut decoder, unit);
        assert!(picture.is_none(), "an image more than there are");
    }
    assert_eq!(decoder.dropped_pictures(), refused.len() as u64);
    still_whole(&pictures, &stream, "while they are held");
    pictures.remove(0);
    let next = decoded(&mut decoder, &after[0]).expect("a picture in the image that came back");
    assert_eq!(next.timestamp, after[0].timestamp);
    pictures.push(next);
    still_whole(&pictures, &stream, "after one came back");
    assert_eq!(decoder.dropped_pictures(), refused.len() as u64);
}

/// Another size is another reader, and what the first one gave stays.
#[test]
#[ignore = "needs the codecs of a phone or an emulator"]
fn a_change_of_size_keeps_the_pictures_of_the_old_one() {
    let Some(mut decoder) = of_the_phone(Codec::H264, 320, 180) else {
        return;
    };
    let (small, large) = (h264(320, 180, 12), h264(854, 480, 12));
    let pictures = held(&mut decoder, &small, HARDWARE_BUFFER_IMAGES);
    let kind = same_pictures(&mut decoder, &large, "large, in buffers");
    assert_eq!(kind, Some(SurfaceKind::HardwareBuffer));
    still_whole(&pictures, &small, "after the change");
    drop(pictures);
    let kind = same_pictures(&mut decoder, &small, "small again, in buffers");
    assert_eq!(kind, Some(SurfaceKind::HardwareBuffer));
    assert_eq!(decoder.dropped_pictures(), 0);
}

#[test]
#[ignore = "needs the codecs of a phone or an emulator"]
fn a_picture_outlives_its_decoder() {
    let stream = h264(320, 180, 8);
    let Some(mut decoder) = of_the_phone(Codec::H264, 320, 180) else {
        return;
    };
    let pictures = held(&mut decoder, &stream, 3);
    drop(decoder);
    still_whole(&pictures, &stream, "after the decoder");
    // The last picture takes the reader with it, on whatever thread it is.
    std::thread::spawn(move || drop(pictures))
        .join()
        .expect("the thread of the window");
}

/// Two streams are watched at once, and one of them ends again and again.
#[test]
#[ignore = "needs the codecs of a phone or an emulator"]
fn two_decoders_with_buffers_do_not_disturb_each_other() {
    let long = std::thread::spawn(|| {
        let Some(mut decoder) = of_the_phone(Codec::H264, 640, 480) else {
            return;
        };
        let stream = h264(640, 480, 40);
        let kind = same_pictures(&mut decoder, &stream, "the long one");
        assert_eq!(kind, Some(SurfaceKind::HardwareBuffer));
    });
    let stream = h264(320, 180, 10);
    for round in 0..6 {
        let Some(mut decoder) = of_the_phone(Codec::H264, 320, 180) else {
            break;
        };
        let kind = same_pictures(&mut decoder, &stream, &format!("short one {round}"));
        assert_eq!(kind, Some(SurfaceKind::HardwareBuffer));
    }
    long.join().expect("the thread of a decoder");
}
