//! A server's description may have several lines; a listing shows it on one
//! (`docs/architecture/03-protocol-v2.md` section 9, "Text").

mod support;

use support::{TempDir, TestServer, owner_of};

#[test]
fn a_description_of_several_lines_stays_on_its_line_of_a_listing() {
    const SHOWN: &str = "Games\\nand talk";
    let server = TestServer::start();
    let dir = TempDir::new("description");
    let link = server.link();
    let (owner, _) = owner_of(&server, &dir);
    let set = ["settings", "set", "description", "Games\r\nand talk"];
    let changed = owner.json(&link, &set);
    assert_eq!(changed["settings"]["description"], "Games\nand talk");

    let table = |args: &[&str]| owner.run(&link, args).ok().stdout;
    let shown = table(&["settings", "show"]);
    let row = shown
        .lines()
        .find(|line| line.starts_with("description"))
        .expect("a row of the description");
    assert!(row.ends_with(SHOWN), "{row}");
    assert_eq!(
        table(&["settings", "get", "description"]),
        format!("{SHOWN}\n")
    );

    // The audit log: the header and the row of this change.
    let audit = table(&["audit", "tail", "--action", "server_updated"]);
    assert_eq!(audit.lines().count(), 2, "{audit}");
    assert!(audit.contains(SHOWN), "{audit}");
}
