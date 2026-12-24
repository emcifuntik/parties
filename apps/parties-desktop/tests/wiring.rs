//! The composition end to end, without a window: what `main` wires, on the
//! fake services, with keys in a file, silent audio, test patterns in place
//! of the screen and the camera, and a temporary data directory, against a
//! real server in this process.
//!
//! One user goes through a first run and comes back for a second:
//!
//! 1. A first run makes an identity through the window's commands, saves
//!    the recovery phrase through the (fake) file dialog and copies the
//!    fingerprint to the (fake) clipboard.
//! 2. A second "instance" hands over a join link through the real pipe;
//!    the join dialog opens with it, and the user joins. The link is the
//!    other spelling of a join code the server's owner created.
//! 3. The user sits in a voice room. A chord of the fake keyboard opens
//!    and closes push to talk, another mutes; a third is captured for the
//!    Hotkeys page and kept. The share dialog and the camera menu list the
//!    test patterns of the trial's video and nothing of this machine; the
//!    one of the menu goes into
//!    the room as the user's camera and comes out again. On show, it
//!    fills the screen and comes back: the window is told each time, and
//!    what it reports of itself meanwhile is not kept as its place.
//! 4. Someone else comes into the room: a cue, and a notification because
//!    the window is not in front.
//! 5. The tray, the close button, the logs folder, the autostart switch.
//! 6. A clean stop, and a second start that finds the identity, the party
//!    and the settings again. The party is not connected yet: Home says
//!    that it is online while the window is on the screen, and asks nobody
//!    while it is in the tray.
//! 7. The log of all of it holds no secret.

mod support;

use std::path::Path;

use parties_audio::sounds::Cue;
use parties_desktop::instance::{self, Handover};
use parties_desktop::policy::Awake;
use parties_desktop::services::fake::Fakes;
use parties_desktop::services::{Notification, TrayEvent, WindowControl};
use parties_desktop::shell::{PHRASE_FILE_NAME, Shell};
use parties_proto::v2::{self, client_frame::Body};
use parties_store::settings::{Chord, HotkeyAction, HotkeyBinding, InputMode, Key, Modifiers};
use parties_ui::Command;
use parties_ui::model::{self, AppSwitch, Onboarding, View};
use support::{QUERY_PERIOD, TestServer, Wire, settled, setup, shows, soon, start, until};

/// What must never be in a log.
struct Secrets {
    /// The words of the recovery phrase.
    words: Vec<String>,
    /// The seed of the identity key.
    seed: Vec<u8>,
    /// The entropy of the recovery phrase.
    entropy: Vec<u8>,
    /// The join code, as text.
    code: String,
    /// The join link.
    link: String,
}

fn hex(bytes: &[u8], upper: bool) -> String {
    bytes
        .iter()
        .map(|byte| {
            if upper {
                format!("{byte:02X}")
            } else {
                format!("{byte:02x}")
            }
        })
        .collect()
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty()
        && haystack
            .windows(needle.len())
            .any(|window| window == needle)
}

/// The secrets of the identity, read from the file keystore of the data
/// directory: `parties_store::secret` documents the entry.
fn keystore_secrets(data: &Path) -> (Vec<u8>, Vec<u8>) {
    let entry = std::fs::read_dir(data.join("keystore"))
        .expect("the file keystore")
        .map(|entry| entry.expect("an entry").path())
        .find(|path| {
            path.extension()
                .is_some_and(|extension| extension == "secret")
        })
        .expect("the identity has a keystore entry");
    let bytes = std::fs::read(entry).expect("readable");
    assert!(bytes.len() >= 34 + 16, "format, recovery, seed, entropy");
    (bytes[2..34].to_vec(), bytes[34..].to_vec())
}

