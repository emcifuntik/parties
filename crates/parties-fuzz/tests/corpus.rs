//! The committed corpus: every target has one, it is small, and
//! `PARTIES_FUZZ_WRITE_CORPUS=1` writes its first inputs again (the files
//! named `seed-*`; what a run found is named `found-*` and stays).

use std::fs;
use std::path::Path;

use parties_fuzz::Target;
use parties_fuzz::runner::corpus_directory;
use parties_fuzz::targets::ALL;

/// The whole corpus may have this many bytes: it is in the repository for
/// good.
const MAX_CORPUS: u64 = 512 * 1024;

fn targets() -> impl Iterator<Item = &'static Target> {
    ALL.iter().copied().flatten()
}

#[test]
fn every_target_has_a_small_corpus() {
    #[cfg(feature = "client")]
    if std::env::var_os("PARTIES_FUZZ_WRITE_CORPUS").is_some() {
        write_seeds();
    }
    let mut whole = 0;
    for target in targets() {
        let directory = corpus_directory(target.name);
        let mut files = 0;
        for entry in fs::read_dir(&directory).expect(target.name) {
            let entry = entry.expect("an entry");
            let name = entry.file_name().into_string().expect("a plain name");
            assert!(
                name.starts_with("seed-") || name.starts_with("found-"),
                "{}: {name}",
                target.name
            );
            let len = entry.metadata().expect("its size").len();
            assert!(
                len <= target.max_len as u64,
                "{}: {name} is longer than what the target reads",
                target.name
            );
            whole += len;
            files += 1;
        }
        assert!(files > 0, "{} has no corpus", target.name);
    }
    assert!(whole <= MAX_CORPUS, "the corpus has {whole} bytes");
}

/// A directory of a target that is gone would be dead weight.
#[test]
fn every_corpus_has_a_target() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("corpus");
    for entry in fs::read_dir(root).expect("the corpus") {
        let name = entry.expect("an entry").file_name();
        let name = name.to_string_lossy();
        if name == ".gitattributes" {
            continue;
        }
        // A build without the client knows fewer targets.
        assert!(
            targets().any(|target| target.name == name) || !cfg!(feature = "client"),
            "{name} is the corpus of no target"
        );
    }
}

#[cfg(feature = "client")]
fn write_seeds() {
    for (name, inputs) in seeds::all() {
        let directory = corpus_directory(name);
        fs::create_dir_all(&directory).expect("the directory");
        for entry in fs::read_dir(&directory).expect("the directory") {
            let path = entry.expect("an entry").path();
            if path
                .file_name()
                .is_some_and(|name| name.to_string_lossy().starts_with("seed-"))
            {
                fs::remove_file(path).expect("an old seed");
            }
        }
        for (index, input) in inputs.iter().enumerate() {
            fs::write(directory.join(format!("seed-{index:02}")), input).expect("a seed");
        }
    }
}

#[cfg(feature = "client")]
#[path = "../../parties-proto/tests/common/mod.rs"]
mod common;

#[cfg(feature = "client")]
mod seeds {
    use core::mem::discriminant;
    use std::io::Cursor;

    use image::{DynamicImage, ImageFormat, Rgba, RgbaImage};
    use parties_audio::codec::{Encoder, EncoderConfig as VoiceConfig};
    use parties_encdec::backends::openh264::OpenH264Encoder;
    use parties_encdec::{
        Codec, CodecSet, EncoderConfig as VideoConfig, GpuFrame, I420Frame, VideoEncoder,
    };
    use parties_identity::{
        Host, JoinCode, JoinLink, PhraseV2, PublicKey, RotationStatement, SigningKey,
    };
    use parties_proto::bulk;
    use parties_proto::bytes::{Bytes, BytesMut};
    use parties_proto::frame::FrameCodec;
    use parties_proto::ids::TrackId;
    use parties_proto::media::{
        AudioDatagram, AudioFlags, AudioHeader, KeyframeReason, KeyframeRequest, VideoCodecId,
        VideoFlags, VideoFrameHeader, VideoLayer, VideoStreamHeader,
    };
    use parties_proto::prost::Message as _;
    use parties_proto::query::{QueryFlags, QueryInfo, QueryRequest};
    use parties_proto::v2::{self, PictureFormat, client_frame, response, server_handshake};
    use parties_proto::varint::VarInt;
    use proptest::strategy::{Strategy, ValueTree as _};
    use proptest::test_runner::{Config, RngAlgorithm, TestRng, TestRunner};

