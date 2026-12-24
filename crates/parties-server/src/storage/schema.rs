//! The schema, as numbered forward-only migrations
//! (`docs/architecture/06-server-design.md` section 7.1).
//!
//! A migration is never edited once a release has shipped it: a change to
//! the schema is a new entry at the end of [`MIGRATIONS`]. The number of the
//! last migration applied is the database's `user_version`.
//!
//! Conventions of every table:
//!
//! - Identifiers are the 64-bit time-sortable ids of the protocol, stored as
//!   `INTEGER`. An id says when its row was created.
//! - Instants are milliseconds since the Unix epoch; `NULL` stands for
//!   "never" or "not set".
//! - Permission masks are `INTEGER`; bit 63 is never set, so they are never
//!   negative.
//! - Enumerations are stored as the numbers the wire uses.

/// One step of the schema.
#[derive(Clone, Copy, Debug)]
pub struct Migration {
    /// The `user_version` of a database that has this step applied. The
    /// steps are numbered 1, 2, 3 and so on.
    pub version: u32,
    /// What the step does, for logs.
    pub name: &'static str,
    /// The statements of the step. They run in one transaction.
    pub sql: &'static str,
}

/// Every migration, in the order they are applied.
pub const MIGRATIONS: &[Migration] = &[
    Migration {
        version: 1,
        name: "members, roles, channels, join codes, bans, audit log, settings, pictures, chat",
        sql: MIGRATION_1,
    },
    Migration {
        version: 2,
        name: "the names of former members",
        sql: MIGRATION_2,
    },
];

/// The schema version this build reads and writes.
pub const SCHEMA_VERSION: u32 = MIGRATIONS[MIGRATIONS.len() - 1].version;

/// The first schema. `join_requests` and `address_events` are added by
/// later migrations, with the code that uses them.
const MIGRATION_1: &str = r"
-- Members. `users` holds the account; its keys are in `user_keys`
-- (docs/architecture/13-profiles-access-and-hardware-keys.md section 6.4).
CREATE TABLE users (
    id               INTEGER PRIMARY KEY,
    display_name     TEXT    NOT NULL,
    nickname         TEXT    NOT NULL DEFAULT '',
    joined_at        INTEGER NOT NULL,
    last_seen_at     INTEGER,
    identity_level   INTEGER NOT NULL DEFAULT 0,
    picture_hash     BLOB,              -- SHA-512; NULL for no picture
    timeout_until    INTEGER,
    server_muted     INTEGER NOT NULL DEFAULT 0,
    server_deafened  INTEGER NOT NULL DEFAULT 0,
    joined_with_code INTEGER,           -- the join code that admitted the member
    invited_by       INTEGER            -- who created that code
);

CREATE TABLE user_keys (
    algorithm    INTEGER NOT NULL,      -- 1 Ed25519
    public_key   BLOB    NOT NULL,
    user_id      INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    seq          INTEGER NOT NULL,      -- the order the keys were added in
    label        TEXT    NOT NULL DEFAULT '',
    added_at     INTEGER NOT NULL,
    last_used_at INTEGER,
    PRIMARY KEY (algorithm, public_key)
) WITHOUT ROWID;

CREATE INDEX user_keys_by_user ON user_keys(user_id, seq);

-- docs/architecture/05-permissions-and-roles.md section 11, with the
-- revision counter of docs/architecture/07-server-management.md section 5.
CREATE TABLE roles (
    id           INTEGER PRIMARY KEY,
    name         TEXT    NOT NULL,
    color        INTEGER NOT NULL DEFAULT 0,
    position     INTEGER NOT NULL UNIQUE,
    permissions  INTEGER NOT NULL,          -- 64-bit mask, bit 63 unused
    limits       TEXT    NOT NULL DEFAULT '{}',
    flags        INTEGER NOT NULL DEFAULT 0, -- 1 everyone, 2 hoisted, 4 mentionable, 8 managed, 16 requires a hardware key
    revision     INTEGER NOT NULL DEFAULT 1,
    created_at   INTEGER NOT NULL
);

