//! What a server reads besides the wire, and what `partiesctl` reads:
//! pictures, the configuration, requests for the metrics, the files of
//! known servers and of the local token, times. What the client and its
//! installer read of a release, and the words of a search.

use core::mem::discriminant;
use std::path::PathBuf;
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use parties_proto::limits::PICTURE_SIDE_PIXELS;
use parties_proto::v2::PictureFormat;
use parties_proto::{picture, preview, text as rules};
use parties_release::made_for;
use parties_server::fuzzing::Searched;
use parties_server::net::files::{SNIFF_LEN, check_picture, sniff_media_type};
use parties_serverd::{config, http};
use parties_update::bundle::Bundle;
use parties_update::features::{self, MAX_FEATURES};
use parties_update::made_for::{mark, read_mark};
use parties_update::manifest::{MAX_MANIFEST_LEN, MAX_PACKAGES, SIGNING_CONTEXT};
use parties_update::{FeatureName, MadeFor, Manifest, ReleaseKey, names};
use partiesctl::{identity, known, local, settings, text, values};

use crate::alloc::bounded;
use crate::{Reached, Shape, Target};

/// The harnesses of this module.
pub const TARGETS: &[Target] = &[
    Target {
        name: "picture_header",
        run: picture_header,
        shape: Shape::Bytes,
        max_len: 4096,
        inputs: 80_000,
        words: &[
            b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR",
            b"\0\0\x01\0",
            b"\xff\xd8\xff",
            b"\xff\xc0",
            b"\xff\xff",
            b"\xff\xd9",
        ],
    },
    Target {
        name: "server_config",
        run: server_config,
        shape: Shape::Text,
        max_len: 8192,
        inputs: 4_000,
        words: &[
            b"[listen]\n",
            b"[public]\n",
            b"[ceilings]\n",
            b"[transport]\n",
            b"[storage]\n",
            b"[log]\n",
            b"[owner]\n",
            b"[metrics]\n",
            b"[backup]\n",
            b"\0PARTIES_PORT=",
            b"port = ",
            b"address = ",
            b"[[",
            b"\"\"\"",
            b"18446744073709551616",
        ],
    },
    Target {
        name: "metrics_request",
        run: metrics_request,
        shape: Shape::Bytes,
        max_len: 2100,
        inputs: 100_000,
        words: &[b"GET ", b"/metrics", b"/health", b" HTTP/1.1\r\n", b"?"],
    },
    Target {
        name: "operator_files",
        run: operator_files,
        shape: Shape::Text,
        max_len: 5000,
        inputs: 20_000,
        words: &[b"address = ", b"server_key = ", b"token = ", b"#", b"\n"],
    },
    Target {
        name: "operator_values",
        run: operator_values,
        shape: Shape::Text,
        max_len: 128,
        inputs: 60_000,
        words: &[
            b"2026-12-22T10:30:00Z",
            b"1w2d",
            b"99999999999999999999",
            b"none",
            b"@everyone",
            b"max_",
            b"=",
        ],
    },
    Target {
        name: "chat_search",
        run: chat_search,
        shape: Shape::Text,
        max_len: 1100,
        inputs: 2_000,
        words: &[
            b"\"",
            b"*",
            b" OR ",
            b" NEAR(",
            b"text:",
            b"^",
            b"a.a.a.a.a.a.a.a",
            b"a a a a a a a a ",
        ],
    },
    Target {
        name: "update_manifest",
        run: update_manifest,
        shape: Shape::Text,
        max_len: 2048,
        inputs: 200,
        words: &[
            b"channel stable\n",
            b"channel beta\n",
            b"channel video\n",
            b"signed 2026-12-22T19:30:05Z\n",
            b"version 2.0.1\n",
            b"data 1\n",
            b"rollout 100\n",
            b"package windows-x86_64 1 ",
            b"-beta.1",
            b"+",
            b"536870913",
        ],
    },
    Target {
        name: "update_features",
        run: update_features,
        shape: Shape::Text,
        max_len: 4096,
        inputs: 20_000,
        words: &[
            b"PARTIES-FEATURES 1\n",
            b"feature video ",
            b"2.1.0-video.3 ",
            b"2026-12-22T19:30:05Z ",
            b"macos-arm64,windows-x86_64\n",
            b"stable",
            b"-",
        ],
    },
    Target {
        name: "update_package",
        run: update_package,
        shape: Shape::Bytes,
        max_len: 4096,
        inputs: 40_000,
        words: &[
            b"PARTIES-PACKAGE 1\n",
            b"version 2.0.1\n",
            b"platform p\n",
            b"channel video\n",
            b"file 0 0 ",
            b"\n\n",
            b"18446744073709551615",
            b"1073741824",
            b"PARTIES-MADE-FOR ",
            b"org.parties.client.image.video\0",
            b"\xfa\xde\x0c\xc0",
            b"\xfa\xde\x0c\x02",
            b"\0\0\0\x18",
        ],
    },
];