    use super::common::{fixtures, strategies};

    type Seeds = Vec<Vec<u8>>;

    pub fn all() -> Vec<(&'static str, Seeds)> {
        vec![
            ("varint", varints()),
            ("frame", frames()),
            ("client_frame", client_frames()),
            ("server_frame", server_frames()),
            ("client_handshake", client_handshakes()),
            ("server_handshake", server_handshakes()),
            ("bulk_answer", bulk_answers()),
            ("transfer_header", transfer_headers()),
            ("datagram", datagrams()),
            (
                "video_header",
                vec![video_header(true), video_header(false)],
            ),
            ("server_query", queries()),
            ("text_rules", texts()),
            ("join_link", links()),
            ("join_code", codes()),
            ("join_code_fields", code_fields()),
            ("key_texts", key_texts()),
            ("recovery_phrase", phrases()),
            ("server_statements", statements()),
            ("opus_packet", voice_packets()),
            ("voice_stream", vec![voice_stream()]),
            ("wav", vec![wav()]),
            ("picture_header", headers_of_pictures()),
            ("server_config", configurations()),
            ("metrics_request", requests()),
            ("operator_files", operator_files()),
            ("operator_values", operator_values()),
            ("chat_search", searches()),
            ("update_manifest", manifests()),
            ("update_package", packages()),
            ("chat_message", chat_messages()),
            (
                "video_stream",
                vec![[video_header(true), vec![0, 0, 0, 1, 0x65, 9, 9]].concat()],
            ),
            ("annexb", bitstreams()),
            ("av1_obu", av1_units()),
            ("h264_decoder", vec![behind_lengths(&h264_units())]),
            ("av1_decoder", vec![behind_lengths(&av1_units())]),
            ("drawn_picture", pictures()),
            ("client_files", client_files()),
            ("handover", handovers()),
            ("download_name", download_names()),
        ]
    }

    /// The same samples of a strategy every time.
    fn samples<T: core::fmt::Debug>(strategy: &impl Strategy<Value = T>, count: usize) -> Vec<T> {
        let rng = TestRng::from_seed(RngAlgorithm::ChaCha, &[7; 32]);
        let mut runner = TestRunner::new_with_rng(Config::default(), rng);
        (0..count)
            .map(|_| strategy.new_tree(&mut runner).expect("a sample").current())
            .collect()
    }

    /// The shortest sample of each kind, up to `most` bytes each.
    fn one_of_each<T, K: PartialEq>(
        samples: Vec<T>,
        kind: impl Fn(&T) -> K,
        bytes: impl Fn(&T) -> Vec<u8>,
        most: usize,
    ) -> Seeds {
        let mut kept: Vec<(K, Vec<u8>)> = Vec::new();
        for sample in &samples {
            let (kind, bytes) = (kind(sample), bytes(sample));
            if bytes.len() < 24 || bytes.len() > most {
                continue;
            }
            match kept.iter_mut().find(|(known, _)| *known == kind) {
                Some((_, shortest)) if shortest.len() <= bytes.len() => {}
                Some((_, shortest)) => *shortest = bytes,
                None => kept.push((kind, bytes)),
            }
        }
        kept.into_iter().map(|(_, bytes)| bytes).collect()
    }

    fn key(seed: u8) -> PublicKey {
        SigningKey::from_seed(&[seed; 32]).public_key()
    }

    fn varints() -> Seeds {
        [0, 63, 64, 16_383, 16_384, 1 << 29, 1 << 30, (1 << 62) - 1]
            .into_iter()
            .map(|value| {
                let mut bytes = Vec::new();
                VarInt::new(value).expect("in range").encode(&mut bytes);
                bytes
            })
            .collect()
    }

