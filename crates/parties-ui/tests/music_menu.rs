//! Headless tests of music: the "Music" row of the Stream menu opens a
//! menu of what plays sound, "Share music" starts what is chosen, the same
//! row stops it, and the tile of music in the room holds what can be done
//! about its sound in place of a "Watch" that would do nothing.

mod common;

use common::{Harness, close};
use lurq::app::events::MouseButton;
use parties_ui::{
    Command,
    fixtures::{self, Pictures, ROOM_GENERAL},
    model::{MusicHeard, MusicMenu, RoomStream, ShellState, StreamSource, UserId, VoiceBlockMenu},
};

/// Sara, a member of the fixture's room who is not the user.
const SARA: UserId = UserId(3);

fn menu(shell: &Harness) -> Option<MusicMenu> {
    shell.model.snapshot().music_menu
}

fn music_of(owner: UserId) -> RoomStream {
    RoomStream {
        owner,
        source: StreamSource::Music,
        quality: String::new(),
        watching: None,
        note: String::new(),
        sound: false,
        preview: None,
        preview_before: None,
    }
}

/// The room of the fixture with exactly these streams in it.
fn room_with(streams: Vec<RoomStream>) -> ShellState {
    let mut state = fixtures::glass_room(&Pictures::none());
    let me = state.me.user;
    state.me.streams.music = streams.iter().any(|stream| stream.owner == me);
    state
        .voice_rooms
        .iter_mut()
        .find(|room| room.id == ROOM_GENERAL)
        .expect("the fixture has the room")
        .streams = streams;
    state
}

#[test]
fn the_music_row_opens_a_menu_of_what_plays_sound() {
    let mut shell = Harness::room();
    shell.click("stream-button");
    shell.click("stream-music");
    let state = shell.model.snapshot();
    // The menu takes the place of the Stream menu, and nothing plays yet.
    assert_eq!(state.open_menu, None);
    assert!(!state.me.streams.is_live(StreamSource::Music));
    let opened = state.music_menu.expect("the music menu is open");
    assert_eq!(opened.room, "General");
    assert_eq!(opened.selected, Some(1));

    // A small dialog in the middle of the window, with what it is for.
    let dialog = shell.bounds("music-menu");
    assert_eq!(dialog.2, 440.0);
    assert!(close(dialog.0, (common::WIDTH as f32 - dialog.2) / 2.0));
    assert!(dialog.3 < 480.0, "a small dialog: {}", dialog.3);
    assert_eq!(shell.text("music-title"), "Share music");
    assert_eq!(
        shell.text("music-room"),
        "Everyone in General will hear it."
    );
    assert_eq!(
        shell.text("music-left-out"),
        "Your microphone and the voices of the room are not part of it."
    );

    // The whole computer first and chosen, then the applications, one row
    // under the other inside the dialog and above the buttons.
    assert_eq!(
        shell.text("music-source-1-name"),
        "Everything this computer plays"
    );
    assert_eq!(shell.text("music-source-2-name"), "Spotify");
    assert!(shell.has_class("music-source-1", "current"));
    assert!(!shell.has_class("music-source-2", "current"));
    let (first, second) = (
        shell.bounds("music-source-1"),
        shell.bounds("music-source-2"),
    );
    assert!(close(first.0, dialog.0 + 24.0) && close(first.2, dialog.2 - 48.0));
    assert!(close(second.1, first.1 + first.3 + 6.0));
    let last = shell.bounds("music-source-4");
    let start = shell.bounds("music-start");
    assert!(start.1 > last.1 + last.3);
    assert!(close(start.1 + start.3, dialog.1 + dialog.3 - 24.0));
    assert!(close(start.0 + start.2, dialog.0 + dialog.2 - 24.0));

    // A press chooses; a number the menu does not list chooses nothing.
    shell.click("music-source-2");
    assert_eq!(menu(&shell).unwrap().selected, Some(2));
    assert!(shell.has_class("music-source-2", "current"));
    shell.model.dispatch(Command::SelectMusicSource(77));
    assert_eq!(menu(&shell).unwrap().selected, Some(2));
}

#[test]
fn share_music_starts_it_and_the_same_row_stops_it() {
    let mut shell = Harness::room();
    shell.click("stream-button");
    shell.click("stream-music");
    shell.click("music-source-3");
    shell.click("music-start");
    let state = shell.model.snapshot();
    assert_eq!(state.music_menu, None);
    assert!(!shell.exists("music-menu"));
    assert!(state.me.streams.is_live(StreamSource::Music));

    // While it plays the same row stops it, without asking.
    shell.click("stream-button");
    assert!(shell.has_class("stream-music", "live"));
    shell.click("stream-music");
    let state = shell.model.snapshot();
    assert!(!state.me.streams.is_live(StreamSource::Music));
    assert_eq!(state.music_menu, None);
    assert_eq!(state.open_menu, Some(VoiceBlockMenu::Stream));
}

