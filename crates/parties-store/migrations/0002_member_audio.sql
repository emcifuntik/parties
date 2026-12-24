-- Schema version 2: how the user hears single members.

-- One row for each member of a party whom the user hears differently from
-- the default: their voice, the sound of the stream they share, and the
-- music they share, each with a volume in percent and a mute for the user
-- alone. As in `settings`, a value that is out of its range is not refused
-- here: it reads as the default.
CREATE TABLE member_audio (
    party_id      INTEGER NOT NULL REFERENCES parties (id) ON DELETE CASCADE,
    -- The member: a user id of the party.
    user_id       INTEGER NOT NULL,
    voice_volume  INTEGER NOT NULL,
    voice_muted   INTEGER NOT NULL,
    stream_volume INTEGER NOT NULL,
    stream_muted  INTEGER NOT NULL,
    music_volume  INTEGER NOT NULL,
    music_muted   INTEGER NOT NULL,
    -- The order of the changes in the party: the highest is the newest.
    changed       INTEGER NOT NULL,
    PRIMARY KEY (party_id, user_id)
) STRICT, WITHOUT ROWID;
