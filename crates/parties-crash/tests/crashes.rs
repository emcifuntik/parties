//! Programs that really crash, and what arrives at a receiver on the
//! loopback interface. Nothing here reaches any other network.
//!
//! Every program is this one, started again with a scenario (`child`).

mod broken;
mod linked;
mod support;

use std::path::PathBuf;
use std::time::{Duration, Instant};

use linked::{contents, link, somebody_elses};
use parties_crash::{Part, Program, Setup, StartError};
use parties_crash::{caught, given_up, is_available, set_enabled, set_gpu, start};
use support::{ADDRESS, Answer, Arrived, FOLDER, Installation, Receiver, SCENARIO, SECRET, files};
use support::{nobody, wait_until};

/// What a start may take at most, whatever the receiver does: far less than
/// the time a delivery is given.
const AT_ONCE: Duration = Duration::from_secs(5);

// --- The programs ---

fn begin(enabled: bool) -> PathBuf {
    let folder = PathBuf::from(std::env::var_os(FOLDER).expect("a folder"));
    let address = std::env::var(ADDRESS).expect("an address");
    let begun = Instant::now();
    let runs = start(&Setup {
        program: Program::Client,
        version: "2.0.1",
        channel: "beta",
        dsn: Some(&address),
        folder: folder.clone(),
        enabled,
    });
    assert!(runs.expect("started"), "SCENARIO FAILED");
    let took = begun.elapsed();
    assert!(took < AT_ONCE, "SCENARIO FAILED: the start took {took:?}");
    folder
}

/// A start on a folder that is a link: there are no reports in this run, and
/// whatever goes wrong in it leaves nothing.
fn begin_on_a_link(address: Option<&str>, enabled: bool) {
    let started = start(&Setup {
        program: Program::Client,
        version: "2.0.1",
        channel: "beta",
        dsn: address,
        folder: PathBuf::from(std::env::var_os(FOLDER).expect("a folder")),
        enabled,
    });
    let error = started.expect_err("SCENARIO FAILED");
    assert!(matches!(error, StartError::Folder(_)), "SCENARIO FAILED");
    assert!(!error.to_string().contains("crash-reports"), "a path");
    assert!(!is_available(), "SCENARIO FAILED");
    set_enabled(enabled);
    let _ = std::thread::spawn(|| panic!("a panic")).join();
    given_up(Part::VideoDecoder, ["nvdec", "H.265"]);
    access_violation();
}

/// Tells Windows not to open a window about the crash.
fn crash_quietly() {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Diagnostics::Debug::{
            SEM_FAILCRITICALERRORS, SEM_NOGPFAULTERRORBOX, SetErrorMode,
        };
        #[allow(unsafe_code)]
        // SAFETY: a setting of this process.
        unsafe {
            SetErrorMode(SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX);
        }
    }
}

fn access_violation() {
    #[allow(unsafe_code)]
    // SAFETY: none, on purpose: nothing is at this address, and the system
    // ends the program.
    unsafe {
        std::ptr::without_provenance_mut::<u32>(16).write_volatile(1);
    }
}

#[inline(never)]
fn endless(depth: u64) -> u64 {
    let room = std::hint::black_box([depth; 64]);
    if room[0] == u64::MAX {
        return 0;
    }
    endless(depth + 1) + room[0]
}

/// Not a test: the program the tests start. Without a scenario it does
/// nothing.
#[test]
fn child() {
    let Ok(scenario) = std::env::var(SCENARIO) else {
        return;
    };
    let secret = std::env::var(SECRET).expect("a secret");
    crash_quietly();
    match &*scenario {
        "panic" => {
            begin(true);
            set_gpu("NVIDIA GeForce RTX 4070", "32.0.15.7688");
            let thread = std::thread::Builder::new().name(secret.clone());
            let panicked = thread
                .spawn(move || panic!("no user {secret}"))
                .expect("a thread");
            panicked.join().expect_err("a panic");
        }
        "access violation" => {
            begin(true);
            set_gpu(&secret, &secret);
            access_violation();
        }
        "stack overflow" => {
            begin(true);
            endless(0);
        }
        #[cfg(target_arch = "x86_64")]
        "broken jump" => {
            begin(true);
            broken::jump_above(secret.as_bytes());
        }
        #[cfg(target_arch = "x86_64")]
        "broken call" => {
            begin(true);
            broken::call(broken::address_of(&secret));
        }
        #[cfg(target_os = "linux")]
        "a held loader" => {
            begin(true);
            broken::hold_the_loader();
            access_violation();
        }
        "send" => {
            let folder = begin(true);
            wait_until(|| files(&folder, "report") == 0 && files(&folder, "run") == 1);
        }
        "nothing" => {
            begin(true);
        }
        "panic while off" => {
            begin(false);
            let _ = std::thread::spawn(|| panic!("a panic")).join();
            given_up(Part::VideoDecoder, ["nvdec", "H.265"]);
            access_violation();
        }
        "switched off after a panic" => {
            let folder = begin(true);
            let _ = std::thread::spawn(|| panic!("a panic")).join();
            assert_eq!(files(&folder, "report"), 1, "SCENARIO FAILED");
            set_enabled(false);
            assert_eq!(files(&folder, "report"), 0, "SCENARIO FAILED");
            access_violation();
        }
        "switched on later" => {
            let folder = begin(false);
            assert!(!folder.exists(), "SCENARIO FAILED");
            set_enabled(true);
            let _ = std::thread::spawn(|| panic!("a panic")).join();
            wait_until(|| files(&folder, "report") == 0);
        }
        "on a link" | "off on a link" => {
            let address = std::env::var(ADDRESS).expect("an address");
            begin_on_a_link(Some(&address), scenario == "on a link");
        }
        "without an address on a link" => begin_on_a_link(None, true),
        "survived" => {
            let folder = begin(true);
            for _ in 0..10 {
                caught(Part::Renderer, || panic!("a frame")).expect_err("a panic");
                given_up(Part::VideoDecoder, ["nvdec", "H.265"]);
            }
            wait_until(|| files(&folder, "report") == 0);
        }
        other => panic!("SCENARIO FAILED: {other}"),
    }
}

