use super::*;
use crate::allowed::PanicText;
use crate::facts::Program;
use crate::report::{Part, Place};
use crate::trace::{MAX_FRAMES, MAX_IMAGES};

const CAUSE: Cause = Cause {
    code: 0xC000_0005,
    detail: 1,
};
const STAMP: Stamp = Stamp {
    id: [0x0b; 16],
    seconds: 1_798_000_000,
};

fn image() -> Image {
    Image {
        base: 0x7ff6_0000_0000,
        size: 0x4000,
        owner: Owner::System,
        id: Short::of(1..=20),
        age: 2,
        stamp: 0x1234_5678,
        name: Short::of(*b"ntdll.dll"),
    }
}

fn facts() -> Facts {
    Facts::of_this_machine(Program::Client, "2.0.1", "beta")
}

fn trace(images: usize) -> Trace {
    let mut trace = Trace::default();
    while trace.push_frame(0x7ff6_0000_1234) {}
    for _ in 0..images {
        trace.push_image(image());
    }
    trace.push_image(Image::of_others(0x1000, 0x10));
    trace
}

fn crash(images: usize) -> Vec<u8> {
    let mut bytes = Vec::new();
    write_facts(&mut bytes, &facts()).expect("written");
    dying::write_cause(&mut bytes, CAUSE);
    dying::write_images(&mut bytes, &trace(images));
    dying::write_frames(&mut bytes, &trace(images));
    bytes
}

fn panic() -> Evidence {
    Evidence::Panic {
        text: PanicText::Literal("a frame\u{20ac} `x`: \"y\"".into()),
        place: Some(Place {
            file: r"C:\work\crates\a.rs".to_owned(),
            line: 7,
        }),
        caught_by: Some(Part::Renderer),
    }
}

fn kinds() -> [Evidence; 3] {
    let given_up = Evidence::GivenUp {
        part: Part::VideoDecoder,
        names: ["NVDEC".into(), "H.265".into()],
    };
    [Evidence::Crash(CAUSE), panic(), given_up]
}

#[test]
fn the_next_start_reads_what_the_crash_wrote() {
    let problem = read_crash(&crash(1)).expect("a crash");
    assert_eq!(problem.facts.version, "2.0.1");
    assert_eq!(problem.evidence, Evidence::Crash(CAUSE));
    assert_eq!(problem.trace.frames(), [0x7ff6_0000_1234; MAX_FRAMES]);
    let others = Image::of_others(0x1000, 0x10);
    assert_eq!(problem.trace.images(), [image(), others]);
    let longest = crash(MAX_IMAGES).len() as u64;
    assert!(longest * 4 <= MAX_LEN, "{longest}");
}

#[test]
fn a_program_that_ended_well_left_no_crash() {
    let mut bytes = Vec::new();
    write_facts(&mut bytes, &facts()).expect("written");
    assert!(read_crash(&bytes).is_none());
    assert!(read_crash(b"").is_none());
    // And a crash without the facts is no report.
    let mut bytes = Vec::new();
    dying::write_cause(&mut bytes, CAUSE);
    assert!(read_crash(&bytes).is_none());
}

#[test]
fn a_report_is_read_as_it_was_written() {
    for evidence in kinds() {
        let bytes = report(STAMP, &facts(), &evidence, &trace(1));
        let (stamp, problem) = read_report(&bytes).expect("a report");
        assert_eq!(stamp, STAMP);
        assert_eq!(problem.facts, facts());
        assert_eq!(problem.evidence, evidence);
        assert_eq!(problem.trace.frames(), trace(1).frames());
        assert_eq!(problem.trace.images(), trace(1).images());
    }
}

/// What a panic said beyond its known beginning does not even get onto the
/// disk.
#[test]
fn a_report_that_waits_has_no_text_that_was_put_together() {
    let evidence = Evidence::Panic {
        text: PanicText::PutTogether("no user Oksana".to_owned()),
        place: None,
        caught_by: None,
    };
    let bytes = report(STAMP, &facts(), &evidence, &Trace::default());
    let text = String::from_utf8(bytes.clone()).expect("text");
    assert!(!text.contains("Oksana"), "{text}");
    assert!(read_report(&bytes).is_some());
}

/// A program may die at any moment, so the record of a crash may end
/// anywhere. A report was written whole or it is none.
#[test]
fn a_file_that_ends_early() {
    let whole = crash(2);
    let images = whole.windows(5).position(|word| word == b"image");
    for length in images.expect("the modules")..whole.len() {
        let problem = read_crash(&whole[..length]).expect("a crash");
        assert_eq!(problem.evidence, Evidence::Crash(CAUSE));
    }
    for evidence in kinds() {
        let whole = report(STAMP, &facts(), &evidence, &trace(2));
        for length in 0..whole.len() {
            assert!(read_report(&whole[..length]).is_none(), "{length}");
        }
    }
}

/// A file that nobody here wrote, or that something wrote over.
#[test]
fn what_is_not_of_this_form_is_none_of_ours() {
    let whole = report(STAMP, &facts(), &panic(), &trace(1));
    let whole = String::from_utf8(whole).expect("text");
    let foreign = "Bank statement of Oksana";
    let with = |line: &str| whole.replacen("image ", &format!("{line}\nimage "), 1);
    assert!(read_report(whole.as_bytes()).is_some());
    for text in [
        foreign.to_owned(),
        format!("{foreign}\n{whole}"),
        format!("{whole}{foreign}\n"),
        with(foreign),
        with(""),
        with("panic {\"text\":\"a second\"}"),
        with("crash 1 1"),
        with("frame 12 Oksana"),
        with("frame Oksana"),
        with("image 1 2 own - 0 0"),
        with("image 1 2 mine - 0 0 -"),
        with("image 1 2 system 0g 0 0 -"),
        with("image 1 2 system - 0 0 Oksana's.dll"),
        whole.replace("\"renderer\"", "\"Oksana\""),
        whole.replace("\"line\":7", "\"line\":\"Oksana\""),
        whole.replace("report 0b", "report x"),
    ] {
        assert!(read_report(text.as_bytes()).is_none(), "{text}");
    }
    // More of anything than is ever written.
    let mut endless = crash(1);
    for _ in 0..1000 {
        endless.extend(b"frame 1\n");
    }
    assert!(read_crash(&endless).is_none());
}

#[test]
fn whatever_is_in_the_file_is_read_without_harm() {
    let mut files = vec![crash(2)];
    files.extend(kinds().map(|evidence| report(STAMP, &facts(), &evidence, &trace(2))));
    for whole in files {
        for at in 0..whole.len() {
            for flip in [0x01, 0x55, 0x80, 0xff] {
                let mut broken = whole.clone();
                broken[at] ^= flip;
                for problem in [
                    read_crash(&broken),
                    read_report(&broken).map(|(_, problem)| problem),
                ] {
                    let Some(problem) = problem else { continue };
                    let _ = crate::report::build(
                        &problem.evidence,
                        &problem.trace,
                        &problem.facts,
                        STAMP,
                    );
                }
            }
        }
    }
}
