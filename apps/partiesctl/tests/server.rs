//! The program against the real server, in process: what an operator does
//! with a server that was just started
//! (`docs/architecture/07-server-management.md` sections 2, 3 and 7).

mod support;

use std::collections::BTreeMap;
use std::sync::Arc;

use parties_identity::{PhraseV2, SigningKey};
use parties_store::{
    DATABASE_FILE_NAME, IdentitySecret, Keystore, MemoryKeystore, NewKey, Store, Timestamp,
};
use serde_json::{Value, json};
use support::{Actor, TempDir, TestServer, run_with, text};

/// A new identity joins with the join code the server printed at its
/// first start, on standard input, and owns the server from then on.
/// Returns it with its user id.
fn owner_of(server: &TestServer, dir: &TempDir) -> (Actor, String) {
    let owner = Actor::new(dir, "owner");
    let status = owner
        .run_stdin(
            &server.link(),
            &[
                "--join-code-stdin",
                "--display-name",
                "Mila",
                "status",
                "--json",
            ],
            &format!("{}\n", server.first_code),
        )
        .ok()
        .json();
    assert_eq!(status["session"]["is_owner"], true);
    let id = text(&status["session"]["user_id"]);
    (owner, id)
}

/// Makes a join code as `owner` and has a new identity join with it. The
/// code travels on standard input. Returns the identity and its user id.
fn join(server: &TestServer, dir: &TempDir, owner: &Actor, name: &str) -> (Actor, String) {
    let created = owner.json(&server.link(), &["joincode", "create", "--label", name]);
    let code = text(&created["code"]);
    let actor = Actor::new(dir, name);
    let status = actor
        .run_stdin(
            &server.link(),
            &[
                "--join-code-stdin",
                "--display-name",
                name,
                "status",
                "--json",
            ],
            &format!("{code}\n"),
        )
        .ok()
        .json();
    let id = text(&status["session"]["user_id"]);
    (actor, id)
}

/// The commands whose effect needs a member in a voice channel or a
/// message in a chat, neither of which this program makes: each reaches
/// the server and comes back with the server's own answer.
#[test]
fn every_remaining_request_reaches_the_server_and_is_answered() {
    let server = TestServer::start();
    let dir = TempDir::new("answered");
    let link = server.link();
    let (owner, _) = owner_of(&server, &dir);
    let (_, guest_id) = join(&server, &dir, &owner, "Guest");
    let voice = text(
        &owner.json(&link, &["channel", "create", "Lobby", "--kind", "voice"])["channel"]["id"],
    );
    let commands: [&[&str]; 11] = [
        &["member", "mute", &guest_id],
        &["member", "mute", &guest_id, "--off"],
        &["member", "deafen", &guest_id],
        &["member", "deafen", &guest_id, "--off"],
        &["member", "move", &guest_id, &voice],
        &["member", "disconnect", &guest_id],
        &["member", "remove-picture", &guest_id],
        &["message", "delete", "12345"],
        &["message", "pin", "12345"],
        &["message", "unpin", "12345"],
        &["channel", "sync", &voice],
    ];
    for command in commands {
        let mut args = command.to_vec();
        args.extend(["--json", "--reason", "a test"]);
        let outcome = owner.run(&link, &args);
        match outcome.code {
            0 => {
                let answer = outcome.json();
                assert!(
                    answer["ok"] == true || answer["channel"].is_object(),
                    "{command:?}: {answer}"
                );
            }
            5 => {
                let status = text(&outcome.error()["status"]);
                assert!(
                    ["NOT_FOUND", "FAILED_PRECONDITION", "INVALID", "CONFLICT"]
                        .contains(&status.as_str()),
                    "{command:?}: {status}"
                );
            }
            other => panic!("{command:?} ended with {other}: {}", outcome.stderr),
        }
    }
}

/// A file that starts as a PNG of 256 by 256 pixels does, padded to
/// `len` bytes. Neither the engine nor the server decodes a picture, so
/// this is one to both.
fn png(len: usize, salt: u8) -> Vec<u8> {
    let mut bytes = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    bytes.extend_from_slice(&13_u32.to_be_bytes());
    bytes.extend_from_slice(b"IHDR");
    bytes.extend_from_slice(&256_u32.to_be_bytes());
    bytes.extend_from_slice(&256_u32.to_be_bytes());
    bytes.resize(len, salt);
    bytes
}

/// The picture of the server: set from a file by a member who may change
/// the server, seen by every member (in a session of its own, so the bytes
/// come from the server), written to a file, and removed.
#[test]
fn the_picture_of_the_server_is_shown_set_and_removed() {
    let server = TestServer::start();
    let dir = TempDir::new("picture");
    let link = server.link();
    let (owner, _) = owner_of(&server, &dir);
    let (guest, _) = join(&server, &dir, &owner, "Guest");

    // A new server has none.
    let none = guest.json(&link, &["settings", "picture", "show"]);
    assert_eq!(none, json!({"picture": null}));
    assert_eq!(
        guest
            .run(&link, &["settings", "picture", "show"])
            .ok()
            .stdout,
        "no picture\n"
    );

    let file = dir.file("party.png");
    let bytes = png(4000, 7);
    std::fs::write(&file, &bytes).expect("the picture file");
    let set = owner.json(&link, &["settings", "picture", "set", &file]);
    let picture = &set["picture"];
    assert_eq!(picture["format"], "png");
    assert_eq!(picture["size"], 4000);
    let sha512 = text(&picture["sha512"]);
    assert_eq!(sha512.len(), 128);

    // Another member, in a session of its own, gets the same bytes.
    let out = dir.file("seen.png");
    let seen = guest.json(&link, &["settings", "picture", "show", "--out", &out]);
    assert_eq!(seen["picture"], *picture);
    assert_eq!(std::fs::read(&out).expect("the written picture"), bytes);
    // A file that is there is not replaced, and nothing is asked.
    let error = guest
        .run(&link, &["settings", "picture", "show", "--out", &out])
        .failed(2)
        .stderr;
    assert!(
        error.contains("the file exists and is not replaced"),
        "{error}"
    );

    // Only a member who may change the server sets or removes it.
    let refused = guest
        .run(&link, &["settings", "picture", "remove", "--json"])
        .failed(5)
        .error();
    assert_eq!(refused["status"], "PERMISSION_DENIED");
    // A file that is not a picture is refused before anything is sent.
    let wrong = dir.file("wide.png");
    let mut wide = png(4000, 7);
    wide[16..20].copy_from_slice(&512_u32.to_be_bytes());
    std::fs::write(&wrong, &wide).expect("the wrong file");
    let error = owner
        .run(&link, &["settings", "picture", "set", &wrong])
        .failed(2)
        .stderr;
    assert!(
        error.contains("the picture is 512 by 256 pixels, not 256 by 256"),
        "{error}"
    );

    owner.run(&link, &["settings", "picture", "remove"]).ok();
    let gone = guest.json(&link, &["settings", "picture", "show"]);
    assert_eq!(gone, json!({"picture": null}));
}