    fn frames() -> Seeds {
        let mut one = BytesMut::new();
        FrameCodec::CONTROL
            .encode_bytes(b"a short frame", &mut one)
            .expect("fits");
        let mut two = one.clone();
        FrameCodec::CONTROL
            .encode_bytes(&[0x0a; 5000], &mut two)
            .expect("fits");
        vec![one.to_vec(), two.to_vec()]
    }

    fn client_frames() -> Seeds {
        one_of_each(
            samples(&strategies::client_frame(), 2000),
            |frame| frame.body.as_ref().map(discriminant::<client_frame::Body>),
            |frame| frame.encode_to_vec(),
            1024,
        )
    }

    fn server_frames() -> Seeds {
        one_of_each(
            samples(&strategies::server_frame(), 1500),
            |frame| match &frame.kind {
                Some(v2::server_frame::Kind::Response(answer)) => {
                    (1, answer.payload.as_ref().map(discriminant), None)
                }
                Some(v2::server_frame::Kind::Event(event)) => {
                    (2, None, event.body.as_ref().map(discriminant))
                }
                None => (0, None, None),
            },
            |frame| frame.encode_to_vec(),
            2048,
        )
    }

    fn client_handshakes() -> Seeds {
        let hello = v2::Hello {
            protocol_minor: 1,
            features: vec!["captions".to_owned()],
            client_name: "Parties".to_owned(),
            client_version: "2.0.0".to_owned(),
            platform: "windows".to_owned(),
        };
        let authenticate = v2::Authenticate {
            user_key: Some(v2::IdentityKey {
                algorithm: v2::KeyAlgorithm::Ed25519.into(),
                public_key: Bytes::copy_from_slice(key(1).as_bytes()),
            }),
            signature: Bytes::from_static(&[7; 64]),
            identity_level_counter: 77,
            join_credential: Some(v2::authenticate::JoinCredential::JoinCode(
                "7KQ2M9X01T".to_owned(),
            )),
            display_name: "Ada".to_owned(),
            picture_sha512: Bytes::from_static(&[2; 64]),
            ..v2::Authenticate::default()
        };
        vec![
            v2::ClientHandshake::from(hello).encode_to_vec(),
            v2::ClientHandshake::from(authenticate).encode_to_vec(),
        ]
    }

    fn server_handshakes() -> Seeds {
        let greeting = v2::HelloAck {
            protocol_minor: 1,
            features: vec!["captions".to_owned()],
            server_identity: Bytes::copy_from_slice(key(2).as_bytes()),
            server_proof: Bytes::from_static(&[3; 64]),
            join: Some(v2::JoinRequirements {
                policy: v2::JoinPolicy::Password.into(),
                password_kdf: Some(v2::PasswordKdf {
                    algorithm: v2::KdfAlgorithm::Argon2id.into(),
                    salt: Bytes::from_static(&[4; 16]),
                    memory_kib: 65_536,
                    iterations: 3,
                    parallelism: 4,
                }),
                ..v2::JoinRequirements::default()
            }),
            server_name: "Friday Night".to_owned(),
        };
        let result = |outcome| v2::ServerHandshake {
            kind: Some(server_handshake::Kind::AuthResult(v2::AuthResult {
                outcome: Some(outcome),
            })),
        };
        vec![
            v2::ServerHandshake {
                kind: Some(server_handshake::Kind::HelloAck(greeting)),
            }
            .encode_to_vec(),
            result(v2::auth_result::Outcome::Ok(v2::AuthOk::default())).encode_to_vec(),
            result(v2::auth_result::Outcome::Refusal(v2::AuthRefusal::default())).encode_to_vec(),
            v2::ServerHandshake {
                kind: Some(server_handshake::Kind::Ready(fixtures::ready())),
            }
            .encode_to_vec(),
        ]
    }

    /// The frames of an answer as the target reads them.
    fn answer(kind: u8, frames: &[v2::Response]) -> Vec<u8> {
        let mut input = vec![kind];
        for frame in frames {
            let bytes = frame.encode_to_vec();
            input.extend_from_slice(&u16::try_from(bytes.len()).expect("short").to_be_bytes());
            input.extend_from_slice(&bytes);
        }
        input
    }

