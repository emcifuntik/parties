//! The parties the user has added
//! (`docs/architecture/08-client-design.md` section 3).
//!
//! The user interface calls a server a "party" (decision D-29), and so does
//! this module. A party record holds where the server is, how the list shows
//! it, the server key the client trusts, and where the user was last time.
//!
//! # Pins
//!
//! The pinned server key belongs to the record, not to the address
//! (`docs/architecture/04-connection-security.md` section 4): a server that
//! moves keeps its record ([`Store::set_party_address`]), and one key is
//! pinned by one record at most. A record without a pin is a server the user
//! has not confirmed yet; the first connection goes through the pinning
//! flow and ends in [`Store::pin_party`]. That call never replaces a
//! different key. Replacing one is [`Store::repin_party`], which the client
//! calls only for the deliberate "trust the new key" action on the party's
//! entry or for a valid rotation statement.
//!
//! The database is not secret, but its integrity matters: whoever can write
//! a pin decides which server the client trusts.

use core::fmt;

use parties_identity::{Host, PublicKey};
use rusqlite::{Connection, OptionalExtension, Row, params};

use crate::db::{Store, id_from_sql, id_to_sql};
use crate::error::StoreError;
use crate::limits::{MAX_DISPLAY_NAME_CHARS, MAX_PARTIES, MAX_PARTY_NAME_CHARS};
use crate::text::check_name;
use crate::time::Timestamp;

/// The id of a party record in this database. It is local to the device and
/// is not reused after the party is removed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PartyId(pub(crate) i64);

impl PartyId {
    /// The id as a number, for a user interface that keys rows by it.
    #[must_use]
    pub const fn get(self) -> i64 {
        self.0
    }
}

/// Where a party's server is reached: a host and a port.
///
/// `Display` writes `host:port`, with an IPv6 address in square brackets.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct PartyAddress {
    host: Host,
    port: u16,
}

impl PartyAddress {
    /// An address.
    ///
    /// # Errors
    ///
    /// [`StoreError::Value`] for port 0.
    pub fn new(host: Host, port: u16) -> Result<Self, StoreError> {
        if port == 0 {
            return Err(StoreError::Value { field: "port" });
        }
        Ok(Self { host, port })
    }

    /// The host.
    #[must_use]
    pub const fn host(&self) -> &Host {
        &self.host
    }

    /// The port, 1 to 65535.
    #[must_use]
    pub const fn port(&self) -> u16 {
        self.port
    }
}

impl fmt::Display for PartyAddress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.host, self.port)
    }
}

impl fmt::Debug for PartyAddress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "PartyAddress({self})")
    }
}

/// The built-in picture a party shows as its tile.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum PartyIcon {
    /// A server rack: the picture of a party that has not chosen one.
    #[default]
    Server,
    /// A moon.
    Moon,
    /// A strip of film.
    Film,
    /// A shield.
    Shield,
}

impl PartyIcon {
    /// Every picture.
    pub const ALL: [Self; 4] = [Self::Server, Self::Moon, Self::Film, Self::Shield];

    /// The stable name the database keeps.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Server => "server",
            Self::Moon => "moon",
            Self::Film => "film",
            Self::Shield => "shield",
        }
    }

    /// The picture with that name. A name this version does not know (a
    /// picture a later version added) reads as [`PartyIcon::Server`].
    #[must_use]
    pub fn from_name(name: &str) -> Self {
        Self::ALL
            .into_iter()
            .find(|icon| icon.name() == name)
            .unwrap_or_default()
    }
}

/// The server key a party is pinned to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pin {
    /// The server's identity key. The whole key is the pin; its six words
    /// are only how people compare it.
    pub key: PublicKey,
    /// When the key was pinned: the "trusted since" a changed key is shown
    /// against.
    pub pinned_at: Timestamp,
}

/// One party of the list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Party {
    /// The id of the record.
    pub id: PartyId,
    /// Where the server is reached.
    pub address: PartyAddress,
    /// The name the list shows: the server's name as last seen.
    pub name: String,
    /// The picture of its tile.
    pub icon: PartyIcon,
    /// The server key the client trusts, if one is pinned.
    pub pin: Option<Pin>,
    /// When the client last signed in there.
    pub last_connected_at: Option<Timestamp>,
    /// The text channel that was open last: a channel id of the protocol.
    pub last_channel: Option<u64>,
    /// The voice room the user was in last, for rejoining after a
    /// reconnect: a channel id of the protocol.
    pub last_voice_room: Option<u64>,
    /// The user's name in this party; `None` uses the display name.
    pub nickname: Option<String>,
    /// When the party was added to the list.
    pub added_at: Timestamp,
}