#[test]
fn an_operator_gets_a_new_server_with_its_first_join_code_and_sets_it_up() {
    let server = TestServer::start();
    let dir = TempDir::new("setup");
    let link = server.link();

    // Before that nobody gets in: the server has no owner and admits a
    // new identity only with a join credential.
    let stranger = Actor::new(&dir, "stranger");
    let refused = stranger.run(&link, &["status", "--json"]).failed(3);
    let error = refused.error();
    assert_eq!(error["kind"], "connect");
    assert_eq!(error["reason"], "sign_in_refused");
    assert_eq!(error["refusal"], "JOIN_REQUIRED");

    // A join code with a wrong secret is refused the same way, and the
    // answer says which credential. The code is not repeated.
    let wrong_code = server.code_with("7KQ2M-9X01T");
    let wrong = stranger
        .run_stdin(
            &link,
            &["--join-code-stdin", "status"],
            &format!("{wrong_code}\n"),
        )
        .failed(3);
    assert!(wrong.stderr.contains("the join code was not accepted"));
    assert!(!wrong.stderr.contains(&wrong_code[..11]));
    assert!(!wrong.stderr.contains("7KQ2M"));

    // The first join code, on standard input: its bearer owns the server.
    let (owner, owner_id) = owner_of(&server, &dir);

    // It is spent: it admits nobody else, with or without `--server`.
    let again = stranger
        .run_stdin(
            &link,
            &["--join-code-stdin", "status"],
            &format!("{}\n", server.first_code),
        )
        .failed(3);
    assert_eq!(again.stdout, "");
    let as_server = stranger.run(&server.first_code, &["status"]).failed(3);
    assert_eq!(as_server.stdout, "");
    assert!(!as_server.stderr.contains(&server.first_code[..11]));

    // Status: the owner, signed in, with every permission.
    let status = owner.json(&link, &["status"]);
    assert_eq!(status["session"]["user_id"], owner_id);
    assert_eq!(status["session"]["is_owner"], true);
    assert_eq!(status["session"]["name"], "Mila");
    assert_eq!(status["server"]["owner_id"], owner_id);
    assert_eq!(status["server"]["address"], server.bare());
    assert_eq!(status["server"]["key"], server.key.public_key().to_string());
    assert_eq!(
        status["server"]["words"],
        server.key.fingerprint().words().to_string()
    );
    assert_eq!(status["server"]["members"], 1);
    let human = owner.run(&link, &["status"]).ok();
    assert!(human.stdout.contains("is owner"));
    assert!(human.stdout.contains(&server.key.fingerprint().to_string()));

    // A channel, a category, and a channel inside it.
    let general = owner.json(
        &link,
        &[
            "channel", "create", "general", "--topic", "hello", "--reason", "setup",
        ],
    );
    let general_id = text(&general["channel"]["id"]);
    assert_eq!(general["channel"]["name"], "general");
    assert_eq!(general["channel"]["kind"], "text");
    assert_eq!(general["channel"]["topic"], "hello");
    let games = owner.json(&link, &["channel", "create", "Games", "--kind", "category"]);
    let games_id = text(&games["channel"]["id"]);
    let lobby = owner.json(
        &link,
        &[
            "channel",
            "create",
            "Lobby",
            "--kind",
            "voice",
            "--parent",
            &games_id,
            "--user-limit",
            "8",
        ],
    );
    let lobby_id = text(&lobby["channel"]["id"]);
    assert_eq!(lobby["channel"]["parent_id"], games_id);
    assert_eq!(lobby["channel"]["user_limit"], 8);

    // Rename, move, change, and the list shows it all.
    let renamed = owner.json(&link, &["channel", "rename", &general_id, "lounge"]);
    assert_eq!(renamed["channel"]["name"], "lounge");
    let moved = owner.json(&link, &["channel", "move", &general_id, &games_id]);
    assert_eq!(moved["channel"]["parent_id"], games_id);
    let changed = owner.json(
        &link,
        &[
            "channel",
            "update",
            &general_id,
            "--slow-mode",
            "30s",
            "--cap",
            "max_upload_size=10",
        ],
    );
    assert_eq!(changed["channel"]["slow_mode_seconds"], 30);
    assert_eq!(changed["channel"]["limit_caps"]["max_upload_size"], 10);
    let listed = owner.json(&link, &["channel", "list"]);
    let names: Vec<String> = listed["channels"]
        .as_array()
        .expect("a list")
        .iter()
        .map(|channel| text(&channel["name"]))
        .collect();
    assert!(names.contains(&"lounge".to_owned()) && names.contains(&"Lobby".to_owned()));
    let table = owner.run(&link, &["channel", "list"]).ok().stdout;
    assert!(table.starts_with("ID"));
    assert!(table.contains("    lounge"), "a child is indented: {table}");
    let order = owner
        .run(
            &link,
            &[
                "channel",
                "order",
                "--parent",
                &games_id,
                &lobby_id,
                &general_id,
            ],
        )
        .ok();
    assert_eq!(order.stdout, "ok\n");

    // A change based on a stale revision is refused as a conflict.
    let stale = owner
        .run(
            &link,
            &[
                "channel",
                "rename",
                &general_id,
                "late",
                "--revision",
                "1",
                "--json",
            ],
        )
        .failed(5);
    assert_eq!(stale.error()["status"], "CONFLICT");

    // An overwrite by permission names.
    let overwritten = owner.json(
        &link,
        &[
            "channel",
            "overwrite",
            "set",
            &general_id,
            "--role",
            "@everyone",
            "--deny",
            "AttachFiles,EmbedLinks",
        ],
    );
    let overwrites = overwritten["channel"]["overwrites"]
        .as_array()
        .expect("a list");
    assert!(
        overwrites
            .iter()
            .any(|overwrite| overwrite["deny"] == json!(["AttachFiles", "EmbedLinks"]))
    );
    let shown = owner.json(&link, &["channel", "overwrite", "list", &general_id]);
    assert_eq!(
        shown["overwrites"].as_array().map(Vec::len),
        overwrites.len().into()
    );
    owner
        .run(
            &link,
            &[
                "channel",
                "overwrite",
                "delete",
                &general_id,
                "--role",
                "@everyone",
            ],
        )
        .ok();

    // A channel nobody has is NOT_FOUND, from the mirror and from the server.
    let missing = owner
        .run(&link, &["channel", "show", "12345", "--json"])
        .failed(5);
    assert_eq!(missing.error()["status"], "NOT_FOUND");
    let missing = owner
        .run(&link, &["channel", "delete", "12345", "--json"])
        .failed(5);
    assert_eq!(missing.error()["status"], "NOT_FOUND");

    // Deleting.
    owner.run(&link, &["channel", "delete", &lobby_id]).ok();
    let listed = owner.json(&link, &["channel", "list"]);
    assert!(
        !listed["channels"]
            .as_array()
            .expect("a list")
            .iter()
            .any(|channel| channel["id"] == lobby_id)
    );
}