    fn bulk_answers() -> Seeds {
        let mut history = fixtures::history_page();
        history.messages.truncate(6);
        let pages = [
            (0, response::Payload::FetchHistory(history)),
            (
                3,
                response::Payload::ListMembers(v2::MemberPage {
                    members: fixtures::member_directory(6),
                    reached_end: true,
                }),
            ),
        ];
        let mut inputs: Seeds = pages
            .into_iter()
            .map(|(kind, page)| {
                answer(
                    kind,
                    &bulk::split_with(1, page, 700).expect("parts that fit"),
                )
            })
            .collect();
        // Two pictures were asked for: one of one part, one that is gone.
        let mut parts = bulk::picture_parts(0, PictureFormat::Png, &Bytes::from(vec![5; 300]));
        parts.push(bulk::missing_picture(1));
        inputs.push(answer(
            16 + 9,
            &[v2::Response {
                request_id: 1,
                status: None,
                payload: Some(response::Payload::FetchPicture(v2::PicturePage { parts })),
            }],
        ));
        // A picture of two parts.
        let long = Bytes::from(vec![6; parties_proto::limits::PICTURE_PART_LEN + 40]);
        let frames: Vec<v2::Response> = bulk::picture_parts(0, PictureFormat::Jpeg, &long)
            .into_iter()
            .map(|part| v2::Response {
                request_id: 1,
                status: None,
                payload: Some(response::Payload::FetchPicture(v2::PicturePage {
                    parts: vec![part],
                })),
            })
            .collect();
        inputs.push(answer(7, &frames));
        let still = Bytes::from(png(16, 9));
        inputs.push(answer(
            8,
            &[v2::Response {
                request_id: 1,
                status: None,
                payload: Some(response::Payload::FetchTrackPreview(
                    bulk::track_preview_page(3, 16, 9, &still),
                )),
            }],
        ));
        inputs.push(answer(
            1,
            &[bulk::failure(
                1,
                v2::Status {
                    code: v2::StatusCode::NotFound.into(),
                    ..v2::Status::default()
                },
            )],
        ));
        inputs
    }

    fn transfer_headers() -> Seeds {
        vec![
            v2::UploadHeader {
                token: Bytes::from_static(&[8; 32]),
                resume: false,
            }
            .encode_to_vec(),
            v2::BeginUpload {
                channel_id: fixtures::general_channel(),
                name: "notes.txt".to_owned(),
                size: 12_000,
                sha512: Bytes::from_static(&[9; 64]),
                ..v2::BeginUpload::default()
            }
            .encode_to_vec(),
            v2::PictureUploadHeader {
                format: PictureFormat::Png.into(),
                size: 20_000,
                ..v2::PictureUploadHeader::default()
            }
            .encode_to_vec(),
            parties_proto::transfer::preview_header(7, 9000).encode_to_vec(),
            v2::DownloadHeader {
                attachment_id: fixtures::message_id(1, 2),
                offset: 500_000,
            }
            .encode_to_vec(),
        ]
    }

    fn voice(seq: u16, payload: &[u8]) -> Vec<u8> {
        let mut bytes = Vec::new();
        AudioDatagram {
            header: AudioHeader {
                track: TrackId(3),
                seq,
                timestamp: u32::from(seq) * 960,
                flags: AudioFlags::from_bits_truncate(1),
                level: 30,
            },
            payload,
        }
        .encode(&mut bytes)
        .expect("fits");
        bytes
    }

    fn datagrams() -> Seeds {
        let mut request = Vec::new();
        KeyframeRequest {
            track: TrackId(70_000),
            reason: KeyframeReason::LOSS,
        }
        .encode(&mut request);
        vec![
            voice(65_530, &[1; 80]),
            voice(3, &[]),
            voice(4, &[2; 1000]),
            request,
            vec![0x7F, 1, 2],
        ]
    }

    fn video_header(keyframe: bool) -> Vec<u8> {
        let mut bytes = Vec::new();
        VideoStreamHeader {
            track: TrackId(if keyframe { 2 } else { 20_000 }),
            frame: VideoFrameHeader {
                frame_seq: 77,
                capture_ts_ms: 123_456,
                flags: if keyframe {
                    VideoFlags::KEYFRAME
                } else {
                    VideoFlags::EMPTY
                },
                layer: VideoLayer::BASE,
                codec: VideoCodecId::H264,
                width: 1920,
                height: 1080,
            },
        }
        .encode(&mut bytes);
        bytes
    }