/// A party to add to the list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewParty {
    /// Where the server is reached.
    pub address: PartyAddress,
    /// The name the list shows.
    pub name: String,
    /// The picture of its tile.
    pub icon: PartyIcon,
    /// The server's identity key, when a join link carried it or the user
    /// already confirmed it. `None` leaves the party without a pin.
    pub server_key: Option<PublicKey>,
    /// The user's name in this party; `None` uses the display name.
    pub nickname: Option<String>,
}

impl NewParty {
    /// A party with that address and name, the default picture, no pin and
    /// no nickname.
    #[must_use]
    pub fn new(address: PartyAddress, name: impl Into<String>) -> Self {
        Self {
            address,
            name: name.into(),
            icon: PartyIcon::default(),
            server_key: None,
            nickname: None,
        }
    }
}

const COLUMNS: &str = "id, host, port, name, icon, server_key, pinned_at, last_connected_at, \
                       last_channel, last_voice_room, nickname, added_at";

/// A row of `parties` as SQLite hands it over, before it is checked.
struct RawParty {
    id: i64,
    host: String,
    port: i64,
    name: String,
    icon: String,
    server_key: Option<Vec<u8>>,
    pinned_at: Option<i64>,
    last_connected_at: Option<i64>,
    last_channel: Option<i64>,
    last_voice_room: Option<i64>,
    nickname: Option<String>,
    added_at: i64,
}

impl RawParty {
    fn read(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            id: row.get(0)?,
            host: row.get(1)?,
            port: row.get(2)?,
            name: row.get(3)?,
            icon: row.get(4)?,
            server_key: row.get(5)?,
            pinned_at: row.get(6)?,
            last_connected_at: row.get(7)?,
            last_channel: row.get(8)?,
            last_voice_room: row.get(9)?,
            nickname: row.get(10)?,
            added_at: row.get(11)?,
        })
    }

    fn check(self) -> Result<Party, StoreError> {
        const BAD_ADDRESS: StoreError = StoreError::Corrupt {
            what: "a party address",
        };
        const BAD_PIN: StoreError = StoreError::Corrupt {
            what: "a pinned server key",
        };

        let host = Host::parse(&self.host).map_err(|_| BAD_ADDRESS)?;
        let port = u16::try_from(self.port).map_err(|_| BAD_ADDRESS)?;
        let address = PartyAddress::new(host, port).map_err(|_| BAD_ADDRESS)?;
        let pin = match (self.server_key, self.pinned_at) {
            (Some(key), Some(pinned_at)) => Some(Pin {
                key: PublicKey::from_slice(&key).map_err(|_| BAD_PIN)?,
                pinned_at: Timestamp::from_unix_millis(pinned_at),
            }),
            (None, None) => None,
            _ => return Err(BAD_PIN),
        };
        Ok(Party {
            id: PartyId(self.id),
            address,
            name: self.name,
            icon: PartyIcon::from_name(&self.icon),
            pin,
            last_connected_at: self.last_connected_at.map(Timestamp::from_unix_millis),
            last_channel: self.last_channel.map(id_from_sql),
            last_voice_room: self.last_voice_room.map(id_from_sql),
            nickname: self.nickname,
            added_at: Timestamp::from_unix_millis(self.added_at),
        })
    }
}

fn check_nickname(nickname: Option<&str>) -> Result<(), StoreError> {
    nickname.map_or(Ok(()), |name| {
        check_name("nickname", name, MAX_DISPLAY_NAME_CHARS)
    })
}

/// Whether a party other than `except` has this address.
fn address_in_use(
    conn: &Connection,
    address: &PartyAddress,
    except: Option<PartyId>,
) -> Result<bool, StoreError> {
    let holder: Option<i64> = conn
        .query_row(
            "SELECT id FROM parties WHERE host = ?1 AND port = ?2",
            params![address.host.to_string(), address.port],
            |row| row.get(0),
        )
        .optional()?;
    Ok(holder.is_some_and(|id| Some(PartyId(id)) != except))
}

