//! `--local` against a real server in process, which keeps its local token
//! the way the `parties-server` executable does
//! (`docs/rust-rewrite/07-server-management.md` section 7.1).
//!
//! `--local` finds the server through its data directory, signs in with
//! the key of the directory as the trust anchor and the local token as the
//! join credential, and from there every command works as with `--server`.
//! These tests hold it to that; to what the token grants and for how long;
//! to refusing a server that presents another key before the token is
//! sent; to the token of an earlier run being refused and counted; and to
//! never showing the token, whatever goes wrong.
//!
//! The two programs as processes are in
//! `apps/parties-serverd/tests/local_process.rs`.

mod support;

use std::collections::BTreeMap;
use std::path::Path;

use parties_identity::SigningKey;
use support::{Actor, Outcome, TempDir, TestServer, run_with, text};

/// The text of a server's `local-token.txt`.
fn token_file(data_dir: &str) -> String {
    std::fs::read_to_string(Path::new(data_dir).join("local-token.txt"))
        .expect("the file of the local token")
}

/// The token in that text, as its 64 hex digits.
fn token_in(file: &str) -> String {
    file.lines()
        .find_map(|line| line.strip_prefix("token = "))
        .expect("a token")
        .trim()
        .to_owned()
}

fn token_of(data_dir: &str) -> String {
    token_in(&token_file(data_dir))
}

/// Writes the text of a `local-token.txt` into a directory of its own, for
/// this account only, and returns the directory: a data directory as
/// `--server-data` takes it.
fn data_dir_with(dir: &TempDir, name: &str, file: &str) -> String {
    let directory = dir.file(name);
    std::fs::create_dir_all(&directory).expect("a directory");
    let path = Path::new(&directory).join("local-token.txt");
    std::fs::write(&path, file).expect("written");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).expect("chmod");
    }
    directory
}

fn local(data_dir: &str, actor: &Actor, args: &[&str]) -> Outcome {
    let mut all = vec![
        "--local",
        "--server-data",
        data_dir,
        "--identity",
        &actor.key_file,
        "--timeout",
        "20s",
    ];
    all.extend_from_slice(args);
    run_with(&all, "", &BTreeMap::new(), None)
}

/// Nothing a run printed holds the token.
#[track_caller]
fn assert_silent_about(outcome: &Outcome, token: &str) {
    for text in [&outcome.stdout, &outcome.stderr] {
        assert!(!text.contains(token), "the token was printed: {text}");
        assert!(
            !text.contains(&token.to_uppercase()),
            "the token was printed: {text}"
        );
    }
}

fn metric(text: &str, name: &str) -> u64 {
    text.lines()
        .find_map(|line| line.strip_prefix(name))
        .unwrap_or_else(|| panic!("no {name} in the metrics"))
        .trim()
        .parse()
        .expect("a count")
}

const LOCAL_ADMITTED: &str = "parties_local_logins_total{result=\"admitted\"}";
const LOCAL_REFUSED: &str = "parties_local_logins_total{result=\"refused\"}";

