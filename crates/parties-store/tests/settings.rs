//! Settings: defaults, a round trip of every value, and what happens to
//! values that do not fit.

mod common;

use common::dir;
use parties_store::settings::{
    AccountSettings, AppSettings, AppearanceSettings, CameraResolution, Chord, CodecChoice,
    FrameRate, HotkeyAction, HotkeyBinding, HotkeySettings, InputMode, Key, Light, Modifiers,
    PICTURE_CACHE_RANGE_MIB, PUSH_TO_TALK_RELEASE_RANGE, SENSITIVITY_RANGE, SHARE_BITRATE_RANGE,
    ShareScale, StorageSettings, UpdateChannel, UpdateSettings, VOLUME_RANGE, VideoSettings,
    VoiceSettings, defaults,
};
use parties_store::{Settings, Store, StoreError, TextProblem};
use rusqlite::Connection;

fn store() -> Store {
    Store::open_in_memory().expect("a database in memory")
}

/// Settings in which every value differs from its default.
fn changed() -> Settings {
    let chord = |modifiers, keys: &[Key]| {
        HotkeyBinding::Chord(Chord::new(modifiers, keys).expect("a valid chord"))
    };
    let mut hotkeys = HotkeySettings::default();
    hotkeys.set(
        HotkeyAction::PushToTalk,
        chord(Modifiers::NONE, &[Key::Mouse(4)]),
    );
    hotkeys.set(
        HotkeyAction::ToggleMute,
        chord(Modifiers::CTRL.with(Modifiers::SHIFT), &[Key::Code(77)]),
    );
    hotkeys.set(HotkeyAction::ToggleDeafen, HotkeyBinding::Unset);
    hotkeys.set(
        HotkeyAction::ToggleScreenShare,
        chord(Modifiers::ALT, &[Key::Code(71), Key::Code(68)]),
    );
    hotkeys.set(
        HotkeyAction::ShareActiveWindow,
        chord(Modifiers::ALT, &[Key::Code(69)]),
    );
    hotkeys.set(
        HotkeyAction::ToggleCamera,
        chord(Modifiers::META, &[Key::Code(67)]),
    );
    hotkeys.set(HotkeyAction::DiagnosticsOverlay, HotkeyBinding::Unset);
    hotkeys.set(
        HotkeyAction::PushToMute,
        chord(Modifiers::NONE, &[Key::Mouse(5)]),
    );

    Settings {
        account: AccountSettings {
            display_name: "Sam".to_owned(),
        },
        voice: VoiceSettings {
            input_device: Some("Microphone (USB Audio)".to_owned()),
            output_device: Some("Speakers (USB Audio)".to_owned()),
            input_mode: InputMode::PushToTalk,
            sensitivity_db: -36,
            noise_suppression: false,
            echo_cancellation: true,
            automatic_gain: true,
            input_volume: 65,
            output_volume: 80,
            push_to_talk_release_ms: 250,
            stream_volume: 150,
            auxiliary_volume: 25,
            auxiliary_send_volume: 200,
        },
        video: VideoSettings {
            camera_device: Some("USB Camera".to_owned()),
            camera_resolution: CameraResolution::P1080,
            camera_frame_rate: FrameRate::Fps60,
            codec: CodecChoice::H265,
            share_scale: ShareScale::Half,
            share_frame_rate: FrameRate::Fps120,
            share_bitrate_kbps: 9000,
            share_audio: false,
        },
        hotkeys,
        app: AppSettings {
            sound_mentions: false,
            sound_room: false,
            sound_streams: false,
            notice_mentions: true,
            notice_room: true,
            notice_streams: true,
            notice_own_stream: true,
            notification_sound: "glass".to_owned(),
            notification_volume: 0,
            do_not_disturb: true,
            start_with_system: true,
            start_minimised: true,
            close_to_tray: false,
            language: Some("de".to_owned()),
            diagnostics_overlay: true,
            crash_reports: false,
            recent_emoji: vec!["\u{1f525}".to_owned(), "\u{1f44d}\u{1f3fd}".to_owned()],
        },
        updates: UpdateSettings {
            channel: Some(UpdateChannel::Stable),
            feature: Some("new-mixer".to_owned()),
            removed_feature: Some("vertical-tabs".to_owned()),
        },
        appearance: AppearanceSettings {
            light: Light::Moss,
            backdrop_blur: false,
            show_chat_images: false,
            reduce_motion: true,
        },
        storage: StorageSettings {
            picture_cache_mib: 1024,
        },
    }
}