#[test]
fn roles_members_and_moderation_follow_the_permissions() {
    let server = TestServer::start();
    let dir = TempDir::new("moderation");
    let link = server.link();
    let (owner, owner_id) = owner_of(&server, &dir);

    // A role with permissions by name.
    let created = owner.json(
        &link,
        &[
            "role",
            "create",
            "Moderator",
            "--permissions",
            "KickMembers,BanMembers,TimeoutMembers,ViewAuditLog",
            "--color",
            "#ff8800",
            "--hoisted",
            "--limit",
            "max_upload_size=50",
            "--reason",
            "staff",
        ],
    );
    let role_id = text(&created["role"]["id"]);
    assert_eq!(
        created["role"]["permissions"],
        json!([
            "ViewAuditLog",
            "KickMembers",
            "BanMembers",
            "TimeoutMembers"
        ])
    );
    assert_eq!(created["role"]["color"], "#ff8800");
    assert_eq!(created["role"]["hoisted"], true);
    assert_eq!(created["role"]["limits"]["max_upload_size"], 50);

    // Editing it: grant and revoke keep the other bits and the limits.
    let edited = owner.json(
        &link,
        &[
            "role",
            "update",
            &role_id,
            "--grant",
            "ManageNicknames",
            "--revoke",
            "TimeoutMembers",
            "--limit",
            "max_video_height=1080",
        ],
    );
    assert_eq!(
        edited["role"]["permissions"],
        json!([
            "ViewAuditLog",
            "KickMembers",
            "BanMembers",
            "ManageNicknames"
        ])
    );
    assert_eq!(edited["role"]["limits"]["max_upload_size"], 50);
    assert_eq!(edited["role"]["limits"]["max_video_height"], 1080);
    let renamed = owner.json(&link, &["role", "update", &role_id, "--name", "Mods"]);
    assert_eq!(renamed["role"]["name"], "Mods");

    // A second role, and their order: the two new roles at the bottom,
    // the roles the server came with above them as they were.
    let helper = owner.json(&link, &["role", "create", "Helper"]);
    let helper_id = text(&helper["role"]["id"]);
    let before = owner.json(&link, &["role", "list"]);
    let mut others: Vec<(u64, String)> = before["roles"]
        .as_array()
        .expect("a list")
        .iter()
        .filter(|role| role["position"] != 0 && role["id"] != helper_id && role["id"] != role_id)
        .map(|role| {
            (
                role["position"].as_u64().expect("a position"),
                text(&role["id"]),
            )
        })
        .collect();
    others.sort();
    let mut order = vec!["role", "order", helper_id.as_str(), role_id.as_str()];
    order.extend(others.iter().map(|(_, id)| id.as_str()));
    owner.run(&link, &order).ok();
    // An order that leaves a role out is refused by the server.
    let partial = owner
        .run(&link, &["role", "order", &helper_id, "--json"])
        .failed(5);
    assert_eq!(partial.error()["status"], "CONFLICT");
    let roles = owner.json(&link, &["role", "list"]);
    let position = |id: &str| {
        roles["roles"]
            .as_array()
            .expect("a list")
            .iter()
            .find(|role| role["id"] == id)
            .map(|role| role["position"].clone())
    };
    assert_eq!(position(&helper_id), Some(json!(1)));
    assert_eq!(position(&role_id), Some(json!(2)));
    let everyone = owner.json(&link, &["role", "show", "@everyone"]);
    assert_eq!(everyone["role"]["position"], 0);
    let table = owner.run(&link, &["role", "list"]).ok().stdout;
    let lines: Vec<&str> = table.lines().collect();
    let last = lines.len() - 1;
    assert!(
        lines[last].contains("@everyone"),
        "the most senior first: {table}"
    );
    assert!(lines[last - 1].contains("Helper") && lines[last - 2].contains("Mods"));

    // Two identities join with codes; one becomes a moderator.
    let (moderator, moderator_id) = join(&server, &dir, &owner, "Jonas");
    let (guest, guest_id) = join(&server, &dir, &owner, "Guest");
    owner
        .run(
            &link,
            &[
                "role",
                "assign",
                &role_id,
                &moderator_id,
                "--reason",
                "promote Jonas",
            ],
        )
        .ok();

    // The member list, in pages.
    let first = owner.json(&link, &["member", "list", "--limit", "2"]);
    assert_eq!(first["members"].as_array().map(Vec::len), Some(2));
    assert_eq!(first["reached_end"], false);
    let after = text(&first["next_after"]);
    let second = owner.json(
        &link,
        &["member", "list", "--limit", "2", "--after", &after],
    );
    assert_eq!(second["members"].as_array().map(Vec::len), Some(1));
    assert_eq!(second["reached_end"], true);
    assert_eq!(second["next_after"], Value::Null);
    let all = owner.json(&link, &["member", "list", "--limit", "1", "--all"]);
    let members = all["members"].as_array().expect("a list");
    assert_eq!(members.len(), 3);
    assert_eq!(all["reached_end"], true);
    let listed = |id: &str| members.iter().find(|member| member["user_id"] == id);
    assert_eq!(
        listed(&owner_id).map(|member| &member["display_name"]),
        Some(&json!("Mila"))
    );
    assert_eq!(
        listed(&moderator_id).map(|member| &member["role_ids"]),
        Some(&json!([role_id]))
    );
    assert_eq!(
        listed(&guest_id).map(|member| &member["role_ids"]),
        Some(&json!([]))
    );
    let with_role = owner.json(&link, &["member", "list", "--role", &role_id]);
    assert_eq!(with_role["members"].as_array().map(Vec::len), Some(1));
    let found = owner.json(&link, &["member", "list", "--query", "jon"]);
    assert_eq!(found["members"][0]["user_id"], moderator_id);
    let table = owner
        .run(&link, &["member", "list", "--limit", "2"])
        .ok()
        .stdout;
    assert!(table.contains("Mods ("), "role names in the table: {table}");
    assert!(table.contains(&format!("(more: --after {after})")));
    let shown = owner.json(&link, &["member", "show", &guest_id]);
    assert_eq!(shown["member"]["display_name"], "Guest");
    assert_eq!(shown["voice"], json!([]));
    let nobody = owner
        .run(&link, &["member", "show", "12345", "--json"])
        .failed(5);
    assert_eq!(nobody.error()["status"], "NOT_FOUND");

    // A nickname, by the moderator.
    moderator
        .run(&link, &["member", "nickname", &guest_id, "Newcomer"])
        .ok();
    let shown = owner.json(&link, &["member", "show", &guest_id]);
    assert_eq!(shown["member"]["nickname"], "Newcomer");

    // The guest lacks the permissions: refused, with the status and the
    // missing permission, in both forms and with the exit code 5.
    let kick = guest
        .run(&link, &["member", "kick", &moderator_id, "--json"])
        .failed(5);
    let error = kick.error();
    assert_eq!(error["kind"], "refused");
    assert_eq!(error["status"], "PERMISSION_DENIED");
    assert_eq!(error["missing_permissions"], json!(["KickMembers"]));
    let ban = guest
        .run(&link, &["member", "ban", &moderator_id])
        .failed(5);
    assert_eq!(ban.stdout, "");
    assert!(
        ban.stderr
            .contains("refused by the server: PERMISSION_DENIED")
    );
    assert!(ban.stderr.contains("missing permissions: BanMembers"));
    let audit = guest.run(&link, &["audit", "tail", "--json"]).failed(5);
    assert_eq!(
        audit.error()["missing_permissions"],
        json!(["ViewAuditLog"])
    );
    let role = guest
        .run(&link, &["role", "create", "Mine", "--json"])
        .failed(5);
    assert_eq!(role.error()["missing_permissions"], json!(["ManageRoles"]));

    // The moderator has them, but not over the owner: a hierarchy rule.
    let above = moderator
        .run(&link, &["member", "kick", &owner_id, "--json"])
        .failed(5);
    let error = above.error();
    assert_eq!(error["status"], "PERMISSION_DENIED");
    assert!(error["rule"].is_string(), "a rule refused: {error}");

    // A timeout needs a permission the role lost again.
    let timeout = moderator
        .run(&link, &["member", "timeout", &guest_id, "10m", "--json"])
        .failed(5);
    assert_eq!(
        timeout.error()["missing_permissions"],
        json!(["TimeoutMembers"])
    );
    owner
        .run(
            &link,
            &[
                "member",
                "timeout",
                &guest_id,
                "10m",
                "--reason",
                "cool down",
            ],
        )
        .ok();
    let shown = owner.json(&link, &["member", "show", &guest_id]);
    assert_ne!(shown["member"]["timeout_until_ms"], 0);
    owner
        .run(&link, &["member", "timeout", &guest_id, "off"])
        .ok();

    // The kick: the guest is out, and needs a code again.
    moderator
        .run(&link, &["member", "kick", &guest_id, "--reason", "bye"])
        .ok();
    let out = guest.run(&link, &["status", "--json"]).failed(3);
    assert_eq!(out.error()["refusal"], "JOIN_REQUIRED");

    // The ban: a new guest is banned, and stays out even with a code.
    let (banned, banned_id) = join(&server, &dir, &owner, "Troll");
    let ban = moderator.json(
        &link,
        &[
            "member",
            "ban",
            &banned_id,
            "--duration",
            "1h",
            "--reason",
            "spam",
        ],
    );
    let ban_id = text(&ban["ban"]["id"]);
    assert_eq!(ban["ban"]["user_id"], banned_id);
    assert_eq!(ban["ban"]["display_name"], "Troll");
    assert_eq!(ban["ban"]["reason"], "spam");
    assert_eq!(ban["ban"]["actor_id"], moderator_id);
    assert_ne!(ban["ban"]["expires_at_ms"], 0);
    let out = banned.run(&link, &["status", "--json"]).failed(3);
    assert_eq!(out.error()["refusal"], "BANNED");
    assert!(
        banned
            .run(&link, &["status"])
            .failed(3)
            .stderr
            .contains("banned until 20")
    );
    let bans = moderator.json(&link, &["ban", "list"]);
    assert_eq!(bans["bans"].as_array().map(Vec::len), Some(1));
    assert_eq!(bans["bans"][0]["id"], ban_id);
    assert_eq!(bans["reached_end"], true);
    let table = moderator.run(&link, &["ban", "list"]).ok().stdout;
    assert!(table.contains("Troll") && table.contains("spam"));

    // A ban by `ban add`, and lifting both.
    let (_, spammer_id) = join(&server, &dir, &owner, "Spammer");
    let second = owner.json(
        &link,
        &["ban", "add", "--member", &spammer_id, "--reason", "abuse"],
    );
    assert_eq!(second["ban"]["user_id"], spammer_id);
    assert_eq!(second["ban"]["expires_at_ms"], 0);
    owner
        .run(&link, &["ban", "remove", &text(&second["ban"]["id"])])
        .ok();
    moderator.run(&link, &["member", "unban", &ban_id]).ok();
    let bans = owner.json(&link, &["ban", "list", "--all"]);
    assert_eq!(bans["bans"], json!([]));

    // The role is taken away and deleted.
    owner
        .run(&link, &["role", "revoke", &role_id, &moderator_id])
        .ok();
    let revoked = moderator.run(&link, &["ban", "list", "--json"]).failed(5);
    assert_eq!(
        revoked.error()["missing_permissions"],
        json!(["BanMembers"])
    );
    owner.run(&link, &["role", "delete", &helper_id]).ok();

    // The audit log names the actor and the reasons.
    let log = owner.json(&link, &["audit", "tail", "--limit", "100"]);
    let entries = log["entries"].as_array().expect("a list");
    let entry = |action: &str| {
        entries
            .iter()
            .find(|entry| entry["action"] == action)
            .unwrap_or_else(|| panic!("no {action} in the log"))
    };
    let kicked = entry("member_kicked");
    assert_eq!(kicked["actor_id"], moderator_id);
    assert_eq!(kicked["reason"], "bye");
    assert_eq!(kicked["target"]["kind"], "member");
    assert_eq!(kicked["target"]["id"], guest_id);
    // Two bans were made: the moderator's and the owner's.
    let banned_entry = entries
        .iter()
        .find(|entry| entry["action"] == "member_banned" && entry["reason"] == "spam")
        .expect("the ban of the member is in the log");
    assert_eq!(banned_entry["actor_id"], moderator_id);
    assert_eq!(banned_entry["target"]["id"], banned_id);
    assert_eq!(entry("member_banned")["reason"], "abuse");
    assert_eq!(entry("member_banned")["actor_id"], owner_id);
    let assigned = entry("role_assigned");
    assert_eq!(assigned["actor_id"], owner_id);
    assert_eq!(assigned["reason"], "promote Jonas");
    assert!(
        entries
            .iter()
            .any(|entry| entry["action"] == "role_created" && entry["reason"] == "staff")
    );
    assert_eq!(entry("member_timed_out")["reason"], "cool down");
    assert_eq!(entry("ownership_claimed")["actor_id"], owner_id);
    // Newest first.
    let ids: Vec<u64> = entries
        .iter()
        .map(|entry| text(&entry["id"]).parse().expect("an id"))
        .collect();
    assert!(ids.windows(2).all(|pair| pair[0] > pair[1]));

    // Filtered and paged.
    let kicks = owner.json(&link, &["audit", "tail", "--action", "member_kicked"]);
    assert_eq!(kicks["entries"].as_array().map(Vec::len), Some(1));
    let by_moderator = owner.json(&link, &["audit", "tail", "--actor", &moderator_id]);
    assert!(
        by_moderator["entries"]
            .as_array()
            .expect("a list")
            .iter()
            .all(|entry| entry["actor_id"] == moderator_id)
    );
    let about_guest = owner.json(
        &link,
        &["audit", "tail", "--target", &format!("member:{guest_id}")],
    );
    assert!(
        about_guest["entries"]
            .as_array()
            .expect("a list")
            .iter()
            .all(|entry| entry["target"]["id"] == guest_id)
    );
    let page = owner.json(&link, &["audit", "tail", "--limit", "2"]);
    assert_eq!(page["entries"].as_array().map(Vec::len), Some(2));
    assert_eq!(page["reached_end"], false);
    let older = owner.json(
        &link,
        &[
            "audit",
            "tail",
            "--limit",
            "2",
            "--before",
            &text(&page["entries"][1]["id"]),
        ],
    );
    assert_eq!(older["entries"][0]["id"], text(&entries[2]["id"]));
    let recent = owner.json(&link, &["audit", "tail", "--since", "1h"]);
    assert_eq!(
        recent["entries"].as_array().map(Vec::len),
        Some(entries.len())
    );
    let none = owner.json(&link, &["audit", "tail", "--until", "1h"]);
    assert_eq!(none["entries"], json!([]));

    // The table names the actor by name, and the reason.
    let table = owner
        .run(&link, &["audit", "tail", "--action", "member_kicked"])
        .ok()
        .stdout;
    assert!(table.contains("Jonas ("), "the actor by name: {table}");
    assert!(table.contains("member_kicked") && table.contains("bye"));
}