    fn queries() -> Seeds {
        let info = QueryInfo {
            server_key: *key(2).as_bytes(),
            flags: QueryFlags::FULL,
            protocol_major: 2,
            protocol_minor_min: 0,
            protocol_minor_max: 1,
            users: 12,
            capacity: 100,
            name: "Friday Night \u{1f389}".to_owned(),
        };
        vec![
            QueryRequest {
                token: [1, 2, 3, 4],
            }
            .encode()
            .to_vec(),
            info.encode_reply([1, 2, 3, 4], &[7; 64]).expect("fits"),
        ]
    }

    fn text(texts: &[&str]) -> Seeds {
        texts.iter().map(|text| text.as_bytes().to_vec()).collect()
    }

    fn texts() -> Seeds {
        text(&[
            "Ada Lovelace",
            "  spaces around  ",
            "Cafe\u{301} \u{2126} \u{fb1d}",
            "notes (final).txt",
            "../..\\folder/file.txt",
            "\u{1f468}\u{200d}\u{1f469}\u{200d}\u{1f467}",
            "1\u{fe0f}\u{20e3}",
            "\u{202e}gnp.exe",
            "image/svg+xml",
            "line one\nline two",
            "\u{1112}\u{1161}\u{11ab}\u{1100}\u{1173}\u{11af}",
        ])
    }

    fn join_links() -> Vec<JoinLink> {
        let secret = || "7KQ2M-9X01T".parse::<JoinCode>().expect("a code");
        let host = |text: &str| Host::parse(text).expect("a host");
        vec![
            JoinLink::new(host("192.0.2.7"), 7800, Some(secret()), key(3)).expect("a link"),
            JoinLink::new(host("[2001:db8::7]"), 9000, None, key(4)).expect("a link"),
            JoinLink::new(host("party.example.org"), 7800, Some(secret()), key(5)).expect("a link"),
        ]
    }

    fn links() -> Seeds {
        join_links()
            .iter()
            .map(|link| link.to_uri().as_bytes().to_vec())
            .chain(text(&["party.example.org", "7kq2m 9xo1t"]))
            .collect()
    }

    fn codes() -> Seeds {
        join_links()
            .iter()
            .map(|link| link.to_code().as_bytes().to_vec())
            .chain([format!(" {}\n==", join_links()[0].to_code().as_str()).into_bytes()])
            .collect()
    }

    /// The bytes of a code less its check of three bytes.
    fn code_fields() -> Seeds {
        const ALPHABET: &[u8; 64] = parties_identity::join::code::CODE_ALPHABET;
        join_links()
            .iter()
            .map(|link| {
                let mut bytes = Vec::new();
                let (mut pending, mut bits) = (0_u32, 0);
                for character in link.to_code().bytes() {
                    let value = ALPHABET
                        .iter()
                        .position(|known| *known == character)
                        .expect("a character of a code");
                    pending = pending << 6 | u32::try_from(value).expect("six bits");
                    bits += 6;
                    if bits >= 8 {
                        bits -= 8;
                        bytes.push((pending >> bits) as u8);
                        pending &= (1 << bits) - 1;
                    }
                }
                bytes.truncate(bytes.len() - 3);
                bytes
            })
            .collect()
    }

    fn key_texts() -> Seeds {
        let mut inputs = vec![key(6).as_bytes().to_vec()];
        inputs.extend(text(&[
            &key(6).to_string(),
            &key(6).fingerprint().to_string(),
            &key(6).fingerprint().words().to_string(),
            &join_links()[0].key_hash().to_string(),
            &"0a".repeat(32),
        ]));
        let mut parameters = Vec::new();
        for number in [65_536_u32, 3, 4] {
            parameters.extend_from_slice(&number.to_be_bytes());
        }
        parameters.extend_from_slice(&[1; 16]);
        inputs.push(parameters);
        inputs
    }

    fn phrases() -> Seeds {
        [&[1_u8; 16][..], &[0; 16], &[0xFF; 32]]
            .into_iter()
            .filter_map(|entropy| PhraseV2::from_entropy(entropy).ok())
            .map(|phrase| phrase.expose().as_bytes().to_vec())
            .collect()
    }

