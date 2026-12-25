-- Rows for every table of schema version 2, in the forms the client writes.
-- The migration tests put them into a version 2 database before they run
-- the migrations that follow; `tests/open.rs` reads them through the API.

INSERT INTO parties (id, position, host, port, name, icon, server_key, pinned_at,
                     last_connected_at, last_channel, last_voice_room, nickname, added_at)
VALUES
    -- The server key is the public key of the Ed25519 seed of 32 bytes 0x07.
    (1, 0, 'voice.example.org', 7800, 'Night Shift', 'moon',
     x'ea4a6c63e29c520abef5507b132ec5f9954776aebebe7b92421eea691446d22c', 1760000000000,
     1760000500000, 81985529216486895, -2, 'sam@night', 1759990000000),
    (2, 1, '[2001:db8::7]', 7801, 'Film Club', 'film', NULL, NULL, NULL, NULL, NULL, NULL,
     1759995000000),
    (3, 2, '192.0.2.7', 65535, 'Old Server', 'an icon of a later version', NULL, NULL, NULL,
     NULL, NULL, NULL, 1759996000000);

INSERT INTO identity_keys (id, is_primary, algorithm, public_key, home, derivation, credential_id,
                           label, added_at, last_used_at)
VALUES
    -- A software key with a recovery phrase.
    (1, 1, 1, x'93a5f261984931e0df5c7434b16d468efb1953098d3cad4fa1506b9e052e7fc7', 1, 2, NULL,
     'This device', 1759990000000, 1760000500000),
    -- A passkey-derived key.
    (2, 0, 1, x'ea4a6c63e29c520abef5507b132ec5f9954776aebebe7b92421eea691446d22c', 2, 2,
     x'0102030405060708', 'Passkey', 1759991000000, NULL),
    -- A hardware key with a P-256 credential.
    (3, 0, 2, x'04aabbccddeeff00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff00112233445566778899',
     3, NULL, x'f00dfeed', 'YubiKey 5C NFC', 1759992000000, 1759999000000);

INSERT INTO key_links (key_id, party_id, linked_at)
VALUES (1, 1, 1760000000000), (1, 2, 1760000100000), (2, 1, 1760000200000);

INSERT INTO settings (key, value)
VALUES
    ('account.display_name', 'sam'),
    ('voice.input_mode', 'push-to-talk'),
    ('voice.output_volume', 80),
    ('voice.echo_cancellation', 1),
    ('video.share_bitrate_kbps', 9000),
    ('hotkeys.push-to-talk', '0:m4'),
    ('hotkeys.toggle-camera', 'none'),
    ('app.close_to_tray', 0),
    ('appearance.light', 'ember');

INSERT INTO profile_picture (id, bytes, sha512, media_type, updated_at)
VALUES
    -- The eight bytes every PNG starts with, and their SHA-512.
    (1, x'89504e470d0a1a0a',
     x'eb8b54891fd672eac48562b91e44b94204c0122580ba6f48fda9aa7ad8d969618b34c5e1629aeddaf959f7bd382972218d077d33afb988f35a1447c4c7837de1',
     2, 1759993000000);

INSERT INTO window_state (window, x, y, width, height, maximised)
VALUES ('main', 120, 80, 1280, 800, 0), ('stream', NULL, NULL, 960, 540, 1);

INSERT INTO member_audio (party_id, user_id, voice_volume, voice_muted, stream_volume,
                          stream_muted, music_volume, music_muted, changed)
VALUES
    (1, 7, 40, 0, 100, 1, 25, 0, 1),
    -- A user id above the signed range is stored as a negative number.
    (1, -2, 100, 1, 100, 0, 100, 0, 2),
    (2, 7, 200, 0, 100, 0, 100, 0, 1);
