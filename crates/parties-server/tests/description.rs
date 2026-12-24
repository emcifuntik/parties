//! The description of a server with several lines: what is kept, told to
//! the members and written into the audit log, and what is refused
//! (`docs/architecture/03-protocol-v2.md` section 9, "Text").

mod common;

use common::{Client, Harness};
use parties_proto::v2::{self, StatusCode, client_frame::Body};
use parties_server::audit::AuditAction;

fn describe(h: &Harness, description: &str) -> Body {
    Body::UpdateServerSettings(v2::UpdateServerSettings {
        base_revision: h.durable().settings.revision,
        description: Some(description.to_owned()),
        ..Default::default()
    })
}

fn told(h: &Harness, client: Client) -> String {
    h.mirror(client).settings.description.clone()
}

#[test]
fn a_description_of_several_lines_is_kept_and_told() {
    let (mut h, owner) = Harness::open();
    let member = h.join(2, "Ada");
    let body = describe(&h, "Games\r\nand talk\r\rFriends only\n");
    h.ok(owner, body);
    let kept = "Games\nand talk\n\nFriends only";
    assert_eq!(h.durable().settings.description, kept);
    assert_eq!(told(&h, member), kept);
    let entry = h.world.storage().audit_log(1).expect("audit log").remove(0);
    assert_eq!(entry.action, AuditAction::ServerUpdated);
    let change = &entry.changes[0];
    assert_eq!((&*change.field, &*change.after), ("description", kept));

    // The same with other line breaks is no other description.
    let revision = h.durable().settings.revision;
    let body = describe(&h, "Games\nand talk\n\nFriends only");
    h.ok(owner, body);
    assert_eq!(h.durable().settings.revision, revision);

    let h = h.restart();
    assert_eq!(h.durable().settings.description, kept);
}

#[test]
fn too_many_lines_and_other_control_characters_are_refused() {
    let (mut h, owner) = Harness::open();
    let body = describe(&h, "Games\nand talk");
    h.ok(owner, body);
    for (refused, why) in [
        (vec!["x"; 33].join("\n"), "33 lines"),
        ("Games\tand talk".to_owned(), "U+0009"),
        ("Games\u{2028}and talk".to_owned(), "U+2028"),
    ] {
        let body = describe(&h, &refused);
        let status = h.refused(owner, body, StatusCode::Invalid);
        assert!(
            status.message.starts_with("description: ") && status.message.contains(why),
            "{}",
            status.message
        );
        assert_eq!(h.durable().settings.description, "Games\nand talk");
    }
    // The name of the server stays on one line.
    let name = Body::UpdateServerSettings(v2::UpdateServerSettings {
        base_revision: h.durable().settings.revision,
        name: Some("Night\nShift".to_owned()),
        ..Default::default()
    });
    h.refused(owner, name, StatusCode::Invalid);
}
