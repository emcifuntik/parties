//! The table `former_members`: the names of people whose membership ended
//! (`docs/architecture/06-server-design.md` section 7.1).
//!
//! The account of somebody who leaves or is removed goes for good. What
//! they wrote and what the audit log says of them stays and names them by
//! their id, so the name the party last saw stays with it.

use std::collections::BTreeMap;

use parties_perm::{Timestamp, UserId};
use parties_proto::ids::MessageId;
use parties_proto::names;
use rusqlite::params;

use super::chat::{Mentions, id_list};
use super::{Storage, StorageError, TARGET_MEMBER, Tx, corrupt, loaded, stored, stored_time};
use crate::bounds::MAX_FORMER_MEMBERS;
use crate::model::MemberState;

impl Storage {
    /// The names of those of `users` whose membership ended and whose name
    /// was kept.
    pub(crate) fn former_names(
        &self,
        users: &[UserId],
    ) -> Result<BTreeMap<UserId, String>, StorageError> {
        let ids = id_list(users.iter().map(|user| user.0));
        let sql = format!("SELECT id, name FROM former_members WHERE id IN ({ids})");
        let mut statement = self.connection.prepare(&sql)?;
        let mut rows = statement.query([])?;
        let mut found = BTreeMap::new();
        while let Some(row) = rows.next()? {
            found.insert(UserId(loaded(row.get(0)?)), row.get(1)?);
        }
        Ok(found)
    }

    /// Whom messages mention by name: pairs of a message and a member. A
    /// message that is gone mentions nobody.
    pub(crate) fn mentioned_in(
        &self,
        messages: &[MessageId],
    ) -> Result<Vec<(MessageId, UserId)>, StorageError> {
        let ids = id_list(messages.iter().map(|message| message.0));
        let sql = format!("SELECT id, mentions FROM messages WHERE id IN ({ids}) ORDER BY id");
        let mut statement = self.connection.prepare(&sql)?;
        let mut rows = statement.query([])?;
        let mut found = Vec::new();
        while let Some(row) = rows.next()? {
            let message = MessageId(loaded(row.get(0)?));
            let mentions = Mentions::from_json(&row.get::<_, String>(1)?)
                .ok_or_else(|| corrupt("messages", "mentions is not a list of mentions"))?;
            found.extend(mentions.users.into_iter().map(|user| (message, user)));
        }
        Ok(found)
    }
}

impl Tx<'_> {
    /// Deletes a member whose membership ended `at` that instant: the
    /// account with its keys, roles and unread markers, the overwrites that
    /// name the member, and the uploads of theirs that no message names.
    /// Their messages stay, and so does the name they went by.
    pub(crate) fn delete_member(
        &self,
        member: &MemberState,
        at: Timestamp,
    ) -> Result<(), StorageError> {
        let id = stored(member.id.0);
        self.tx.execute(
            "INSERT INTO former_members (id, name, left_at) VALUES (?1, ?2, ?3)",
            params![
                id,
                names::shown(&member.display_name, &member.nickname),
                stored_time(at)
            ],
        )?;
        self.trim_former_members(MAX_FORMER_MEMBERS)?;
        self.tx.execute(
            "DELETE FROM overwrites WHERE target_kind = ?1 AND target_id = ?2",
            params![TARGET_MEMBER, id],
        )?;
        self.tx.execute(
            "DELETE FROM attachments WHERE uploader_id = ?1 AND message_id IS NULL",
            [id],
        )?;
        self.tx.execute("DELETE FROM users WHERE id = ?1", [id])?;
        Ok(())
    }

    /// Drops the names of those who have been gone the longest, until at
    /// most `keep` are left.
    fn trim_former_members(&self, keep: usize) -> Result<(), StorageError> {
        self.tx.execute(
            "DELETE FROM former_members WHERE id IN (SELECT id FROM former_members \
             ORDER BY left_at DESC, id DESC LIMIT -1 OFFSET ?1)",
            [i64::try_from(keep).unwrap_or(i64::MAX)],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_names_of_those_gone_the_longest_go_first() {
        let mut storage = Storage::open_in_memory().expect("opens");
        storage
            .write(|tx| {
                for (id, left_at) in [(5, 300), (6, 100), (7, 200)] {
                    tx.tx.execute(
                        "INSERT INTO former_members (id, name, left_at) VALUES (?1, ?2, ?3)",
                        params![id, format!("member {id}"), left_at],
                    )?;
                }
                tx.trim_former_members(2)
            })
            .expect("writes");
        let kept = storage
            .former_names(&[UserId(5), UserId(6), UserId(7)])
            .expect("reads");
        assert_eq!(
            kept.keys().copied().collect::<Vec<_>>(),
            [UserId(5), UserId(7)]
        );
    }
}