#[test]
fn settings_join_codes_and_statistics() {
    let server = TestServer::start();
    let dir = TempDir::new("settings");
    let link = server.link();
    let (owner, owner_id) = owner_of(&server, &dir);

    // Settings shown.
    let shown = owner.json(&link, &["settings", "get"]);
    let revision = shown["settings"]["revision"].as_u64().expect("a revision");
    assert_eq!(shown["settings"]["join_policy"], "join_code");
    let one = owner.json(&link, &["settings", "get", "join_policy"]);
    assert_eq!(
        one,
        json!({"setting": {"key": "join_policy", "value": "join_code"}})
    );
    assert_eq!(
        owner
            .run(&link, &["settings", "get", "join_policy"])
            .ok()
            .stdout,
        "join_code\n"
    );
    let table = owner.run(&link, &["settings", "show"]).ok().stdout;
    assert!(
        table
            .lines()
            .any(|line| line.starts_with("max_message_chars"))
    );

    // Settings changed: several at once, with a reason.
    let changed = owner.json(
        &link,
        &[
            "settings",
            "set",
            "name",
            "Night Shift",
            "description",
            "after hours",
            "default_slow_mode_seconds",
            "10m",
            "max_members",
            "50",
            "show_last_seen",
            "true",
            "--reason",
            "rename",
        ],
    );
    assert_eq!(changed["settings"]["name"], "Night Shift");
    assert_eq!(changed["settings"]["description"], "after hours");
    assert_eq!(changed["settings"]["default_slow_mode_seconds"], 600);
    assert_eq!(changed["settings"]["max_members"], 50);
    assert_eq!(changed["settings"]["show_last_seen"], true);
    assert!(changed["settings"]["revision"].as_u64() > Some(revision));
    // A later run sees them.
    let again = owner.json(&link, &["settings", "get", "name"]);
    assert_eq!(again["setting"]["value"], "Night Shift");
    assert_eq!(
        owner.json(&link, &["status"])["server"]["name"],
        "Night Shift"
    );

    // A value the server refuses names the status.
    let invalid = owner
        .run(
            &link,
            &["settings", "set", "audit_retention_days", "1", "--json"],
        )
        .failed(5);
    assert_eq!(invalid.error()["status"], "INVALID");
    // A stale revision is a conflict.
    let stale = owner
        .run(
            &link,
            &[
                "settings",
                "set",
                "name",
                "Late",
                "--revision",
                "1",
                "--json",
            ],
        )
        .failed(5);
    assert_eq!(stale.error()["status"], "CONFLICT");

    // The restrictions on new members and the caps keep what is not named.
    let policy = owner.json(
        &link,
        &[
            "settings",
            "new-members",
            "--period",
            "10m",
            "--restricted",
            "AttachFiles",
        ],
    );
    assert_eq!(
        policy["settings"]["new_members"],
        json!({"period_ms": 600_000, "require_role": false, "restricted": ["AttachFiles"]})
    );
    let policy = owner.json(
        &link,
        &["settings", "new-members", "--require-role", "true"],
    );
    assert_eq!(
        policy["settings"]["new_members"],
        json!({"period_ms": 600_000, "require_role": true, "restricted": ["AttachFiles"]})
    );
    let caps = owner.json(
        &link,
        &["settings", "caps", "--cap", "max_video_height=1080"],
    );
    assert_eq!(caps["settings"]["limit_caps"]["max_video_height"], 1080);
    let caps = owner.json(&link, &["settings", "caps", "--cap", "max_video_fps=60"]);
    assert_eq!(caps["settings"]["limit_caps"]["max_video_height"], 1080);
    assert_eq!(caps["settings"]["limit_caps"]["max_video_fps"], 60);
    let caps = owner.json(
        &link,
        &["settings", "caps", "--cap", "max_video_height=none"],
    );
    assert_eq!(
        caps["settings"]["limit_caps"]["max_video_height"],
        Value::Null
    );

    // A join password from standard input, and the policy that asks for it.
    let set = owner
        .run_stdin(
            &link,
            &["settings", "password", "--stdin", "--json"],
            "correct horse\n",
        )
        .ok()
        .json();
    assert_eq!(set["settings"]["join_password_set"], true);
    owner
        .run(&link, &["settings", "set", "join_policy", "password"])
        .ok();
    let newcomer = Actor::new(&dir, "newcomer");
    let wrong = newcomer
        .run_stdin(&link, &["--password-stdin", "status", "--json"], "wrong\n")
        .failed(3);
    assert_eq!(wrong.error()["refusal"], "JOIN_REQUIRED");
    assert!(!wrong.stderr.contains("wrong\n") || wrong.stderr.contains("was not accepted"));
    let admitted = newcomer
        .run_stdin(
            &link,
            &[
                "--password-stdin",
                "--display-name",
                "Pia",
                "status",
                "--json",
            ],
            "correct horse\n",
        )
        .ok()
        .json();
    assert_eq!(admitted["session"]["name"], "Pia");
    assert_eq!(admitted["session"]["is_owner"], false);
    // The audit log records that the password changed, never the password.
    let log = owner
        .run(&link, &["audit", "tail", "--limit", "100", "--json"])
        .ok();
    assert!(!log.stdout.contains("correct horse"));
    assert!(log.stdout.contains("\"secret\":true"));
    owner
        .run(&link, &["settings", "set", "join_policy", "join_code"])
        .ok();

    // Join codes: created, listed, redeemed through a link, revoked.
    let created = owner.json(
        &link,
        &[
            "joincode",
            "create",
            "--label",
            "for Jonas",
            "--lifetime",
            "2d",
            "--reason",
            "invite",
        ],
    );
    let code = text(&created["code"]);
    let code_id = text(&created["join_code"]["id"]);
    assert_eq!(code.len(), 44, "an IPv4 address and a secret");
    assert!(code.starts_with('E'), "the version of the format");
    assert_eq!(created["join_code"]["label"], "for Jonas");
    assert_eq!(created["join_code"]["creator_id"], owner_id);
    assert_eq!(created["join_code"]["state"], "active");
    // The link is the same thing in another spelling: the address the
    // host configured, the port the server listens on, the hash of the
    // server's key and the secret.
    let whole = parties_identity::JoinLink::read(&code).expect("a join code");
    assert_eq!(whole.host().to_string(), "127.0.0.1");
    assert_eq!(whole.port(), server.address.port());
    assert!(whole.key_hash().matches(&server.key.public_key()));
    assert_eq!(text(&created["link"]), whole.to_uri().as_str());
    let human = owner.run(&link, &["joincode", "create"]).ok().stdout;
    assert!(human.starts_with("code "), "{human}");
    assert!(human.contains("link ") && human.contains("#h="));

    // The code is all a new person needs: it names the server, and its
    // secret admits. No link, no address, no key beside it.
    let jonas = Actor::new(&dir, "jonas");
    let status = jonas.json(&code, &["status"]);
    let jonas_id = text(&status["session"]["user_id"]);
    let listed = owner.json(&link, &["joincode", "list", "--include-inactive"]);
    let spent = listed["join_codes"]
        .as_array()
        .expect("a list")
        .iter()
        .find(|record| record["id"] == code_id)
        .expect("listed")
        .clone();
    assert_eq!(spent["state"], "spent");
    assert_eq!(spent["uses"], 1);
    assert_eq!(spent["redeemed_by"], json!([jonas_id]));
    // Only the active ones without the option.
    let active = owner.json(&link, &["joincode", "list"]);
    let active = active["join_codes"].as_array().expect("a list");
    assert!(active.iter().all(|record| record["state"] == "active"));
    assert!(!active.iter().any(|record| record["id"] == code_id));
    let unused = text(&active[0]["id"]);
    owner
        .run(
            &link,
            &["joincode", "revoke", &unused, "--reason", "not needed"],
        )
        .ok();
    let after = owner.json(
        &link,
        &[
            "joincode",
            "list",
            "--include-inactive",
            "--all",
            "--limit",
            "1",
        ],
    );
    let revoked = after["join_codes"]
        .as_array()
        .expect("a list")
        .iter()
        .find(|record| record["id"] == unused)
        .expect("listed")
        .clone();
    assert_eq!(revoked["state"], "revoked");
    assert_eq!(after["reached_end"], true);
    let table = owner
        .run(&link, &["joincode", "list", "--include-inactive"])
        .ok()
        .stdout;
    assert!(table.contains("for Jonas") && table.contains("spent") && table.contains("Mila ("));
    // A member may make a code of their own, and may not touch another's.
    let own = jonas.json(&link, &["joincode", "create"]);
    assert_eq!(own["join_code"]["creator_id"], jonas_id);
    let others = text(&owner.json(&link, &["joincode", "create"])["join_code"]["id"]);
    let refused = jonas
        .run(&link, &["joincode", "revoke", &others, "--json"])
        .failed(5);
    assert_eq!(refused.error()["kind"], "refused");
    let several = jonas
        .run(&link, &["joincode", "create", "--uses", "5", "--json"])
        .failed(5);
    assert_eq!(
        several.error()["missing_permissions"],
        json!(["ManageJoinCodes"])
    );

    // Statistics.
    let stats = owner.json(&link, &["stats"]);
    assert_eq!(stats["stats"]["members"], 3);
    assert!(stats["stats"]["sessions"].as_u64() >= Some(1));
    assert!(stats["stats"]["started_at_ms"].as_u64() > Some(0));
    let table = owner.run(&link, &["stats"]).ok().stdout;
    assert!(table.contains("members") && table.contains("host: port"));
    let refused = jonas.run(&link, &["stats", "--json"]).failed(5);
    assert_eq!(
        refused.error()["missing_permissions"],
        json!(["ManageServer"])
    );
}