#[test]
fn cancel_closes_the_menu_and_nothing_plays() {
    let mut shell = Harness::with(fixtures::glass_music_menu(&Pictures::none()));
    assert!(shell.exists("music-menu"));
    shell.click("music-cancel");
    let state = shell.model.snapshot();
    assert_eq!(state.music_menu, None);
    assert!(!state.me.streams.is_live(StreamSource::Music));
    assert!(!shell.exists("music-menu"));
}

#[test]
fn a_menu_with_nothing_chosen_offers_no_start() {
    let mut state = fixtures::glass_music_menu(&Pictures::none());
    {
        let menu = state.music_menu.as_mut().expect("the menu is open");
        menu.sources.clear();
        menu.selected = None;
        menu.looking = true;
    }
    let mut shell = Harness::with(state);
    assert_eq!(
        shell.text("music-empty-line"),
        "Looking for what plays sound"
    );
    assert!(!shell.exists("music-start"));
    assert!(shell.exists("music-cancel"));
    // The dialog is lower with nothing to list, and still holds its
    // button.
    let dialog = shell.bounds("music-menu");
    let cancel = shell.bounds("music-cancel");
    assert!(close(cancel.1 + cancel.3, dialog.1 + dialog.3 - 24.0));
}

#[test]
fn the_tile_of_somebody_elses_music_has_its_volume_and_a_mute() {
    let mut shell = Harness::with(room_with(vec![music_of(SARA)]));
    let tile = "stage-stream-3";
    // Nothing to watch: no "Watch" and no way to the whole screen.
    assert!(shell.exists(tile));
    assert!(!shell.exists("stage-stream-3-watch"));
    assert!(!shell.exists("stage-stream-3-expand"));
    assert!(!shell.exists("stage-stream-3-stop"));
    assert_eq!(shell.text("stage-stream-3-caption"), "Sharing music");
    assert_eq!(shell.text("stage-stream-3-volume"), "100%");

    // The controls lie inside the tile, in one line.
    let bounds = shell.bounds(tile);
    let mute = shell.bounds("stage-stream-3-mute");
    let slider = shell.bounds("stage-stream-3-music-volume");
    let value = shell.bounds("stage-stream-3-volume");
    assert!(mute.0 > bounds.0 && value.0 + value.2 < bounds.0 + bounds.2);
    assert!(mute.0 + mute.2 < slider.0 && slider.0 + slider.2 < value.0);
    assert!(mute.1 + mute.3 < bounds.1 + bounds.3);

    // The knob goes where the slider is pressed, over the whole range,
    // and the slider keeps its width whatever the number is.
    let track = "stage-stream-3-music-volume-slider";
    for (along, volume) in [(0.0, 0..=2), (0.25, 45..=55), (0.995, 197..=200)] {
        shell.press(track, along, MouseButton::Left);
        let heard = shell.model.snapshot().music_heard;
        assert_eq!((heard.len(), heard[0].owner), (1, SARA));
        assert!(volume.contains(&heard[0].volume), "{along}: {heard:?}");
        let shown = shell.text("stage-stream-3-volume");
        assert_eq!(shown, format!("{}%", heard[0].volume));
        assert_eq!(shell.bounds("stage-stream-3-music-volume"), slider);
    }
    // The arrows of the keyboard move it too.
    shell.key("Tab");
    shell.press(track, 0.5, MouseButton::Left);
    let half = shell.model.snapshot().music_heard[0].volume;
    let mut knob = shell.tree.get_element_by_id_mut(track).expect("the slider");
    knob.focus();
    shell.key("ArrowRight");
    assert!(shell.model.snapshot().music_heard[0].volume > half);

    shell.click("stage-stream-3-mute");
    assert!(shell.model.snapshot().music_heard[0].muted);
    assert!(shell.has_class("stage-stream-3-mute", "on"));
    assert_eq!(
        shell.text("stage-stream-3-caption"),
        "Sharing music, muted for you"
    );
    shell.click("stage-stream-3-mute");
    assert!(!shell.model.snapshot().music_heard[0].muted);
    assert_eq!(shell.text("stage-stream-3-caption"), "Sharing music");
}

