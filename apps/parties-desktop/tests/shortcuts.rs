//! The capture of a shortcut for the Hotkeys page, end to end on the fake
//! keyboard: it ends with its page and with the focus, and keys another
//! action has are not taken from it unasked.

mod support;

use parties_desktop::services::fake::Fakes;
use parties_desktop::shell::Shell;
use parties_store::settings::{Chord, HotkeyAction, HotkeyBinding, Key, Modifiers};
use parties_ui::Command;
use parties_ui::model::{self, SettingsPage, View};
use support::{POLL, STEP, setup, shows, soon, start, until};

/// Lets go of every key, and gives the thread that reads the keys the
/// time to see them up: it looks every eight milliseconds.
async fn let_go(fakes: &Fakes) {
    fakes.keys.release();
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
}

/// Gives the thread that reads the keys the time to begin a capture: it
/// begins once a reading has seen no key.
async fn pause() {
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
}

/// The keys the Hotkeys page shows for an action.
fn shown_keys(shell: &Shell, action: model::HotkeyAction) -> Option<String> {
    shell
        .model()
        .hotkeys()
        .shortcut(action)
        .and_then(|shortcut| shortcut.keys.as_ref().map(model::KeyChord::label))
}

/// Waits until the database holds `wanted` for `action`.
async fn stored(shell: &Shell, action: HotkeyAction, wanted: &HotkeyBinding) {
    let core = shell.core().expect("running");
    let deadline = tokio::time::Instant::now() + STEP;
    loop {
        let settings = soon(core.with_store(|store| store.hotkey_settings().expect("readable")))
            .await
            .expect("the core is running");
        if settings.binding(action) == wanted {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the database never held {wanted:?} for {action:?}"
        );
        tokio::time::sleep(POLL).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_capture_ends_with_its_page_and_its_focus_and_asks_about_a_clash() {
    let data = tempfile::tempdir().expect("a directory");
    let fakes = Fakes::new();
    let shell = start(setup(data.path(), false), &fakes).await;
    let model = shell.model();
    model.dispatch(Command::ShowView(View::Settings));
    model.dispatch(Command::ShowSettingsPage(SettingsPage::Hotkeys));
    let camera = model::HotkeyAction::ToggleCamera;

    // Another page of Settings ends the capture: in the window at once,
    // and for the keys too.
    model.dispatch(Command::CaptureHotkey(camera));
    assert!(shell.capturing_shortcut());
    model.dispatch(Command::ShowSettingsPage(SettingsPage::VoiceAndAudio));
    assert_eq!(model.hotkeys().capturing, None);
    until("the keys are no longer captured", || {
        !shell.capturing_shortcut()
    })
    .await;
    // Keys pressed now are no answer to anything.
    fakes.keys.hold(Modifiers::ALT, &[Key::Code(0x47)]);
    pause().await;
    let_go(&fakes).await;
    assert_eq!(shown_keys(&shell, camera), None);

    // The window loses the focus: the capture ends.
    model.dispatch(Command::ShowSettingsPage(SettingsPage::Hotkeys));
    model.dispatch(Command::CaptureHotkey(camera));
    fakes.window.set_in_front(false);
    shows(&model, "the capture ended with the focus", |_| {
        model.hotkeys().capturing.is_none()
    })
    .await;
    until("the keys are no longer captured", || {
        !shell.capturing_shortcut()
    })
    .await;
    fakes.window.set_in_front(true);

    // The keys of "Toggle mute", captured for the camera: the page asks,
    // and the camera keeps them.
    model.dispatch(Command::CaptureHotkey(camera));
    pause().await;
    fakes
        .keys
        .hold(Modifiers::CTRL.with(Modifiers::SHIFT), &[Key::Code(0x4D)]);
    pause().await;
    let_go(&fakes).await;
    shows(&model, "the question", |_| model.hotkeys().clash.is_some()).await;
    let clash = model.hotkeys().clash.expect("a clash");
    assert_eq!(
        (clash.action, clash.holder, clash.keys.label().as_str()),
        (camera, model::HotkeyAction::ToggleMute, "Ctrl + Shift + M")
    );
    assert_eq!(shown_keys(&shell, camera), None, "nothing is taken unasked");
    model.dispatch(Command::KeepHotkeyFor(camera));
    until("the keys on the camera", || {
        shown_keys(&shell, camera).as_deref() == Some("Ctrl + Shift + M")
            && shown_keys(&shell, model::HotkeyAction::ToggleMute).is_none()
    })
    .await;
    let ctrl_shift_m =
        Chord::new(Modifiers::CTRL.with(Modifiers::SHIFT), &[Key::Code(0x4D)]).expect("a chord");
    stored(
        &shell,
        HotkeyAction::ToggleCamera,
        &HotkeyBinding::Chord(ctrl_shift_m),
    )
    .await;
    stored(&shell, HotkeyAction::ToggleMute, &HotkeyBinding::Unset).await;

    // The cross of the page takes a shortcut away.
    model.dispatch(Command::SetHotkey(model::HotkeyAction::ToggleDeafen, None));
    stored(&shell, HotkeyAction::ToggleDeafen, &HotkeyBinding::Unset).await;

    soon(shell.stop()).await;
    drop(shell);

    // The next run shows what the database keeps, and "Reset" writes the
    // defaults back.
    let shell = start(setup(data.path(), false), &fakes).await;
    let model = shell.model();
    until("the kept shortcuts on the page", || {
        shown_keys(&shell, camera).as_deref() == Some("Ctrl + Shift + M")
            && shown_keys(&shell, model::HotkeyAction::ToggleMute).is_none()
            && shown_keys(&shell, model::HotkeyAction::ToggleDeafen).is_none()
    })
    .await;
    model.dispatch(Command::ResetHotkeys);
    for action in HotkeyAction::ALL {
        stored(&shell, *action, &HotkeyBinding::Default).await;
    }
    until("the default keys on the page", || {
        shown_keys(&shell, model::HotkeyAction::ToggleMute).as_deref() == Some("Ctrl + Shift + M")
    })
    .await;
    soon(shell.stop()).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_user_is_asked_for_the_keys_when_they_use_shortcuts() {
    let data = tempfile::tempdir().expect("a directory");
    let fakes = Fakes::new();
    fakes.keys.hold_back(true);
    let shell = start(setup(data.path(), false), &fakes).await;
    let model = shell.model();

    // The page says that the shortcuts are held back. A client that only
    // started has asked for nothing.
    shows(&model, "the shortcuts are held back", |_| {
        model.hotkeys().held_back
    })
    .await;
    model.dispatch(Command::SetInputMode(model::InputMode::VoiceActivity));
    model.dispatch(Command::ResetHotkeys);
    assert!(model.hotkeys().held_back, "a reset allows nothing");
    pause().await;
    assert!(fakes.keys.asked().is_empty());

    // Push to talk is of no use without them.
    model.dispatch(Command::SetInputMode(model::InputMode::PushToTalk));
    until("asked once", || fakes.keys.asked() == [false]).await;

    // So is a shortcut of the user's own.
    model.dispatch(Command::ShowView(View::Settings));
    model.dispatch(Command::ShowSettingsPage(SettingsPage::Hotkeys));
    model.dispatch(Command::CaptureHotkey(model::HotkeyAction::ToggleCamera));
    pause().await;
    fakes.keys.hold(Modifiers::ALT, &[Key::Code(0x47)]);
    pause().await;
    let_go(&fakes).await;
    until("asked again", || fakes.keys.asked() == [false, false]).await;

    // The button of the page insists, and the note goes with the answer.
    model.dispatch(Command::AllowHotkeysEverywhere);
    until("asked with force", || {
        fakes.keys.asked() == [false, false, true]
    })
    .await;
    assert!(model.hotkeys().held_back, "nothing was allowed yet");
    fakes.keys.hold_back(false);
    shows(&model, "the shortcuts work everywhere", |_| {
        !model.hotkeys().held_back
    })
    .await;
    soon(shell.stop()).await;
}