#[test]
fn the_key_of_the_server_decides_before_anything_is_sent() {
    let server = TestServer::start();
    let dir = TempDir::new("trust");
    let link = server.link();
    let (owner, _) = owner_of(&server, &dir);
    let created = owner.json(&link, &["joincode", "create"]);
    let code = text(&created["code"]);
    let code_id = text(&created["join_code"]["id"]);

    // A join code with the wrong key, as someone who tampered with it or
    // took the party's place at its address would hand it on: refused
    // with the trust exit code, and its secret was not presented.
    let other = SigningKey::generate();
    let true_code = parties_identity::JoinLink::read(&code).expect("a join code");
    let wrong = parties_identity::JoinLink::new(
        true_code.host().clone(),
        true_code.port(),
        true_code.join_code().cloned(),
        other.public_key(),
    )
    .expect("a code")
    .to_code()
    .as_str()
    .to_owned();
    let visitor = Actor::new(&dir, "visitor");
    let refused = visitor.run(&wrong, &["status", "--json"]).failed(4);
    let error = refused.error();
    assert_eq!(error["kind"], "trust");
    assert_eq!(error["reason"], "not_the_named_key");
    assert_eq!(
        error["named_key_hash"],
        parties_identity::KeyHash::of(&other.public_key()).to_string()
    );
    assert_eq!(error["fingerprint"], server.key.fingerprint().to_string());
    let human = visitor.run(&wrong, &["status"]).failed(4);
    assert_eq!(human.stdout, "");
    assert!(
        human
            .stderr
            .contains("another key than the one the join code names"),
        "{}",
        human.stderr
    );
    assert!(human.stderr.contains("nothing was sent"));
    assert!(
        human
            .stderr
            .contains(&server.key.fingerprint().words().to_string())
    );
    assert!(!human.stderr.contains(&code), "the code is not printed");
    // Nothing was sent: the code is unused, and there is no new member.
    let listed = owner.json(&link, &["joincode", "list"]);
    assert_eq!(listed["join_codes"][0]["id"], code_id);
    assert_eq!(listed["join_codes"][0]["uses"], 0);
    assert_eq!(owner.json(&link, &["status"])["server"]["members"], 1);
    assert!(!std::path::Path::new(&visitor.known).exists());

    // No key at all: the six words are printed and the command refuses.
    let bare = server.bare();
    let unknown = owner.run(&bare, &["status"]).failed(4);
    assert_eq!(unknown.stdout, "");
    assert!(
        unknown
            .stderr
            .contains(&server.key.fingerprint().words().to_string())
    );
    assert!(
        unknown
            .stderr
            .contains(&server.key.fingerprint().to_string())
    );
    assert!(unknown.stderr.contains("--trust-on-first-use"));
    let error = owner.run(&bare, &["status", "--json"]).failed(4).error();
    assert_eq!(error["reason"], "unknown_key");
    assert_eq!(error["words"], server.key.fingerprint().words().to_string());
    assert!(
        !std::path::Path::new(&owner.known).exists(),
        "nothing was recorded"
    );

    // With --trust-on-first-use the key is trusted, recorded, and that is
    // said.
    let trusted = owner
        .run(&bare, &["status", "--json", "--trust-on-first-use"])
        .ok();
    assert!(trusted.stderr.contains("trusted the key"));
    assert!(
        trusted
            .stderr
            .contains(&server.key.fingerprint().words().to_string())
    );
    assert!(trusted.stderr.contains("recorded it in"));
    assert_eq!(trusted.json()["session"]["is_owner"], true);
    let record = std::fs::read_to_string(&owner.known).expect("the file of known servers");
    assert_eq!(
        record,
        format!("{} {}\n", server.address, server.key.public_key())
    );

    // From now on the address alone is enough, silently, and the record
    // does not grow.
    let pinned = owner.run(&bare, &["status", "--json"]).ok();
    assert_eq!(pinned.stderr, "");
    owner.run(&bare, &["status", "--trust-on-first-use"]).ok();
    assert_eq!(
        std::fs::read_to_string(&owner.known).expect("the file"),
        record
    );

    // A record with another key: the server is refused, with or without
    // --trust-on-first-use, and a link with the real key is a
    // contradiction.
    std::fs::write(
        &owner.known,
        format!("{} {}\n", server.address, other.public_key()),
    )
    .expect("written");
    for extra in [&[][..], &["--trust-on-first-use"][..]] {
        let mut args = vec!["status", "--json"];
        args.extend_from_slice(extra);
        let changed = owner.run(&bare, &args).failed(4);
        assert_eq!(changed.error()["reason"], "key_changed");
    }
    let contradiction = owner.run(&link, &["status", "--json"]).failed(4);
    assert_eq!(contradiction.error()["reason"], "link_contradicts_record");
    // Lines that are no records are skipped with a warning.
    std::fs::write(&owner.known, "garbage\n").expect("written");
    let warned = owner.run(&link, &["status", "--json"]).ok();
    assert!(warned.stderr.contains("warning") && warned.stderr.contains("line 1"));
}

