use super::*;
use crate::facts::{Gpu, Program};
use crate::trace::Short;

const STAMP: Stamp = Stamp {
    id: [0xab; 16],
    seconds: 1_798_000_000,
};

fn facts() -> Facts {
    Facts {
        program: Program::Client,
        version: "2.0.1".to_owned(),
        channel: "beta".to_owned(),
        system: "10.0.26100".to_owned(),
        gpu: Some(Gpu {
            name: "NVIDIA GeForce RTX 4070".to_owned(),
            driver: "32.0.15.7688".to_owned(),
        }),
    }
}

fn trace() -> Trace {
    let mut trace = Trace::default();
    for frame in [0x1010, 0x2020, 0x3030] {
        trace.push_frame(frame);
    }
    for (base, owner) in [
        (0x1000, Owner::Own),
        (0x2000, Owner::System),
        (0x3000, Owner::Other),
    ] {
        trace.push_image(Image {
            base,
            size: 0x1000,
            owner,
            id: Short::of(1..=20),
            age: 1,
            stamp: 0x1234_abcd,
            name: Short::of(*b"system.dll"),
        });
    }
    trace
}

fn panic(text: &str, file: &str) -> Evidence {
    Evidence::Panic {
        text: PanicText::PutTogether(text.to_owned()),
        place: Some(Place {
            file: file.to_owned(),
            line: 7,
        }),
        caught_by: None,
    }
}

/// The event out of the envelope, whose other lines are checked.
fn event(report: &[u8]) -> Value {
    let text = std::str::from_utf8(report).expect("text");
    let lines: Vec<&str> = text.split('\n').collect();
    assert_eq!(lines.len(), 4, "{text}");
    let item: Value = serde_json::from_str(lines[1]).expect("the head of the item");
    assert_eq!(item["length"], lines[2].len());
    serde_json::from_str(lines[2]).expect("the event")
}

/// Every field there is. One more in `build` has to be added here, and to
/// the list in docs/architecture/11-quality-and-release.md section 8.
#[test]
fn a_report_has_these_fields_and_no_others() {
    fn paths(value: &Value, at: &str, found: &mut Vec<String>) {
        match value {
            Value::Object(fields) => {
                for (name, field) in fields {
                    paths(field, &format!("{at}.{name}"), found);
                }
            }
            Value::Array(entries) => {
                for entry in entries {
                    paths(entry, &format!("{at}[]"), found);
                }
            }
            _ => found.push(at.to_owned()),
        }
    }
    let evidence = Evidence::Panic {
        text: PanicText::Literal("a frame".into()),
        place: None,
        caught_by: Some(Part::Renderer),
    };
    let mut found = Vec::new();
    let report = build(&evidence, &trace(), &facts(), STAMP);
    paths(&event(&report), "", &mut found);
    found.retain(|path| cfg!(windows) || path != ".debug_meta.images[].debug_file");
    found.sort();
    found.dedup();
    let mut expected = vec![
        ".contexts.device.arch",
        ".contexts.gpu.driver_version",
        ".contexts.gpu.name",
        ".contexts.os.name",
        ".contexts.os.version",
        ".debug_meta.images[].code_file",
        ".debug_meta.images[].code_id",
        ".debug_meta.images[].debug_id",
        ".debug_meta.images[].image_addr",
        ".debug_meta.images[].image_size",
        ".debug_meta.images[].type",
        ".environment",
        ".event_id",
        ".exception.values[].mechanism.handled",
        ".exception.values[].mechanism.type",
        ".exception.values[].stacktrace.frames[].function",
        ".exception.values[].stacktrace.frames[].instruction_addr",
        ".exception.values[].type",
        ".exception.values[].value",
        ".fingerprint[]",
        ".level",
        ".platform",
        ".release",
        ".sdk.name",
        ".sdk.settings.infer_ip",
        ".tags.caught_by",
        ".timestamp",
    ];
    if cfg!(windows) {
        expected.push(".debug_meta.images[].debug_file");
        expected.sort_unstable();
    }
    assert_eq!(found, expected);
}

#[test]
fn a_report_says_what_happened_and_where() {
    let evidence = panic("index out of bounds: the len is 3", "crates/a/src/b.rs");
    let report = event(&build(&evidence, &trace(), &facts(), STAMP));
    let exception = &report["exception"]["values"][0];
    assert_eq!(
        exception["value"],
        "index out of bounds at crates/a/src/b.rs:7"
    );
    assert_eq!(exception["mechanism"]["handled"], false);
    assert_eq!(report["release"], "parties-client@2.0.1");
    assert_eq!(report["environment"], "beta");
    assert_eq!(report["contexts"]["os"]["version"], "10.0.26100");
    assert_eq!(report["contexts"]["gpu"]["driver_version"], "32.0.15.7688");
    // The outermost call first, as Sentry has it.
    let frames = &exception["stacktrace"]["frames"];
    assert_eq!(frames[1]["instruction_addr"], "0x2020");
    assert_eq!(frames[2]["instruction_addr"], "0x1010");
    // Of a module of somebody else no more than that it is one.
    assert_eq!(frames[0], json!({ "function": "other" }));
    let images = report["debug_meta"]["images"].as_array().expect("modules");
    let names: Vec<_> = images.iter().map(|image| &image["code_file"]).collect();
    assert_eq!(names, ["parties-client", "system.dll"]);

    let cause = Cause {
        code: 0xC0FF_EE00,
        detail: 1,
    };
    let report = event(&build(&Evidence::Crash(cause), &trace(), &facts(), STAMP));
    assert_eq!(report["level"], "fatal");
    assert_eq!(
        report["exception"]["values"][0]["type"],
        "another exception"
    );

    let given_up = Evidence::GivenUp {
        part: Part::VideoDecoder,
        names: ["nvdec".into(), "H.265".into()],
    };
    let report = event(&build(&given_up, &trace(), &facts(), STAMP));
    let exception = &report["exception"]["values"][0];
    assert_eq!(exception["type"], "video decoder given up");
    assert_eq!(exception["value"], "nvdec H.265");
    assert_eq!(exception["mechanism"]["handled"], true);
}