    fn statements() -> Seeds {
        let (first, second) = (
            SigningKey::from_seed(&[1; 32]),
            SigningKey::from_seed(&[2; 32]),
        );
        let list = [
            RotationStatement::sign(&first, &second.public_key()).expect("a change of key"),
            RotationStatement::sign(&second, &key(3)).expect("a change of key"),
        ];
        vec![
            RotationStatement::list_to_bytes(&list[..1]),
            RotationStatement::list_to_bytes(&list),
        ]
    }

    /// A tone of 20 ms as a packet of the two layouts.
    fn voice_packets() -> Seeds {
        let mut packets = Seeds::new();
        for config in [VoiceConfig::VOICE, VoiceConfig::STREAM] {
            let mut encoder = Encoder::new(config).expect("an encoder");
            let len = config.channels.frame_len();
            for frame in 0..4 {
                let pcm: Vec<f32> = (0..len)
                    .map(|sample| ((frame * len + sample) as f32 * 0.05).sin() * 0.3)
                    .collect();
                let mut packet = [0; 512];
                let len = encoder.encode(&pcm, &mut packet).expect("a packet");
                if frame >= 2 {
                    packets.push(packet[..len].to_vec());
                }
            }
        }
        packets
    }

    fn voice_stream() -> Vec<u8> {
        let mut input = Vec::new();
        for seq in [0, 1, 2, 4, 3, 5, 9, 10, 6, 11, 12, 13] {
            // A header of ten bytes and a payload of 30: five times eight.
            let mut packet = voice(seq, &[seq as u8; 30]);
            packet.resize(40, 0);
            input.push(5 << 1 | 1);
            input.extend_from_slice(&packet);
            input.push(0);
        }
        input
    }

    fn wav() -> Vec<u8> {
        let samples = [0_i16, 100, -100, i16::MAX, i16::MIN];
        let mut file = b"RIFF\x2e\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0".to_vec();
        file.extend_from_slice(&48_000_u32.to_le_bytes());
        file.extend_from_slice(&96_000_u32.to_le_bytes());
        file.extend_from_slice(&[2, 0, 16, 0]);
        file.extend_from_slice(b"data\x0a\0\0\0");
        for sample in samples {
            file.extend_from_slice(&sample.to_le_bytes());
        }
        file
    }

    fn picture(width: u32, height: u32) -> DynamicImage {
        DynamicImage::ImageRgba8(RgbaImage::from_fn(width, height, |x, y| {
            let shade = u8::try_from((x * 7 + y * 13) % 256).unwrap_or(0);
            Rgba([shade, 90, 255 - shade, if x < 3 { 80 } else { 255 }])
        }))
    }

    fn encoded(picture: &DynamicImage, format: ImageFormat) -> Vec<u8> {
        let mut file = Cursor::new(Vec::new());
        let written = if format == ImageFormat::Jpeg {
            DynamicImage::ImageRgb8(picture.to_rgb8()).write_to(&mut file, format)
        } else {
            picture.write_to(&mut file, format)
        };
        written.expect("a picture");
        file.into_inner()
    }

    fn png(width: u32, height: u32) -> Vec<u8> {
        encoded(&picture(width, height), ImageFormat::Png)
    }

    fn pictures() -> Seeds {
        [
            ImageFormat::Png,
            ImageFormat::Jpeg,
            ImageFormat::Gif,
            ImageFormat::WebP,
        ]
        .into_iter()
        .map(|format| encoded(&picture(24, 16), format))
        .collect()
    }

    /// The start of two profile pictures: the checks read no further.
    fn headers_of_pictures() -> Seeds {
        let profile = picture(256, 256);
        let mut inputs: Seeds = [ImageFormat::Png, ImageFormat::Jpeg]
            .into_iter()
            .map(|format| {
                let mut file = encoded(&profile, format);
                file.truncate(700);
                file
            })
            .collect();
        inputs.push(b"RIFF\x10\0\0\0WEBPVP8L".to_vec());
        inputs
    }