#[test]
fn the_identity_comes_from_a_key_file_in_three_forms_or_from_a_client() {
    let server = TestServer::start();
    let dir = TempDir::new("identity");
    let link = server.link();
    let (owner, _) = owner_of(&server, &dir);

    // `identity show` prints the public half, never the key.
    let shown = run_with(
        &["--identity", &owner.key_file, "identity", "show", "--json"],
        "",
        &BTreeMap::new(),
        None,
    )
    .ok();
    assert_eq!(shown.json()["identity"]["public_key"], owner.public_key);
    let secret = std::fs::read_to_string(&owner.key_file).expect("the key file");
    assert_eq!(secret.trim().len(), 64);
    assert!(!shown.stdout.contains(secret.trim()));

    // The same key as 32 raw bytes signs in as the same member.
    let seed: Vec<u8> = (0..32)
        .map(|index| u8::from_str_radix(&secret[index * 2..index * 2 + 2], 16).expect("hex"))
        .collect();
    let raw = dir.file("raw.key");
    std::fs::write(&raw, &seed).expect("written");
    make_private(&raw);
    let as_raw = Actor {
        key_file: raw,
        known: dir.file("raw.known"),
        public_key: owner.public_key.clone(),
    };
    assert_eq!(as_raw.json(&link, &["status"])["session"]["is_owner"], true);

    // A recovery phrase is an identity of its own.
    let phrase = PhraseV2::from_entropy(&[0x5a; 16]).expect("a phrase");
    let words = dir.file("phrase.key");
    std::fs::write(&words, format!("{}\n", phrase.expose().as_str())).expect("written");
    make_private(&words);
    let shown = run_with(
        &["--identity", &words, "identity", "show", "--json"],
        "",
        &BTreeMap::new(),
        None,
    )
    .ok();
    assert_eq!(
        shown.json()["identity"]["public_key"],
        phrase.signing_key().public_key().to_string()
    );

    // A file that is no key, and one that is not there: exit code 1, and
    // nothing of the file is printed.
    let bad = dir.file("bad.key");
    std::fs::write(&bad, "hunter2 hunter2\n").expect("written");
    make_private(&bad);
    let as_bad = Actor {
        key_file: bad,
        known: dir.file("bad.known"),
        public_key: String::new(),
    };
    let refused = as_bad.run(&link, &["status", "--json"]).failed(1);
    assert_eq!(refused.error()["kind"], "local");
    assert!(refused.stderr.contains("bad.key") && !refused.stderr.contains("hunter2"));
    let missing = Actor {
        key_file: dir.file("missing.key"),
        known: dir.file("missing.known"),
        public_key: String::new(),
    };
    missing.run(&link, &["status"]).failed(1);
    // `identity new` does not replace a file.
    let again = run_with(
        &["identity", "new", &owner.key_file],
        "",
        &BTreeMap::new(),
        None,
    )
    .failed(1);
    assert!(again.stderr.contains("owner.key"));
    assert_eq!(
        std::fs::read_to_string(&owner.key_file).expect("the file"),
        secret
    );

    // The data directory of a desktop client: its database, and its key in
    // the keystore (one in memory here: the keystore of the operating
    // system is the user's).
    let client = dir.path().join("client");
    std::fs::create_dir_all(&client).expect("a directory");
    let keystore = Arc::new(MemoryKeystore::new());
    let client_phrase = PhraseV2::from_entropy(&[0x33; 16]).expect("a phrase");
    let client_key = client_phrase.signing_key().public_key().to_string();
    {
        let mut store = Store::open(client.join(DATABASE_FILE_NAME)).expect("a client database");
        store
            .add_key(
                &*keystore,
                NewKey::Device {
                    secret: &IdentitySecret::from_phrase(client_phrase),
                    label: "This device",
                },
                Timestamp::now(),
            )
            .expect("the identity is stored");
    }
    let keystore: Arc<dyn Keystore> = keystore;
    let client_dir = client.to_str().expect("text").to_owned();
    let shown = run_with(
        &["--client-data", &client_dir, "identity", "show", "--json"],
        "",
        &BTreeMap::new(),
        Some(Arc::clone(&keystore)),
    )
    .ok();
    assert_eq!(shown.json()["identity"]["public_key"], client_key);
    // It joins with a code, and the client database keeps the pin: the
    // next run needs no key in the link.
    let code = text(&owner.json(&link, &["joincode", "create"])["code"]);
    let joined = run_with(
        &[
            "--client-data",
            &client_dir,
            "--server",
            &code,
            "--display-name",
            "Desk",
            "status",
            "--json",
        ],
        "",
        &BTreeMap::new(),
        Some(Arc::clone(&keystore)),
    )
    .ok();
    assert_eq!(joined.json()["session"]["name"], "Desk");
    let pinned = run_with(
        &[
            "--client-data",
            &client_dir,
            "--server",
            &server.bare(),
            "status",
            "--json",
        ],
        "",
        &BTreeMap::new(),
        Some(Arc::clone(&keystore)),
    )
    .ok();
    assert_eq!(pinned.json()["session"]["name"], "Desk");
    // Without a keystore, and with a directory that is no client's.
    let no_keystore = run_with(
        &["--client-data", &client_dir, "--server", &link, "status"],
        "",
        &BTreeMap::new(),
        None,
    )
    .failed(1);
    assert!(no_keystore.stderr.contains("keystore"));
    let empty = dir.path().join("empty");
    std::fs::create_dir_all(&empty).expect("a directory");
    let not_a_client = run_with(
        &[
            "--client-data",
            empty.to_str().expect("text"),
            "--server",
            &link,
            "status",
        ],
        "",
        &BTreeMap::new(),
        Some(keystore),
    )
    .failed(1);
    assert!(
        not_a_client
            .stderr
            .contains("not the data directory of a client")
    );
    assert!(!empty.join(DATABASE_FILE_NAME).exists(), "nothing was made");
}

