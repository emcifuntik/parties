//! What the client parses beyond the wire messages: bitstreams on their
//! way to a decoder, the software decoders, pictures it draws, its own
//! files, and what another process hands it.

use core::mem::discriminant;

use parties_core::fuzzing::{cache_name, open_cached, seal_cached, shows_message_bytes};
use parties_desktop::{cli, instance};
use parties_encdec::bitstream::{annexb, obu};
use parties_encdec::{Backend, Codec, DecoderConfig, EncodedFrame, HardwareDecode, VideoDecoder};
use parties_proto::bytes::Bytes;
use parties_proto::limits::MAX_VIDEO_FRAME_STREAM_LEN;
use parties_proto::links::{self as addresses, is_link};
use parties_shell::file_names::suggested_file_name;
use parties_shell::links;
use parties_store::fuzzing::secret_entry;
use parties_ui::live::{limits as ui_limits, picture, preview};
use parties_video::transport::unpack_stream;

use crate::alloc::bounded;
use crate::{Reached, Shape, Target};

/// The harnesses of this module.
pub const TARGETS: &[Target] = &[
    Target {
        name: "chat_message",
        run: chat_message,
        shape: Shape::Protobuf,
        max_len: 65_536,
        inputs: 20_000,
        words: &[],
    },
    Target {
        name: "video_stream",
        run: video_stream,
        shape: Shape::Bytes,
        max_len: 4096,
        inputs: 100_000,
        words: &[],
    },
    Target {
        name: "annexb",
        run: annexb,
        shape: Shape::Bytes,
        max_len: 8192,
        inputs: 10_000,
        words: &[
            &[0, 0, 1],
            &[0, 0, 0, 1],
            &[0, 0, 1, 0x67],
            &[0, 0, 1, 0x68],
            &[0, 0, 1, 0x65],
            &[0, 0, 1, 0x0c, 0xff, 0x80],
            &[0, 0, 1, 0x4c, 0x01],
            &[0, 0, 0, 2],
        ],
    },
    Target {
        name: "av1_obu",
        run: av1_obu,
        shape: Shape::Bytes,
        max_len: 8192,
        inputs: 100_000,
        words: &[&[0x12, 0x00], &[0x0a, 0x0b], &[0x32], &[0xff; 8]],
    },
    Target {
        name: "h264_decoder",
        run: h264_decoder,
        shape: Shape::Bytes,
        max_len: 65_536,
        inputs: 600,
        words: &[&[0, 0, 0, 1], &[0, 0, 1, 0x67], &[0, 0, 1, 0x65]],
    },
    Target {
        name: "av1_decoder",
        run: av1_decoder,
        shape: Shape::Bytes,
        max_len: 65_536,
        inputs: 300,
        words: &[&[0x12, 0x00], &[0x0a, 0x0b]],
    },
    Target {
        name: "drawn_picture",
        run: drawn_picture,
        shape: Shape::Bytes,
        max_len: 65_536,
        inputs: 1_500,
        words: &[
            b"\x89PNG\r\n\x1a\n",
            b"IHDR",
            b"IDAT",
            b"GIF89a",
            b"RIFF",
            b"WEBPVP8 ",
            b"WEBPVP8L",
            b"WEBPVP8X",
            b"\xff\xd8\xff\xe1\0\x10Exif\0\0",
            b"\xff\xc0",
            b"\xff\xff\xff\xff",
        ],
    },
    Target {
        name: "client_files",
        run: client_files,
        shape: Shape::Bytes,
        max_len: 4096,
        inputs: 400,
        words: &[],
    },
    Target {
        name: "handover",
        run: handover,
        shape: Shape::Text,
        max_len: 1200,
        inputs: 40_000,
        words: &[
            b"PARTIES-HANDOVER 1\n",
            b"activate\n",
            b"link ",
            b"parties://",
            b"--open-link",
            b"\0",
            b"--keystore\0file",
        ],
    },
    Target {
        name: "download_name",
        run: download_name,
        shape: Shape::Text,
        max_len: 1200,
        inputs: 40_000,
        words: &[b"CON", b"com1.txt", b"..", b"\\", b":", b". ", b"nul "],
    },
    Target {
        name: "message_links",
        run: message_links,
        shape: Shape::Text,
        max_len: 4096,
        inputs: 40_000,
        words: &[
            b"http://",
            b"https://",
            b"://",
            b"[::1]",
            b"@",
            b")",
            b"\xe2\x80\xae",
        ],
    },
];

fn chat_message(data: &[u8]) -> Reached {
    Reached::at(shows_message_bytes(data))
}