CREATE TABLE member_roles (
    user_id  INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    role_id  INTEGER NOT NULL REFERENCES roles(id) ON DELETE CASCADE,
    PRIMARY KEY (user_id, role_id)
) WITHOUT ROWID;

CREATE TABLE channels (
    id                INTEGER PRIMARY KEY,
    kind              INTEGER NOT NULL,      -- 1 category, 2 voice, 3 text
    parent_id         INTEGER REFERENCES channels(id) ON DELETE SET NULL,
    position          INTEGER NOT NULL,
    name              TEXT    NOT NULL,
    topic             TEXT    NOT NULL DEFAULT '',
    user_limit        INTEGER NOT NULL DEFAULT 0,
    limit_caps        TEXT    NOT NULL DEFAULT '{}',
    slow_mode_seconds INTEGER NOT NULL DEFAULT 0,
    flags             INTEGER NOT NULL DEFAULT 0,
    revision          INTEGER NOT NULL DEFAULT 1,
    created_at        INTEGER NOT NULL
);

CREATE INDEX channels_by_parent ON channels(parent_id, position);

CREATE TABLE overwrites (
    channel_id   INTEGER NOT NULL REFERENCES channels(id) ON DELETE CASCADE,
    target_kind  INTEGER NOT NULL,          -- 0 role, 1 member
    target_id    INTEGER NOT NULL,
    allow        INTEGER NOT NULL,
    deny         INTEGER NOT NULL,
    PRIMARY KEY (channel_id, target_kind, target_id),
    CHECK (allow & deny = 0)
) WITHOUT ROWID;

-- docs/architecture/13-profiles-access-and-hardware-keys.md section 5. The
-- code itself is never stored: `code_hash` is SHA-256 over a domain label
-- and its ten symbols.
CREATE TABLE join_codes (
    id          INTEGER PRIMARY KEY,
    code_hash   BLOB    NOT NULL UNIQUE,
    label       TEXT    NOT NULL DEFAULT '',
    creator_id  INTEGER NOT NULL,
    max_uses    INTEGER NOT NULL,
    expires_at  INTEGER NOT NULL,
    revoked_at  INTEGER
);

CREATE TABLE join_code_roles (
    join_code_id INTEGER NOT NULL REFERENCES join_codes(id) ON DELETE CASCADE,
    role_id      INTEGER NOT NULL REFERENCES roles(id) ON DELETE CASCADE,
    PRIMARY KEY (join_code_id, role_id)
) WITHOUT ROWID;

-- Who redeemed a code, in the order they did. The number of rows is the
-- number of uses.
CREATE TABLE join_code_uses (
    join_code_id INTEGER NOT NULL REFERENCES join_codes(id) ON DELETE CASCADE,
    seq          INTEGER NOT NULL,
    user_id      INTEGER NOT NULL,
    PRIMARY KEY (join_code_id, seq)
) WITHOUT ROWID;

-- docs/architecture/04-connection-security.md section 6.3: a ban names a
-- member and nothing else. A banned member is removed, so the ban keeps what
-- refuses them when they come back: the keys of their account in
-- `ban_keys`.
CREATE TABLE bans (
    id                 INTEGER PRIMARY KEY,
    user_id            INTEGER NOT NULL,   -- the id the member had
    display_name       TEXT    NOT NULL DEFAULT '',
    reason             TEXT    NOT NULL DEFAULT '',
    actor_id           INTEGER,            -- NULL: the host
    created_at         INTEGER NOT NULL,
    expires_at         INTEGER
);

CREATE TABLE ban_keys (
    ban_id      INTEGER NOT NULL REFERENCES bans(id) ON DELETE CASCADE,
    public_key  BLOB    NOT NULL,
    PRIMARY KEY (ban_id, public_key)
) WITHOUT ROWID;

