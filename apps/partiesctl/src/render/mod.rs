//! From a result to the text that is printed: pure functions, one per
//! form.
//!
//! | Module | Form |
//! |---|---|
//! | [`table`] | What a person reads: tables and lists of fields |
//! | [`json`] | What a script reads: one JSON object on one line, with a stable shape |

pub mod json;
pub mod table;

use parties_proto::v2;

use crate::output::{Names, Output};

/// The field of the change that marks an audit entry as an action of a
/// local session (`docs/architecture/07-server-management.md` sections 6
/// and 7.1): the server writes it as the entry's first change.
pub const LOCAL_ORIGIN_FIELD: &str = "origin";

/// The value of that change.
pub const LOCAL_ORIGIN: &str = "local";

/// Whether an audit entry records an action of a local session
/// (`partiesctl --local`): its first change is the server's mark. The wire
/// entry has no field of its own for it.
#[must_use]
pub fn is_local_action(entry: &v2::AuditEntry) -> bool {
    entry.changes.first().is_some_and(|change| {
        change.field == LOCAL_ORIGIN_FIELD
            && change.after == LOCAL_ORIGIN
            && change.before.is_empty()
            && !change.secret
    })
}

/// The text of a result in the form the command line asked for.
#[must_use]
pub fn render(output: &Output, names: &Names, as_json: bool) -> String {
    if as_json {
        json::line(&json::output(output))
    } else {
        table::output(output, names)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn change(field: &str, before: &str, after: &str) -> v2::AuditChange {
        v2::AuditChange {
            field: field.to_owned(),
            before: before.to_owned(),
            after: after.to_owned(),
            secret: false,
        }
    }

    fn entry(changes: Vec<v2::AuditChange>) -> v2::AuditEntry {
        v2::AuditEntry {
            id: 1,
            actor_id: 7,
            action: v2::AuditAction::ChannelCreated as i32,
            changes,
            reason: "from the console".to_owned(),
            ..v2::AuditEntry::default()
        }
    }

    #[test]
    fn the_mark_is_the_one_the_server_writes() {
        assert_eq!(
            LOCAL_ORIGIN_FIELD,
            parties_server::audit::LOCAL_ORIGIN_FIELD
        );
        assert_eq!(LOCAL_ORIGIN, parties_server::audit::LOCAL_ORIGIN);
        // An entry the server marked is read as marked here.
        let mut marked = parties_server::audit::AuditEntry {
            id: parties_proto::ids::AuditEntryId(1),
            actor: Some(parties_perm::UserId(7)),
            action: parties_server::audit::AuditAction::ChannelCreated,
            target: parties_server::audit::AuditTarget::Server,
            target_name: String::new(),
            changes: Vec::new(),
            reason: String::new(),
        };
        assert!(!is_local_action(&marked.to_wire()));
        marked.mark_local();
        assert!(is_local_action(&marked.to_wire()));
    }

    #[test]
    fn only_the_first_change_marks_a_local_action() {
        assert!(is_local_action(&entry(vec![change("origin", "", "local")])));
        assert!(is_local_action(&entry(vec![
            change("origin", "", "local"),
            change("name", "", "ops"),
        ])));
        for other in [
            Vec::new(),
            vec![change("name", "", "ops")],
            // A change of a field that happens to be called so, later in
            // the list or with a value before, is a change.
            vec![change("name", "", "ops"), change("origin", "", "local")],
            vec![change("origin", "remote", "local")],
            vec![change("origin", "", "elsewhere")],
        ] {
            assert!(!is_local_action(&entry(other)));
        }
    }

    #[test]
    fn a_local_action_has_its_column_and_its_field() {
        let local = entry(vec![
            change("origin", "", "local"),
            change("name", "", "ops"),
        ]);
        let plain = entry(vec![change("name", "", "ops")]);
        let output = Output::Audit {
            entries: vec![local, plain],
            reached_end: true,
        };
        let names = Names::default();

        let table = render(&output, &names, false);
        let lines: Vec<&str> = table.lines().collect();
        let column = lines[0].find("LOCAL").expect("the column");
        assert!(lines[1][column..].starts_with("local"), "{table}");
        assert!(lines[2][column..].starts_with('-'), "{table}");
        // The mark is the column, not one more change.
        assert!(!lines[1].contains("origin"), "{table}");
        assert!(lines[1].contains("name: - -> ops"), "{table}");
        assert!(lines[2].contains("name: - -> ops"), "{table}");

        let json: serde_json::Value =
            serde_json::from_str(&render(&output, &names, true)).expect("JSON");
        assert_eq!(json["entries"][0]["local"], true);
        assert_eq!(json["entries"][1]["local"], false);
        // The changes are what the server sent, mark included.
        assert_eq!(json["entries"][0]["changes"][0]["field"], "origin");
        assert_eq!(json["entries"][0]["changes"][1]["field"], "name");
    }
}