/// Whether a party other than `except` is pinned to this key.
fn server_key_in_use(
    conn: &Connection,
    key: &PublicKey,
    except: Option<PartyId>,
) -> Result<bool, StoreError> {
    let holder: Option<i64> = conn
        .query_row(
            "SELECT id FROM parties WHERE server_key = ?1",
            params![key.as_bytes().as_slice()],
            |row| row.get(0),
        )
        .optional()?;
    Ok(holder.is_some_and(|id| Some(PartyId(id)) != except))
}

/// Adds a party at the end of the list. For use inside a transaction.
pub(crate) fn insert_party(
    conn: &Connection,
    new: &NewParty,
    now: Timestamp,
) -> Result<PartyId, StoreError> {
    check_name("party name", &new.name, MAX_PARTY_NAME_CHARS)?;
    check_nickname(new.nickname.as_deref())?;
    let count: i64 = conn.query_row("SELECT count(*) FROM parties", [], |row| row.get(0))?;
    if usize::try_from(count).is_ok_and(|count| count >= MAX_PARTIES) {
        return Err(StoreError::Full {
            what: "parties",
            limit: MAX_PARTIES,
        });
    }
    if address_in_use(conn, &new.address, None)? {
        return Err(StoreError::AddressInUse);
    }
    if let Some(key) = &new.server_key
        && server_key_in_use(conn, key, None)?
    {
        return Err(StoreError::ServerKeyInUse);
    }
    conn.execute(
        "INSERT INTO parties (position, host, port, name, icon, server_key, pinned_at, nickname, \
                              added_at) \
         VALUES ((SELECT coalesce(max(position), -1) + 1 FROM parties), \
                 ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            new.address.host.to_string(),
            new.address.port,
            new.name,
            new.icon.name(),
            new.server_key.as_ref().map(|key| key.as_bytes().as_slice()),
            new.server_key.map(|_| now.unix_millis()),
            new.nickname,
            now.unix_millis(),
        ],
    )?;
    Ok(PartyId(conn.last_insert_rowid()))
}

/// Whether a party with this id exists.
pub(crate) fn party_exists(conn: &Connection, id: PartyId) -> Result<bool, StoreError> {
    Ok(conn
        .query_row("SELECT 1 FROM parties WHERE id = ?1", [id.0], |_| Ok(()))
        .optional()?
        .is_some())
}

impl Store {
    /// Adds a party at the end of the list.
    ///
    /// A `server_key` in `new` is pinned at `now`.
    ///
    /// # Errors
    ///
    /// [`StoreError::Text`] for a name or nickname that does not fit,
    /// [`StoreError::Full`] at [`MAX_PARTIES`], [`StoreError::AddressInUse`]
    /// and [`StoreError::ServerKeyInUse`] when a party of the list already
    /// has that address or that pin.
    pub fn add_party(&mut self, new: &NewParty, now: Timestamp) -> Result<PartyId, StoreError> {
        let transaction = self.conn.transaction()?;
        let id = insert_party(&transaction, new, now)?;
        transaction.commit()?;
        Ok(id)
    }