/// Fails when the log holds a secret in any form a logger would give it.
fn assert_log_holds_no_secret(secrets: &Secrets) {
    let log = support::log_text();
    assert!(
        contains(&log, b"the client started"),
        "the log of this run is the one that is searched"
    );

    // The phrase: any three words of it in a row, whatever stands between
    // them (spaces, quotes and commas of a debug print, line breaks).
    let letters: String = log
        .iter()
        .map(|byte| {
            let character = char::from(*byte).to_ascii_lowercase();
            if character.is_ascii_lowercase() {
                character
            } else {
                ' '
            }
        })
        .collect();
    let spaced: Vec<&str> = letters.split_whitespace().collect();
    let spaced = format!(" {} ", spaced.join(" "));
    for three in secrets.words.windows(3) {
        let needle = format!(" {} ", three.join(" "));
        assert!(
            !spaced.contains(&needle),
            "three words of the recovery phrase are in the log"
        );
    }

    // The key and the entropy: as bytes, and as hexadecimal either way.
    for (what, secret) in [("seed", &secrets.seed), ("entropy", &secrets.entropy)] {
        assert!(!contains(&log, secret), "the {what} is in the log as bytes");
        for upper in [false, true] {
            assert!(
                !contains(&log, hex(secret, upper).as_bytes()),
                "the {what} is in the log as hexadecimal"
            );
        }
    }

    // The join code and its link, whole; and the secret in them, with and
    // without its dash, in either case.
    let secret = parties_identity::JoinLink::read(&secrets.code)
        .expect("a join code")
        .join_code()
        .expect("a code with a secret")
        .clone();
    for needle in [
        secrets.code.clone(),
        secrets.link.clone(),
        secret.expose().to_string(),
        secret.expose().to_lowercase(),
        secret.expose_compact().to_string(),
        secret.expose_compact().to_lowercase(),
    ] {
        assert!(
            !contains(&log, needle.as_bytes()),
            "the join code or the link is in the log"
        );
    }
}

/// Waits until the thread that reads the keys has read them twice more:
/// the first of those readings began after the keys were last changed, and
/// the second began after it was over, with what it fired. Unlike a sleep,
/// this holds however busy the machine is.
async fn seen(fakes: &Fakes) {
    let from = fakes.keys.readings();
    until("the keys are read", || fakes.keys.readings() >= from + 2).await;
}

/// Waits until a capture reads the keys: what is pressed from now on is
/// its chord.
async fn capturing(fakes: &Fakes) {
    let from = fakes.keys.capture_readings();
    until("the capture reads the keys", || {
        fakes.keys.capture_readings() > from
    })
    .await;
}

/// Lets go of every key, and waits until the thread that reads the keys
/// saw them up: a key that goes up and down again between two readings
/// never went up for it.
async fn let_go(fakes: &Fakes) {
    fakes.keys.release();
    seen(fakes).await;
}

fn chord(modifiers: Modifiers, keys: &[Key]) -> Chord {
    Chord::new(modifiers, keys).expect("a chord")
}

/// The keys the Hotkeys page shows for an action.
fn shown_keys(shell: &Shell, action: model::HotkeyAction) -> Option<String> {
    shell
        .model()
        .hotkeys()
        .shortcut(action)
        .and_then(|shortcut| shortcut.keys.as_ref().map(model::KeyChord::label))
}

