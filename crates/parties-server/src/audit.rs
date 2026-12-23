//! The audit log (`docs/architecture/07-server-management.md` section 6).
//!
//! Every administrative request that is carried out writes one entry, in the
//! transaction that makes its change: there is no change without its entry
//! and no entry without its change. A request that is refused writes none.
//! Automatic actions, such as the end of a timeout, and actions of the host
//! have no actor.
//!
//! An action of a local session (`partiesctl --local`, [`crate::local`])
//! names the member the session signed in as, like any other, and is told
//! apart from that member's own actions by its first change: the field
//! [`LOCAL_ORIGIN_FIELD`] with the value [`LOCAL_ORIGIN`]
//! ([`AuditEntry::mark_local`], [`AuditEntry::is_local`]). The wire schema
//! has no field of its own for where an action came from, and the list of
//! changes is what every reader of the log is shown.
//!
//! What an entry records is the wire schema's: the action is a
//! `parties_proto::v2::AuditAction` and the target one of its
//! `AuditTargetKind`s, so that `FetchAuditLog` sends entries as they are
//! stored. This module adds what the server needs to write them: the target
//! as a typed value with the name it had, and a collector of changes that
//! applies the bounds of the schema (16 changes, 256 characters a value) and
//! never takes a secret by value.
//!
//! No request edits or deletes an entry. The retention setting of the
//! server removes entries by age, never one by one.

use parties_perm::{ChannelId, RoleId, UserId};
use parties_proto::ids::{AuditEntryId, JoinCodeId, MessageId};
use parties_proto::limits::{MAX_AUDIT_CHANGES, MAX_AUDIT_VALUE_CHARS};
use parties_proto::v2;

pub use parties_proto::v2::AuditAction;

use crate::ids::BanId;

/// What an audit entry is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AuditTarget {
    /// The server itself: its settings, the order of its roles or channels.
    Server,
    /// A channel or a category.
    Channel(ChannelId),
    /// A role.
    Role(RoleId),
    /// A member.
    Member(UserId),
    /// A chat message.
    Message(MessageId),
    /// A join code. Its identifier, never the code.
    JoinCode(JoinCodeId),
    /// A ban.
    Ban(BanId),
}

impl AuditTarget {
    /// The kind as the wire names it, and the identifier; 0 for the server.
    #[must_use]
    pub const fn to_wire(self) -> (v2::AuditTargetKind, u64) {
        match self {
            Self::Server => (v2::AuditTargetKind::Server, 0),
            Self::Channel(id) => (v2::AuditTargetKind::Channel, id.0),
            Self::Role(id) => (v2::AuditTargetKind::Role, id.0),
            Self::Member(id) => (v2::AuditTargetKind::Member, id.0),
            Self::Message(id) => (v2::AuditTargetKind::Message, id.0),
            Self::JoinCode(id) => (v2::AuditTargetKind::JoinCode, id.0),
            Self::Ban(id) => (v2::AuditTargetKind::Ban, id.0),
        }
    }

    /// Reads a stored or transmitted target. `None` for the unspecified
    /// kind and for one this version does not know.
    #[must_use]
    pub fn from_wire(kind: i32, id: u64) -> Option<Self> {
        Some(match v2::AuditTargetKind::try_from(kind).ok()? {
            v2::AuditTargetKind::Server => Self::Server,
            v2::AuditTargetKind::Channel => Self::Channel(ChannelId(id)),
            v2::AuditTargetKind::Role => Self::Role(RoleId(id)),
            v2::AuditTargetKind::Member => Self::Member(UserId(id)),
            v2::AuditTargetKind::Message => Self::Message(MessageId(id)),
            v2::AuditTargetKind::JoinCode => Self::JoinCode(JoinCodeId(id)),
            v2::AuditTargetKind::Ban => Self::Ban(BanId(id)),
            v2::AuditTargetKind::Unspecified => return None,
        })
    }
}

/// One changed value of an audit entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuditChange {
    /// The name of the field in the wire schema, for example `name` or
    /// `permissions`.
    pub field: String,
    /// The value before, as text; empty when there was none.
    pub before: String,
    /// The value after, as text; empty when there is none.
    pub after: String,
    /// The value is a secret: the entry records that it changed, and both
    /// values are empty.
    pub secret: bool,
}