-- docs/architecture/07-server-management.md section 6. `action` and
-- `target_kind` are the numbers of the wire schema's `AuditAction` and
-- `AuditTargetKind`. No request updates or deletes a row; the retention
-- setting removes rows by age.
CREATE TABLE audit_log (
    id          INTEGER PRIMARY KEY,
    actor_id    INTEGER,            -- NULL: the server itself or the host
    action      INTEGER NOT NULL,
    target_kind INTEGER NOT NULL,
    target_id   INTEGER NOT NULL DEFAULT 0,
    target_name TEXT    NOT NULL DEFAULT '',
    changes     TEXT    NOT NULL DEFAULT '[]',  -- JSON: [{field, before, after, secret}]
    reason      TEXT    NOT NULL DEFAULT ''
);

CREATE INDEX audit_log_by_target ON audit_log(target_kind, target_id);
CREATE INDEX audit_log_by_actor ON audit_log(actor_id);

-- The runtime settings, one row per setting, and the recorded owner. A
-- setting without a row has its default, so a later version adds a setting
-- without a migration. `value` has no declared type: it holds an integer, a
-- text or a blob, as the setting needs.
CREATE TABLE server_settings (
    key   TEXT PRIMARY KEY,
    value NOT NULL
) WITHOUT ROWID;

-- The profile pictures the server holds, by hash, with their bytes
-- (docs/architecture/13-profiles-access-and-hardware-keys.md section 3). A
-- picture is at most 128 KiB and is stored once, however many members use
-- it. How many members refer to a picture is counted from `users`.
CREATE TABLE pictures (
    hash       BLOB PRIMARY KEY,
    size       INTEGER NOT NULL,
    media_type INTEGER NOT NULL,    -- 1 JPEG, 2 PNG
    added_at   INTEGER NOT NULL,
    data       BLOB    NOT NULL
) WITHOUT ROWID;

-- Chat (docs/architecture/03-protocol-v2.md section 5.6). The id of a
-- message says when it was sent, and the messages of a channel sort by id.
-- A deleted message is a deleted row: a reply to it finds nothing and is
-- shown as a reply to a deleted message.
CREATE TABLE messages (
    id          INTEGER PRIMARY KEY,
    channel_id  INTEGER NOT NULL REFERENCES channels(id) ON DELETE CASCADE,
    author_id   INTEGER,              -- NULL: written by the server
    text        TEXT    NOT NULL DEFAULT '',
    reply_to_id INTEGER,              -- the message answered; it may be gone
    mentions    TEXT    NOT NULL DEFAULT '{}',  -- JSON: {users, roles, everyone}
    edited_at   INTEGER,
    pinned      INTEGER NOT NULL DEFAULT 0,
    system      TEXT                  -- JSON of the notice of a system message
);

CREATE INDEX messages_by_channel ON messages(channel_id, id);
CREATE INDEX messages_by_author ON messages(channel_id, author_id, id);
CREATE INDEX messages_pinned ON messages(channel_id, id) WHERE pinned <> 0;

-- Who a message notified when it was sent: what the unread markers count.
-- An edit changes what a message shows as mentioned, not these rows.
CREATE TABLE message_mentions (
    message_id INTEGER NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
    channel_id INTEGER NOT NULL,
    kind       INTEGER NOT NULL,      -- 0 a member, 1 a role, 2 everyone
    target_id  INTEGER NOT NULL,      -- 0 for everyone
    PRIMARY KEY (channel_id, kind, target_id, message_id)
) WITHOUT ROWID;

CREATE INDEX message_mentions_by_message ON message_mentions(message_id);

-- The full-text index over the text of messages, kept in step by triggers.
-- Letters are folded for case and nothing else: a diacritic is part of a
-- word.
CREATE VIRTUAL TABLE messages_fts USING fts5(
    text,
    content = 'messages',
    content_rowid = 'id',
    tokenize = 'unicode61 remove_diacritics 0'
);