fn video_stream(data: &[u8]) -> Reached {
    let stream = Bytes::copy_from_slice(data);
    match bounded(64, || unpack_stream(stream.clone())) {
        Ok((header, payload)) => {
            assert!(data.len() as u64 <= MAX_VIDEO_FRAME_STREAM_LEN);
            assert!(data.ends_with(&payload));
            let codec = header.frame.codec.known();
            Reached::at((codec.map(|codec| codec as i32), payload.is_empty()))
        }
        Err(error) => Reached::at(discriminant(&error)),
    }
}

fn annexb(data: &[u8]) -> Reached {
    let mut reached = Vec::new();
    for codec in [Codec::H264, Codec::H265, Codec::Av1] {
        let units: Vec<&[u8]> = annexb::nal_units(data).collect();
        assert!(units.iter().all(|unit| !unit.is_empty()));
        assert!(units.iter().map(|unit| unit.len()).sum::<usize>() <= data.len());

        let mut stripped = Vec::new();
        let has_filler = bounded(64 + 2 * data.len(), || {
            annexb::strip_filler_nal_units(codec, data, &mut stripped)
        });
        if has_filler {
            assert!(stripped.len() <= data.len());
            let mut again = Vec::new();
            assert!(
                !annexb::strip_filler_nal_units(codec, &stripped, &mut again),
                "filler is left"
            );
        } else {
            assert!(stripped.is_empty());
        }

        let mut prefixed = Vec::new();
        annexb::annexb_to_length_prefixed(codec, data, &mut prefixed);
        // The lengths written are the lengths read.
        let mut rest = &prefixed[..];
        let mut count = 0;
        while let Some((len, after)) = rest.split_first_chunk::<4>() {
            let len = u32::from_be_bytes(*len) as usize;
            assert!(len > 0);
            rest = after.get(len..).expect("a unit as long as it says");
            count += 1;
        }
        assert!(rest.is_empty());
        assert!(count <= units.len());

        let sets = annexb::parameter_sets(codec, data);
        if let Some(sets) = &sets {
            assert!(!sets.sps.is_empty() && !sets.pps.is_empty());
            assert_eq!(sets.vps.is_some(), codec == Codec::H265);
        }
        reached.push((has_filler, count.min(4), sets.is_some()));
    }
    // The other way round: a sample of an Apple encoder.
    let mut wire = Vec::new();
    bounded(64 + 6 * data.len(), || {
        annexb::length_prefixed_to_annexb(data, &mut wire);
    });
    assert!(wire.len() <= data.len());
    Reached::at((reached, wire.len().min(9)))
}

fn av1_obu(data: &[u8]) -> Reached {
    let mut reached = Vec::new();
    for kind in 0..16 {
        let found = bounded(0, || obu::find_obu(data, kind));
        if let Some(found) = found {
            assert!(!found.is_empty() && found.len() <= data.len());
            assert_eq!((found[0] >> 3) & 0x0F, kind);
            assert!(obu::sequence_profile(found) < 8);
            reached.push(kind);
        }
    }
    let record = obu::av1_configuration_record_of(data);
    if let Some(record) = &record {
        assert!(record.len() <= data.len() + 4);
    }
    Reached::at((reached, record.is_some()))
}

/// Access units, each behind its length in two bytes, through a software
/// decoder. The hardware decoders are drivers: a fuzzer has no business in
/// them on a machine somebody uses.
fn decode_units(codec: Codec, mut decoder: Box<dyn VideoDecoder>, data: &[u8]) -> Reached {
    let mut reached = Vec::new();
    let mut rest = data;
    let mut timestamp = 0;
    while let Some((len, after)) = rest.split_first_chunk::<2>() {
        let len = usize::from(u16::from_be_bytes(*len)).min(after.len());
        let (unit, after) = after.split_at(len);
        rest = after;
        timestamp += 1;
        let decoded = decoder.decode(&EncodedFrame {
            codec,
            keyframe: timestamp == 1,
            timestamp,
            data: unit.to_vec(),
        });
        reached.push(match decoded {
            Ok(Some(_)) => 1_u8,
            Ok(None) => 2,
            Err(_) => 3,
        });
        if timestamp == 16 {
            break;
        }
    }
    while let Ok(Some(_)) = decoder.flush() {
        reached.push(4);
    }
    Reached::at(reached)
}

fn software_config(codec: Codec) -> DecoderConfig {
    DecoderConfig {
        hardware: HardwareDecode::Disabled,
        ..DecoderConfig::new(codec)
    }
}

fn h264_decoder(data: &[u8]) -> Reached {
    use parties_encdec::backends::openh264::OpenH264Decoder;
    let decoder = OpenH264Decoder::new(&software_config(Codec::H264)).expect("a decoder");
    assert_eq!(decoder.info().backend, Backend::OpenH264);
    decode_units(Codec::H264, Box::new(decoder), data)
}

fn av1_decoder(data: &[u8]) -> Reached {
    use parties_encdec::backends::software_av1::SoftwareAv1Decoder;
    let decoder = SoftwareAv1Decoder::new(&software_config(Codec::Av1)).expect("a decoder");
    decode_units(Codec::Av1, Box::new(decoder), data)
}