    fn configurations() -> Seeds {
        text(&[
            include_str!("../../../packaging/server/server.toml"),
            "[listen]\naddresses = [\"127.0.0.1\", \"::1\"]\nport = 7800\n\
             [public]\naddress = \"party.example.org\"\nport = 7801\n\
             [storage]\ndata_dir = \"data\"\n\
             [log]\nlevel = \"info\"\nformat = \"json\"\n\
             [ceilings]\nmax_connections = 100\nmax_unauthenticated = 20\nmax_file_storage_gb = 5\n\
             [transport]\ncongestion = \"bbr\"\n\
             [backup]\ninterval_hours = 24\nkeep = 7\n\
             [metrics]\nlisten = \"127.0.0.1:9187\"\nallow_remote = false\n",
            "\0PARTIES_PORT=7900\nPARTIES_LOG_LEVEL=debug",
        ])
    }

    fn requests() -> Seeds {
        text(&[
            "GET /metrics HTTP/1.1\r\nHost: localhost\r\n\r\n",
            "GET /health?x=1 HTTP/1.0\r\n\r\n",
            "POST / HTTP/1.1\r\n\r\n",
        ])
    }

    fn operator_files() -> Seeds {
        text(&[
            &format!(
                "# servers\nparty.example.org:7800 {}\n[2001:db8::1]:9000 {}\n",
                key(1),
                key(2)
            ),
            &format!(
                "address = 127.0.0.1:7800\nserver_key = {}\ntoken = {}\n",
                key(1),
                "ab".repeat(32)
            ),
        ])
    }

    fn searches() -> Seeds {
        text(&[
            "message another",
            "say \"hi\" OR NOT c*",
            "text:a NEAR(b c)",
            "a.a.a.a",
            "Zażółć gęślą",
        ])
    }

    fn manifests() -> Seeds {
        let package = |platform: &str| {
            format!(
                "package {platform} 48211968 {} Parties-2.0.1-{platform}-setup.exe\n",
                "ab".repeat(32)
            )
        };
        text(&[
            &format!(
                "channel stable\nversion 2.0.1\nrollout 25\n{}",
                package("windows-x86_64")
            ),
            &format!(
                "channel beta\nversion 2.1.0-beta.2\nrollout 100\n{}{}",
                package("windows-aarch64"),
                package("windows-x86_64")
            ),
            &format!("PARTIES-UPDATE 1\n{}\nchannel stable\n", "0".repeat(128)),
        ])
    }

    fn packages() -> Seeds {
        let version = parties_update::Version::new(2, 0, 1);
        let pack = |files: &[(&str, &[u8])]| {
            parties_update::bundle::pack(&version, "windows-x86_64", files).expect("a package")
        };
        vec![
            pack(&[("LICENSE.txt", b"MIT")]),
            pack(&[("parties.exe", &[9; 5000]), ("empty", b""), ("a", b"abc")]),
        ]
    }

    fn operator_values() -> Seeds {
        text(&[
            "1h30m",
            "7d",
            "2026-12-22T10:30:00Z",
            "2024-02-29",
            "max_upload_size=50",
            "max_upload_size=none",
            "party.example.org:7800",
            "[::1]:7800",
            "ViewChannel,Connect",
            "none",
            "@everyone",
            "#ff8800",
            "user:5",
            "member_kicked",
        ])
    }

    fn chat_messages() -> Seeds {
        one_of_each(
            fixtures::messages(),
            |message| {
                (
                    message.attachments.len(),
                    message.reactions.len().min(1),
                    message.system.is_some(),
                    message.reply_to.is_some(),
                    message.mentions.is_some(),
                )
            },
            |message| message.encode_to_vec(),
            1024,
        )
    }

    fn i420(index: usize) -> I420Frame {
        let (width, height) = (64, 48);
        let y: Vec<u8> = (0..width * height)
            .map(|at| (16 + (at % width + at / width + 5 * index) % 200) as u8)
            .collect();
        let chroma = vec![(110 + index) as u8; width * height / 4];
        I420Frame::from_planes(64, 48, &y, width, &chroma, &chroma, width / 2).expect("a frame")
    }