/// How many values each group has: one row each when none is the default.
const ROWS: [(&str, i64); 8] = [
    ("account", 1),
    ("voice", 13),
    ("video", 8),
    ("hotkeys", 8),
    ("app", 17),
    ("updates", 3),
    ("appearance", 4),
    ("storage", 1),
];

fn rows(conn: &Connection, group: &str) -> i64 {
    conn.query_row(
        "SELECT count(*) FROM settings WHERE key LIKE ?1",
        [format!("{group}.%")],
        |row| row.get(0),
    )
    .expect("a row count")
}

#[test]
fn the_defaults_are_the_documented_ones() {
    let settings = store().settings().expect("the settings of a new database");
    assert_eq!(settings, Settings::default());

    assert_eq!(settings.account.display_name, "");

    let voice = &settings.voice;
    assert_eq!(voice.input_device, None);
    assert_eq!(voice.output_device, None);
    assert_eq!(voice.input_mode, InputMode::VoiceActivity);
    assert_eq!(voice.sensitivity_db, -54);
    assert!(voice.noise_suppression);
    assert!(!voice.echo_cancellation);
    assert!(!voice.automatic_gain);
    assert_eq!(voice.input_volume, 100);
    assert_eq!(voice.output_volume, 100);
    assert_eq!(voice.push_to_talk_release_ms, 0);
    assert_eq!(voice.stream_volume, 100);
    assert_eq!(voice.auxiliary_volume, 100);
    assert_eq!(voice.auxiliary_send_volume, 100);

    let video = &settings.video;
    assert_eq!(video.camera_device, None);
    assert_eq!(video.camera_resolution, CameraResolution::P720);
    assert_eq!(video.camera_frame_rate, FrameRate::Fps30);
    assert_eq!(video.codec, CodecChoice::Automatic);
    assert_eq!(video.share_scale, ShareScale::Source);
    assert_eq!(video.share_frame_rate, FrameRate::Fps60);
    assert_eq!(video.share_bitrate_kbps, 8000);
    assert!(video.share_audio);

    for action in HotkeyAction::ALL {
        assert_eq!(settings.hotkeys.binding(*action), &HotkeyBinding::Default);
    }

    let app = &settings.app;
    assert_eq!(app.notification_sound, "soft-chime");
    assert_eq!(app.notification_volume, 100);
    assert!(!app.start_with_system);
    assert!(!app.start_minimised);
    assert!(app.close_to_tray);
    assert_eq!(app.language, None);
    assert!(!app.diagnostics_overlay);
    assert!(app.recent_emoji.is_empty());

    // Nobody chose: the build says what is followed.
    assert_eq!(settings.updates.channel, None);
    assert_eq!(settings.updates.feature, None);
    assert_eq!(settings.updates.removed_feature, None);

    assert_eq!(settings.appearance.light, Light::Night);
    assert!(settings.appearance.backdrop_blur);
    assert!(settings.appearance.show_chat_images);

    assert_eq!(settings.storage.picture_cache_mib, 256);
    assert!(PICTURE_CACHE_RANGE_MIB.contains(&defaults::PICTURE_CACHE_MIB));

    // The constants are where the defaults come from, and they are inside
    // the ranges.
    assert_eq!(voice.sensitivity_db, defaults::SENSITIVITY_DB);
    assert_eq!(video.share_bitrate_kbps, defaults::SHARE_BITRATE_KBPS);
    assert!(SENSITIVITY_RANGE.contains(&defaults::SENSITIVITY_DB));
    assert!(VOLUME_RANGE.contains(&defaults::VOLUME));
    assert!(PUSH_TO_TALK_RELEASE_RANGE.contains(&defaults::PUSH_TO_TALK_RELEASE_MS));
    assert!(SHARE_BITRATE_RANGE.contains(&defaults::SHARE_BITRATE_KBPS));
}