    /// The list, in the user's order.
    ///
    /// # Errors
    ///
    /// [`StoreError::Corrupt`] if a row does not hold what this crate
    /// writes.
    pub fn parties(&self) -> Result<Vec<Party>, StoreError> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT {COLUMNS} FROM parties ORDER BY position, id"
        ))?;
        let rows = statement.query_map([], RawParty::read)?;
        rows.map(|row| row?.check()).collect()
    }

    /// One party, or `None` when there is none with this id.
    ///
    /// # Errors
    ///
    /// As [`Store::parties`].
    pub fn party(&self, id: PartyId) -> Result<Option<Party>, StoreError> {
        self.conn
            .query_row(
                &format!("SELECT {COLUMNS} FROM parties WHERE id = ?1"),
                [id.0],
                RawParty::read,
            )
            .optional()?
            .map(RawParty::check)
            .transpose()
    }

    /// The party with that address, if one is in the list.
    ///
    /// # Errors
    ///
    /// As [`Store::parties`].
    pub fn party_by_address(&self, address: &PartyAddress) -> Result<Option<Party>, StoreError> {
        self.conn
            .query_row(
                &format!("SELECT {COLUMNS} FROM parties WHERE host = ?1 AND port = ?2"),
                params![address.host.to_string(), address.port],
                RawParty::read,
            )
            .optional()?
            .map(RawParty::check)
            .transpose()
    }

    /// The party pinned to that server key, if one is in the list. This is
    /// how a join link to a server that moved finds its record.
    ///
    /// # Errors
    ///
    /// As [`Store::parties`].
    pub fn party_by_server_key(&self, key: &PublicKey) -> Result<Option<Party>, StoreError> {
        self.conn
            .query_row(
                &format!("SELECT {COLUMNS} FROM parties WHERE server_key = ?1"),
                params![key.as_bytes().as_slice()],
                RawParty::read,
            )
            .optional()?
            .map(RawParty::check)
            .transpose()
    }

    /// Removes a party, and with it which keys are linked there and how its
    /// members are heard. Returns whether there was one.
    ///
    /// # Errors
    ///
    /// [`StoreError::Database`].
    pub fn remove_party(&mut self, id: PartyId) -> Result<bool, StoreError> {
        let removed = self
            .conn
            .execute("DELETE FROM parties WHERE id = ?1", [id.0])?;
        Ok(removed > 0)
    }

    /// Moves a party to position `index` of the list, counted from 0. An
    /// index past the end moves it to the end.
    ///
    /// # Errors
    ///
    /// [`StoreError::UnknownParty`].
    pub fn move_party(&mut self, id: PartyId, index: usize) -> Result<(), StoreError> {
        let transaction = self.conn.transaction()?;
        let mut order: Vec<i64> = {
            let mut statement =
                transaction.prepare("SELECT id FROM parties ORDER BY position, id")?;
            let rows = statement.query_map([], |row| row.get(0))?;
            rows.collect::<Result<_, _>>()?
        };
        let from = order
            .iter()
            .position(|&party| party == id.0)
            .ok_or(StoreError::UnknownParty)?;
        order.remove(from);
        order.insert(index.min(order.len()), id.0);
        for (position, party) in (0_i64..).zip(&order) {
            transaction.execute(
                "UPDATE parties SET position = ?1 WHERE id = ?2",
                params![position, party],
            )?;
        }
        transaction.commit()?;
        Ok(())
    }

    /// Changes the name the list shows.
    ///
    /// # Errors
    ///
    /// [`StoreError::Text`], [`StoreError::UnknownParty`].
    pub fn set_party_name(&mut self, id: PartyId, name: &str) -> Result<(), StoreError> {
        check_name("party name", name, MAX_PARTY_NAME_CHARS)?;
        self.update_party(
            "UPDATE parties SET name = ?2 WHERE id = ?1",
            params![id.0, name],
        )
    }

    /// Changes the picture of the tile.
    ///
    /// # Errors
    ///
    /// [`StoreError::UnknownParty`].
    pub fn set_party_icon(&mut self, id: PartyId, icon: PartyIcon) -> Result<(), StoreError> {
        self.update_party(
            "UPDATE parties SET icon = ?2 WHERE id = ?1",
            params![id.0, icon.name()],
        )
    }

    /// Changes where the server is reached. The pin stays: a server that
    /// moves keeps its identity.
    ///
    /// # Errors
    ///
    /// [`StoreError::AddressInUse`] when another party has that address,
    /// [`StoreError::UnknownParty`].
    pub fn set_party_address(
        &mut self,
        id: PartyId,
        address: &PartyAddress,
    ) -> Result<(), StoreError> {
        let transaction = self.conn.transaction()?;
        if address_in_use(&transaction, address, Some(id))? {
            return Err(StoreError::AddressInUse);
        }
        let changed = transaction.execute(
            "UPDATE parties SET host = ?2, port = ?3 WHERE id = ?1",
            params![id.0, address.host.to_string(), address.port],
        )?;
        if changed == 0 {
            return Err(StoreError::UnknownParty);
        }
        transaction.commit()?;
        Ok(())
    }

    /// Changes the user's name in a party; `None` goes back to the display
    /// name.
    ///
    /// # Errors
    ///
    /// [`StoreError::Text`], [`StoreError::UnknownParty`].
    pub fn set_party_nickname(
        &mut self,
        id: PartyId,
        nickname: Option<&str>,
    ) -> Result<(), StoreError> {
        check_nickname(nickname)?;
        self.update_party(
            "UPDATE parties SET nickname = ?2 WHERE id = ?1",
            params![id.0, nickname],
        )
    }

    /// Pins a party to the server key the user confirmed or a join link
    /// carried.
    ///
    /// A party that is already pinned to this key stays as it is, with the
    /// time of its first pin.
    ///
    /// # Errors
    ///
    /// [`StoreError::PinnedToAnotherKey`] when the party is pinned to a
    /// different key: this call never replaces a pin.
    /// [`StoreError::ServerKeyInUse`] when another party is pinned to the
    /// key, [`StoreError::UnknownParty`].
    pub fn pin_party(
        &mut self,
        id: PartyId,
        key: &PublicKey,
        now: Timestamp,
    ) -> Result<(), StoreError> {
        self.write_pin(id, key, now, false)
    }

    /// Replaces the pin of a party: the deliberate "trust the new key"
    /// action on the party's entry, or a valid rotation statement
    /// (`docs/architecture/04-connection-security.md` section 4). The
    /// connect path never calls this for a key a server merely presented.
    ///
    /// # Errors
    ///
    /// [`StoreError::ServerKeyInUse`] when another party is pinned to the
    /// key, [`StoreError::UnknownParty`].
    pub fn repin_party(
        &mut self,
        id: PartyId,
        key: &PublicKey,
        now: Timestamp,
    ) -> Result<(), StoreError> {
        self.write_pin(id, key, now, true)
    }

    /// Records a successful sign-in.
    ///
    /// # Errors
    ///
    /// [`StoreError::UnknownParty`].
    pub fn record_connected(&mut self, id: PartyId, now: Timestamp) -> Result<(), StoreError> {
        self.update_party(
            "UPDATE parties SET last_connected_at = ?2 WHERE id = ?1",
            params![id.0, now.unix_millis()],
        )
    }

    /// Remembers the text channel that is open, or that none is.
    ///
    /// # Errors
    ///
    /// [`StoreError::UnknownParty`].
    pub fn set_last_channel(
        &mut self,
        id: PartyId,
        channel: Option<u64>,
    ) -> Result<(), StoreError> {
        self.update_party(
            "UPDATE parties SET last_channel = ?2 WHERE id = ?1",
            params![id.0, channel.map(id_to_sql)],
        )
    }

    /// Remembers the voice room the user is in, or that they left voice.
    ///
    /// # Errors
    ///
    /// [`StoreError::UnknownParty`].
    pub fn set_last_voice_room(
        &mut self,
        id: PartyId,
        room: Option<u64>,
    ) -> Result<(), StoreError> {
        self.update_party(
            "UPDATE parties SET last_voice_room = ?2 WHERE id = ?1",
            params![id.0, room.map(id_to_sql)],
        )
    }

    /// Runs an `UPDATE` of one party.
    fn update_party(&self, sql: &str, params: impl rusqlite::Params) -> Result<(), StoreError> {
        match self.conn.execute(sql, params)? {
            0 => Err(StoreError::UnknownParty),
            _ => Ok(()),
        }
    }

    fn write_pin(
        &mut self,
        id: PartyId,
        key: &PublicKey,
        now: Timestamp,
        replace: bool,
    ) -> Result<(), StoreError> {
        let transaction = self.conn.transaction()?;
        let current: Option<Vec<u8>> = transaction
            .query_row(
                "SELECT server_key FROM parties WHERE id = ?1",
                [id.0],
                |row| row.get(0),
            )
            .optional()?
            .ok_or(StoreError::UnknownParty)?;
        match current {
            Some(pinned) if pinned == key.as_bytes() => return Ok(()),
            Some(_) if !replace => return Err(StoreError::PinnedToAnotherKey),
            _ => {}
        }
        if server_key_in_use(&transaction, key, Some(id))? {
            return Err(StoreError::ServerKeyInUse);
        }
        transaction.execute(
            "UPDATE parties SET server_key = ?2, pinned_at = ?3 WHERE id = ?1",
            params![id.0, key.as_bytes().as_slice(), now.unix_millis()],
        )?;
        transaction.commit()?;
        Ok(())
    }
}