/// A picture of a member or in a message, as the window prepares it.
fn drawn_picture(data: &[u8]) -> Reached {
    let kind = preview::kind_of(data);
    let size = picture::size_of(data);
    // The decoder may hold the picture and a working copy, and the preview
    // is made beside it; a file of a few bytes must not ask for more.
    let made = bounded(3 * decode_room(), || preview::make(data));
    if made.is_some() {
        assert!(kind.is_some(), "a picture of a kind that is not shown");
    }
    if let Ok((width, height)) = size {
        assert!(width > 0 && height > 0);
    }
    Reached::at((
        kind.map(|kind| format!("{kind:?}")),
        size.is_ok(),
        made.is_some(),
    ))
}

fn decode_room() -> usize {
    usize::try_from(ui_limits::MAX_PREVIEW_DECODE_BYTES).unwrap_or(usize::MAX / 4)
}

/// The files of the client itself: an entry of the keystore, a file and a
/// name of the picture cache.
fn client_files(data: &[u8]) -> Reached {
    let secret = secret_entry(data);
    if let Ok(written) = &secret {
        assert_eq!(written, data, "an entry has one form");
    }
    let sealed = seal_cached(data).expect("sealing");
    assert_eq!(open_cached(&sealed).as_deref(), Some(data));
    if let Some(content) = open_cached(data) {
        assert_eq!(seal_cached(&content).as_deref(), Some(data));
    }
    let name = core::str::from_utf8(data).ok().and_then(cache_name);
    if let Some(name) = &name {
        assert_eq!(name.as_bytes(), data, "a file of the cache has one name");
    }
    Reached::at((secret.err().map(|e| discriminant(&e)), name.is_some()))
}

/// What a second start of the client sends to the first, and the command
/// line a web page can cause through a `parties://` link. Arguments are
/// apart by zero bytes.
fn handover(data: &[u8]) -> Reached {
    let decoded = instance::decode(data);
    if let Ok(handover) = &decoded {
        assert_eq!(instance::encode(handover), data, "a handover has one form");
    }
    let Ok(input) = core::str::from_utf8(data) else {
        return Reached::at("not text");
    };
    let args: Vec<String> = input.split('\0').map(str::to_owned).collect();
    let from_a_page = args.iter().any(|arg| arg == "--open-link");
    let parsed = cli::parse(args);
    if let Ok(cli::Invocation::Run(options)) = &parsed {
        if let Some(link) = &options.link {
            assert!(links::check(link).is_ok());
        }
        if from_a_page {
            assert!(
                options.link.is_some() && options.data_dir.is_none(),
                "a link brought an option along"
            );
        }
    }
    Reached::at((
        decoded
            .map(|handover| discriminant(&handover))
            .map_err(|e| discriminant(&e)),
        parsed
            .map(|run| discriminant(&run))
            .map_err(|e| discriminant(&e)),
    ))
}

/// The name a downloaded file is offered under.
fn download_name(data: &[u8]) -> Reached {
    let Ok(input) = core::str::from_utf8(data) else {
        return Reached::at("not text");
    };
    let name = suggested_file_name(input);
    assert!(!name.is_empty());
    assert!(!name.contains(['/', '\\', ':', '<', '>', '|', '?', '*', '"', '\0']));
    assert!(!name.starts_with('.') && !name.ends_with(['.', ' ']));
    assert_eq!(suggested_file_name(&name), name, "cleaning twice");
    let stem = name.split('.').next().unwrap_or_default().trim_end();
    assert!(
        !["CON", "PRN", "AUX", "NUL", "COM1", "LPT1", "COM²", "CONIN$"]
            .iter()
            .any(|device| stem.eq_ignore_ascii_case(device)),
        "the name of a device"
    );
    Reached::at((name == input, name == "download", name.len().min(3)))
}

/// The addresses of a message a click opens.
fn message_links(data: &[u8]) -> Reached {
    let Ok(input) = core::str::from_utf8(data) else {
        return Reached::at("not text");
    };
    let found = bounded(32 * addresses::MAX_LINKS, || addresses::links(input));
    assert!(found.len() <= addresses::MAX_LINKS);
    let mut past = 0;
    for range in &found {
        assert!(range.start >= past && range.end > range.start);
        past = range.end;
        let address = &input[range.clone()];
        // What the text shows as an address is what the check before the
        // opening takes.
        assert!(is_link(address), "{address:?}");
        let scheme = address.to_ascii_lowercase();
        assert!(scheme.starts_with("http://") || scheme.starts_with("https://"));
        assert!(!address.contains(|c: char| c.is_whitespace() || c.is_control()));
    }
    Reached::at((found.len().min(4), past == input.len(), is_link(input)))
}
