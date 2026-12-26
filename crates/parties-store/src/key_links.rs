//! Which party holds which key of the identity
//! (`docs/architecture/13-profiles-access-and-hardware-keys.md` section
//! 6.4). The client asks the server of a party to take a key (`LinkKey`),
//! offers to link the keys a party does not hold, and tells every party
//! that may hold a key to stop taking it before the key is removed.
//!
//! The answer to `LinkKey` can be lost: the connection breaks, or the
//! client ends. So the party is on record from before it is asked, and
//! only a refusal takes it off again. Between a party that holds a key and
//! one that never saw it there is the party that **may** hold it.

use rusqlite::{Connection, params};

use crate::db::Store;
use crate::error::StoreError;
use crate::identity::{KeyId, read_key};
use crate::parties::{PartyId, party_exists};
use crate::time::Timestamp;

/// The `linked_at` of a party that was asked to take a key and of which no
/// answer is on record.
const ASKED: i64 = 0;

/// A party whose server holds a key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyLink {
    /// The party.
    pub party: PartyId,
    /// When the client first learned that the server holds the key.
    pub linked_at: Timestamp,
}

/// A link needs its key and its party.
fn check_ends(conn: &Connection, key: KeyId, party: PartyId) -> Result<(), StoreError> {
    read_key(conn, key)?;
    if party_exists(conn, party)? {
        Ok(())
    } else {
        Err(StoreError::UnknownParty)
    }
}

impl Store {
    /// Records that the server of a party is about to be asked to take a
    /// key, and may hold it from now on. Returns whether nothing was on
    /// record before: then a refusal says that it does not, and
    /// [`Store::set_key_unlinked`] is right. A link that is known stays.
    ///
    /// # Errors
    ///
    /// [`StoreError::UnknownKey`], [`StoreError::UnknownParty`].
    pub fn set_key_asked(&mut self, key: KeyId, party: PartyId) -> Result<bool, StoreError> {
        let transaction = self.conn.transaction()?;
        check_ends(&transaction, key, party)?;
        let added = transaction.execute(
            "INSERT OR IGNORE INTO key_links (key_id, party_id, linked_at) VALUES (?1, ?2, ?3)",
            params![key.0, party.0, ASKED],
        )?;
        transaction.commit()?;
        Ok(added > 0)
    }

    /// Records that the server of a party holds a key: the key joined
    /// there, or `LinkKey` succeeded. Recording it again keeps the first
    /// time.
    ///
    /// # Errors
    ///
    /// [`StoreError::UnknownKey`], [`StoreError::UnknownParty`].
    pub fn set_key_linked(
        &mut self,
        key: KeyId,
        party: PartyId,
        now: Timestamp,
    ) -> Result<(), StoreError> {
        let transaction = self.conn.transaction()?;
        check_ends(&transaction, key, party)?;
        transaction.execute(
            "INSERT INTO key_links (key_id, party_id, linked_at) VALUES (?1, ?2, ?3) \
             ON CONFLICT (key_id, party_id) DO UPDATE SET linked_at = excluded.linked_at \
             WHERE key_links.linked_at = ?4",
            params![key.0, party.0, now.unix_millis(), ASKED],
        )?;
        transaction.commit()?;
        Ok(())
    }

    /// Records that the server of a party does not hold a key. Returns
    /// whether it was recorded as one that holds it or may hold it.
    ///
    /// # Errors
    ///
    /// [`StoreError::Database`].
    pub fn set_key_unlinked(&mut self, key: KeyId, party: PartyId) -> Result<bool, StoreError> {
        let removed = self.conn.execute(
            "DELETE FROM key_links WHERE key_id = ?1 AND party_id = ?2",
            params![key.0, party.0],
        )?;
        Ok(removed > 0)
    }

    /// The parties whose server is known to hold a key, in the order of the
    /// list.
    ///
    /// # Errors
    ///
    /// [`StoreError::Database`].
    pub fn key_links(&self, key: KeyId) -> Result<Vec<KeyLink>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT key_links.party_id, key_links.linked_at \
             FROM key_links JOIN parties ON parties.id = key_links.party_id \
             WHERE key_links.key_id = ?1 AND key_links.linked_at <> ?2 \
             ORDER BY parties.position, parties.id",
        )?;
        let rows = statement.query_map([key.0, ASKED], |row| {
            Ok(KeyLink {
                party: PartyId(row.get(0)?),
                linked_at: Timestamp::from_unix_millis(row.get(1)?),
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The parties whose server holds a key or may hold it, in the order of
    /// the list: those to tell before the key is removed.
    ///
    /// # Errors
    ///
    /// [`StoreError::Database`].
    pub fn parties_that_may_hold(&self, key: KeyId) -> Result<Vec<PartyId>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT id FROM parties \
             WHERE id IN (SELECT party_id FROM key_links WHERE key_id = ?1) \
             ORDER BY position, id",
        )?;
        let rows = statement.query_map([key.0], |row| row.get(0).map(PartyId))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The parties whose server is not known to hold a key, in the order of
    /// the list: where the client still offers to link it.
    ///
    /// # Errors
    ///
    /// [`StoreError::Database`].
    pub fn parties_without_key(&self, key: KeyId) -> Result<Vec<PartyId>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT id FROM parties \
             WHERE id NOT IN \
                 (SELECT party_id FROM key_links WHERE key_id = ?1 AND linked_at <> ?2) \
             ORDER BY position, id",
        )?;
        let rows = statement.query_map([key.0, ASKED], |row| row.get(0).map(PartyId))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }
}