/// How long a search in the few messages of [`chat_search`] may take, in a
/// debug build on a busy machine.
const SEARCH_TIME: Duration = Duration::from_secs(2);

/// The words of a search, as the server takes them from a member.
fn chat_search(data: &[u8]) -> Reached {
    const LIMIT: usize = 50;
    thread_local! {
        static SEARCHED: Searched = {
            let same = "a ".repeat(1000);
            let plain = (0..300).map(|number| format!("message {number}: a word, and \"another\""));
            let messages: Vec<String> = plain.chain((0..20).map(|_| same.clone())).collect();
            Searched::new(messages.iter().map(String::as_str)).expect("a database")
        };
    }
    let Ok(input) = core::str::from_utf8(data) else {
        return Reached::at("not text");
    };
    let Ok(words) = rules::search_query(input) else {
        return Reached::at("refused");
    };
    SEARCHED.with(|searched| {
        let mut left = 3;
        loop {
            let started = Instant::now();
            // Every text a member can send is a search, never an error.
            let found = searched.search(&words, LIMIT).expect("a search");
            assert!(found.is_none_or(|found| found <= LIMIT));
            // Something else on the machine may have taken the time once.
            if started.elapsed() <= SEARCH_TIME {
                return Reached::at((
                    found.map(|found| found.min(3)),
                    words.split_whitespace().count().min(8),
                ));
            }
            left -= 1;
            assert!(left > 0, "a search took {:?}", started.elapsed());
        }
    })
}

/// A manifest as it arrives, and the same bytes as a text that the release
/// key signed.
fn update_manifest(data: &[u8]) -> Reached {
    use ed25519_dalek::{Signer as _, SigningKey};
    static SECRET: LazyLock<SigningKey> = LazyLock::new(|| SigningKey::from_bytes(&[7; 32]));
    static KEY: LazyLock<ReleaseKey> = LazyLock::new(|| {
        ReleaseKey::parse(&hex(SECRET.verifying_key().as_bytes())).expect("a release key")
    });
    // Nobody signed it, whatever it says.
    let arrived = bounded(data.len() * 2 + 1024, || Manifest::open(data, &KEY));
    let arrived = arrived.expect_err("a manifest without a signature");

    let signature = SECRET.sign(&[SIGNING_CONTEXT, data].concat()).to_bytes();
    let mut file = format!("PARTIES-UPDATE 1\n{}\n", hex(&signature)).into_bytes();
    file.extend_from_slice(data);
    match bounded(data.len() * 8 + 1024, || Manifest::open(&file, &KEY)) {
        Ok(manifest) => {
            assert_eq!(manifest.body().as_bytes(), data, "one way to write it");
            assert!(file.len() as u64 <= MAX_MANIFEST_LEN);
            assert!((1..=MAX_PACKAGES).contains(&manifest.packages.len()));
            assert!(manifest.rollout <= 100);
            for package in &manifest.packages {
                plain_file_name(&package.name);
            }
            Reached::at(("manifest", manifest.packages.len()))
        }
        Err(error) => Reached::at((discriminant(&arrived), error.to_string())),
    }
}

