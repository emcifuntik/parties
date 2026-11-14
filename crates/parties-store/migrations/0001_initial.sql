-- Schema version 1 of the Parties client database.
--
-- Times are milliseconds since the Unix epoch. Identifiers that come from a
-- server (channels, voice rooms) are unsigned 64-bit numbers, stored with
-- the same bits as a signed one. No table holds a secret: identity keys and
-- recovery phrases live in the keystore.

-- The parties the user has added (the protocol calls a party a server).
CREATE TABLE parties (
    id                INTEGER PRIMARY KEY AUTOINCREMENT,
    -- Place in the list; the list is read in order of (position, id).
    position          INTEGER NOT NULL,
    -- A DNS name in lowercase, an IPv4 address, or an IPv6 address in
    -- square brackets.
    host              TEXT    NOT NULL,
    port              INTEGER NOT NULL CHECK (port BETWEEN 1 AND 65535),
    name              TEXT    NOT NULL,
    -- The name of a built-in picture.
    icon              TEXT    NOT NULL,
    -- The pinned identity key of the server, and when it was pinned.
    server_key        BLOB    CHECK (server_key IS NULL OR length(server_key) = 32),
    pinned_at         INTEGER,
    last_connected_at INTEGER,
    last_channel      INTEGER,
    last_voice_room   INTEGER,
    -- The user's name in this party; NULL uses the display name.
    nickname          TEXT,
    added_at          INTEGER NOT NULL,
    CHECK ((server_key IS NULL) = (pinned_at IS NULL)),
    UNIQUE (host, port)
) STRICT;

-- A pin names one server, wherever it is reachable.
CREATE UNIQUE INDEX parties_server_key
    ON parties (server_key)
    WHERE server_key IS NOT NULL;

-- The keys of the user's identity: the public half and where the secret
-- half is kept.
CREATE TABLE identity_keys (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    -- 1 for the key that signs in by default, 0 for a linked key.
    is_primary    INTEGER NOT NULL CHECK (is_primary IN (0, 1)),
    -- 1 Ed25519, 2 WebAuthn ES256, 3 WebAuthn Ed25519.
    algorithm     INTEGER NOT NULL,
    public_key    BLOB    NOT NULL UNIQUE,
    -- 1 this device's keystore, 2 a passkey (and this device's keystore
    -- once unlocked here), 3 a hardware key.
    home          INTEGER NOT NULL,
    -- The derivation of the recovery phrase, 1 or 2; NULL when the key has
    -- no phrase.
    derivation    INTEGER,
    -- The id of the passkey or of the hardware-key credential.
    credential_id BLOB,
    label         TEXT    NOT NULL,
    added_at      INTEGER NOT NULL,
    last_used_at  INTEGER
) STRICT;

CREATE UNIQUE INDEX identity_keys_primary
    ON identity_keys (is_primary)
    WHERE is_primary = 1;

-- The parties whose server is known to hold a key of the user.
CREATE TABLE key_links (
    key_id    INTEGER NOT NULL REFERENCES identity_keys (id) ON DELETE CASCADE,
    party_id  INTEGER NOT NULL REFERENCES parties (id) ON DELETE CASCADE,
    linked_at INTEGER NOT NULL,
    PRIMARY KEY (key_id, party_id)
) STRICT, WITHOUT ROWID;

-- Application settings, one row per value: "voice.output_volume". A missing
-- row is the default.
CREATE TABLE settings (
    key   TEXT PRIMARY KEY,
    value ANY  NOT NULL
) STRICT, WITHOUT ROWID;

-- The user's picture: the normalised file and its SHA-512.
CREATE TABLE profile_picture (
    id         INTEGER PRIMARY KEY CHECK (id = 1),
    bytes      BLOB    NOT NULL,
    sha512     BLOB    NOT NULL CHECK (length(sha512) = 64),
    -- 1 JPEG, 2 PNG.
    media_type INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
) STRICT;

-- Where each window was when it was last closed.
CREATE TABLE window_state (
    window    TEXT    PRIMARY KEY,
    x         INTEGER,
    y         INTEGER,
    width     INTEGER NOT NULL,
    height    INTEGER NOT NULL,
    maximised INTEGER NOT NULL CHECK (maximised IN (0, 1)),
    CHECK ((x IS NULL) = (y IS NULL))
) STRICT, WITHOUT ROWID;