#[test]
fn every_command_works_over_local_for_an_identity_without_rights() {
    let server = TestServer::start();
    let data_dir = server.offer_local_access();
    let token = token_of(&data_dir);
    let dir = TempDir::new("local");
    // An identity the server has never seen: no member, no join code.
    let operator = Actor::new(&dir, "operator");
    let refused = operator
        .run(&server.link(), &["status", "--json"])
        .failed(3);
    assert_eq!(refused.error()["refusal"], "JOIN_REQUIRED");

    // Over --local it is admitted, with what the owner may do, and it is
    // not the owner.
    let status = local(&data_dir, &operator, &["status", "--json"]).ok();
    assert_silent_about(&status, &token);
    let status = status.json();
    assert_eq!(status["server"]["address"], server.address.to_string());
    assert_eq!(status["server"]["key"], server.key.public_key().to_string());
    assert_eq!(status["session"]["is_owner"], false);
    assert_eq!(status["server"]["owner_id"], serde_json::Value::Null);
    let held: Vec<&str> = status["session"]["permissions"]
        .as_array()
        .expect("permissions")
        .iter()
        .filter_map(serde_json::Value::as_str)
        .collect();
    for name in parties_perm::CATALOGUE.iter().map(|entry| entry.name) {
        assert!(
            held.contains(&name),
            "every permission, as the owner has: no {name} in {held:?}"
        );
    }
    let me = text(&status["session"]["user_id"]);

    // Commands that need rights: a channel, a role, the role for itself, a
    // join code, the settings.
    let created = local(
        &data_dir,
        &operator,
        &[
            "channel",
            "create",
            "ops",
            "--reason",
            "from the console",
            "--json",
        ],
    )
    .ok();
    assert_silent_about(&created, &token);
    assert_eq!(created.json()["channel"]["name"], "ops");
    let role = local(
        &data_dir,
        &operator,
        &[
            "role",
            "create",
            "Admin",
            "--permissions",
            "Administrator",
            "--json",
        ],
    )
    .ok()
    .json();
    let role_id = text(&role["role"]["id"]);
    local(&data_dir, &operator, &["joincode", "create", "--json"]).ok();
    let listed = local(&data_dir, &operator, &["channel", "list"]).ok();
    assert!(listed.stdout.contains("ops"), "{}", listed.stdout);
    assert_silent_about(&listed, &token);

    // The audit log tells what was done over --local from what a member
    // does: a field in JSON, a column in the table.
    let log = local(&data_dir, &operator, &["audit", "tail", "--json"]).ok();
    assert_silent_about(&log, &token);
    let log = log.json();
    let entries = log["entries"].as_array().expect("entries");
    assert!(entries.len() >= 3, "{log}");
    for entry in entries {
        assert_eq!(entry["actor_id"], me.as_str(), "{entry}");
        assert_eq!(entry["local"], true, "{entry}");
    }
    let channel_created = entries
        .iter()
        .find(|entry| entry["action"] == "channel_created")
        .expect("the channel");
    assert_eq!(channel_created["reason"], "from the console");
    let table = local(&data_dir, &operator, &["audit", "tail"]).ok();
    let lines: Vec<&str> = table.stdout.lines().collect();
    let column = lines[0].find("LOCAL").expect("the column");
    let line = lines
        .iter()
        .find(|line| line.contains("channel_created"))
        .expect("the channel");
    assert!(line[column..].starts_with("local"), "{line}");
    assert!(!line.contains("origin"), "{line}");
    assert!(line.contains("from the console"), "{line}");

    // The rights were the session's, not the identity's: the same key over
    // the network is a member, and a member without a role.
    let plain = operator.run(
        &server.link(),
        &["channel", "create", "not-allowed", "--json"],
    );
    let plain = plain.failed(5);
    assert_eq!(plain.error()["status"], "PERMISSION_DENIED");

    // What gives the identity rights that last is what the local session
    // does for it: the role, to itself.
    local(
        &data_dir,
        &operator,
        &["role", "assign", &role_id, &me, "--reason", "bootstrap"],
    )
    .ok();
    let lasting = operator.json(&server.link(), &["channel", "create", "mine"]);
    assert_eq!(lasting["channel"]["name"], "mine");
    // And what the member does now is the member's own: not a local
    // action.
    let log = operator.json(&server.link(), &["audit", "tail", "--limit", "1"]);
    assert_eq!(log["entries"][0]["action"], "channel_created");
    assert_eq!(log["entries"][0]["local"], false);

    // The ownership is not the local session's to take, and `--local`
    // carries no join code: the first join code makes an owner when it is
    // presented over the network, as a sign-in of its own.
    let with_code = run_with(
        &[
            "--local",
            "--server-data",
            &data_dir,
            "--identity",
            &operator.key_file,
            "--join-code-stdin",
            "status",
        ],
        &format!("{}\n", server.first_code),
        &BTreeMap::new(),
        None,
    )
    .failed(2);
    assert!(with_code.stderr.contains("--local takes no join code"));
    let status = local(&data_dir, &operator, &["status", "--json"])
        .ok()
        .json();
    assert_eq!(status["session"]["is_owner"], false);
    let status = operator
        .run_stdin(
            &server.link(),
            &["--join-code-stdin", "status", "--json"],
            &format!("{}\n", server.first_code),
        )
        .ok()
        .json();
    assert_eq!(status["session"]["is_owner"], true);

    // Every one of those runs was a local login the server admitted, and
    // none was refused.
    let metrics = server.metrics();
    assert!(metric(&metrics, LOCAL_ADMITTED) >= 9, "{metrics}");
    assert_eq!(metric(&metrics, LOCAL_REFUSED), 0);
    assert!(!metrics.contains(&token), "the token is in no metric");
}