#[test]
fn every_setting_survives_closing_and_opening_the_database() {
    let dir = dir();
    let path = dir.path().join("client.sqlite");
    let changed = changed();

    // The fixture really changes every value: no group equals its default.
    let default = Settings::default();
    assert_ne!(changed.account, default.account);
    assert_ne!(changed.voice, default.voice);
    assert_ne!(changed.video, default.video);
    assert_ne!(changed.hotkeys, default.hotkeys);
    assert_ne!(changed.app, default.app);
    assert_ne!(changed.updates, default.updates);
    assert_ne!(changed.appearance, default.appearance);
    assert_ne!(changed.storage, default.storage);

    let mut store = Store::open(&path).unwrap();
    store.set_settings(&changed).unwrap();
    assert_eq!(store.settings().unwrap(), changed);
    drop(store);

    let store = Store::open(&path).unwrap();
    assert_eq!(store.settings().unwrap(), changed);
    assert_eq!(store.account_settings().unwrap(), changed.account);
    assert_eq!(store.voice_settings().unwrap(), changed.voice);
    assert_eq!(store.video_settings().unwrap(), changed.video);
    assert_eq!(store.hotkey_settings().unwrap(), changed.hotkeys);
    assert_eq!(store.app_settings().unwrap(), changed.app);
    assert_eq!(store.update_settings().unwrap(), changed.updates);
    assert_eq!(store.appearance_settings().unwrap(), changed.appearance);
    drop(store);

    // Every value has a row of its own: two values that shared a key would
    // show as a missing row here.
    let conn = Connection::open(&path).unwrap();
    for (group, count) in ROWS {
        assert_eq!(rows(&conn, group), count, "rows of {group}");
    }
}

#[test]
fn each_group_is_written_by_itself() {
    let changed = changed();
    let default = Settings::default();

    let mut store = store();
    store.set_voice_settings(&changed.voice).unwrap();
    let read = store.settings().unwrap();
    assert_eq!(read.voice, changed.voice);
    assert_eq!(read.video, default.video);
    assert_eq!(read.app, default.app);

    store.set_account_settings(&changed.account).unwrap();
    store.set_video_settings(&changed.video).unwrap();
    store.set_hotkey_settings(&changed.hotkeys).unwrap();
    store.set_app_settings(&changed.app).unwrap();
    store.set_update_settings(&changed.updates).unwrap();
    store.set_appearance_settings(&changed.appearance).unwrap();
    store.set_storage_settings(&changed.storage).unwrap();
    assert_eq!(store.settings().unwrap(), changed);

    // Going back to the defaults, group by group.
    store.set_voice_settings(&default.voice).unwrap();
    assert_eq!(store.voice_settings().unwrap(), default.voice);
    assert_eq!(store.video_settings().unwrap(), changed.video);
    store.set_settings(&default).unwrap();
    assert_eq!(store.settings().unwrap(), default);
}

