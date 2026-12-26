//! The video decoders of the phone as `VideoDecoders.java` tells them.
//! Nothing here calls the system, so it is tested without a phone.

use parties_encdec::Codec;
use parties_encdec::backends::media_codec::{HardwareDecoder, mime_type};

/// How many lines `VideoDecoders.list` has for each decoder: the type of the
/// video, its name, whether it has the feature `low-latency` (`true`), and
/// the numbers of its colour formats with commas between them.
const LINES_PER_DECODER: usize = 4;

/// The most decoders that are read. A phone lists a few for each codec.
const MAX_DECODERS: usize = 64;

/// The most colour formats of one decoder that are read. Those of the
/// emulator list six; the rest of what a phone lists would not be asked for.
const MAX_COLOR_FORMATS: usize = 64;

/// The end of the name of a decoder for protected video
/// (`MediaCodec.createByCodecName`): it is listed beside the ordinary one
/// and gives no picture that may be read.
const PROTECTED: &str = ".secure";

/// The decoders in what `VideoDecoders.list` returns, in its order: those of
/// a codec the client knows whose pictures may be read.
#[must_use]
pub fn read(lines: &[String]) -> Vec<HardwareDecoder> {
    lines
        .chunks_exact(LINES_PER_DECODER)
        .take(MAX_DECODERS)
        .filter_map(|decoder| {
            let codec = codec_of(&decoder[0])?;
            let name = decoder[1].clone();
            (!name.ends_with(PROTECTED)).then(|| HardwareDecoder {
                codec,
                name,
                color_formats: color_formats(&decoder[3]),
                low_latency: decoder[2] == "true",
            })
        })
        .collect()
}

/// The codec Android calls `mime`. Types are compared without their case.
fn codec_of(mime: &str) -> Option<Codec> {
    Codec::ALL
        .into_iter()
        .find(|&codec| mime_type(codec).eq_ignore_ascii_case(mime))
}

fn color_formats(numbers: &str) -> Vec<i32> {
    numbers
        .split(',')
        .take(MAX_COLOR_FORMATS)
        .filter_map(|number| number.parse().ok())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(text: &[&str]) -> Vec<String> {
        text.iter().map(|&line| line.to_owned()).collect()
    }

    /// What the emulator with Android 16 answers.
    #[test]
    fn decoders_are_read_in_their_order() {
        let read = read(&lines(&[
            "video/hevc",
            "c2.goldfish.hevc.decoder",
            "false",
            "2130708361,2135033992,19,21,20,39",
            "video/av01",
            "c2.vendor.av1.decoder",
            "true",
            "21",
        ]));
        assert_eq!(
            read,
            [
                HardwareDecoder {
                    codec: Codec::H265,
                    name: "c2.goldfish.hevc.decoder".to_owned(),
                    color_formats: vec![0x7F00_0789, 0x7F42_0888, 19, 21, 20, 39],
                    low_latency: false,
                },
                HardwareDecoder {
                    codec: Codec::Av1,
                    name: "c2.vendor.av1.decoder".to_owned(),
                    color_formats: vec![21],
                    low_latency: true,
                },
            ]
        );
    }

    #[test]
    fn protected_and_unknown_decoders_are_left_out() {
        let read = read(&lines(&[
            "video/avc",
            "c2.vendor.avc.decoder.secure",
            "false",
            "21",
            "video/x-vnd.on2.vp9",
            "c2.vendor.vp9.decoder",
            "false",
            "21",
            "VIDEO/AVC",
            "c2.vendor.avc.decoder",
            "false",
            "21",
        ]));
        assert_eq!(read.len(), 1);
        assert_eq!(read[0].name, "c2.vendor.avc.decoder");
    }

    #[test]
    fn what_cannot_be_read_is_left_out() {
        assert_eq!(read(&[]), []);
        let odd = read(&lines(&[
            "video/avc",
            "first",
            "yes",
            "x,,99999999999,21,",
            "video/avc",
            "cut",
        ]));
        assert_eq!(odd.len(), 1);
        assert_eq!(odd[0].color_formats, [21]);
        assert!(!odd[0].low_latency);
    }

    #[test]
    fn a_list_without_an_end_is_cut() {
        let numbers = "21,".repeat(500);
        let many = lines(&["video/avc", "a", "false", &numbers].repeat(500));
        let read = read(&many);
        assert_eq!(read.len(), MAX_DECODERS);
        assert_eq!(read[0].color_formats.len(), MAX_COLOR_FORMATS);
    }
}