#[test]
fn a_server_that_presents_another_key_is_refused_before_the_token_is_sent() {
    let server = TestServer::start();
    let data_dir = server.offer_local_access();
    let file = token_file(&data_dir);
    let token = token_in(&file);
    let dir = TempDir::new("local-mismatch");
    let operator = Actor::new(&dir, "operator");

    // The record of another server: the same address and token, another
    // key. (A directory copied from elsewhere, or another program on the
    // port.)
    let other = SigningKey::from_seed(&[77; 32]).public_key();
    let forged = file.replace(&server.key.public_key().to_string(), &other.to_string());
    assert_ne!(forged, file);
    let forged_dir = data_dir_with(&dir, "another-server", &forged);

    let json = local(&forged_dir, &operator, &["status", "--json"]).failed(4);
    let error = json.error();
    assert_eq!(error["kind"], "trust");
    assert_eq!(error["reason"], "local_key_mismatch");
    assert_eq!(error["address"], server.address.to_string());
    assert_eq!(
        error["trusted_fingerprint"],
        other.fingerprint().to_string(),
        "the key on record"
    );
    assert_eq!(
        error["fingerprint"],
        server.key.public_key().fingerprint().to_string(),
        "the key the server presented"
    );
    assert_silent_about(&json, &token);

    let human = local(&forged_dir, &operator, &["status"]).failed(4);
    assert_eq!(human.stdout, "");
    assert!(human.stderr.contains("nothing was sent"));
    assert!(human.stderr.contains("the local token stays where it is"));
    assert_silent_about(&human, &token);

    // The connections ended at the server's certificate. The token in that
    // file is the right one, and the server never saw it: it counted no
    // local login, admitted or refused, and no login at all.
    let metrics = server.metrics();
    assert_eq!(metric(&metrics, LOCAL_ADMITTED), 0);
    assert_eq!(metric(&metrics, LOCAL_REFUSED), 0);
    assert_eq!(
        metric(&metrics, "parties_handshakes_total{result=\"admitted\"}"),
        0
    );
    assert_eq!(
        metric(&metrics, "parties_handshakes_total{result=\"auth_failed\"}"),
        0
    );
    // With the directory that names the server's key, the same token signs
    // in.
    local(&data_dir, &operator, &["status"]).ok();
    assert_eq!(metric(&server.metrics(), LOCAL_ADMITTED), 1);
}

#[test]
fn a_token_of_an_earlier_run_is_refused_and_counted_and_wrong_tokens_lock_out() {
    let server = TestServer::start();
    let dir = TempDir::new("local-earlier");
    let operator = Actor::new(&dir, "operator");

    // The first run's token, kept by someone who copied the file.
    let data_dir = server.offer_local_access();
    let earlier_file = token_file(&data_dir);
    let earlier = token_in(&earlier_file);
    local(&data_dir, &operator, &["status"]).ok();
    // The server starts again: another token. (In process the server stays
    // and offers local access anew, which is what a start does.)
    let data_dir = server.offer_local_access();
    let current = token_of(&data_dir);
    assert_ne!(current, earlier);
    let stale_dir = data_dir_with(&dir, "copied", &earlier_file);

    // The old token is refused: exit code 3, the server's refusal, and
    // nothing that tells what was wrong with it.
    let refused = local(&stale_dir, &operator, &["status", "--json"]).failed(3);
    let error = refused.error();
    assert_eq!(error["reason"], "sign_in_refused");
    assert_eq!(error["refusal"], "JOIN_REQUIRED");
    assert_silent_about(&refused, &earlier);
    assert_silent_about(&refused, &current);
    let human = local(&stale_dir, &operator, &["channel", "list"]).failed(3);
    assert_eq!(human.stdout, "");
    assert!(human.stderr.contains("did not accept the local token"));
    assert_silent_about(&human, &earlier);
    // The server counted both, and the identity is a member by now (the
    // first run admitted it): a member with a wrong token is refused too,
    // not let in as the member.
    assert_eq!(metric(&server.metrics(), LOCAL_REFUSED), 2);

    // The current token still works: two wrong ones lock nobody out.
    local(&data_dir, &operator, &["status"]).ok();

    // Ten wrong tokens from an address within the window do: after them
    // the right token is refused as well, with the same answer.
    for _ in 0..8 {
        local(&stale_dir, &operator, &["status"]).failed(3);
    }
    assert_eq!(metric(&server.metrics(), LOCAL_REFUSED), 10);
    let locked = local(&data_dir, &operator, &["status", "--json"]).failed(3);
    assert_eq!(locked.error()["refusal"], "JOIN_REQUIRED");
    assert_silent_about(&locked, &current);
    assert_eq!(metric(&server.metrics(), LOCAL_REFUSED), 11);
    assert_eq!(
        metric(&server.metrics(), LOCAL_ADMITTED),
        2,
        "no local login was admitted since"
    );

    // The lockout holds join credentials from that address, and nothing
    // else: the member signs in over the network as before. It is in the
    // audit log, which the server's owner reads.
    let owner = Actor::new(&dir, "owner");
    owner
        .run_stdin(
            &server.link(),
            &["--join-code-stdin", "status"],
            &format!("{}\n", server.code_with("7KQ2M-9X01T")),
        )
        .failed(3);
    // (A join code is a join credential from the locked-out address too.)
    operator.run(&server.link(), &["status"]).ok();
    let metrics = server.metrics();
    assert!(!metrics.contains(&earlier) && !metrics.contains(&current));
}