/// The tile and the card of who shares are two views of one volume.
#[test]
fn the_tile_and_the_card_follow_one_another() {
    let mut shell = Harness::with(room_with(vec![music_of(SARA)]));
    let on_the_tile = "stage-stream-3-volume";
    shell.right_click("member-3");
    assert_eq!(shell.text("profile-card-music-value"), "100%");
    shell.press("profile-card-music-slider", 0.25, MouseButton::Left);
    shell.click("profile-card-music-mute");
    let on_the_card = shell.text("profile-card-music-value");
    assert_ne!(on_the_card, "100%");
    assert_eq!(shell.text(on_the_tile), on_the_card);
    assert!(shell.has_class("stage-stream-3-mute", "on"));

    shell.click_between_panels();
    shell.press(
        "stage-stream-3-music-volume-slider",
        0.75,
        MouseButton::Left,
    );
    shell.click("stage-stream-3-mute");
    let moved = shell.text(on_the_tile);
    assert_ne!(moved, on_the_card);
    shell.right_click("member-3");
    assert_eq!(shell.text("profile-card-music-value"), moved);
    assert!(!shell.has_class("profile-card-music-mute", "on"));
}

/// The owner of the state answers from another thread: a slider that has
/// moved on since is not thrown back, and one that was not is.
#[test]
fn an_answer_from_before_leaves_a_slider_that_has_moved_on() {
    let shell = Harness::with(room_with(vec![music_of(SARA)]));
    let volume = shell.model.music_volume_signal(SARA);
    let mut base = shell.model.snapshot();
    base.music_heard = vec![MusicHeard::untouched(SARA)];
    volume.set(140);
    shell.model.apply_over(&base, base.clone());
    assert_eq!(volume.get_untracked(), 140);
    let mut changed = base.clone();
    changed.music_heard[0].volume = 60;
    shell.model.apply_over(&base, changed);
    assert_eq!(volume.get_untracked(), 60);
}

#[test]
fn the_tile_of_the_users_own_music_stops_it() {
    let state = room_with(Vec::new());
    let me = state.me.user;
    let mut shell = Harness::with(room_with(vec![music_of(me), music_of(SARA)]));
    let own = format!("stage-stream-{}", me.0);
    // The user's own music has no volume here: it is not played back to
    // them. Sara's has, in the grid of several streams too.
    assert!(shell.exists(&format!("{own}-stop")));
    assert!(!shell.exists(&format!("{own}-mute")));
    assert!(!shell.exists(&format!("{own}-watch")));
    assert!(shell.exists("stage-stream-3-mute"));

    shell.click(&format!("{own}-stop"));
    assert!(
        !shell
            .model
            .snapshot()
            .me
            .streams
            .is_live(StreamSource::Music)
    );
}

#[test]
fn the_menu_and_the_tiles_hold_at_the_smallest_supported_window() {
    use parties_ui::theme::metrics::{WINDOW_MIN_HEIGHT, WINDOW_MIN_WIDTH};
    let (width, height) = (WINDOW_MIN_WIDTH as f32, WINDOW_MIN_HEIGHT as f32);

    // The tiles of music next to a screen, in the grid of several streams:
    // every control stays inside its tile, and the tiles inside the panel.
    let state = room_with(Vec::new());
    let me = state.me.user;
    let mut shell = Harness::with(room_with(vec![music_of(me), music_of(SARA)]));
    shell.tree.resize(WINDOW_MIN_WIDTH, WINDOW_MIN_HEIGHT);
    shell.pass();
    let panel = shell.bounds("room-panel");
    for (tile, last) in [
        (format!("stage-stream-{}", me.0), "stop"),
        ("stage-stream-3".to_owned(), "volume"),
    ] {
        let bounds = shell.bounds(&tile);
        assert!(bounds.0 >= panel.0 && bounds.0 + bounds.2 <= panel.0 + panel.2);
        assert!(bounds.1 >= panel.1 && bounds.1 + bounds.3 <= panel.1 + panel.3);
        let control = shell.bounds(&format!("{tile}-{last}"));
        assert!(
            control.0 > bounds.0 && control.0 + control.2 <= bounds.0 + bounds.2,
            "{tile}: {control:?} in {bounds:?}"
        );
        assert!(control.1 > bounds.1 && control.1 + control.3 <= bounds.1 + bounds.3);
    }
    // The controls stand under who shares it, not over the name.
    let slider = shell.bounds("stage-stream-3-music-volume");
    let caption = shell.bounds("stage-stream-3-caption");
    assert!(slider.1 >= caption.1 + caption.3, "{slider:?} {caption:?}");
    assert!(slider.2 >= 80.0, "wide enough to be moved: {slider:?}");

    // The dialog with all its rows fits the window.
    let mut shell = Harness::with(fixtures::glass_music_menu(&Pictures::none()));
    shell.tree.resize(WINDOW_MIN_WIDTH, WINDOW_MIN_HEIGHT);
    shell.pass();
    let dialog = shell.bounds("music-menu");
    assert!(dialog.0 >= 0.0 && dialog.0 + dialog.2 <= width);
    assert!(dialog.1 >= 0.0 && dialog.1 + dialog.3 <= height);
    let start = shell.bounds("music-start");
    assert!(start.1 + start.3 <= dialog.1 + dialog.3);
}