/// The list of features as it arrives: nobody signs it.
fn update_features(data: &[u8]) -> Reached {
    match bounded(data.len() * 8 + 1024, || features::read(data)) {
        Ok(listed) => {
            assert!(listed.len() <= MAX_FEATURES);
            for feature in &listed {
                let name = feature.name.as_str();
                assert_eq!(FeatureName::parse(name).as_ref(), Some(&feature.name));
                assert!((1..=MAX_PACKAGES).contains(&feature.platforms.len()));
            }
            let written = features::write(&listed).expect("what was read");
            assert_eq!(written.as_bytes(), data, "one way to write it");
            Reached::at(("features", listed.len().min(8)))
        }
        Err(error) => Reached::at(error.to_string()),
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// A name that joined to a directory is a file right in it.
fn plain_file_name(name: &str) {
    assert!(names::is_file_name(name));
    let mut parts = std::path::Path::new(name).components();
    assert!(
        matches!(parts.next(), Some(std::path::Component::Normal(part)) if part == name)
            && parts.next().is_none(),
        "{name:?}"
    );
    assert!(!name.contains(['/', '\\', ':', '\0']), "{name:?}");
}

/// The package an installer carries, and what the release command reads of a
/// client, an installer and a disk image: which channel they were made for.
fn update_package(data: &[u8]) -> Reached {
    Reached::at((carried_package(data).0, made_for_channel(data)))
}

/// The kind of channel in the bytes of a client and of a package.
fn made_for_channel(data: &[u8]) -> [u8; 2] {
    let said = [
        bounded(1024, || read_mark(data)),
        bounded(data.len() * 8 + 1024, || made_for::said_by(data)),
    ];
    for made_for in said.iter().flatten() {
        let text = made_for.to_string();
        assert_eq!(MadeFor::parse(&text).as_ref(), Some(made_for));
        assert_eq!(read_mark(&mark(&text)).as_ref(), Some(made_for));
    }
    said.map(|made_for| match made_for {
        None => 0,
        Some(MadeFor::NoUpdates) => 1,
        Some(MadeFor::Channel(channel)) if channel.is_feature() => 2,
        Some(MadeFor::Channel(_)) => 3,
    })
}

fn carried_package(data: &[u8]) -> Reached {
    /// The largest file unpacked here: a list may honestly say 1 GiB.
    const UNPACKED: u64 = 1024 * 1024;
    let bundle = match bounded(data.len() * 8 + 1024, || Bundle::read(data)) {
        Ok(bundle) => bundle,
        Err(error) => return Reached::at(error.to_string()),
    };
    // An installer has it between other bytes.
    let installer = [b"MZ", data, b"PARTIES-PACKAGE 1\n"].concat();
    assert_eq!(Bundle::inside(&installer).as_ref(), Some(&bundle));
    let names: Vec<String> = bundle.names().map(str::to_owned).collect();
    assert!((1..=parties_update::bundle::MAX_FILES).contains(&names.len()));
    let size = bundle.unpacked_len();
    let mut whole = 0;
    let mut unpacked = 0;
    for name in &names {
        plain_file_name(name);
        if size > UNPACKED {
            continue;
        }
        // Compressed data that says more than its list is cut short.
        let limit = usize::try_from(size).unwrap_or(0) * 3 + 256 * 1024;
        if let Ok(file) = bounded(limit, || bundle.file(name)) {
            whole += file.len() as u64;
            unpacked += 1;
        }
    }
    assert!(whole <= size);
    Reached::at((names.len().min(4), unpacked))
}

fn picture_header(data: &[u8]) -> Reached {
    let kind = sniff_media_type(&data[..data.len().min(SNIFF_LEN)]);
    let mut reached = vec![kind.len()];
    for format in [
        PictureFormat::Png,
        PictureFormat::Jpeg,
        PictureFormat::Unspecified,
    ] {
        let checked = bounded(0, || check_picture(format, data));
        reached.push(match checked {
            Ok(_) => 1,
            Err(error) => 2 + error as usize,
        });
        // What the server hands out must be what the client keeps, or the
        // members see no picture and fetch it again and again.
        #[cfg(feature = "client")]
        if checked.is_ok() {
            assert_eq!(
                parties_core::fuzzing::kept_picture(data),
                Some((format, PICTURE_SIDE_PIXELS, PICTURE_SIDE_PIXELS)),
                "the server takes a picture that the client refuses"
            );
        }
    }
    if let Some((width, height)) = picture::png_size(data) {
        assert_eq!(
            check_picture(PictureFormat::Png, data).is_ok(),
            (width, height) == (PICTURE_SIDE_PIXELS, PICTURE_SIDE_PIXELS)
        );
    }
    if let Ok((width, height)) = preview::check(data) {
        assert!(preview::dimensions_allowed(width, height));
        reached.push(10);
    }
    Reached::at(reached)
}

/// The text of `server.toml`, and behind a zero byte the environment, a
/// variable in each line.
fn server_config(data: &[u8]) -> Reached {
    let Ok(input) = core::str::from_utf8(data) else {
        return Reached::at("not text");
    };
    let (file, environment) = input.split_once('\0').unwrap_or((input, ""));
    let variable = |name: &str| {
        environment
            .lines()
            .filter_map(|line| line.split_once('='))
            .find(|(key, _)| *key == name)
            .map(|(_, value)| value.to_owned())
    };
    let parsed = config::parse(
        file,
        None,
        variable,
        None,
        Some(PathBuf::from("the-default")),
    );
    match parsed {
        Ok(config) => {
            // What an operator reads about it can always be written.
            let _ = format!("{config:?}");
            Reached::at("configuration")
        }
        Err(error) => {
            assert!(!error.to_string().is_empty());
            Reached::at(error.to_string().split('`').next().map(str::len))
        }
    }
}

fn metrics_request(data: &[u8]) -> Reached {
    Reached::at(discriminant(&bounded(0, || http::route(data))))
}

fn operator_files(data: &[u8]) -> Reached {
    let key = identity::parse_key(data);
    let Ok(input) = core::str::from_utf8(data) else {
        return Reached::at(("not text", key.is_ok()));
    };
    let (servers, bad) = known::parse(input);
    assert!(servers.len() <= known::MAX_KNOWN_SERVERS);
    let written: String = servers.iter().map(known::line).collect();
    assert_eq!(known::parse(&written), (servers.clone(), Vec::new()));
    let token = local::parse(input);
    if let Ok(server) = &token {
        assert!(server.address.ip().is_loopback());
    }
    Reached::at((
        servers.len().min(3),
        bad.len().min(3),
        token.err(),
        key.is_ok(),
    ))
}

fn operator_values(data: &[u8]) -> Reached {
    let Ok(input) = core::str::from_utf8(data) else {
        return Reached::at("not text");
    };
    let mut reached = Vec::new();
    if let Ok(duration) = text::parse_duration(input) {
        assert_eq!(
            text::parse_duration(&text::duration(duration.as_secs())),
            Ok(duration),
            "a duration as it is printed"
        );
        assert_eq!(
            text::parse_seconds(input).map(u64::from),
            Ok(duration.as_secs())
        );
        reached.push(1);
    }
    if let Ok(text::Moment::At(at)) = text::parse_moment(input)
        && at != 0
    {
        assert_eq!(
            text::parse_moment(&text::time(at)),
            Ok(text::Moment::At(at)),
            "a time as it is printed"
        );
        reached.push(2);
    }
    let shown = text::visible(input);
    assert!(!shown.chars().any(text::is_hidden));
    if settings::parse_limit(input).is_ok() {
        assert!(settings::parse_cap(input).is_ok());
        reached.push(3);
    }
    if let Ok((host, port)) = values::authority_of(input) {
        assert_eq!(
            values::authority_of(&format!("{host}:{port}")),
            Ok((host, port))
        );
        reached.push(4);
    }
    if let Ok(set) = values::permissions(input) {
        let names = values::permission_names(set).join(",");
        if !names.is_empty() {
            assert_eq!(values::permissions(&names), Ok(set));
        }
        reached.push(5);
    }
    for (place, ok) in [
        values::server(input).is_ok(),
        values::join_code(input).is_ok(),
        values::role(input).is_ok(),
        values::color(input).is_ok(),
        values::timeout(input).is_ok(),
        values::audit_target(input).is_ok(),
        values::audit_action(input).is_ok(),
        values::parent(input).is_ok(),
    ]
    .into_iter()
    .enumerate()
    {
        if ok {
            reached.push(10 + place);
        }
    }
    Reached::at(reached)
}
