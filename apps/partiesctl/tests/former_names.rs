//! The tables name people who are no longer members
//! (`docs/architecture/03-protocol-v2.md` section 5.6, "Former members").

mod support;

use support::{TempDir, TestServer, join, owner_of, text};

#[test]
fn the_audit_log_bans_and_join_codes_name_who_is_gone() {
    let server = TestServer::start();
    let dir = TempDir::new("former-names");
    let link = server.link();
    let (owner, _) = owner_of(&server, &dir);
    let role = owner.json(
        &link,
        &[
            "role",
            "create",
            "Moderator",
            "--permissions",
            "BanMembers,CreateJoinCodes",
        ],
    );
    let (ada, ada_id) = join(&server, &dir, &owner, "Ada");
    let role_id = text(&role["role"]["id"]);
    owner
        .run(&link, &["role", "assign", &role_id, &ada_id])
        .ok();
    let (_, bob_id) = join(&server, &dir, &owner, "Bob");
    ada.run(&link, &["member", "ban", &bob_id]).ok();
    ada.run(&link, &["joincode", "create", "--label", "hers"])
        .ok();
    owner.run(&link, &["member", "kick", &ada_id]).ok();

    // Every run signs in anew and has never seen her.
    let named = format!("Ada ({ada_id})");
    for command in [
        &["audit", "tail", "--action", "member_banned"][..],
        &["ban", "list"],
        &["joincode", "list", "--all", "--include-inactive"],
    ] {
        let table = owner.run(&link, command).ok().stdout;
        assert!(table.contains(&named), "{command:?}:\n{table}");
    }
}
