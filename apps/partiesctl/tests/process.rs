//! The executable itself, run as a child process against the real server:
//! arguments as the operating system passes them, a secret on a real
//! standard input, the exit codes a script sees, and a reader that closes
//! the pipe.
//!
//! The server runs in this process, on the loopback interface. The child
//! gets a configuration directory of its own, so it never reads or writes
//! the files of the user who runs the tests.

mod support;

use core::time::Duration;
use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::mpsc;
use std::time::Instant;

use serde_json::{Value, json};
use support::{Actor, TempDir, TestServer, text};

/// The longest a child may take. Far above what loopback needs, and far
/// below forever.
const STEP: Duration = Duration::from_secs(30);

/// The executable, with an environment that points nowhere near the
/// user's files.
fn partiesctl(dir: &TempDir) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_partiesctl"));
    let home = dir.path().join("home");
    for name in [
        "PARTIESCTL_SERVER",
        "PARTIESCTL_IDENTITY",
        "PARTIESCTL_KNOWN_SERVERS",
        "PARTIESCTL_JOIN_CODE",
        "PARTIESCTL_JOIN_PASSWORD",
        "PARTIESCTL_CLAIM_TOKEN",
    ] {
        command.env_remove(name);
    }
    command
        .env("APPDATA", &home)
        .env("HOME", &home)
        .env("XDG_CONFIG_HOME", &home)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    command
}