/// Texts and a key where the numbers of a crash are: on a stack that was
/// written over, in a register, in the exception.
#[test]
fn no_memory_is_in_the_numbers_of_a_report() {
    let texts: [&[u8; 32]; 2] = [
        b"see you at eight, Kitchen club!!",
        &std::array::from_fn(|index| (index as u8 + 1).wrapping_mul(0x2f)),
    ];
    for text in texts {
        let mut words = text.chunks_exact(8).map(|word| word.try_into().expect("8"));
        let words: [u64; 4] =
            std::array::from_fn(|_| u64::from_ne_bytes(words.next().expect("four words")));
        // Between calls that are some, as a stack has them.
        let mut found = trace();
        for word in words {
            found.push_frame(word);
            found.push_frame(0x1020);
        }
        let mut first = Trace::default();
        first.push_frame(words[0]);
        for trace in [found, first] {
            for word in words {
                let cause = Cause {
                    code: word as u32,
                    detail: (word >> 32) as u32,
                };
                let report = build(&Evidence::Crash(cause), &trace, &facts(), STAMP);
                assert_holds_no_word(&report, text);
                let frames = &event(&report)["exception"]["values"][0]["stacktrace"]["frames"];
                let frames = frames.as_array().expect("calls").iter();
                let outside =
                    frames.filter(|frame| **frame == json!({ "function": "outside every module" }));
                assert!(outside.count() > 0);
            }
        }
    }
}

/// No four bytes of `text` in a row are in the report, neither as they are
/// nor as a number, in either order and to either base.
fn assert_holds_no_word(report: &[u8], text: &[u8]) {
    let report = String::from_utf8_lossy(report).to_lowercase();
    for piece in text.windows(4) {
        let piece: [u8; 4] = piece.try_into().expect("four");
        let (little, big) = (u32::from_le_bytes(piece), u32::from_be_bytes(piece));
        for told in [
            format!("{little:x}"),
            format!("{big:x}"),
            little.to_string(),
            big.to_string(),
            String::from_utf8_lossy(&piece).to_lowercase(),
        ] {
            assert!(!report.contains(&told), "{told} in {report}");
        }
    }
}

/// Everything a report must never hold, put into every field that comes
/// from a running program.
#[test]
fn nothing_of_the_user_is_in_the_bytes() {
    let secrets = [
        "Oksana",
        "Kitchen party",
        "see you at eight",
        "203.0.113.7",
        "party.example.org",
        "PRTY-7K4M-Q2XD",
        "ed25519:3b6a27bcceb6a42d",
        "holiday.png",
        "Bank statement - Browser",
        "4815162342",
    ];
    for secret in secrets {
        let mut found = trace();
        for owner in [Owner::Own, Owner::Other] {
            found.push_image(Image {
                owner,
                name: Short::of(secret.bytes()),
                ..Image::default()
            });
        }
        let of_people = Facts {
            system: format!("6.1.0-{secret}"),
            gpu: Some(Gpu {
                name: secret.to_owned(),
                driver: format!("of {secret}"),
            }),
            ..facts()
        };
        for text in [
            secret.to_owned(),
            format!("called `Result::unwrap()` on an `Err` value: {secret}"),
            format!("wgpu error: Validation Error\n\nCaused by: {secret}"),
        ] {
            for file in [
                format!("C:\\Users\\{secret}\\work\\main.rs"),
                format!("/home/{secret}/.cargo/registry/src/x/lurq/src/lib.rs"),
            ] {
                let evidence = panic(&text, &file);
                let mut of_people = of_people.clone();
                // Four numbers with dots may be the version of a driver:
                // no driver has an address for one, so it is fed to all
                // but this field.
                if secret.starts_with("203") {
                    of_people.gpu = None;
                }
                let report = build(&evidence, &found, &of_people, STAMP);
                let report = String::from_utf8(report).expect("text");
                assert!(!report.contains(secret), "{secret} in {report}");
            }
        }
    }
}

#[test]
fn a_report_is_bounded() {
    let mut trace = Trace::default();
    while trace.push_frame(u64::MAX) {}
    while trace.push_image(Image {
        base: u64::MAX,
        size: u64::MAX,
        owner: Owner::System,
        id: Short::of([0xff; 20]),
        name: Short::of([b'x'; 200]),
        ..Image::default()
    }) {}
    let long = "x".repeat(100_000);
    let facts = Facts {
        version: long.clone(),
        channel: long.clone(),
        system: "1".repeat(100_000),
        gpu: Some(Gpu {
            name: format!("AMD {long}"),
            driver: "1.".repeat(100_000),
        }),
        ..facts()
    };
    let report = build(&panic(&long, &long), &trace, &facts, STAMP);
    assert!(report.len() < 32 * 1024, "{}", report.len());
}

#[test]
fn the_same_problem_is_known_again() {
    let at = |file: &str| problem_of(&panic("a text", file), &trace());
    assert_eq!(at("crates/a.rs"), at("crates/a.rs"));
    assert_ne!(at("crates/a.rs"), at("crates/b.rs"));
    let crash =
        |code: u32, trace: &Trace| problem_of(&Evidence::Crash(Cause { code, detail: 0 }), trace);
    assert_eq!(crash(1, &trace()), crash(1, &trace()));
    assert_ne!(crash(1, &trace()), crash(2, &trace()));
    assert_ne!(crash(1, &trace()), crash(1, &Trace::default()));
}