// --- What arrives ---

/// Nothing of the user and of the machine is in a delivery.
fn assert_nothing_private(arrived: &Arrived) {
    let home = std::env::home_dir().expect("a home folder");
    let home = home.to_str().expect("text").to_owned();
    let mut secrets = vec![
        "Oksana".to_owned(),
        "Kitchen".to_owned(),
        home.replace('\\', "/"),
        home.replace('\\', "\\\\"),
        home,
    ];
    let names = ["COMPUTERNAME", "HOSTNAME", "USERNAME", "USER"];
    // A name of four letters may be part of anything.
    secrets.extend(
        names
            .iter()
            .filter_map(|name| std::env::var(name).ok())
            .filter(|name| name.len() > 4),
    );
    for secret in secrets {
        for text in [&arrived.head, &arrived.body] {
            assert!(!text.contains(&secret), "{secret:?} in {text}");
        }
    }
}

#[test]
fn a_panic_arrives_with_its_place_and_without_its_words() {
    let receiver = Receiver::new(Answer::Status(200));
    let installation = Installation::new();
    installation.run("panic", &nobody());
    assert_eq!(installation.waiting(), 1, "nobody took it");
    installation.run("send", &receiver.address());

    let arrived = receiver.wait_for(1).remove(0);
    assert_nothing_private(&arrived);
    let head = arrived.head.to_ascii_lowercase();
    assert!(
        head.starts_with("post /api/42/envelope/ http/1.1"),
        "{head}"
    );
    assert!(head.contains("sentry_key=0a1b2c3d"), "{head}");
    let (kind, text) = arrived.heading();
    assert_eq!(kind, "panic");
    let (words, place) = text.split_once(" at ").expect("words and a place");
    assert_eq!(words, "a text that was put together (left out)");
    assert!(
        place.starts_with("crates/parties-crash/tests/crashes.rs:"),
        "{place}"
    );
    let event = arrived.event();
    assert_eq!(event["release"], "parties-client@2.0.1");
    assert_eq!(event["environment"], "beta");
    assert_eq!(event["contexts"]["gpu"]["name"], "NVIDIA GeForce RTX 4070");
    assert_the_program_is_on_the_stack(&arrived);
}

#[test]
fn a_crash_outside_rust_is_sent_with_the_next_start() {
    let receiver = Receiver::new(Answer::Status(200));
    let installation = Installation::new();
    let ended = installation.run("access violation", &receiver.address());
    assert!(!ended.success());
    assert!(
        receiver.arrived().is_empty(),
        "a dying program sends nothing"
    );
    installation.run("send", &receiver.address());

    let arrived = receiver.wait_for(1).remove(0);
    assert_nothing_private(&arrived);
    let (kind, _) = arrived.heading();
    let expected = if cfg!(windows) {
        "EXCEPTION_ACCESS_VIOLATION"
    } else if cfg!(target_os = "macos") {
        "EXC_BAD_ACCESS"
    } else {
        "SIGSEGV"
    };
    assert_eq!(kind, expected);
    let event = arrived.event();
    assert_eq!(event["level"], "fatal");
    // The secret was the name of the card.
    assert_eq!(event["contexts"]["gpu"]["name"], "another graphics card");
    assert_the_program_is_on_the_stack(&arrived);

    // One crash is one report.
    installation.run("send", &receiver.address());
    assert_eq!(receiver.arrived().len(), 1);
}

