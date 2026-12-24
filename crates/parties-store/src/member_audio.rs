//! How the user hears single members of a party
//! (`docs/architecture/08-client-design.md` section 3): the volume and the
//! mute for oneself of their voice, of the sound of the stream they share,
//! and of the music they share.
//!
//! A row belongs to the party's record and names the member by their user
//! id there, so a party that is reached at another address keeps its rows,
//! and one that is removed takes them along. Only what differs from the
//! default has a row. A party has at most [`MAX_MEMBER_AUDIO_ROWS`]; past
//! that the row that was changed longest ago goes.
//!
//! A volume that is out of its range is brought to the nearest bound when it
//! is written. What is read back out of range, or is no number at all,
//! reads as the default of that one value.

use std::collections::BTreeMap;

use rusqlite::types::ValueRef;
use rusqlite::{Connection, Row, params};

use crate::db::{Store, id_from_sql, id_to_sql};
use crate::error::StoreError;
use crate::limits::MAX_MEMBER_AUDIO_ROWS;
use crate::parties::{PartyId, party_exists};
use crate::settings::{VOLUME_RANGE, defaults};

/// How the user hears one thing that comes from a member.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Heard {
    /// The volume, in percent ([`VOLUME_RANGE`]).
    pub volume: u16,
    /// The user muted it for themselves.
    pub muted: bool,
}

impl Default for Heard {
    fn default() -> Self {
        Self {
            volume: defaults::VOLUME,
            muted: false,
        }
    }
}

/// How the user hears one member of a party.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MemberAudio {
    /// What the member says.
    pub voice: Heard,
    /// The sound of the stream the member shares.
    pub stream: Heard,
    /// The music the member shares.
    pub music: Heard,
}

impl Heard {
    fn read(row: &Row<'_>, volume: &str, muted: &str) -> rusqlite::Result<Self> {
        let default = Self::default();
        Ok(Self {
            volume: integer(row, volume)?
                .and_then(|volume| u16::try_from(volume).ok())
                .filter(|volume| VOLUME_RANGE.contains(volume))
                .unwrap_or(default.volume),
            muted: match integer(row, muted)? {
                Some(0) => false,
                Some(1) => true,
                _ => default.muted,
            },
        })
    }

    fn within_range(self) -> Self {
        Self {
            volume: self
                .volume
                .clamp(*VOLUME_RANGE.start(), *VOLUME_RANGE.end()),
            ..self
        }
    }
}

impl MemberAudio {
    fn read(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            voice: Heard::read(row, "voice_volume", "voice_muted")?,
            stream: Heard::read(row, "stream_volume", "stream_muted")?,
            music: Heard::read(row, "music_volume", "music_muted")?,
        })
    }

    fn within_range(self) -> Self {
        Self {
            voice: self.voice.within_range(),
            stream: self.stream.within_range(),
            music: self.music.within_range(),
        }
    }
}

/// The number a column holds, or `None` for what is none.
fn integer(row: &Row<'_>, column: &str) -> rusqlite::Result<Option<i64>> {
    Ok(match row.get_ref(column)? {
        ValueRef::Integer(value) => Some(value),
        _ => None,
    })
}

impl Store {
    /// How the user hears the members of a party, by user id: those they
    /// hear differently from [`MemberAudio::default`]. Nobody for a party
    /// that is not in the list.
    ///
    /// # Errors
    ///
    /// [`StoreError::Database`].
    pub fn member_audio(&self, party: PartyId) -> Result<BTreeMap<u64, MemberAudio>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT * FROM member_audio WHERE party_id = ?1 ORDER BY changed DESC, user_id LIMIT ?2",
        )?;
        let rows = statement.query_map(params![party.0, row_limit()], |row| {
            Ok((integer(row, "user_id")?, MemberAudio::read(row)?))
        })?;
        let mut members = BTreeMap::new();
        for row in rows {
            let (Some(user_id), audio) = row? else {
                continue;
            };
            if audio != MemberAudio::default() {
                members.insert(id_from_sql(user_id), audio);
            }
        }
        Ok(members)
    }

    /// Writes how the user hears these members of a party, in the order they
    /// were changed, the newest last: all of them or none. A member who is
    /// heard as by default has no row afterwards. Past
    /// [`MAX_MEMBER_AUDIO_ROWS`] the rows that were changed longest ago go.
    ///
    /// # Errors
    ///
    /// [`StoreError::UnknownParty`].
    pub fn set_member_audio(
        &mut self,
        party: PartyId,
        members: &[(u64, MemberAudio)],
    ) -> Result<(), StoreError> {
        let transaction = self.conn.transaction()?;
        if !party_exists(&transaction, party)? {
            return Err(StoreError::UnknownParty);
        }
        let mut changed = newest_change(&transaction, party)?;
        for &(user_id, audio) in members {
            let audio = audio.within_range();
            if audio == MemberAudio::default() {
                transaction.execute(
                    "DELETE FROM member_audio WHERE party_id = ?1 AND user_id = ?2",
                    params![party.0, id_to_sql(user_id)],
                )?;
            } else {
                changed = changed.saturating_add(1);
                write_row(&transaction, party, user_id, &audio, changed)?;
            }
        }
        transaction.execute(
            "DELETE FROM member_audio WHERE party_id = ?1 AND user_id IN \
                 (SELECT user_id FROM member_audio WHERE party_id = ?1 \
                  ORDER BY changed DESC, user_id LIMIT -1 OFFSET ?2)",
            params![party.0, row_limit()],
        )?;
        transaction.commit()?;
        Ok(())
    }
}

/// [`MAX_MEMBER_AUDIO_ROWS`] as SQLite takes it.
fn row_limit() -> i64 {
    i64::try_from(MAX_MEMBER_AUDIO_ROWS).unwrap_or(i64::MAX)
}

/// The number of the newest change in a party, 0 before the first.
fn newest_change(conn: &Connection, party: PartyId) -> Result<i64, StoreError> {
    let newest: Option<i64> = conn.query_row(
        "SELECT max(changed) FROM member_audio WHERE party_id = ?1",
        [party.0],
        |row| integer(row, "max(changed)"),
    )?;
    Ok(newest.unwrap_or(0))
}

fn write_row(
    conn: &Connection,
    party: PartyId,
    user_id: u64,
    audio: &MemberAudio,
    changed: i64,
) -> Result<(), StoreError> {
    conn.execute(
        "INSERT OR REPLACE INTO member_audio \
             (party_id, user_id, voice_volume, voice_muted, stream_volume, stream_muted, \
              music_volume, music_muted, changed) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        params![
            party.0,
            id_to_sql(user_id),
            audio.voice.volume,
            audio.voice.muted,
            audio.stream.volume,
            audio.stream.muted,
            audio.music.volume,
            audio.music.muted,
            changed,
        ],
    )?;
    Ok(())
}