/// Waits for a child to end, and ends it when it does not.
fn wait(child: &mut Child) -> ExitStatus {
    let started = Instant::now();
    loop {
        if let Some(status) = child.try_wait().expect("the child can be waited for") {
            return status;
        }
        if started.elapsed() > STEP {
            let _ = child.kill();
            let _ = child.wait();
            panic!("the child did not end in time");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

struct Finished {
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

/// Runs a child to its end with `stdin` on its standard input.
fn finish(mut command: Command, stdin: Option<&str>) -> Finished {
    if stdin.is_some() {
        command.stdin(Stdio::piped());
    }
    let mut child = command.spawn().expect("the executable starts");
    if let Some(text) = stdin {
        let mut pipe = child.stdin.take().expect("a pipe");
        pipe.write_all(text.as_bytes()).expect("written");
        // Dropping the pipe ends the input.
    }
    let mut stdout = child.stdout.take().expect("a pipe");
    let mut stderr = child.stderr.take().expect("a pipe");
    let out = std::thread::spawn(move || {
        let mut text = String::new();
        let _ = stdout.read_to_string(&mut text);
        text
    });
    let err = std::thread::spawn(move || {
        let mut text = String::new();
        let _ = stderr.read_to_string(&mut text);
        text
    });
    let status = wait(&mut child);
    Finished {
        code: status.code(),
        stdout: out.join().expect("read"),
        stderr: err.join().expect("read"),
    }
}

fn as_actor(command: &mut Command, server: &str, actor: &Actor) {
    command
        .args(["--server", server])
        .args(["--identity", &actor.key_file])
        .args(["--known-servers", &actor.known])
        .args(["--timeout", "20s"]);
}

#[test]
fn help_and_mistakes_have_their_exit_codes_and_streams() {
    let dir = TempDir::new("process-help");
    let mut help = partiesctl(&dir);
    help.arg("--help");
    let help = finish(help, None);
    assert_eq!(help.code, Some(0));
    assert!(help.stdout.contains("Usage: partiesctl"));
    assert!(help.stdout.contains("Exit codes:"));
    assert_eq!(help.stderr, "");

    let mut nested = partiesctl(&dir);
    nested.args(["channel", "overwrite", "set", "--help"]);
    let nested = finish(nested, None);
    assert_eq!(nested.code, Some(0));
    assert!(nested.stdout.contains("--allow <PERMISSIONS>"));

    let nothing = finish(partiesctl(&dir), None);
    assert_eq!(nothing.code, Some(2));
    assert_eq!(nothing.stdout, "");
    assert!(nothing.stderr.contains("Usage:"));

    let mut unknown = partiesctl(&dir);
    unknown.arg("frobnicate");
    let unknown = finish(unknown, None);
    assert_eq!(unknown.code, Some(2));
    assert!(unknown.stderr.contains("unrecognized subcommand"));

    let mut bad = partiesctl(&dir);
    bad.args(["--server", "h", "--identity", "k", "role", "create", "x"])
        .args(["--permissions", "Fly"]);
    let bad = finish(bad, None);
    assert_eq!(bad.code, Some(2));
    assert!(bad.stderr.contains("`Fly` is not a permission"));

    let mut local = partiesctl(&dir);
    local.args(["permissions", "--json"]);
    let local = finish(local, None);
    assert_eq!(local.code, Some(0));
    let listed: Value = serde_json::from_str(&local.stdout).expect("JSON");
    assert_eq!(listed["permissions"][0]["name"], "ViewChannel");
}

#[test]
fn a_script_takes_the_server_joins_and_reads_the_exit_codes() {
    let server = TestServer::start();
    let dir = TempDir::new("process-script");
    let link = server.link();

    // The first join code: on a real standard input, and nowhere in the
    // arguments.
    let owner = Actor::new(&dir, "owner");
    let mut first = partiesctl(&dir);
    as_actor(&mut first, &link, &owner);
    first.args(["--join-code-stdin", "status", "--json"]);
    first.args(["--display-name", "Mila"]);
    let joined = finish(first, Some(&format!("{}\n", server.first_code)));
    assert_eq!(joined.code, Some(0), "{}", joined.stderr);
    assert_eq!(joined.stderr, "");
    let joined: Value = serde_json::from_str(&joined.stdout).expect("JSON");
    assert_eq!(joined["session"]["is_owner"], true);
    let owner_id = text(&joined["session"]["user_id"]);

    // A name with spaces and an argument that begins like an option
    // arrive as they were typed.
    let mut create = partiesctl(&dir);
    as_actor(&mut create, &link, &owner);
    create.args(["channel", "create", "night shift", "--json"]);
    create.args(["--topic=--not an option", "--reason", "set up"]);
    let created = finish(create, None);
    assert_eq!(created.code, Some(0), "{}", created.stderr);
    let created: Value = serde_json::from_str(&created.stdout).expect("JSON");
    assert_eq!(created["channel"]["name"], "night shift");
    assert_eq!(created["channel"]["topic"], "--not an option");

    // A join code out of one run into the environment of the next.
    let mut code = partiesctl(&dir);
    as_actor(&mut code, &link, &owner);
    code.args(["joincode", "create", "--json"]);
    let code = finish(code, None);
    assert_eq!(code.code, Some(0), "{}", code.stderr);
    let code: Value = serde_json::from_str(&code.stdout).expect("JSON");
    let guest = Actor::new(&dir, "guest");
    let mut join = partiesctl(&dir);
    join.env("PARTIESCTL_SERVER", &link)
        .env("PARTIESCTL_IDENTITY", &guest.key_file)
        .env("PARTIESCTL_KNOWN_SERVERS", &guest.known)
        .env("PARTIESCTL_JOIN_CODE", text(&code["code"]))
        .args(["status", "--json", "--display-name", "Guest"]);
    let joined = finish(join, None);
    assert_eq!(joined.code, Some(0), "{}", joined.stderr);
    let joined: Value = serde_json::from_str(&joined.stdout).expect("JSON");
    assert_eq!(joined["session"]["is_owner"], false);

    // Refused by the server: 5, with the status and the permission, as
    // text and as JSON, and nothing on standard output.
    let mut kick = partiesctl(&dir);
    as_actor(&mut kick, &link, &guest);
    kick.args(["member", "kick", &owner_id]);
    let kick = finish(kick, None);
    assert_eq!(kick.code, Some(5));
    assert_eq!(kick.stdout, "");
    assert!(kick.stderr.contains("PERMISSION_DENIED"));
    assert!(kick.stderr.contains("missing permissions: KickMembers"));
    let mut ban = partiesctl(&dir);
    as_actor(&mut ban, &link, &guest);
    ban.args(["member", "ban", &owner_id, "--json"]);
    let ban = finish(ban, None);
    assert_eq!(ban.code, Some(5));
    let error: Value = serde_json::from_str(ban.stderr.trim()).expect("JSON");
    assert_eq!(error["error"]["status"], "PERMISSION_DENIED");
    assert_eq!(error["error"]["missing_permissions"], json!(["BanMembers"]));
    assert_eq!(error["error"]["exit_code"], 5);

    // Trust refused: 4. A link with another key.
    let other = parties_identity::SigningKey::generate().public_key();
    let mut wrong = partiesctl(&dir);
    as_actor(
        &mut wrong,
        &format!(
            "parties://{}#h={}",
            server.address,
            parties_identity::KeyHash::of(&other)
        ),
        &guest,
    );
    wrong.arg("status");
    let wrong = finish(wrong, None);
    assert_eq!(wrong.code, Some(4));
    assert_eq!(wrong.stdout, "");
    assert!(wrong.stderr.contains("nothing was sent"));
    // And no key at all: the words, and 4.
    let mut bare = partiesctl(&dir);
    as_actor(&mut bare, &server.bare(), &guest);
    bare.arg("status");
    let bare = finish(bare, None);
    assert_eq!(bare.code, Some(4));
    assert!(
        bare.stderr
            .contains(&server.key.fingerprint().words().to_string())
    );
    // Nothing went to the configuration directory of the child.
    assert!(!dir.path().join("home").exists());

    // Could not connect: 3.
    let socket = std::net::UdpSocket::bind("127.0.0.1:0").expect("a socket");
    let nowhere = socket.local_addr().expect("an address").to_string();
    drop(socket);
    let mut lost = partiesctl(&dir);
    lost.args(["--server", &nowhere, "--identity", &guest.key_file])
        .args(["--known-servers", &guest.known, "--timeout", "1s", "status"]);
    let lost = finish(lost, None);
    assert_eq!(lost.code, Some(3));
    assert!(lost.stderr.contains("could not connect"));

    // A key file that is not there: 1.
    let mut missing = partiesctl(&dir);
    missing.args(["--server", &link, "--identity"]);
    missing.arg(dir.path().join("missing.key"));
    missing.arg("status");
    let missing = finish(missing, None);
    assert_eq!(missing.code, Some(1));
    assert!(missing.stderr.contains("missing.key"));
}

#[test]
fn a_followed_audit_log_prints_new_entries_and_ends_quietly_when_its_reader_leaves() {
    let server = TestServer::start();
    let dir = TempDir::new("process-follow");
    let link = server.link();
    let owner = Actor::new(&dir, "owner");
    owner
        .run_stdin(
            &link,
            &["--join-code-stdin", "status"],
            &format!("{}\n", server.first_code),
        )
        .ok();

    let mut follow = partiesctl(&dir);
    as_actor(&mut follow, &link, &owner);
    follow.args(["audit", "tail", "--follow"]);
    let mut child = follow.spawn().expect("the executable starts");
    let stdout = child.stdout.take().expect("a pipe");
    let mut stderr = child.stderr.take().expect("a pipe");

    // The lines of the child, as they come. The thread ends when the
    // receiver is dropped, and with it the read end of the pipe closes.
    let (lines, received) = mpsc::channel::<String>();
    let reader = std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines() {
            let Ok(line) = line else { break };
            if lines.send(line).is_err() {
                break;
            }
        }
    });
    let next = || {
        received
            .recv_timeout(STEP)
            .expect("the child prints in time")
    };

    // What the log holds already: the header and the change of owner.
    assert!(next().starts_with("ID"));
    assert!(next().contains("ownership_claimed"));

    // A new entry appears by itself, without a second header.
    owner
        .run(
            &link,
            &["channel", "create", "first", "--reason", "watch me"],
        )
        .ok();
    let line = next();
    assert!(line.contains("channel_created"), "{line}");
    assert!(line.contains("watch me"), "{line}");
    assert!(line.contains("first"), "{line}");

    // The reader leaves: it stops listening, and closes its end of the
    // pipe at the next line it is handed.
    drop(received);
    owner.run(&link, &["channel", "create", "second"]).ok();
    reader.join().expect("the reader ends");
    // The entry after that cannot be written: the child ends quietly, with
    // the exit code 0 and nothing on standard error.
    owner.run(&link, &["channel", "create", "third"]).ok();
    let status = wait(&mut child);
    let mut complaints = String::new();
    let _ = stderr.read_to_string(&mut complaints);
    assert_eq!(status.code(), Some(0), "{complaints}");
    assert_eq!(complaints, "");
}

#[test]
fn a_reader_that_leaves_at_once_is_not_an_error() {
    let dir = TempDir::new("process-pipe");
    for _ in 0..5 {
        let mut command = partiesctl(&dir);
        command.args(["audit", "tail", "--help"]);
        let mut child = command.spawn().expect("the executable starts");
        // Close the read end before or while the child writes: whichever
        // side wins, the child ends with 0 and says nothing.
        drop(child.stdout.take());
        let mut stderr = child.stderr.take().expect("a pipe");
        let status = wait(&mut child);
        let mut complaints = String::new();
        let _ = stderr.read_to_string(&mut complaints);
        assert_eq!(status.code(), Some(0), "{complaints}");
        assert_eq!(complaints, "");
    }
}