/// The innermost call of a crash and several more lie in this program, whose
/// debug information has an identity.
fn assert_the_program_is_on_the_stack(arrived: &Arrived) {
    let event = arrived.event();
    let number = |value: &serde_json::Value| {
        let text = value.as_str().expect("a text");
        u64::from_str_radix(text.trim_start_matches("0x"), 16).expect("a number")
    };
    let images = event["debug_meta"]["images"].as_array().expect("modules");
    let own = images
        .iter()
        .find(|image| image["code_file"] == "parties-client")
        .expect("the program itself");
    assert!(own["debug_id"].as_str().expect("an identity").len() >= 36);
    assert!(
        !own["debug_id"]
            .as_str()
            .expect("an identity")
            .starts_with("00000000-0000")
    );
    let base = number(&own["image_addr"]);
    let end = base + own["image_size"].as_u64().expect("a size");
    let frames = &event["exception"]["values"][0]["stacktrace"]["frames"];
    let calls: Vec<bool> = frames
        .as_array()
        .expect("calls")
        .iter()
        .map(|frame| (base..end).contains(&number(&frame["instruction_addr"])))
        .collect();
    assert!(calls.iter().filter(|own| **own).count() > 5, "{event}");
    assert_eq!(calls.last(), Some(&true), "the innermost call: {event}");
}

/// What lay on the stack or in a pointer when they were broken is no call:
/// neither the bytes that are sent nor the file of the crash have it.
#[cfg(target_arch = "x86_64")]
#[test]
fn a_broken_stack_and_a_broken_pointer_are_not_told() {
    let forbidden = support::TOLD_TO_CHILDREN.as_bytes();
    for scenario in ["broken jump", "broken call"] {
        let receiver = Receiver::new(Answer::Status(200));
        let installation = Installation::new();
        assert!(!installation.run(scenario, &nobody()).success());
        let on_disk = installation.record();
        assert!(on_disk.contains("\ncrash "), "{scenario}: {on_disk}");
        broken::assert_holds_no_word_of(&on_disk, forbidden);
        installation.run("send", &receiver.address());
        let arrived = receiver.wait_for(1).remove(0);
        assert_nothing_private(&arrived);
        broken::assert_holds_no_word_of(&arrived.body, forbidden);
        let event = arrived.event();
        let frames = &event["exception"]["values"][0]["stacktrace"]["frames"];
        let innermost = frames.as_array().and_then(|frames| frames.last());
        let nowhere = serde_json::json!({ "function": "outside every module" });
        assert_eq!(innermost, Some(&nowhere), "{scenario}: {event}");
        if scenario == "broken call" {
            // Who called: on Linux that one alone, on Windows all of them.
            let least = if cfg!(windows) { 6 } else { 2 };
            assert!(frames.as_array().expect("calls").len() >= least, "{event}");
        }
    }
}

/// The loader of the system has locks of its own, and a thread that holds one
/// may never go on. On Windows the lock a program can take from outside does
/// not stop the look at a crash (tried with `LdrEnumerateLoadedModules`), so
/// there only the test of the watchdog itself says that a hanging one ends.
#[cfg(target_os = "linux")]
#[test]
fn a_crash_ends_even_if_the_loader_answers_nobody() {
    let receiver = Receiver::new(Answer::Status(200));
    let installation = Installation::new();
    let begun = Instant::now();
    installation.run("a held loader", &nobody());
    let took = begun.elapsed();
    assert!(took < Duration::from_secs(30), "{took:?}");
    installation.run("send", &receiver.address());
    let (_, numbers) = receiver.wait_for(1).remove(0).heading();
    assert!(numbers.starts_with("code "), "{numbers}");
}

#[test]
fn a_stack_that_overflowed_is_reported() {
    let receiver = Receiver::new(Answer::Status(200));
    let installation = Installation::new();
    installation.run("stack overflow", &receiver.address());
    installation.run("send", &receiver.address());
    let arrived = receiver.wait_for(1).remove(0);
    let (kind, _) = arrived.heading();
    assert!(!kind.is_empty());
    if cfg!(windows) {
        assert_eq!(kind, "EXCEPTION_STACK_OVERFLOW");
    }
}

#[test]
fn what_is_survived_is_told_once() {
    let receiver = Receiver::new(Answer::Status(200));
    Installation::new().run("survived", &receiver.address());
    let arrived = receiver.wait_for(2);
    let mut headings: Vec<_> = arrived.iter().map(Arrived::heading).collect();
    headings.sort();
    assert!(
        headings[0].1.starts_with("a frame at crates/"),
        "{headings:?}"
    );
    assert_eq!(headings[1].0, "video decoder given up");
    assert_eq!(headings[1].1, "nvdec H.265");
    for arrived in arrived {
        let event = arrived.event();
        assert_eq!(event["level"], "error");
        let mechanism = &event["exception"]["values"][0]["mechanism"];
        assert_eq!(mechanism["handled"], true);
    }
}