CREATE TRIGGER messages_fts_insert AFTER INSERT ON messages BEGIN
    INSERT INTO messages_fts(rowid, text) VALUES (new.id, new.text);
END;

CREATE TRIGGER messages_fts_delete AFTER DELETE ON messages BEGIN
    INSERT INTO messages_fts(messages_fts, rowid, text) VALUES ('delete', old.id, old.text);
END;

CREATE TRIGGER messages_fts_update AFTER UPDATE OF text ON messages BEGIN
    INSERT INTO messages_fts(messages_fts, rowid, text) VALUES ('delete', old.id, old.text);
    INSERT INTO messages_fts(rowid, text) VALUES (new.id, new.text);
END;

-- Files (docs/architecture/03-protocol-v2.md section 7). The bytes are a
-- file of the network part, named by the id. A row without a message is an
-- upload that is announced (`complete` 0, with its token) or finished and
-- waiting for the message that names it.
CREATE TABLE attachments (
    id          INTEGER PRIMARY KEY,
    channel_id  INTEGER NOT NULL REFERENCES channels(id) ON DELETE CASCADE,
    uploader_id INTEGER NOT NULL,
    message_id  INTEGER REFERENCES messages(id) ON DELETE CASCADE,
    seq         INTEGER NOT NULL DEFAULT 0,  -- the place among the attachments of the message
    name        TEXT    NOT NULL,
    size        INTEGER NOT NULL,
    media_type  TEXT    NOT NULL,
    sha512      BLOB    NOT NULL,
    width       INTEGER NOT NULL DEFAULT 0,
    height      INTEGER NOT NULL DEFAULT 0,
    complete    INTEGER NOT NULL DEFAULT 0,
    token       BLOB,
    created_at  INTEGER NOT NULL,
    touched_at  INTEGER NOT NULL
);

CREATE INDEX attachments_by_message ON attachments(message_id, seq);
CREATE INDEX attachments_by_uploader ON attachments(uploader_id, created_at);

-- One row per member who reacted. The order the emoji of a message were
-- first used in is the order of the rows.
CREATE TABLE reactions (
    message_id INTEGER NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
    emoji      TEXT    NOT NULL,
    user_id    INTEGER NOT NULL,
    UNIQUE (message_id, emoji, user_id)
);

-- The unread markers: the newest message a member acknowledged in a
-- channel.
CREATE TABLE read_states (
    user_id      INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    channel_id   INTEGER NOT NULL REFERENCES channels(id) ON DELETE CASCADE,
    last_read_id INTEGER NOT NULL,
    PRIMARY KEY (user_id, channel_id)
) WITHOUT ROWID;
";

/// The names of people whose membership ended from now on. Nothing is filled
/// in for those who were gone before (decision D-49).
const MIGRATION_2: &str = r"
-- Who left or was removed: the id their messages and audit entries go on
-- naming, and the name the party last saw. Nothing else of them is kept
-- (docs/architecture/13-profiles-access-and-hardware-keys.md section 2).
CREATE TABLE former_members (
    id      INTEGER PRIMARY KEY,   -- the id the member had; it is given to nobody else
    name    TEXT    NOT NULL,      -- the nickname, or the display name without one
    left_at INTEGER NOT NULL
);

CREATE INDEX former_members_by_end ON former_members(left_at, id);
";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migrations_are_numbered_from_one_without_a_gap() {
        for (index, migration) in MIGRATIONS.iter().enumerate() {
            assert_eq!(usize::try_from(migration.version), Ok(index + 1));
            assert!(!migration.name.is_empty());
            assert!(!migration.sql.trim().is_empty());
        }
        assert_eq!(usize::try_from(SCHEMA_VERSION), Ok(MIGRATIONS.len()));
    }
}