#[test]
fn a_value_equal_to_its_default_has_no_row() {
    let dir = dir();
    let path = dir.path().join("client.sqlite");
    let mut store = Store::open(&path).unwrap();
    store.set_settings(&changed()).unwrap();

    // One value changed, the rest of the group at its default.
    let voice = VoiceSettings {
        output_volume: 70,
        ..VoiceSettings::default()
    };
    store.set_voice_settings(&voice).unwrap();
    store.set_app_settings(&AppSettings::default()).unwrap();
    assert_eq!(store.voice_settings().unwrap(), voice);
    drop(store);

    let conn = Connection::open(&path).unwrap();
    assert_eq!(rows(&conn, "voice"), 1);
    assert_eq!(rows(&conn, "app"), 0);
    let stored: i64 = conn
        .query_row(
            "SELECT value FROM settings WHERE key = 'voice.output_volume'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(stored, 70);
}

#[test]
fn every_named_value_reads_back() {
    let mut store = store();

    for &input_mode in InputMode::ALL {
        let voice = VoiceSettings {
            input_mode,
            ..VoiceSettings::default()
        };
        store.set_voice_settings(&voice).unwrap();
        assert_eq!(store.voice_settings().unwrap().input_mode, input_mode);
        assert_eq!(InputMode::from_name(input_mode.name()), Some(input_mode));
    }
    for &camera_resolution in CameraResolution::ALL {
        for &rate in FrameRate::ALL {
            let video = VideoSettings {
                camera_resolution,
                camera_frame_rate: rate,
                share_frame_rate: rate,
                ..VideoSettings::default()
            };
            store.set_video_settings(&video).unwrap();
            assert_eq!(store.video_settings().unwrap(), video);
        }
    }
    for &codec in CodecChoice::ALL {
        for &share_scale in ShareScale::ALL {
            let video = VideoSettings {
                codec,
                share_scale,
                ..VideoSettings::default()
            };
            store.set_video_settings(&video).unwrap();
            assert_eq!(store.video_settings().unwrap(), video);
        }
    }
    for &light in Light::ALL {
        for backdrop_blur in [true, false] {
            let appearance = AppearanceSettings {
                light,
                backdrop_blur,
                // The other way round, so that each is seen both ways.
                show_chat_images: !backdrop_blur,
                reduce_motion: backdrop_blur,
            };
            store.set_appearance_settings(&appearance).unwrap();
            assert_eq!(store.appearance_settings().unwrap(), appearance);
        }
    }
    assert_eq!(Light::ALL.len(), 8);
    assert_eq!(FrameRate::Fps120.fps(), 120);
    assert_eq!(CameraResolution::P1080.height(), 1080);
    assert_eq!(Light::from_name("no-such-light"), None);
}

#[test]
fn every_action_takes_every_kind_of_binding() {
    let mut store = store();
    let chord = Chord::new(
        Modifiers::CTRL.with(Modifiers::ALT).with(Modifiers::META),
        &[
            Key::Code(0),
            Key::Code(u32::MAX),
            Key::Mouse(1),
            Key::Mouse(16),
        ],
    )
    .unwrap();
    assert_eq!(chord.keys().len(), 4);
    assert!(chord.modifiers().contains(Modifiers::META));

    for &action in HotkeyAction::ALL {
        for binding in [
            HotkeyBinding::Chord(chord.clone()),
            HotkeyBinding::Unset,
            HotkeyBinding::Default,
        ] {
            let mut hotkeys = HotkeySettings::default();
            hotkeys.set(action, binding.clone());
            store.set_hotkey_settings(&hotkeys).unwrap();
            let read = store.hotkey_settings().unwrap();
            assert_eq!(read.binding(action), &binding, "{action:?}");
            // The other actions are untouched.
            for &other in HotkeyAction::ALL {
                if other != action {
                    assert_eq!(read.binding(other), &HotkeyBinding::Default);
                }
            }
        }
    }

    let mut hotkeys = changed().hotkeys;
    store.set_hotkey_settings(&hotkeys).unwrap();
    hotkeys.reset();
    assert_eq!(hotkeys, HotkeySettings::default());
    store.set_hotkey_settings(&hotkeys).unwrap();
    assert_eq!(store.hotkey_settings().unwrap(), HotkeySettings::default());
}

#[test]
fn a_number_outside_its_range_is_brought_to_the_nearest_bound() {
    let mut store = store();
    let voice = VoiceSettings {
        sensitivity_db: 12,
        output_volume: 900,
        push_to_talk_release_ms: 5000,
        stream_volume: 201,
        ..VoiceSettings::default()
    };
    store.set_voice_settings(&voice).unwrap();
    let read = store.voice_settings().unwrap();
    assert_eq!(read.sensitivity_db, 0);
    assert_eq!(read.output_volume, 200);
    assert_eq!(read.push_to_talk_release_ms, 1000);
    assert_eq!(read.stream_volume, 200);

    let voice = VoiceSettings {
        sensitivity_db: -90,
        ..VoiceSettings::default()
    };
    store.set_voice_settings(&voice).unwrap();
    assert_eq!(store.voice_settings().unwrap().sensitivity_db, -60);

    for (asked, stored) in [
        (0, 500),
        (499, 500),
        (500, 500),
        (50_000, 50_000),
        (u32::MAX, 50_000),
    ] {
        let video = VideoSettings {
            share_bitrate_kbps: asked,
            ..VideoSettings::default()
        };
        store.set_video_settings(&video).unwrap();
        assert_eq!(store.video_settings().unwrap().share_bitrate_kbps, stored);
    }

    // The limit of the picture cache has a floor and a ceiling.
    for (asked, stored) in [
        (0, 64),
        (63, 64),
        (64, 64),
        (512, 512),
        (4096, 4096),
        (u32::MAX, 4096),
    ] {
        let storage = StorageSettings {
            picture_cache_mib: asked,
        };
        store.set_storage_settings(&storage).unwrap();
        assert_eq!(store.storage_settings().unwrap().picture_cache_mib, stored);
    }
}

#[test]
fn rows_this_version_cannot_use_read_as_the_default() {
    let dir = dir();
    let path = dir.path().join("client.sqlite");
    drop(Store::open(&path).unwrap());

    // What a damaged file, a later version or a curious user leaves behind.
    let conn = Connection::open(&path).unwrap();
    conn.execute_batch(
        "INSERT INTO settings (key, value) VALUES
            ('voice.noise_suppression', 'yes'),
            ('voice.echo_cancellation', 2),
            ('voice.automatic_gain', 1.0),
            ('voice.input_mode', 'telepathy'),
            ('voice.output_volume', 100000),
            ('voice.sensitivity_db', -9223372036854775807),
            ('voice.stream_volume', 'loud'),
            ('voice.input_device', 7),
            ('voice.output_device', x'00ff'),
            ('voice.a_setting_of_a_later_version', 1),
            ('voicemail.output_volume', 3),
            ('video.share_frame_rate', '144'),
            ('video.codec', 'vp9'),
            ('video.camera_device', ''),
            ('hotkeys.push-to-talk', '3:k77+k77'),
            ('hotkeys.toggle-mute', 12),
            ('hotkeys.no-such-action', '0:m4'),
            ('app.language', 'de'),
            ('app.notification_sound', char(7)),
            ('account.display_name', 'a name that is far longer than thirty-two characters'),
            ('appearance.light', 'NIGHT'),
            ('appearance.backdrop_blur', -1);",
    )
    .unwrap();
    conn.execute(
        "INSERT INTO settings (key, value) VALUES ('video.camera_device', ?1) \
         ON CONFLICT (key) DO UPDATE SET value = excluded.value",
        ["x".repeat(10_000)],
    )
    .unwrap();
    drop(conn);

    let store = Store::open(&path).unwrap();
    let read = store.settings().expect("settings, whatever the rows hold");
    let expected = Settings {
        voice: VoiceSettings {
            // Numbers are brought into their range; the rest is unusable.
            output_volume: 200,
            sensitivity_db: -60,
            ..VoiceSettings::default()
        },
        app: AppSettings {
            // The one row that is fine.
            language: Some("de".to_owned()),
            ..AppSettings::default()
        },
        ..Settings::default()
    };
    assert_eq!(read, expected);
}

#[test]
fn a_text_that_does_not_fit_is_refused_and_nothing_is_written() {
    let mut store = store();
    let before = changed();
    store.set_settings(&before).unwrap();

    let refused = |result: Result<(), StoreError>, expected_field: &str, expected: TextProblem| {
        match result {
            Err(StoreError::Text { field, problem }) => {
                assert_eq!(field, expected_field);
                assert_eq!(problem, expected);
            }
            other => panic!("{other:?}"),
        }
    };

    let mut account = before.account.clone();
    account.display_name = "n".repeat(33);
    refused(
        store.set_account_settings(&account),
        "display name",
        TextProblem::TooLong { max_chars: 32 },
    );
    account.display_name = "two\nlines".to_owned();
    refused(
        store.set_account_settings(&account),
        "display name",
        TextProblem::Character,
    );

    let mut voice = before.voice.clone();
    voice.output_volume = 10;
    voice.input_device = Some("d".repeat(257));
    refused(
        store.set_voice_settings(&voice),
        "input device",
        TextProblem::TooLong { max_chars: 256 },
    );
    voice.input_device = Some(String::new());
    refused(
        store.set_voice_settings(&voice),
        "input device",
        TextProblem::Empty,
    );

    // One bad group refuses the whole of `set_settings`.
    let mut all = Settings::default();
    all.app.language = Some("\u{202E}".to_owned());
    refused(store.set_settings(&all), "language", TextProblem::Character);

    assert_eq!(store.settings().unwrap(), before);

    // The longest texts that fit do.
    let mut voice = before.voice.clone();
    voice.input_device = Some("\u{444}".repeat(256));
    store.set_voice_settings(&voice).unwrap();
    assert_eq!(store.voice_settings().unwrap(), voice);
    let mut account = before.account;
    account.display_name = "\u{1F600}".repeat(32);
    store.set_account_settings(&account).unwrap();
    assert_eq!(store.account_settings().unwrap(), account);
}

#[test]
fn an_empty_name_means_not_set() {
    let mut store = store();
    let mut settings = changed();
    settings.account.display_name = String::new();
    settings.app.notification_sound = String::new();
    store.set_settings(&settings).unwrap();

    let read = store.settings().unwrap();
    assert_eq!(read.account.display_name, "");
    // A sound that is not set is the default sound.
    assert_eq!(read.app.notification_sound, defaults::NOTIFICATION_SOUND);
}