#[test]
fn a_record_that_cannot_be_used_is_refused_without_a_connection_and_without_the_token() {
    let dir = TempDir::new("local-record");
    let operator = Actor::new(&dir, "operator");
    let key = SigningKey::from_seed(&[5; 32]).public_key();
    let token = "c3".repeat(32);

    // An address that leaves this host: the token is for loopback only.
    let remote = data_dir_with(
        &dir,
        "remote",
        &format!("address = 192.0.2.7:7800\nserver_key = {key}\ntoken = {token}\n"),
    );
    let refused = local(&remote, &operator, &["status"]).failed(1);
    assert!(refused.stderr.contains("loopback"), "{}", refused.stderr);
    assert_silent_about(&refused, &token);

    // Not the server's file.
    let nonsense = data_dir_with(&dir, "nonsense", &format!("{token}\n"));
    let refused = local(&nonsense, &operator, &["status", "--json"]).failed(1);
    assert!(
        text(&refused.error()["message"]).contains("local-token.txt"),
        "{}",
        refused.stderr
    );
    assert_silent_about(&refused, &token);

    // A record of a server that is gone (it was terminated, and its file
    // stayed): nothing answers. Exit code 3.
    let socket = std::net::UdpSocket::bind("127.0.0.1:0").expect("a socket");
    let nowhere = socket.local_addr().expect("an address");
    drop(socket);
    let gone = data_dir_with(
        &dir,
        "gone",
        &format!("address = {nowhere}\nserver_key = {key}\ntoken = {token}\n"),
    );
    let lost = run_with(
        &[
            "--local",
            "--server-data",
            &gone,
            "--identity",
            &operator.key_file,
            "--timeout",
            "1s",
            "status",
        ],
        "",
        &BTreeMap::new(),
        None,
    )
    .failed(3);
    assert!(lost.stderr.contains("could not connect"), "{}", lost.stderr);
    assert_silent_about(&lost, &token);

    // A mistake in the identity is reported before the server is asked
    // anything: exit code 1.
    let missing = dir.file("no-such.key");
    let no_identity = run_with(
        &[
            "--local",
            "--server-data",
            &gone,
            "--identity",
            &missing,
            "status",
        ],
        "",
        &BTreeMap::new(),
        None,
    )
    .failed(1);
    assert!(no_identity.stderr.contains("no-such.key"));
    assert_silent_about(&no_identity, &token);

    // No data directory can be worked out: say how to name one. On Windows
    // only, where a run without %ProgramData% in its environment has no
    // default; elsewhere the default is a fixed path, the one of a real
    // server of this machine, which no test goes near.
    if cfg!(windows) {
        let unknown = run_with(
            &["--local", "--identity", &operator.key_file, "status"],
            "",
            &BTreeMap::new(),
            None,
        )
        .failed(1);
        assert!(unknown.stderr.contains("--server-data"));
    }
}

#[test]
fn the_known_servers_file_plays_no_part_over_local() {
    let server = TestServer::start();
    let data_dir = server.offer_local_access();
    let dir = TempDir::new("local-known");
    let operator = Actor::new(&dir, "operator");
    // A file of known servers that names another key for this very
    // address: over the network that is a contradiction, exit code 4.
    let other = SigningKey::from_seed(&[78; 32]).public_key();
    std::fs::write(&operator.known, format!("{} {other}\n", server.address)).expect("written");
    let contradicted = operator.run(&server.link(), &["status"]).failed(4);
    assert!(contradicted.stderr.contains("on record"));

    // Over --local the data directory is the record: the file is not read,
    // and not written either.
    let status = run_with(
        &[
            "--local",
            "--server-data",
            &data_dir,
            "--identity",
            &operator.key_file,
            "--known-servers",
            &operator.known,
            "status",
            "--json",
        ],
        "",
        &BTreeMap::new(),
        None,
    )
    .ok();
    assert_eq!(status.stderr, "");
    assert_eq!(
        std::fs::read_to_string(&operator.known).expect("readable"),
        format!("{} {other}\n", server.address)
    );
}