/// A value of an audit entry, cut to the length the schema allows.
fn cut(value: &str) -> String {
    value.chars().take(MAX_AUDIT_VALUE_CHARS).collect()
}

/// The changes of one audit entry, collected while a request is checked.
/// An entry lists at most [`MAX_AUDIT_CHANGES`] of them; what comes after
/// is not recorded.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AuditChanges(Vec<AuditChange>);

impl AuditChanges {
    /// No change yet.
    #[must_use]
    pub const fn new() -> Self {
        Self(Vec::new())
    }

    fn push(&mut self, field: &str, before: &str, after: &str, secret: bool) {
        if self.0.len() < MAX_AUDIT_CHANGES {
            self.0.push(AuditChange {
                field: field.to_owned(),
                before: cut(before),
                after: cut(after),
                secret,
            });
        }
    }

    /// Records a value that was set where there was none before.
    pub fn set(&mut self, field: &str, after: impl ToString) {
        self.push(field, "", &after.to_string(), false);
    }

    /// Records a value that was removed.
    pub fn removed(&mut self, field: &str, before: impl ToString) {
        self.push(field, &before.to_string(), "", false);
    }

    /// Records a change, unless the two values are equal.
    pub fn change<T: ToString + PartialEq>(&mut self, field: &str, before: &T, after: &T) {
        if before != after {
            self.push(field, &before.to_string(), &after.to_string(), false);
        }
    }

    /// Records that a secret changed, without either value.
    pub fn secret(&mut self, field: &str) {
        self.push(field, "", "", true);
    }

    /// Whether nothing was recorded.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The recorded changes.
    #[must_use]
    pub fn into_vec(self) -> Vec<AuditChange> {
        self.0
    }
}

/// The field of the change that marks an action of a local session.
pub const LOCAL_ORIGIN_FIELD: &str = "origin";

/// The value of that change.
pub const LOCAL_ORIGIN: &str = "local";

/// One entry of the audit log.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuditEntry {
    /// The identifier. It is time-sortable, so it also says when the entry
    /// was written.
    pub id: AuditEntryId,
    /// Who acted; `None` for the server itself and for the host.
    pub actor: Option<UserId>,
    /// What was done.
    pub action: AuditAction,
    /// What it was done to.
    pub target: AuditTarget,
    /// The name the target had when the entry was written, so that the
    /// entry still reads after the target is gone. Empty for a message and
    /// for the server.
    pub target_name: String,
    /// The values that changed.
    pub changes: Vec<AuditChange>,
    /// The reason the actor gave; may be empty.
    pub reason: String,
}

impl AuditEntry {
    /// Marks the entry as an action of a local session: the mark becomes
    /// its first change, so that the bound on the number of changes never
    /// cuts it off.
    pub fn mark_local(&mut self) {
        if self.is_local() {
            return;
        }
        self.changes.insert(
            0,
            AuditChange {
                field: LOCAL_ORIGIN_FIELD.to_owned(),
                before: String::new(),
                after: LOCAL_ORIGIN.to_owned(),
                secret: false,
            },
        );
        self.changes.truncate(MAX_AUDIT_CHANGES);
    }

    /// Whether the entry records an action of a local session.
    #[must_use]
    pub fn is_local(&self) -> bool {
        self.changes.first().is_some_and(|change| {
            change.field == LOCAL_ORIGIN_FIELD
                && change.after == LOCAL_ORIGIN
                && change.before.is_empty()
        })
    }

    /// The entry as `FetchAuditLog` sends it.
    #[must_use]
    pub fn to_wire(&self) -> v2::AuditEntry {
        let (kind, id) = self.target.to_wire();
        v2::AuditEntry {
            id: self.id.0,
            actor_id: self.actor.map_or(0, |actor| actor.0),
            action: self.action as i32,
            target: Some(v2::AuditTarget {
                kind: kind as i32,
                id,
                name: self.target_name.clone(),
            }),
            changes: self
                .changes
                .iter()
                .map(|change| v2::AuditChange {
                    field: change.field.clone(),
                    before: change.before.clone(),
                    after: change.after.clone(),
                    secret: change.secret,
                })
                .collect(),
            reason: self.reason.clone(),
        }
    }
}

