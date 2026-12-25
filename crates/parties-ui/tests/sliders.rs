//! Headless tests of every slider of the window: its track stays where it
//! is, and as wide as it is, whatever value it is moved to. A track that
//! gave way to a longer number would move under the pointer that drags it.

mod common;

use common::{Harness, screens::SIZES};
use parties_ui::{
    Command,
    fixtures::{self, Pictures, ROOM_GENERAL},
    model::{PictureCrop, RoomStream, SettingsPage, ShellState, StreamSource, UserId},
};

/// A member of the fixture's room who is not the user.
const SARA: UserId = UserId(3);

/// Percents of one, two and three figures, with narrow and with wide ones.
const PERCENTS: [i32; 8] = [0, 1, 9, 44, 99, 100, 111, 200];

/// Moves the slider `id` of `shell` to each of `values`, at every size a
/// window takes. `value` is the id of the number behind the track, if it is
/// in the same row.
fn stays(
    mut shell: Harness,
    (id, value): (&str, Option<&str>),
    values: &[i32],
    set: impl Fn(&Harness, i32),
) {
    for size in SIZES {
        shell.tree.resize(size.0, size.1);
        shell.pass();
        let mut first = None;
        for &to in values {
            set(&shell, to);
            shell.pass();
            let track = shell.bounds(id);
            let at = format!("{id} at {to} in {size:?}");
            assert!(track.2 > 0.0, "{at} has no width");
            assert_eq!(*first.get_or_insert(track), track, "{at}");
            // A number for which a short bar has no room is not laid out.
            let Some((x, _, width, _)) = value.map(|value| shell.bounds(value)) else {
                continue;
            };
            assert!(
                width == 0.0 || x >= track.0 + track.2,
                "{at}: the number is at {x}, over the track {track:?}"
            );
        }
    }
}

#[test]
fn the_volume_of_the_notifications() {
    stays(
        Harness::settings(SettingsPage::AppAndNotifications),
        ("app-sound-volume", Some("app-sound-volume-value")),
        &PERCENTS,
        |shell, to| shell.model.sound_volume_signal().set(to),
    );
}

#[test]
fn the_volume_of_a_watched_stream() {
    stays(
        Harness::stream(),
        ("stream-volume", Some("stream-volume-value")),
        &PERCENTS,
        |shell, to| shell.model.stream_volume_signal().set(to),
    );
}

/// The room of the fixture, in which Sara alone shares music.
fn room_with_music() -> ShellState {
    let mut state = fixtures::glass_room(&Pictures::none());
    let room = state
        .voice_rooms
        .iter_mut()
        .find(|room| room.id == ROOM_GENERAL)
        .expect("the fixture has the room");
    room.streams = vec![RoomStream {
        owner: SARA,
        source: StreamSource::Music,
        quality: String::new(),
        watching: None,
        note: String::new(),
        sound: false,
        preview: None,
        preview_before: None,
    }];
    state
}

#[test]
fn the_volume_of_somebody_elses_music() {
    stays(
        Harness::with(room_with_music()),
        ("stage-stream-3-music-volume", Some("stage-stream-3-volume")),
        &PERCENTS,
        |shell, to| shell.model.dispatch(Command::SetMusicVolume(SARA, to)),
    );
}

#[test]
fn the_volumes_on_the_card_of_a_member() {
    let card = || {
        let mut shell = Harness::with(room_with_music());
        shell.right_click("member-3");
        shell
    };
    stays(
        card(),
        ("profile-card-volume", None),
        &PERCENTS,
        |shell, to| shell.model.card_volume_signal().set(to),
    );
    stays(
        card(),
        ("profile-card-music", None),
        &PERCENTS,
        |shell, to| shell.model.dispatch(Command::SetMusicVolume(SARA, to)),
    );
}

#[test]
fn the_sliders_of_voice_and_video() {
    let voice = || Harness::settings(SettingsPage::VoiceAndAudio);
    stays(
        voice(),
        ("voice-output-volume", None),
        &[0, 9, 44, 99, 100],
        |shell, to| shell.model.output_volume_signal().set(to),
    );
    stays(
        voice(),
        ("voice-sensitivity", None),
        &[-60, -44, -11, -9, 0],
        |shell, to| shell.model.sensitivity_signal().set(to),
    );
    stays(
        Harness::settings(SettingsPage::VideoAndSharing),
        ("video-bitrate", None),
        &[1, 9, 11, 44, 100],
        |shell, to| shell.model.share_bitrate_signal().set(to),
    );
}

#[test]
fn the_zoom_of_a_picture_being_adjusted() {
    let mut shell = Harness::settings(SettingsPage::Profile);
    shell.click("profile-change-picture");
    shell.pass();
    stays(
        shell,
        ("crop-zoom", None),
        &[PictureCrop::ZOOM_MIN, 111, 244, PictureCrop::ZOOM_MAX],
        |shell, to| shell.model.crop_zoom_signal().set(to),
    );
}

/// Every slider hears the keyboard: an arrow is a step, Home and End are
/// its ends.
#[test]
fn the_keys_move_every_slider() {
    let settings = |page| {
        let mut state = fixtures::glass_settings(&Pictures::none(), page);
        // A hotkey that is being recorded takes every key.
        state.hotkeys.capturing = None;
        Harness::with(state)
    };
    let mut card = Harness::new();
    card.right_click("member-2");
    let mut crop = settings(SettingsPage::Profile);
    crop.click("profile-change-picture");
    crop.pass();
    let sliders = [
        (
            "app-sound-volume",
            settings(SettingsPage::AppAndNotifications),
        ),
        ("voice-output-volume", settings(SettingsPage::VoiceAndAudio)),
        ("voice-sensitivity", settings(SettingsPage::VoiceAndAudio)),
        ("video-bitrate", settings(SettingsPage::VideoAndSharing)),
        ("stream-volume", Harness::stream()),
        ("profile-card-volume", card),
        ("crop-zoom", crop),
    ];
    for (id, mut shell) in sliders {
        let value = |shell: &Harness| match id {
            "app-sound-volume" => shell.model.sound_volume_signal(),
            "voice-output-volume" => shell.model.output_volume_signal(),
            "voice-sensitivity" => shell.model.sensitivity_signal(),
            "video-bitrate" => shell.model.share_bitrate_signal(),
            "stream-volume" => shell.model.stream_volume_signal(),
            "profile-card-volume" => shell.model.card_volume_signal(),
            _ => shell.model.crop_zoom_signal(),
        };
        shell.click(&format!("{id}-slider"));
        let middle = value(&shell).get_untracked();
        shell.key("ArrowLeft");
        assert_eq!(value(&shell).get_untracked(), middle - 1, "{id}");
        shell.key("Home");
        let least = value(&shell).get_untracked();
        shell.key("End");
        let most = value(&shell).get_untracked();
        assert!(
            least < middle - 1 && middle < most,
            "{id}: {least} to {most}"
        );
    }
}