#[cfg(unix)]
fn make_private(path: &str) {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).expect("chmod");
}

#[cfg(not(unix))]
fn make_private(_: &str) {}

#[test]
fn secrets_come_from_the_environment_a_file_or_standard_input() {
    let server = TestServer::start();
    let dir = TempDir::new("secrets");
    let link = server.link();

    // The first join code from the environment, where it names the
    // server too: no `--server` is given at all.
    let owner = Actor::new(&dir, "owner");
    let env = BTreeMap::from([
        ("PARTIESCTL_IDENTITY", owner.key_file.clone()),
        ("PARTIESCTL_KNOWN_SERVERS", owner.known.clone()),
        ("PARTIESCTL_JOIN_CODE", server.first_code.clone()),
    ]);
    let joined = run_with(&["status", "--json"], "", &env, None).ok();
    assert_eq!(joined.json()["session"]["is_owner"], true);
    // The owner needs no credential from then on; the spent one in the
    // environment still says where the server is.
    run_with(&["status"], "", &env, None).ok();
    let code = text(&owner.json(&link, &["joincode", "create"])["code"]);

    // The join code from the environment.
    let member = Actor::new(&dir, "member");
    let env = BTreeMap::from([
        ("PARTIESCTL_SERVER", link.clone()),
        ("PARTIESCTL_IDENTITY", member.key_file.clone()),
        ("PARTIESCTL_KNOWN_SERVERS", member.known.clone()),
        ("PARTIESCTL_JOIN_CODE", code.clone()),
    ]);
    let joined = run_with(&["status", "--json"], "", &env, None).ok();
    assert_eq!(joined.json()["session"]["is_owner"], false);
    // A member needs no credential; a stale one in the environment is
    // ignored by the server.
    run_with(&["status"], "", &env, None).ok();

    // Standard input that holds no secret, or a wrong one: exit code 2,
    // and nothing is repeated.
    let empty = owner
        .run_stdin(&link, &["--join-code-stdin", "status"], "")
        .failed(2);
    assert!(empty.stderr.contains("nothing to read"));
    let not_a_code = owner
        .run_stdin(
            &link,
            &["--join-code-stdin", "status"],
            "NOTACODE-TOO-LONG\n",
        )
        .failed(2);
    assert!(not_a_code.stderr.contains("not a join code"));
    assert!(!not_a_code.stderr.contains("NOTACODE"));
    // A typing mistake in a code is told as that, before anything is
    // sent: the last character of a true code, changed.
    let last = if code.ends_with('A') { "B" } else { "A" };
    let mistyped = format!("{}{last}", &code[..code.len() - 1]);
    for run in [
        owner.run_stdin(
            &link,
            &["--join-code-stdin", "status"],
            &format!("{mistyped}\n"),
        ),
        owner.run(&mistyped, &["status"]),
    ] {
        let run = run.failed(2);
        assert!(run.stderr.contains("typing mistake"), "{}", run.stderr);
        assert!(!run.stderr.contains(&mistyped[..11]));
    }
    // Ten characters are no join code, and are not repeated.
    let short = owner
        .run_stdin(&link, &["--join-code-stdin", "status"], "7KQ2M-9X01T\n")
        .failed(2);
    assert!(short.stderr.contains("not a join code"), "{}", short.stderr);
    assert!(!short.stderr.contains("7KQ2M"));
    // A code that only says where the server is admits nobody: it is a
    // server, not a join credential.
    let bare = parties_identity::JoinLink::read(&link)
        .expect("a link")
        .to_code();
    let no_secret = owner
        .run_stdin(
            &link,
            &["--join-code-stdin", "status"],
            &format!("{}\n", bare.as_str()),
        )
        .failed(2);
    assert!(no_secret.stderr.contains("holds no secret"));
    owner.run(&bare, &["status"]).ok();
    // `--server` beside a join code says where to connect; a key in it
    // that is not the key of the code is a contradiction.
    let other = format!(
        "parties://{}#h={}",
        server.address,
        parties_identity::KeyHash::of(&SigningKey::from_seed(&[9; 32]).public_key())
    );
    let contradiction = Actor::new(&dir, "other")
        .run_stdin(
            &other,
            &["--join-code-stdin", "status"],
            &format!("{code}\n"),
        )
        .failed(2);
    assert!(contradiction.stderr.contains("another server key"));
    let no_password = owner
        .run_stdin(&link, &["settings", "password", "--stdin"], "\n")
        .failed(2);
    assert!(no_password.stderr.contains("nothing to read"));
    // A password from a file.
    let password_file = dir.file("password.txt");
    std::fs::write(&password_file, "open sesame\n").expect("written");
    let set = owner.json(&link, &["settings", "password", "--file", &password_file]);
    assert_eq!(set["settings"]["join_password_set"], true);
}