/// The changes of an entry as the JSON text the database stores.
#[must_use]
pub fn changes_to_json(changes: &[AuditChange]) -> String {
    let list: Vec<serde_json::Value> = changes
        .iter()
        .map(|change| {
            let mut object = serde_json::Map::new();
            object.insert("field".to_owned(), change.field.as_str().into());
            object.insert("before".to_owned(), change.before.as_str().into());
            object.insert("after".to_owned(), change.after.as_str().into());
            if change.secret {
                object.insert("secret".to_owned(), true.into());
            }
            serde_json::Value::Object(object)
        })
        .collect();
    serde_json::Value::Array(list).to_string()
}

/// Reads [`changes_to_json`] back. `None` when the text is not a list of
/// such objects.
#[must_use]
pub fn changes_from_json(text: &str) -> Option<Vec<AuditChange>> {
    let value: serde_json::Value = serde_json::from_str(text).ok()?;
    value
        .as_array()?
        .iter()
        .map(|entry| {
            let text = |name: &str| Some(entry.get(name)?.as_str()?.to_owned());
            Some(AuditChange {
                field: text("field")?,
                before: text("before")?,
                after: text("after")?,
                secret: entry
                    .get("secret")
                    .and_then(serde_json::Value::as_bool)
                    .unwrap_or(false),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn targets_round_trip_through_their_wire_form() {
        for target in [
            AuditTarget::Server,
            AuditTarget::Channel(ChannelId(3)),
            AuditTarget::Role(RoleId(4)),
            AuditTarget::Member(UserId(5)),
            AuditTarget::Message(MessageId(8)),
            AuditTarget::JoinCode(JoinCodeId(6)),
            AuditTarget::Ban(BanId(7)),
        ] {
            let (kind, id) = target.to_wire();
            assert_eq!(AuditTarget::from_wire(kind as i32, id), Some(target));
        }
        assert_eq!(AuditTarget::from_wire(0, 1), None);
        assert_eq!(AuditTarget::from_wire(99, 1), None);
    }

    #[test]
    fn changes_round_trip_and_equal_values_are_not_recorded() {
        let mut changes = AuditChanges::new();
        changes.change("name", &"a \"quoted\" name", &"b");
        changes.change("color", &7, &7);
        changes.set("role", 12);
        changes.removed("topic", "old");
        changes.secret("join_password");
        let changes = changes.into_vec();
        assert_eq!(changes.len(), 4);
        assert!(changes[3].secret);
        assert!(changes[3].before.is_empty() && changes[3].after.is_empty());
        let text = changes_to_json(&changes);
        assert_eq!(changes_from_json(&text), Some(changes));
        assert_eq!(changes_from_json("{}"), None);
        assert_eq!(changes_from_json(r#"[{"field":1}]"#), None);
    }

    #[test]
    fn the_mark_of_a_local_action_comes_first_and_survives_the_bound() {
        let mut changes = AuditChanges::new();
        for index in 0..40 {
            changes.set(&format!("field{index}"), index);
        }
        let mut entry = AuditEntry {
            id: AuditEntryId(1),
            actor: Some(UserId(5)),
            action: AuditAction::ServerUpdated,
            target: AuditTarget::Server,
            target_name: String::new(),
            changes: changes.into_vec(),
            reason: String::new(),
        };
        assert!(!entry.is_local());
        entry.mark_local();
        entry.mark_local();
        assert!(entry.is_local());
        assert_eq!(entry.changes.len(), MAX_AUDIT_CHANGES);
        assert_eq!(entry.changes[0].field, LOCAL_ORIGIN_FIELD);
        assert_eq!(entry.changes[0].after, LOCAL_ORIGIN);
        assert_eq!(entry.changes[1].field, "field0");
        // It is in what a client is sent, and it comes back from the form
        // the database keeps.
        let wire = entry.to_wire();
        assert_eq!(wire.changes[0].field, "origin");
        assert_eq!(wire.changes[0].after, "local");
        let stored = changes_from_json(&changes_to_json(&entry.changes)).expect("readable");
        assert_eq!(stored, entry.changes);
    }

    #[test]
    fn an_entry_holds_a_bounded_number_of_bounded_values() {
        let mut changes = AuditChanges::new();
        for index in 0..40 {
            changes.set(&format!("field{index}"), "x".repeat(1000));
        }
        let changes = changes.into_vec();
        assert_eq!(changes.len(), MAX_AUDIT_CHANGES);
        assert!(
            changes
                .iter()
                .all(|change| change.after.chars().count() == MAX_AUDIT_VALUE_CHARS)
        );
    }
}