/// The shortcut of Alt and G as the page shows it.
const ALT_G: &str = if cfg!(target_os = "macos") {
    "Option + G"
} else {
    "Alt + G"
};

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_first_run_a_voice_room_and_a_second_run() {
    support::log_dir();
    let server_dir = tempfile::tempdir().expect("a directory");
    let server = TestServer::start(server_dir.path());
    let mut owner = Wire::claim(&server, 1).await;
    let code = owner.create_code().await;
    let link = server.link(&code);

    let data = tempfile::tempdir().expect("a directory");
    let fakes = Fakes::new();
    // As the installed client: it may write the (fake) autostart entry.
    let shell = start(setup(data.path(), true), &fakes).await;
    let model = shell.model();

    // ----- 1. The first run -----
    assert!(matches!(
        model.snapshot().onboarding,
        Some(Onboarding::Create(_))
    ));
    assert_eq!(
        fakes.links.registered(),
        1,
        "the link handler is registered"
    );
    assert_eq!(fakes.autostart.writes(), 0, "the setting is off: no entry");
    // The time zone of the (fake) system reaches the dates of the window:
    // one hour behind UTC, the first instant of 1970 is still 1969.
    assert_eq!(parties_ui::live::text::date(0), "31 Dec 1969");

    model.onboarding_name_signal().set("Mila".to_owned());
    model.dispatch(Command::CreateIdentity);
    let state = shows(&model, "the recovery phrase", |state| {
        matches!(state.onboarding, Some(Onboarding::Backup(_)))
    })
    .await;
    let Some(Onboarding::Backup(backup)) = state.onboarding else {
        unreachable!();
    };
    let words = backup.words;
    assert_eq!(words.len(), 12);

    // "Save as a file" asks the dialog where, and writes the words there.
    let phrase_file = data.path().join("saved-phrase.txt");
    *fakes.dialogs.phrase_file.lock().expect("the answer") = Some(phrase_file.clone());
    model.dispatch(Command::SaveRecoveryPhrase);
    until("the phrase file", || phrase_file.is_file()).await;
    until("the file is written", || {
        std::fs::read_to_string(&phrase_file).is_ok_and(|text| text.ends_with('\n'))
    })
    .await;
    assert_eq!(
        std::fs::read_to_string(&phrase_file).expect("readable"),
        format!("{}\n", words.join(" "))
    );
    assert_eq!(fakes.dialogs.asked(), ["recovery phrase"]);
    shows(&model, "the notice that it was saved", |state| {
        state
            .toasts
            .iter()
            .any(|toast| toast.text.starts_with("Recovery phrase saved"))
    })
    .await;
    assert_eq!(PHRASE_FILE_NAME, "parties-recovery-phrase.txt");
    // A dialog the user closes changes nothing.
    model.dispatch(Command::SaveRecoveryPhrase);
    until("the second dialog", || fakes.dialogs.asked().len() == 2).await;

    // A link that arrives before the user has an identity waits.
    shell.open_link(link.clone());
    assert!(model.snapshot().join.is_none(), "no join dialog yet");
    assert_eq!(fakes.window.shown(), 1, "the window came to the front");

    model.dispatch(Command::SetPhraseWritten(true));
    model.dispatch(Command::FinishBackup);
    let state = shows(&model, "the link that waited", |state| {
        state.onboarding.is_none() && state.join.is_some()
    })
    .await;
    assert_eq!(state.switcher.view, View::Home);
    until("the link in the dialog that waited", || {
        model.join_code_dialog_signal().get_untracked() == link
    })
    .await;
    model.dispatch(Command::CancelJoin);
    assert!(model.snapshot().join.is_none());

    // The fingerprint goes to the clipboard on its command.
    model.dispatch(Command::CopyFingerprint);
    until("the clipboard", || fakes.clipboard.texts().len() == 1).await;
    let core = shell.core().expect("running");
    let fingerprint = soon(core.with_store(|store| {
        store
            .identity()
            .expect("readable")
            .expect("an identity")
            .primary
            .fingerprint()
            .expect("a fingerprint")
            .to_string()
    }))
    .await
    .expect("the core is running");
    drop(core);
    assert_eq!(fakes.clipboard.texts(), [fingerprint]);

    // ----- 2. A second instance hands over a link -----
    {
        use parties_desktop::instance::Claim;

        let pipe = instance::pipe_name(data.path());
        let Claim::Primary(listener) = instance::claim(&pipe).expect("claimed") else {
            panic!("this data directory has one client");
        };
        tokio::spawn(listener.serve({
            let shell = shell.clone();
            move |handover| shell.handover(handover)
        }));
        // The second start: it finds the pipe taken and hands over.
        assert!(matches!(
            instance::claim(&pipe).expect("answered"),
            Claim::Running
        ));
        assert_eq!(
            soon(instance::hand_over(&pipe, &Handover::Link(link.clone())))
                .await
                .expect("handed over"),
            instance::Delivery::Taken
        );
    }
    shows(&model, "the join dialog of the handover", |state| {
        state.join.is_some()
    })
    .await;
    until("the link in the dialog", || {
        model.join_code_dialog_signal().get_untracked() == link
    })
    .await;
    assert_eq!(fakes.window.shown(), 2);

    model.dispatch(Command::ContinueJoin);
    let state = shows(&model, "the party", |state| {
        matches!(state.switcher.view, View::Party(_)) && !state.party.name.is_empty()
    })
    .await;
    assert_eq!(state.me.name, "Mila");
    assert_eq!(state.home.parties.len(), 1);
    until("the sound of the connection", || {
        fakes.cues.cues() == [Cue::ServerConnected]
    })
    .await;
    assert_eq!(fakes.cues.played()[0].1, 1.0, "at the default volume");

    // ----- 3. A voice room and the shortcuts -----
    let room = state.voice_rooms.first().expect("a voice room").id;
    assert_eq!(fakes.wakefulness.told(), [], "it may sleep");
    model.dispatch(Command::JoinRoom(room));
    shows(&model, "the user in the room", |state| {
        state.me.room.is_some()
    })
    .await;
    until("the computer stays awake", || {
        fakes.wakefulness.told() == [Awake::System]
    })
    .await;
    until("the sound of the room", || {
        fakes.cues.cues().contains(&Cue::JoinChannel)
    })
    .await;

    // Push to mute: the Hotkeys page captures a key for it, and with
    // voice activity as the input mode the key mutes while it is down.
    model.dispatch(Command::CaptureHotkey(model::HotkeyAction::PushToMute));
    capturing(&fakes).await;
    fakes.keys.hold(Modifiers::NONE, &[Key::Code(0x56)]);
    seen(&fakes).await;
    let_go(&fakes).await;
    until("push to mute has its key", || {
        shown_keys(&shell, model::HotkeyAction::PushToMute).as_deref() == Some("V")
    })
    .await;
    fakes.keys.hold(Modifiers::NONE, &[Key::Code(0x56)]);
    shows(&model, "muted while the key is down", |state| {
        state.me.muted
    })
    .await;
    let_go(&fakes).await;
    shows(&model, "unmuted when the key goes up", |state| {
        !state.me.muted
    })
    .await;

    // Push to talk is watched for once it is the input mode.
    assert!(!shell.talking());
    fakes.keys.hold(Modifiers::NONE, &[Key::Mouse(4)]);
    seen(&fakes).await;
    assert!(!shell.talking(), "voice activity: the key means nothing");
    let_go(&fakes).await;
    model.dispatch(Command::SetInputMode(model::InputMode::PushToTalk));
    settled(&shell).await;
    fakes.keys.hold(Modifiers::NONE, &[Key::Mouse(4)]);
    until("talking", || shell.talking()).await;
    // A modifier in mid-sentence does not cut it.
    fakes.keys.hold(Modifiers::SHIFT, &[Key::Mouse(4)]);
    seen(&fakes).await;
    assert!(shell.talking());
    let_go(&fakes).await;
    until("not talking any more", || !shell.talking()).await;

    // A toggle: Ctrl + Shift + M mutes, once.
    fakes
        .keys
        .hold(Modifiers::CTRL.with(Modifiers::SHIFT), &[Key::Code(0x4D)]);
    shows(&model, "muted", |state| state.me.muted).await;
    seen(&fakes).await;
    settled(&shell).await;
    assert!(model.snapshot().me.muted, "held: it toggles once");
    let_go(&fakes).await;
    until("the sound of muting", || {
        fakes.cues.cues().contains(&Cue::Mute)
    })
    .await;
    fakes
        .keys
        .hold(Modifiers::CTRL.with(Modifiers::SHIFT), &[Key::Code(0x4D)]);
    shows(&model, "unmuted", |state| !state.me.muted).await;
    let_go(&fakes).await;
    until("the sound of unmuting", || {
        fakes.cues.cues().contains(&Cue::Unmute)
    })
    .await;

    // The Hotkeys page captures a new chord for "Toggle deafen": Alt + G.
    assert_eq!(
        shown_keys(&shell, model::HotkeyAction::ToggleDeafen).as_deref(),
        Some("Ctrl + Shift + D")
    );
    model.dispatch(Command::CaptureHotkey(model::HotkeyAction::ToggleDeafen));
    assert_eq!(
        model.hotkeys().capturing,
        Some(model::HotkeyAction::ToggleDeafen)
    );
    capturing(&fakes).await;
    fakes.keys.hold(Modifiers::ALT, &[Key::Code(0x47)]);
    seen(&fakes).await;
    settled(&shell).await;
    assert!(!model.snapshot().me.deafened, "a capture fires nothing");
    let_go(&fakes).await;
    until("the captured chord on the page", || {
        shown_keys(&shell, model::HotkeyAction::ToggleDeafen).as_deref() == Some(ALT_G)
    })
    .await;
    assert_eq!(model.hotkeys().capturing, None);
    // The new chord works, and the old one no longer does.
    fakes
        .keys
        .hold(Modifiers::CTRL.with(Modifiers::SHIFT), &[Key::Code(0x44)]);
    seen(&fakes).await;
    settled(&shell).await;
    assert!(!model.snapshot().me.deafened);
    fakes.keys.hold(Modifiers::ALT, &[Key::Code(0x47)]);
    shows(&model, "deafened", |state| state.me.deafened).await;
    let_go(&fakes).await;
    fakes.keys.hold(Modifiers::ALT, &[Key::Code(0x47)]);
    shows(&model, "undeafened", |state| !state.me.deafened).await;
    let_go(&fakes).await;
    until("the sounds of deafening", || {
        let cues = fakes.cues.cues();
        cues.contains(&Cue::Deafen) && cues.contains(&Cue::Undeafen)
    })
    .await;
    // The user takes the shortcut of the screen share away.
    model.dispatch(Command::SetHotkey(
        model::HotkeyAction::ToggleScreenShare,
        None,
    ));
    // Both are in the database, in its own form.
    let core = shell.core().expect("running");
    let stored = |core: std::sync::Arc<parties_ui::live::LiveCore>| async move {
        soon(core.with_store(|store| store.hotkey_settings().expect("readable")))
            .await
            .expect("the core is running")
    };
    let wanted = HotkeyBinding::Chord(chord(Modifiers::ALT, &[Key::Code(0x47)]));
    let deadline = tokio::time::Instant::now() + support::STEP;
    loop {
        let hotkeys = stored(core.clone()).await;
        if *hotkeys.binding(HotkeyAction::ToggleDeafen) == wanted
            && *hotkeys.binding(HotkeyAction::ToggleScreenShare) == HotkeyBinding::Unset
        {
            assert_eq!(
                *hotkeys.binding(HotkeyAction::PushToMute),
                HotkeyBinding::Chord(chord(Modifiers::NONE, &[Key::Code(0x56)]))
            );
            assert_eq!(
                *hotkeys.binding(HotkeyAction::ToggleMute),
                HotkeyBinding::Default,
                "what nobody touched stays the default"
            );
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the shortcuts never reached the database"
        );
        tokio::time::sleep(support::POLL).await;
    }
    drop(core);

    // The video of the composition reached the engine: the share dialog
    // lists the test pattern of a trial, and nothing of this machine.
    model.dispatch(Command::ChooseShare(model::StreamSource::Screen));
    let state = shows(&model, "what can be shared", |state| {
        state
            .share
            .as_ref()
            .is_some_and(|share| !share.sources.is_empty())
    })
    .await;
    let share = state.share.expect("the share dialog");
    assert_eq!(share.room, "General");
    assert_eq!(
        share
            .sources
            .iter()
            .map(|source| source.title.as_str())
            .collect::<Vec<_>>(),
        ["Test pattern"],
        "no screen and no window of the machine, and no camera at all"
    );
    model.dispatch(Command::CancelShare);
    // The shortcut that shares the active window opens no dialog: what
    // stands for the window in front in a trial goes into the room, with
    // its sound. Pressed again it comes out.
    let shares = |state: &model::ShellState| {
        state.voice_rooms.iter().any(|room| {
            room.streams.iter().any(|stream| {
                stream.owner == state.me.user && stream.source == model::StreamSource::Screen
            })
        })
    };
    let ctrl_shift = Modifiers::CTRL.with(Modifiers::SHIFT);
    fakes.keys.hold(ctrl_shift, &[Key::Code(0x45)]);
    let state = shows(&model, "the active window in the room", shares).await;
    assert_eq!(state.share, None, "nothing is asked");
    let_go(&fakes).await;
    until("the sound of the user's own share", || {
        fakes.cues.cues().contains(&Cue::StreamStarted)
    })
    .await;
    fakes.keys.hold(ctrl_shift, &[Key::Code(0x45)]);
    shows(&model, "the active window out of the room", |state| {
        !shares(state) && !state.me.streams.screen
    })
    .await;
    let_go(&fakes).await;
    // A camera has a menu of its own, which lists the trial's pattern for
    // one and no camera of the machine.
    model.dispatch(Command::ChooseShare(model::StreamSource::Camera));
    let state = shows(&model, "the cameras", |state| {
        state
            .camera_menu
            .as_ref()
            .is_some_and(|menu| menu.chosen().is_some())
    })
    .await;
    assert_eq!(state.share, None);
    let menu = state.camera_menu.expect("the camera menu");
    assert_eq!(menu.room, "General");
    assert_eq!(
        menu.cameras
            .iter()
            .map(|camera| camera.name.as_str())
            .collect::<Vec<_>>(),
        ["Test pattern (camera)"],
        "no camera of the machine"
    );
    // The pattern goes into the room as the user's camera, and comes out
    // of it again.
    model.dispatch(Command::StartCamera);
    let camera_of = |state: &model::ShellState| {
        state.voice_rooms.iter().any(|room| {
            room.streams.iter().any(|stream| {
                stream.owner == state.me.user && stream.source == model::StreamSource::Camera
            })
        })
    };
    shows(&model, "the camera in the room", |state| {
        state.camera_menu.is_none() && state.me.streams.camera && camera_of(state)
    })
    .await;

    // The whole screen. The window stands somewhere; the user opens the
    // camera and has it fill the screen: the shell makes the window as
    // large as its screen, and only then.
    shell.window_moved(300, 200);
    shell.window_resized(1440, 900);
    let me = model.snapshot().me.user;
    model.dispatch(Command::WatchStream(me, model::StreamSource::Camera));
    shows(&model, "the camera on show", |state| {
        state.stream_view.is_some()
    })
    .await;
    assert!(!fakes.window.full_screen(), "a stream opens in the window");
    model.dispatch(Command::SetStreamFullscreen(true));
    until("the window on the whole screen", || {
        fakes.window.full_screen()
    })
    .await;
    assert!(model.stream_fullscreen());
    // What the window reports of itself now is the screen's corner and
    // the screen's size: not where the window is to open the next time.
    shell.window_moved(0, 0);
    shell.window_resized(1920, 1080);
    // Escape, or the button of the bar: back into the window. The stream
    // stays on show.
    model.dispatch(Command::SetStreamFullscreen(false));
    until("the window back from the whole screen", || {
        !fakes.window.full_screen()
    })
    .await;
    assert!(!model.stream_fullscreen());
    assert!(model.snapshot().stream_view.is_some());
    assert_eq!(fakes.window.full_screen_changes(), 2, "told once each way");
    // Once more, and this time the camera goes off while it fills the
    // screen: the window comes back without a command about the screen.
    model.dispatch(Command::SetStreamFullscreen(true));
    until("the window on the whole screen again", || {
        fakes.window.full_screen()
    })
    .await;
    shell.window_resized(1920, 1080);
    model.dispatch(Command::ChooseShare(model::StreamSource::Camera));
    shows(&model, "the camera out of the room", |state| {
        !state.me.streams.camera && !camera_of(state)
    })
    .await;
    until("the window back when the stream ended", || {
        !fakes.window.full_screen()
    })
    .await;
    assert!(model.snapshot().stream_view.is_none());
    assert_eq!(fakes.window.full_screen_changes(), 4);

    // ----- 4. Someone else comes into the room -----
    model.dispatch(Command::SetAppSwitch(AppSwitch::NotifyRoomJoins, true));
    settled(&shell).await;
    assert!(
        fakes.notifier.shown().is_empty(),
        "nothing so far was worth a notification"
    );
    fakes.window.set_in_front(false);
    owner
        .ok(Body::JoinVoice(v2::JoinVoice {
            channel_id: owner.voice_room(),
            ..v2::JoinVoice::default()
        }))
        .await;
    until("the sound of someone joining", || {
        fakes.cues.cues().contains(&Cue::UserJoined)
    })
    .await;
    until("the notification", || !fakes.notifier.shown().is_empty()).await;
    let party = model.snapshot().party.name;
    assert_eq!(
        fakes.notifier.shown(),
        [Notification {
            title: party,
            body: "Owner joined General".to_owned(),
        }]
    );
    // With the window in front the same thing is only a sound.
    fakes.window.set_in_front(true);
    owner.ok(Body::LeaveVoice(v2::LeaveVoice {})).await;
    until("the sound of someone leaving", || {
        fakes.cues.cues().contains(&Cue::UserLeft)
    })
    .await;
    owner
        .ok(Body::JoinVoice(v2::JoinVoice {
            channel_id: owner.voice_room(),
            ..v2::JoinVoice::default()
        }))
        .await;
    until("the second sound of someone joining", || {
        fakes
            .cues
            .cues()
            .iter()
            .filter(|cue| **cue == Cue::UserJoined)
            .count()
            == 2
    })
    .await;
    assert_eq!(fakes.notifier.shown().len(), 1);

    // ----- 5. The tray, the close button, the logs, the autostart -----
    // Without a tray icon a close quits, whatever the setting says.
    model.dispatch(Command::SetAppSwitch(AppSwitch::CloseToTray, true));
    assert!(shell.close_requested(), "no tray icon: the client ends");
    assert!(fakes.window.visible());
    shell.set_tray_available(true);
    assert!(!shell.close_requested(), "the window goes to the tray");
    assert!(!fakes.window.visible());
    shell.tray_event(TrayEvent::Open);
    assert!(fakes.window.visible());
    model.dispatch(Command::SetAppSwitch(AppSwitch::CloseToTray, false));
    assert!(
        shell.close_requested(),
        "the setting is off: the client ends"
    );
    // The menu of the tray.
    shell.tray_event(TrayEvent::ToggleMute);
    shows(&model, "muted from the tray", |state| state.me.muted).await;
    shell.tray_event(TrayEvent::ToggleMute);
    shows(&model, "unmuted from the tray", |state| !state.me.muted).await;
    assert!(!fakes.window.has_quit());
    shell.tray_event(TrayEvent::Quit);
    assert!(fakes.window.has_quit());

    model.dispatch(Command::OpenLogsFolder);
    until("the logs folder", || !fakes.files.opened().is_empty()).await;
    assert_eq!(fakes.files.opened(), [data.path().join("logs")]);

    assert!(!fakes.autostart.enabled());
    model.dispatch(Command::SetAppSwitch(AppSwitch::StartWithSystem, true));
    until("the autostart entry", || fakes.autostart.enabled()).await;

    // ----- 6. A clean stop and a second start -----
    settled(&shell).await;
    assert!(!fakes.cues.cues().contains(&Cue::ServerDisconnected));
    soon(shell.stop()).await;
    soon(shell.stop()).await;
    assert!(shell.core().is_none(), "stopped");
    assert!(shell.hotkeys_idle(), "nothing reads the keys any more");
    // Commands after the stop do nothing and do not panic.
    model.dispatch(Command::ToggleMute);
    drop(shell);
    // The database is whole in its file: nothing waits in the write-ahead
    // log beside it, whoever still holds something of the engine.
    let log = data.path().join("client.sqlite-wal");
    assert_eq!(
        std::fs::metadata(&log).map_or(0, |log| log.len()),
        0,
        "the stop merged the log into the database"
    );

    let (seed, entropy) = keystore_secrets(data.path());
    let secrets = Secrets {
        words: words.into_inner(),
        seed,
        entropy,
        code,
        link,
    };

    // What the server was asked before the second start.
    let asked_before = server.queries();
    let again = Fakes::new();
    let shell = start(setup(data.path(), true), &again).await;
    let model = shell.model();
    let state = model.snapshot();
    // The window opens where it stood, not at the corner of the screen it
    // filled for a stream.
    assert_eq!(shell.window_place(), Some((300, 200)));
    assert!(state.onboarding.is_none(), "the identity is there");
    assert_eq!(state.me.name, "Mila");
    assert_eq!(state.home.parties.len(), 1, "the party is there");
    assert!(!state.home.identity.fingerprint.is_empty());
    // The settings: the switches, the input mode, the shortcuts.
    assert!(model.app().is_on(AppSwitch::StartWithSystem));
    assert!(model.app().is_on(AppSwitch::NotifyRoomJoins));
    assert!(!model.app().is_on(AppSwitch::CloseToTray));
    assert_eq!(model.voice().input_mode, model::InputMode::PushToTalk);
    assert_eq!(
        shown_keys(&shell, model::HotkeyAction::ToggleDeafen).as_deref(),
        Some(ALT_G)
    );
    assert_eq!(
        shown_keys(&shell, model::HotkeyAction::ToggleScreenShare),
        None
    );
    assert_eq!(
        shown_keys(&shell, model::HotkeyAction::ToggleMute).as_deref(),
        Some("Ctrl + Shift + M")
    );
    // The system is as the settings say: one write brings the new (fake)
    // registry in line, and the link handler is registered again.
    assert!(again.autostart.enabled());
    assert_eq!(again.autostart.writes(), 1);
    assert_eq!(again.links.registered(), 1);
    // Push to talk is the input mode of the last run: its key works at
    // once, without the page being touched.
    let core = shell.core().expect("running");
    let mode = soon(core.with_store(|store| store.voice_settings().expect("readable").input_mode))
        .await
        .expect("the core is running");
    drop(core);
    assert_eq!(mode, InputMode::PushToTalk);
    again.keys.hold(Modifiers::NONE, &[Key::Mouse(4)]);
    until("talking in the second run", || shell.talking()).await;
    let_go(&again).await;
    until("not talking in the second run", || !shell.talking()).await;

    // The party is saved and not connected, and Home is on show in a
    // window on the screen: the party is asked how it is, and its card
    // says that it is there.
    shows(&model, "the saved party online on Home", |state| {
        state.home.parties[0].link.is_online() && !state.home.parties[0].link.is_connected()
    })
    .await;
    assert!(server.queries() > asked_before);
    // In the tray the window shows nothing to anybody, and asks nobody:
    // the shell tells the core that the window left the screen.
    WindowControl::hide(&*again.window);
    // The answer runs out: no query was answered for its lifetime, so the
    // party has not been asked for longer than a period (the shell looks
    // twice a second). A query that was under way has ended by then.
    shows(&model, "the answer has run out", |state| {
        !state.home.parties[0].link.is_online()
    })
    .await;
    let quiet = server.queries();
    tokio::time::sleep(2 * QUERY_PERIOD).await;
    assert_eq!(
        server.queries(),
        quiet,
        "the party was asked while the window was in the tray"
    );
    // Back on the screen, in front or not: asked again.
    again.window.show(false);
    shows(&model, "the saved party online again", |state| {
        state.home.parties[0].link.is_online()
    })
    .await;

    // The party connects again from its record: the key is pinned, and
    // the member needs no code any more.
    let party = state.home.parties[0].id;
    model.dispatch(Command::ShowView(View::Party(party)));
    shows(&model, "the party again", |state| {
        matches!(state.switcher.view, View::Party(_)) && !state.voice_rooms.is_empty()
    })
    .await;
    until("the sound of the connection in the second run", || {
        again.cues.cues().contains(&Cue::ServerConnected)
    })
    .await;
    soon(shell.stop()).await;

    drop(owner);
    server.shutdown().await;

    // ----- 7. The log -----
    assert_log_holds_no_secret(&secrets);
}