// --- The switch ---

#[test]
fn switched_off_nothing_is_collected_or_sent() {
    let receiver = Receiver::new(Answer::Status(200));
    let installation = Installation::new();
    // A report waits, from a start with the switch on.
    installation.run("panic", &nobody());
    assert_eq!(installation.waiting(), 1);
    // The next start has it off: the report goes, and nothing takes its place.
    installation.run("panic while off", &receiver.address());
    assert!(!installation.folder.exists());
    installation.run("send", &receiver.address());
    assert!(receiver.arrived().is_empty());
}

/// One thing in the folder that cannot be deleted keeps nothing else, and
/// the next start tries again.
#[test]
fn switched_off_every_start_deletes_what_it_can() {
    let installation = Installation::new();
    installation.run("panic", &nobody());
    // With a name of ours: any other would be left alone.
    let stays = installation.folder.join(format!("{:032x}.part", 0));
    std::fs::create_dir(&stays).expect("made");
    installation.run("panic while off", &nobody());
    assert_eq!(files(&installation.folder, "report"), 0);
    assert!(stays.exists());
    std::fs::remove_dir(&stays).expect("deleted");
    std::fs::write(installation.folder.join("counts"), b"x").expect("written");
    installation.run("panic while off", &nobody());
    assert!(!installation.folder.exists());
}

/// The folder leads to files of somebody else: whatever the switch says and
/// whether the build has an address, not one of them is touched.
#[test]
fn a_folder_that_is_a_link_is_left_alone() {
    let receiver = Receiver::new(Answer::Status(200));
    for scenario in ["off on a link", "without an address on a link", "on a link"] {
        let installation = Installation::new();
        let target = installation.folder.with_file_name("letters");
        somebody_elses(&target);
        let before = contents(&target);
        link(&installation.folder, &target);
        assert!(!installation.run(scenario, &receiver.address()).success());
        assert_eq!(contents(&target), before, "{scenario}");
    }
    assert!(receiver.arrived().is_empty());
}

/// A profile that was moved, with a link in its old place.
#[test]
fn a_link_further_up_changes_nothing() {
    let mut installation = Installation::new();
    let profile = installation.folder.with_file_name("profile");
    let moved = installation.folder.with_file_name("moved");
    std::fs::create_dir(&moved).expect("made");
    link(&profile, &moved);
    installation.folder = profile.join("crash-reports");
    installation.run("panic", &nobody());
    assert_eq!(files(&moved.join("crash-reports"), "report"), 1);
    installation.run("panic while off", &nobody());
    assert!(contents(&moved).is_empty());
}

#[test]
fn switching_off_deletes_what_waits_at_once() {
    let receiver = Receiver::new(Answer::Status(200));
    let installation = Installation::new();
    installation.run("switched off after a panic", &nobody());
    assert_eq!(installation.waiting(), 0);
    installation.run("send", &receiver.address());
    assert!(
        receiver.arrived().is_empty(),
        "neither the panic nor the crash"
    );
}

#[test]
fn switching_on_works_without_a_restart() {
    let receiver = Receiver::new(Answer::Status(200));
    Installation::new().run("switched on later", &receiver.address());
    receiver.wait_for(1);
}

// --- Receivers that are not there ---

#[test]
fn without_a_network_reports_wait_and_are_bounded() {
    let receiver = Receiver::new(Answer::Status(200));
    let installation = Installation::new();
    for _ in 0..5 {
        installation.run("access violation", &nobody());
    }
    // The last crash becomes a report with the start after it.
    installation.run("nothing", &nobody());
    installation.run("send", &receiver.address());
    // Five times the same crash: three reports a day.
    receiver.wait_for(3);
}

#[test]
fn a_receiver_that_never_answers_keeps_nobody_waiting() {
    let receiver = Receiver::new(Answer::Silence);
    let installation = Installation::new();
    let begun = Instant::now();
    installation.run("panic", &receiver.address());
    installation.run("panic", &receiver.address());
    // Two starts and two ends, each less than the time of one delivery.
    let took = begun.elapsed();
    assert!(took < 2 * AT_ONCE, "{took:?}");
    assert_eq!(installation.waiting(), 2);
}

#[test]
fn a_report_the_receiver_refuses_is_not_sent_again() {
    let installation = Installation::new();
    let busy = Receiver::new(Answer::Status(503));
    installation.run("panic", &busy.address());
    installation.run("nothing", &nobody());
    assert_eq!(installation.waiting(), 1, "busy is no refusal");
    let refusing = Receiver::new(Answer::Status(400));
    installation.run("send", &refusing.address());
    refusing.wait_for(1);
    assert_eq!(installation.waiting(), 0);
}