#[test]
fn what_cannot_be_reached_or_is_not_there_yet_has_the_connect_exit_code() {
    let dir = TempDir::new("unreachable");
    let actor = Actor::new(&dir, "nobody");
    // A port nothing listens on.
    let socket = std::net::UdpSocket::bind("127.0.0.1:0").expect("a socket");
    let address = socket.local_addr().expect("an address").to_string();
    drop(socket);
    let unreachable = run_with(
        &[
            "--server",
            &address,
            "--identity",
            &actor.key_file,
            "--known-servers",
            &actor.known,
            "--timeout",
            "1s",
            "status",
            "--json",
        ],
        "",
        &BTreeMap::new(),
        None,
    )
    .failed(3);
    let error = unreachable.error();
    assert_eq!(error["kind"], "connect");
    assert_eq!(error["refusal"], Value::Null);

    // A name that does not resolve.
    let unresolved = run_with(
        &[
            "--server",
            "no-such-host.invalid",
            "--identity",
            &actor.key_file,
            "--known-servers",
            &actor.known,
            "--timeout",
            "5s",
            "status",
        ],
        "",
        &BTreeMap::new(),
        None,
    )
    .failed(3);
    assert!(unresolved.stderr.contains("could not connect"));

    // --local on a data directory no server runs on: nothing to connect
    // to. (What --local does with a running server is in `tests/local.rs`.)
    let empty = dir.file("no-server-here");
    std::fs::create_dir_all(&empty).expect("a directory");
    let local = run_with(
        &[
            "--local",
            "--server-data",
            &empty,
            "--identity",
            &actor.key_file,
            "status",
            "--json",
        ],
        "",
        &BTreeMap::new(),
        None,
    )
    .failed(3);
    assert_eq!(local.error()["reason"], "local_unavailable");
}

#[test]
fn the_local_commands_need_no_server() {
    let listed = run_with(&["permissions", "--json"], "", &BTreeMap::new(), None)
        .ok()
        .json();
    let permissions = listed["permissions"].as_array().expect("a list");
    assert_eq!(permissions.len(), parties_perm::CATALOGUE.len());
    assert_eq!(permissions[0]["name"], "ViewChannel");
    assert_eq!(permissions[0]["scope"], "channel");
    let table = run_with(&["permissions"], "", &BTreeMap::new(), None)
        .ok()
        .stdout;
    assert!(table.starts_with("NAME"));
    assert!(table.contains("Administrator"));

    // Help goes to standard output with the exit code 0; a mistake to
    // standard error with 2.
    let help = run_with(&["member", "ban", "--help"], "", &BTreeMap::new(), None).ok();
    assert!(help.stdout.contains("Usage: partiesctl member ban"));
    assert_eq!(help.stderr, "");
    let mistake = run_with(&["member", "ban"], "", &BTreeMap::new(), None).failed(2);
    assert_eq!(mistake.stdout, "");
    assert!(mistake.stderr.contains("required"));
}