    fn h264_units() -> Seeds {
        let mut encoder = OpenH264Encoder::new(&VideoConfig {
            preferred_codec: Codec::H264,
            allowed_codecs: CodecSet::ALL,
            bitrate: 200_000,
            ..VideoConfig::new(64, 48)
        })
        .expect("an encoder");
        (0..4)
            .filter_map(|index| {
                encoder
                    .encode(
                        &GpuFrame::from_i420(i420(index), index as i64 * 33_333),
                        index == 0,
                    )
                    .expect("an encoded frame")
            })
            .map(|frame| frame.data)
            .collect()
    }

    /// The H.264 stream, one with filler and an H.265 skeleton.
    fn bitstreams() -> Seeds {
        let stream = h264_units().concat();
        let with_filler = [
            &stream[..],
            &[0, 0, 0, 1, 0x0C, 0xFF, 0xFF, 0x80],
            &stream[..],
        ]
        .concat();
        let h265 = [
            &[0, 0, 0, 1, 0x40, 1, 2, 3][..],
            &[0, 0, 0, 1, 0x42, 1, 4, 5],
            &[0, 0, 0, 1, 0x44, 1, 6],
            &[0, 0, 1, 0x4C, 1, 0xFF, 0x80],
            &[0, 0, 1, 0x26, 1, 9, 9, 9],
        ]
        .concat();
        let sample = [&[0, 0, 0, 3][..], &[0x65, 1, 2], &[0, 0, 0, 1], &[0x41]].concat();
        vec![stream, with_filler, h265, sample]
    }

    fn av1_units() -> Seeds {
        use rav1e::prelude::{Config, Context, EncoderConfig, EncoderStatus};
        let mut config = EncoderConfig::with_speed_preset(10);
        config.width = 64;
        config.height = 48;
        config.low_latency = true;
        config.quantizer = 120;
        let mut context: Context<u8> = Config::new()
            .with_encoder_config(config)
            .with_threads(1)
            .new_context()
            .expect("an encoder");
        for index in 0..3 {
            let source = i420(index);
            let mut frame = context.new_frame();
            for (plane, (data, stride)) in
                frame
                    .planes
                    .iter_mut()
                    .zip([(source.y(), 64), (source.u(), 32), (source.v(), 32)])
            {
                plane.copy_from_raw_u8(data, stride, 1);
            }
            context.send_frame(frame).expect("a frame");
        }
        context.flush();
        let mut units = Seeds::new();
        loop {
            match context.receive_packet() {
                Ok(packet) => units.push(packet.data),
                Err(EncoderStatus::Encoded) => {}
                Err(EncoderStatus::LimitReached) => return units,
                Err(error) => panic!("{error}"),
            }
        }
    }

    fn behind_lengths(units: &[Vec<u8>]) -> Vec<u8> {
        let mut input = Vec::new();
        for unit in units {
            input.extend_from_slice(&u16::try_from(unit.len()).expect("short").to_be_bytes());
            input.extend_from_slice(unit);
        }
        input
    }

    fn client_files() -> Seeds {
        let seed = [1; 32];
        let key_only = [&[1, 0][..], &seed].concat();
        let phrase = PhraseV2::from_entropy(&[1; 16]).expect("a phrase");
        let with_phrase = [
            &[1, 2][..],
            phrase.signing_key().to_seed().as_slice(),
            phrase.entropy(),
        ]
        .concat();
        let mut inputs = vec![
            key_only,
            with_phrase,
            parties_core::fuzzing::seal_cached(b"a picture").expect("sealed"),
        ];
        inputs.extend(text(&[&"5e".repeat(16), &"5e".repeat(32)]));
        inputs
    }

    fn handovers() -> Seeds {
        let link = join_links()[0].to_uri();
        text(&[
            "PARTIES-HANDOVER 1\nactivate\n",
            &format!("PARTIES-HANDOVER 1\nlink {}\n", link.as_str()),
            &format!("--open-link\0{}", link.as_str()),
            "--data-dir\0data\0--keystore\0file",
            "--position\0-1200,40\0--no-activate",
        ])
    }

    fn download_names() -> Seeds {
        text(&[
            "notes.txt",
            "..\\..\\Startup\\x.exe",
            "NUL.txt",
            "photo\u{202e}gpj.exe",
            " .hidden. ",
            "a.txt:stream",
        ])
    }
}
