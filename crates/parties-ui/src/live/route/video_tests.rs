//! Sharing, the share dialog and the stream on show, on sources made by
//! hand.

use parties_core::video::{Codec, LimitKind, Scale, SourceError};
use parties_core::{
    ConnectionState, LeaveCause, RequestError, ShareEnd, ShareKind as VideoKind, ShareSettings,
    ShareSource, ShareTargets, SyntheticPattern, SyntheticTarget, VideoError, WatchState,
};
use parties_perm::Permissions;
use parties_store::settings as stored;

use super::super::effect::{Outcome, ShownStream, StreamKey};
use super::super::limits::MAX_SHOWN_STILLS;
use super::super::project::project;
use super::super::source::SessionKey;
use super::super::testing::{
    GENERAL, JONAS, LOBBY, ME, NOW, data, in_lobby, member, one_party, party_data, sources, stream,
    table,
};
use super::super::view::StreamOnShow;
use super::*;
use crate::model::{
    ChannelId, ListField, SettingsPage, ShareKind, StreamSource, ToastKind, UserId,
};

/// The window on the party with the id 1.
fn on_party() -> ViewState {
    let mut view = ViewState::new(true, "Mila");
    view.front = Some(1);
    view.view = View::Party(PartyId(1));
    view
}

fn go(view: &mut ViewState, sources: &Sources, command: Command) -> Vec<Effect> {
    route(view, sources, command, NOW)
}

/// Opens the screen `owner` shares.
fn watch(owner: u64) -> Command {
    Command::WatchStream(UserId(owner), StreamSource::Screen)
}

fn texts(view: &ViewState) -> Vec<(&str, ToastKind)> {
    view.toasts
        .iter()
        .map(|entry| (entry.toast.text.as_str(), entry.toast.kind.clone()))
        .collect()
}

/// The one session of the tests.
const SESSION: SessionKey = SessionKey(1);

/// A party with the user in the Lobby, with these shares and streams.
fn room(shares: Vec<(VideoKind, u32)>, others: Vec<parties_core::VideoStream>) -> Sources {
    let mut sources = one_party();
    in_lobby(data(&mut sources), shares, others);
    sources
}

/// What a client without capture devices lists.
fn patterns() -> ShareTargets {
    let pattern = |kind, width, height| SyntheticPattern {
        kind,
        width,
        height,
        fps: 30,
        detail: 0,
    };
    ShareTargets {
        synthetic: vec![
            SyntheticTarget {
                name: "Test pattern".to_owned(),
                pattern: pattern(VideoKind::Screen, 1280, 720),
            },
            SyntheticTarget {
                name: "Test pattern (camera)".to_owned(),
                pattern: pattern(VideoKind::Camera, 640, 360),
            },
        ],
        ..ShareTargets::default()
    }
}

/// Opens the share dialog for `source` and lists the patterns in it.
fn open_dialog(view: &mut ViewState, sources: &Sources, source: StreamSource) {
    let effects = go(view, sources, Command::ChooseShare(source));
    assert_eq!(effects, [Effect::ListShareTargets]);
    let more = settle(view, sources, Outcome::ShareTargets(patterns()), NOW);
    assert!(more.is_empty());
}

/// What a desk lists: two screens, the main one first as the engine
/// orders them, two windows and a camera.
fn desk() -> ShareTargets {
    use parties_core::video::{CameraTarget, ScreenTarget, WindowTarget};
    let window = |id, title: &str, name: &str| WindowTarget {
        id,
        title: title.to_owned(),
        process_name: Some(name.to_owned()),
        process_id: 400,
    };
    ShareTargets {
        screens: vec![
            ScreenTarget {
                id: 11,
                name: "Screen 1".to_owned(),
                width: 3840,
                height: 2160,
                primary: true,
            },
            ScreenTarget {
                id: 12,
                name: "Screen 2".to_owned(),
                width: 1920,
                height: 1080,
                primary: false,
            },
        ],
        windows: vec![
            window(21, "parties, main.rs", "Tern.exe"),
            window(22, "Photo board", "Orbit.exe"),
        ],
        cameras: vec![CameraTarget {
            id: "usb#cam".to_owned(),
            name: "Integrated camera".to_owned(),
        }],
        ..ShareTargets::default()
    }
}

/// The tab of the share dialog, and the source it has chosen.
fn tab_and_choice(view: &ViewState, sources: &Sources) -> (ShareKind, Option<String>) {
    let dialog = project(sources, view, NOW).share.expect("the share dialog");
    (
        dialog.tab,
        dialog.chosen().map(|source| source.title.clone()),
    )
}

// --- Sharing ---

#[test]
fn the_dialog_opens_on_the_tab_of_the_row_that_was_chosen() {
    let sources = room(Vec::new(), Vec::new());

    // "Screen": the screens, from the moment the dialog opens, before the
    // engine has listed anything.
    let mut view = on_party();
    assert_eq!(
        go(
            &mut view,
            &sources,
            Command::ChooseShare(StreamSource::Screen)
        ),
        [Effect::ListShareTargets]
    );
    assert_eq!(tab_and_choice(&view, &sources), (ShareKind::Screen, None));
    // The lists arrive: windows are among them, and in front of nothing.
    // The tab stays, and the main screen is chosen.
    settle(&mut view, &sources, Outcome::ShareTargets(desk()), NOW);
    assert_eq!(
        tab_and_choice(&view, &sources),
        (ShareKind::Screen, Some("Screen 1".to_owned()))
    );
    let dialog = project(&sources, &view, NOW).share.expect("the dialog");
    assert_eq!(dialog.count_line(), "2 screens");
    assert_eq!(
        dialog
            .listed()
            .iter()
            .map(|source| (source.title.as_str(), source.detail.as_str()))
            .collect::<Vec<_>>(),
        [
            ("Screen 1", "3840 \u{d7} 2160, main"),
            ("Screen 2", "1920 \u{d7} 1080")
        ]
    );
    // Listed again, the tab and the choice stay.
    assert_eq!(
        go(&mut view, &sources, Command::RefreshShareSources),
        [Effect::ListShareTargets]
    );
    settle(&mut view, &sources, Outcome::ShareTargets(desk()), NOW);
    assert_eq!(
        tab_and_choice(&view, &sources),
        (ShareKind::Screen, Some("Screen 1".to_owned()))
    );
    // What is shared from here is the screen.
    assert!(matches!(
        go(&mut view, &sources, Command::StartSharing).as_slice(),
        [Effect::Share {
            source: ShareSource::Screen { id: 11 },
            ..
        }]
    ));

    // The desk has a camera, and the dialog has none: neither as a tab nor
    // among what it lists.
    let mut view = on_party();
    go(
        &mut view,
        &sources,
        Command::ChooseShare(StreamSource::Screen),
    );
    settle(&mut view, &sources, Outcome::ShareTargets(desk()), NOW);
    let dialog = project(&sources, &view, NOW).share.expect("the dialog");
    assert_eq!(ShareKind::ALL, [ShareKind::Screen, ShareKind::Window]);
    assert_eq!(
        dialog
            .sources
            .iter()
            .map(|source| source.title.as_str())
            .collect::<Vec<_>>(),
        ["Screen 1", "Screen 2", "Tern", "Orbit"]
    );
    assert!(
        view.share
            .as_ref()
            .expect("the dialog")
            .targets
            .iter()
            .all(|target| target.source.kind() == VideoKind::Screen)
    );

    // The windows are one tab away, and a tab the user chose stays when
    // the lists come again.
    let mut view = on_party();
    go(
        &mut view,
        &sources,
        Command::ChooseShare(StreamSource::Screen),
    );
    settle(&mut view, &sources, Outcome::ShareTargets(desk()), NOW);
    go(
        &mut view,
        &sources,
        Command::SetShareKind(ShareKind::Window),
    );
    settle(&mut view, &sources, Outcome::ShareTargets(desk()), NOW);
    assert_eq!(
        tab_and_choice(&view, &sources),
        (ShareKind::Window, Some("Tern".to_owned()))
    );
}

#[test]
fn a_screen_share_without_a_screen_to_list_shows_the_windows() {
    let sources = room(Vec::new(), Vec::new());
    let mut view = on_party();
    go(
        &mut view,
        &sources,
        Command::ChooseShare(StreamSource::Screen),
    );
    // Nothing lists a screen: the grid is not left empty while there are
    // windows to share.
    let windows_only = ShareTargets {
        screens: Vec::new(),
        ..desk()
    };
    settle(
        &mut view,
        &sources,
        Outcome::ShareTargets(windows_only),
        NOW,
    );
    assert_eq!(
        tab_and_choice(&view, &sources),
        (ShareKind::Window, Some("Tern".to_owned()))
    );
    // A desk with a camera and nothing else to share has an empty dialog:
    // a camera is not shared from here.
    let mut view = on_party();
    go(
        &mut view,
        &sources,
        Command::ChooseShare(StreamSource::Screen),
    );
    let camera_only = ShareTargets {
        screens: Vec::new(),
        windows: Vec::new(),
        ..desk()
    };
    settle(&mut view, &sources, Outcome::ShareTargets(camera_only), NOW);
    assert_eq!(tab_and_choice(&view, &sources), (ShareKind::Screen, None));
    assert!(go(&mut view, &sources, Command::StartSharing).is_empty());
}

#[test]
fn a_row_of_the_stream_menu_asks_what_to_share() {
    let sources = room(Vec::new(), Vec::new());
    let mut view = on_party();
    view.open_menu = Some(VoiceBlockMenu::Stream);

    open_dialog(&mut view, &sources, StreamSource::Screen);
    assert_eq!(view.open_menu, None, "the menu closes for the dialog");
    let state = project(&sources, &view, NOW);
    let dialog = state.share.expect("the share dialog");
    assert_eq!(dialog.room, "Lobby");
    // "Screen" opens on the screens.
    assert_eq!(dialog.tab, ShareKind::Screen);
    assert_eq!(dialog.count_line(), "1 screen");
    assert_eq!(
        dialog.chosen().map(|source| source.title.as_str()),
        Some("Test pattern")
    );
    // The formats of the Video and sharing page, as the dialog starts.
    // Whose sound goes out follows from what is shared: a screen carries
    // everything the computer plays, and the line is no list.
    assert_eq!(
        (
            dialog.resolution.as_str(),
            dialog.frame_rate.as_str(),
            dialog.codec.as_str(),
            dialog.share_audio,
            dialog.audio_scope.as_str(),
            dialog.audio_scope_fixed,
        ),
        (
            "Source",
            "60 fps",
            "Automatic",
            true,
            "Everything on this computer",
            true
        )
    );
    // A window carries the sound of its application.
    go(
        &mut view,
        &sources,
        Command::SetShareKind(ShareKind::Window),
    );
    let windows = project(&sources, &view, NOW).share.expect("the dialog");
    assert_eq!(
        (windows.audio_scope.as_str(), windows.audio_scope_fixed),
        ("This window only", true)
    );

    // The pattern that stands for a camera is not in the dialog: one
    // source is listed, the screen. The formats are a screen's on either
    // tab, and the sound stays a choice of the share.
    assert_eq!(windows.sources.len(), 1);
    assert_eq!(
        (
            windows.resolution.as_str(),
            windows.frame_rate.as_str(),
            windows.share_audio
        ),
        ("Source", "60 fps", true)
    );
    // A source of another tab is not chosen by its number.
    let screen = windows.sources[0].id;
    go(&mut view, &sources, Command::SelectShareSource(screen));
    assert_eq!(
        project(&sources, &view, NOW)
            .share
            .and_then(|dialog| dialog.chosen().map(|source| source.kind)),
        None
    );

    go(&mut view, &sources, Command::CancelShare);
    assert_eq!(view.share, None);
    assert_eq!(project(&sources, &view, NOW).share, None);
}

#[test]
fn sharing_hands_the_engine_the_source_and_the_formats_of_the_dialog() {
    let mut sources = room(Vec::new(), Vec::new());
    sources.client.settings.video.share_bitrate_kbps = 9000;
    let mut view = on_party();
    open_dialog(&mut view, &sources, StreamSource::Screen);

    // The lists of the dialog offer the formats, and the page stays as it
    // was until the share starts.
    for (field, index) in [
        (ListField::PickerResolution, 2),
        (ListField::PickerFrameRate, 1),
        (ListField::PickerCodec, 3),
    ] {
        assert!(go(&mut view, &sources, Command::OpenList(field)).is_empty());
        assert_eq!(view.open_list, Some(field), "{field:?}");
        let saved = go(&mut view, &sources, Command::ChooseListOption(index));
        assert!(saved.is_empty(), "nothing is written for {field:?}");
    }
    let state = project(&sources, &view, NOW);
    let dialog = state.share.expect("the dialog");
    assert_eq!(
        (
            dialog.resolution.as_str(),
            dialog.frame_rate.as_str(),
            dialog.codec.as_str()
        ),
        ("Half", "30 fps", "H.264")
    );
    assert_eq!(state.video.share_resolution, "Source");
    // Whose sound a share carries is not a choice the engine has.
    go(
        &mut view,
        &sources,
        Command::OpenList(ListField::PickerAudioScope),
    );
    assert_eq!(view.open_list, None);
    go(&mut view, &sources, Command::SetShareWithAudio(false));

    let effects = go(&mut view, &sources, Command::StartSharing);
    let chosen = ShareSettings {
        scale: Scale::Half,
        max_height: None,
        fps: 30,
        bitrate_bps: 9_000_000,
        codec: Codec::H264,
        audio: false,
    };
    let [Effect::SaveSettings(saved), share] = effects.as_slice() else {
        panic!("{effects:?}");
    };
    assert_eq!(
        *share,
        Effect::Share {
            session: SESSION,
            source: ShareSource::Synthetic(patterns().synthetic[0].pattern),
            settings: chosen,
        }
    );
    assert_eq!(view.share, None, "the dialog closes");

    // What was chosen last is what the next share starts from: that of the
    // dialog, which has nothing new to keep then, and that of the shortcut.
    sources.client.settings = (**saved).clone();
    open_dialog(&mut view, &sources, StreamSource::Screen);
    let again = go(&mut view, &sources, Command::StartSharing);
    assert_eq!(again.as_slice(), core::slice::from_ref(share));
    assert_eq!(
        go(&mut view, &sources, Command::ShareActiveWindow),
        [Effect::ShareActiveWindow {
            session: SESSION,
            settings: chosen,
        }]
    );
}

#[test]
fn the_shortcut_of_the_active_window_shares_at_once_and_stops_what_runs() {
    // Outside a room it says what is missing.
    let outside = one_party();
    let mut view = on_party();
    assert!(go(&mut view, &outside, Command::ShareActiveWindow).is_empty());
    assert_eq!(
        view.toasts[0].toast.text,
        "Could not share the active window. Join a voice room first."
    );

    // In a room no dialog opens, and one that is open goes. A camera is a
    // stream of its own.
    let sources = room(vec![(VideoKind::Camera, 9)], Vec::new());
    let mut view = on_party();
    open_dialog(&mut view, &sources, StreamSource::Screen);
    let effects = go(&mut view, &sources, Command::ShareActiveWindow);
    assert!(matches!(
        effects.as_slice(),
        [Effect::ShareActiveWindow {
            session: SESSION,
            ..
        }]
    ));
    assert_eq!(view.share, None);

    // A second press stops the share, whatever window it is of.
    let sharing = room(vec![(VideoKind::Screen, 9)], Vec::new());
    assert_eq!(
        go(&mut view, &sharing, Command::ShareActiveWindow),
        [Effect::StopShare {
            session: SESSION,
            kind: VideoKind::Screen,
        }]
    );

    // The desktop, or Parties itself, is in front.
    settle(&mut view, &sources, Outcome::NoActiveWindow, NOW);
    let last = view.toasts.last().expect("a notice");
    assert!(
        last.toast
            .text
            .starts_with("There is no window to share here.")
    );
}

#[test]
fn nothing_chosen_shares_nothing_and_a_share_is_not_started_twice() {
    // The camera is on: that is a stream of its own, and no reason not to
    // share a screen.
    let sources = room(vec![(VideoKind::Camera, 9)], Vec::new());
    let mut view = on_party();
    // Before the engine has listed anything there is nothing to share.
    assert_eq!(
        go(
            &mut view,
            &sources,
            Command::ChooseShare(StreamSource::Screen)
        ),
        [Effect::ListShareTargets]
    );
    assert!(go(&mut view, &sources, Command::StartSharing).is_empty());
    assert!(view.share.is_some(), "the dialog stays");
    assert_eq!(
        go(&mut view, &sources, Command::RefreshShareSources),
        [Effect::ListShareTargets]
    );
    settle(&mut view, &sources, Outcome::ShareTargets(patterns()), NOW);

    // A screen was shared some other way while the dialog was open: it is
    // not started a second time.
    let sharing = room(
        vec![(VideoKind::Camera, 9), (VideoKind::Screen, 8)],
        Vec::new(),
    );
    let mut second = view.clone();
    assert!(go(&mut second, &sharing, Command::StartSharing).is_empty());
    assert!(second.share.is_some());
    assert_eq!(
        texts(&second),
        [("You are sharing your screen already.", ToastKind::Failed)]
    );

    // With the camera on and no screen shared, the screen goes out.
    assert!(matches!(
        go(&mut view, &sources, Command::StartSharing).as_slice(),
        [Effect::Share {
            source: ShareSource::Synthetic(pattern),
            ..
        }] if pattern.kind == VideoKind::Screen
    ));
    assert!(view.share.is_none() && view.toasts.is_empty());
}

#[test]
fn a_second_press_stops_a_share_and_music_asks_what_to_share() {
    let sources = room(vec![(VideoKind::Screen, 5)], Vec::new());
    let mut view = on_party();
    view.open_menu = Some(VoiceBlockMenu::Stream);
    for command in [
        Command::ChooseShare(StreamSource::Screen),
        Command::ToggleStream(StreamSource::Screen),
    ] {
        assert_eq!(
            go(&mut view, &sources, command),
            [Effect::StopShare {
                session: SESSION,
                kind: VideoKind::Screen,
            }]
        );
        assert_eq!(view.share, None);
        assert_eq!(view.open_menu, Some(VoiceBlockMenu::Stream));
    }
    assert!(project(&sources, &view, NOW).me.streams.screen);
    // Music runs next to a screen: its row asks what to share.
    assert_eq!(
        go(
            &mut view,
            &sources,
            Command::ChooseShare(StreamSource::Music)
        ),
        [Effect::ListShareTargets]
    );
    assert!(view.music.is_some());
    assert_eq!(view.open_menu, None);

    // Outside a voice room there is nothing to share into.
    let outside = one_party();
    let mut view = on_party();
    for source in StreamSource::ALL {
        assert!(go(&mut view, &outside, Command::ChooseShare(source)).is_empty());
        assert_eq!(view, on_party());
    }
}

#[test]
fn a_change_of_the_page_is_for_the_next_share_only() {
    let mut sources = room(
        vec![(VideoKind::Screen, 5), (VideoKind::Camera, 6)],
        Vec::new(),
    );
    let mut view = on_party();
    // Each command of the page is saved, and nothing else: the shares
    // that run keep what they were started with.
    for command in [
        Command::SetPreferredCodec(crate::model::CodecChoice::H264),
        Command::SetShareAudio(false),
    ] {
        let effects = go(&mut view, &sources, command.clone());
        assert!(
            matches!(effects.as_slice(), [Effect::SaveSettings(_)]),
            "{command:?}: {effects:?}"
        );
        write_through(&mut sources, &effects);
    }
    let video = &sources.client.settings.video;
    assert_eq!(video.codec, stored::CodecChoice::H264);
    assert!(!video.share_audio);
    // The next camera starts from the page as it is now.
    assert_eq!(super::video::camera_settings(video).codec, Codec::H264);
}
// --- Refusals and what ends by itself ---

#[test]
fn a_refusal_is_one_notice_in_the_windows_words() {
    let sources = room(Vec::new(), Vec::new());
    let refused = |error: VideoError| {
        let mut view = on_party();
        let more = settle(
            &mut view,
            &sources,
            Outcome::VideoRefused {
                failed: "Could not share your screen.".to_owned(),
                error,
            },
            NOW,
        );
        assert!(more.is_empty());
        view.toasts
            .iter()
            .map(|entry| entry.toast.text.clone())
            .collect::<Vec<_>>()
    };
    let denied = RequestError::PermissionDenied {
        missing: Permissions::STREAM_SCREEN,
        rule: None,
        message: "TEXT OF A SERVER".to_owned(),
    };
    let said = refused(VideoError::Request(denied));
    assert_eq!(said.len(), 1);
    assert!(
        said[0].starts_with("Could not share your screen. You need the permission \""),
        "{said:?}"
    );
    assert!(!said[0].contains("SERVER"));
    assert_eq!(
        refused(VideoError::Request(RequestError::LimitExceeded {
            message: "max_published_video_tracks".to_owned(),
        })),
        ["Could not share your screen. Your roles in this party do not allow one more."]
    );
    assert_eq!(
        refused(VideoError::Limit(LimitKind::MaxVideoHeight)),
        ["Could not share your screen. The picture does not fit the size your roles allow."]
    );
    assert_eq!(
        refused(VideoError::NotInRoom),
        ["Could not share your screen. Join a voice room first."]
    );
    assert_eq!(
        refused(VideoError::Source(SourceError::Unavailable(
            "developer text"
        ))),
        ["Could not share your screen. It cannot be captured on this device."]
    );
    assert_eq!(
        refused(VideoError::Pipeline("thread spawn failed".to_owned())),
        ["Could not share your screen. The video could not be started on this device."]
    );
    // What the user took back, and what had ended already, is not news.
    assert!(refused(VideoError::Stopped).is_empty());
    assert!(refused(VideoError::NotSharing).is_empty());
}

#[test]
fn a_share_that_ended_by_itself_is_said_with_its_reason() {
    let sources = one_party();
    let said = |kind, reason| {
        let mut view = on_party();
        settle(
            &mut view,
            &sources,
            Outcome::ShareEnded { kind, reason },
            NOW,
        );
        assert_eq!(view.toasts.len(), 1);
        assert_eq!(view.toasts[0].toast.kind, ToastKind::Failed);
        view.toasts[0].toast.text.clone()
    };
    // A share that went with the room the user left is said with the
    // leave, if at all.
    for cause in [
        LeaveCause::User,
        LeaveCause::OtherParty,
        LeaveCause::Moved,
        LeaveCause::Removed,
        LeaveCause::Deleted,
    ] {
        let mut view = on_party();
        settle(
            &mut view,
            &sources,
            Outcome::ShareEnded {
                kind: VideoKind::Screen,
                reason: ShareEnd::LeftRoom(cause),
            },
            NOW,
        );
        assert!(view.toasts.is_empty());
    }
    assert_eq!(
        said(VideoKind::Camera, ShareEnd::Disconnected),
        "Your camera was turned off. The connection to the party was lost."
    );
    assert_eq!(
        said(VideoKind::Screen, ShareEnd::Unpublished),
        "Your screen share ended. The party ended it."
    );
    assert_eq!(
        said(VideoKind::Screen, ShareEnd::Source(SourceError::DeviceLost)),
        "Your screen share ended. The capture device was lost."
    );
    assert_eq!(
        said(VideoKind::Camera, ShareEnd::Limit(LimitKind::MaxVideoFps)),
        "Your camera was turned off. Your roles allow no frame rate to share with."
    );
}

/// Two parties: Night Shift (1) in front, and the user's voice in the
/// Lobby of Cinema Sunday (2), sharing a screen there.
fn voice_elsewhere() -> Sources {
    let mut sources = sources(vec![
        (1, "Night Shift", Some(party_data("Night Shift"))),
        (2, "Cinema Sunday", Some(party_data("Cinema Sunday"))),
    ]);
    in_lobby(
        &mut sources.sessions[1].data,
        vec![(VideoKind::Screen, 9)],
        Vec::new(),
    );
    sources.microphone = Some(SessionKey(2));
    sources
}

#[test]
fn the_voice_controls_act_on_the_party_that_has_the_microphone() {
    const ELSEWHERE: SessionKey = SessionKey(2);
    let sources = voice_elsewhere();
    let mut view = on_party();
    view.center = CenterView::Chat;

    // The voice block shows the room, and says which party it is in.
    let state = project(&sources, &view, NOW);
    let room = state.me.room.clone().expect("the user's room");
    assert_eq!((room.name.as_str(), room.party_id), ("Lobby", PartyId(2)));
    assert_eq!(room.party.as_deref(), Some("Cinema Sunday"));
    assert_eq!(state.me.place(), "In Lobby \u{b7} Cinema Sunday");
    assert_eq!(state.me.room_here(), None, "no room of Night Shift");
    assert!(state.me.streams.screen);

    // Mute and deafen.
    assert_eq!(
        go(&mut view, &sources, Command::ToggleMute),
        [Effect::SetMuted {
            session: ELSEWHERE,
            party: 2,
            muted: true,
        }]
    );
    assert_eq!(
        go(&mut view, &sources, Command::ToggleDeafen),
        [Effect::SetDeafened {
            session: ELSEWHERE,
            party: 2,
            deafened: true,
        }]
    );
    // The Stream menu stops the share that runs there, and opens the
    // share dialog for that room.
    assert_eq!(
        go(
            &mut view,
            &sources,
            Command::ChooseShare(StreamSource::Screen)
        ),
        [Effect::StopShare {
            session: ELSEWHERE,
            kind: VideoKind::Screen,
        }]
    );
    assert_eq!(
        go(
            &mut view,
            &sources,
            Command::ChooseShare(StreamSource::Camera)
        ),
        [Effect::ListShareTargets]
    );
    let state = project(&sources, &view, NOW);
    assert_eq!(
        state.camera_menu.map(|menu| menu.room).as_deref(),
        Some("Lobby")
    );
    // "Leave" leaves that room; Night Shift stays as it was.
    view.close_menus();
    assert_eq!(
        go(&mut view, &sources, Command::LeaveRoom),
        [Effect::LeaveVoice {
            session: ELSEWHERE,
            party: 2,
        }]
    );
    assert_eq!(view.camera, None);

    // A moderator of Cinema Sunday muted and deafened the user: neither
    // toggle asks anything.
    let mut held = voice_elsewhere();
    let mut mila = member(ME, "Mila");
    mila.server_muted = true;
    mila.server_deafened = true;
    let data = &mut held.sessions[1].data;
    data.members = table(vec![mila.clone(), member(JONAS, "Jonas")], |member| {
        member.user_id
    });
    data.me = std::sync::Arc::new(mila);
    assert!(go(&mut view, &held, Command::ToggleMute).is_empty());
    assert!(go(&mut view, &held, Command::ToggleDeafen).is_empty());
    let state = project(&held, &view, NOW);
    assert!(state.me.server_muted && state.me.server_deafened);
    assert_eq!(
        state.me.held_by_moderator(),
        Some("A moderator muted and deafened you.")
    );

    // Without a room anywhere the voice is the party in front's.
    let mut none = voice_elsewhere();
    none.microphone = None;
    let effects = go(&mut view, &none, Command::ToggleMute);
    assert!(matches!(
        effects.as_slice(),
        [Effect::SetMuted {
            session: SessionKey(1),
            party: 1,
            ..
        }]
    ));
}

#[test]
fn a_leave_the_user_did_not_make_here_says_who_made_it() {
    // In the Lobby now, after a move.
    let sources = room(Vec::new(), Vec::new());
    let left = |cause, to, shares: &[VideoKind]| {
        let mut view = on_party();
        settle(
            &mut view,
            &sources,
            Outcome::LeftRoom {
                session: SESSION,
                room: "Stage".to_owned(),
                to,
                cause,
                shares: shares.to_vec(),
            },
            NOW,
        );
        assert!(view.toasts.len() <= 1);
        view.toasts
            .first()
            .map(|entry| {
                assert_eq!(entry.toast.kind, ToastKind::Failed);
                entry.toast.text.clone()
            })
            .unwrap_or_default()
    };
    assert_eq!(
        left(LeaveCause::Moved, Some(LOBBY), &[VideoKind::Screen]),
        "You were moved to Lobby. Your screen share ended."
    );
    assert_eq!(
        left(LeaveCause::Moved, Some(999), &[]),
        "You were moved to another room."
    );
    assert_eq!(
        left(LeaveCause::Removed, None, &[]),
        "You were taken out of Stage."
    );
    assert_eq!(
        left(
            LeaveCause::Deleted,
            None,
            &[VideoKind::Screen, VideoKind::Camera]
        ),
        "Stage was deleted. Your screen share ended. Your camera was turned off."
    );
    assert_eq!(
        left(LeaveCause::OtherParty, None, &[VideoKind::Camera]),
        "Your camera was turned off. You joined a room in another party."
    );
    // The user's own leave is no news, and neither is a room of another
    // party that ended nothing.
    assert_eq!(left(LeaveCause::User, None, &[VideoKind::Screen]), "");
    assert_eq!(left(LeaveCause::OtherParty, None, &[]), "");
}

// --- Watching ---

#[test]
fn opening_a_stream_puts_it_on_show_and_makes_it_the_one_that_is_watched() {
    let jonas = stream(5, JONAS, VideoKind::Screen);
    let sources = room(vec![(VideoKind::Camera, 6)], vec![jonas.clone()]);
    let mut view = on_party();
    assert_eq!(wanted_stream(&view, &sources), None);

    // Nothing is asked of the engine by an effect: the wish is followed.
    assert!(go(&mut view, &sources, watch(JONAS)).is_empty());
    assert_eq!(view.center, CenterView::Room);
    assert_eq!(
        view.stream,
        Some(StreamOnShow::new(JONAS, VideoKind::Screen))
    );
    let wish = StreamKey {
        session: SESSION,
        track: 5,
    };
    assert_eq!(wanted_stream(&view, &sources), Some(wish));
    let shown = project(&sources, &view, NOW)
        .stream_view
        .expect("the stream is on show");
    assert_eq!(
        (shown.owner, shown.source),
        (UserId(JONAS), StreamSource::Screen)
    );
    assert!(!shown.diagnostics_open && !shown.fullscreen);
    assert_eq!(shown.problem, "");

    go(&mut view, &sources, Command::SetStreamDiagnostics(true));
    assert!(
        project(&sources, &view, NOW)
            .stream_view
            .unwrap()
            .diagnostics_open
    );
    // Opening it again keeps its card.
    go(&mut view, &sources, watch(JONAS));
    assert!(view.stream.is_some_and(|shown| shown.diagnostics));

    // The user's own stream is shown and not watched: its pictures are
    // what was captured.
    go(
        &mut view,
        &sources,
        Command::WatchStream(UserId(ME), StreamSource::Camera),
    );
    assert_eq!(view.stream.map(|shown| shown.owner), Some(ME));
    assert_eq!(wanted_stream(&view, &sources), None);

    // Somebody who shares nothing has nothing to open.
    go(&mut view, &sources, watch(4242));
    assert_eq!(view.stream.map(|shown| shown.owner), Some(ME));

    // The room again: back to its tiles.
    go(&mut view, &sources, watch(JONAS));
    go(&mut view, &sources, Command::ShowRoom);
    assert_eq!(view.stream, None);
    assert_eq!(view.center, CenterView::Room);
    assert_eq!(wanted_stream(&view, &sources), None);
    assert_eq!(project(&sources, &view, NOW).stream_view, None);
}

#[test]
fn a_stream_leaves_the_show_with_its_room_its_owner_and_its_connection() {
    let sources = room(Vec::new(), vec![stream(5, JONAS, VideoKind::Screen)]);
    let on_show = || {
        let mut view = on_party();
        go(&mut view, &sources, watch(JONAS));
        go(
            &mut view,
            &sources,
            Command::ChooseShare(StreamSource::Screen),
        );
        assert!(view.stream.is_some() && view.share.is_some());
        view
    };

    // Nothing changed: both stay.
    let mut view = on_show();
    stream_upkeep(&mut view, &sources);
    assert!(view.stream.is_some() && view.share.is_some());

    // The owner stopped sharing: the stream leaves, the dialog stays.
    let mut stopped = sources.clone();
    in_lobby(data(&mut stopped), Vec::new(), Vec::new());
    let mut view = on_show();
    stream_upkeep(&mut view, &stopped);
    assert!(view.stream.is_none() && view.share.is_some());

    // The user is in no room any more: both leave.
    let mut left = sources.clone();
    data(&mut left).voice_states = parties_core::Table::default();
    let mut view = on_show();
    stream_upkeep(&mut view, &left);
    assert_eq!((view.stream, view.share.is_some()), (None, false));

    // The connection is being made again: the mirror holds the room as it
    // was, and nothing of it is watched.
    let mut lost = sources.clone();
    data(&mut lost).connection = ConnectionState::Reconnecting {
        attempt: 1,
        retry_in: core::time::Duration::from_secs(1),
    };
    let mut view = on_show();
    assert_eq!(wanted_stream(&view, &lost), None);
    stream_upkeep(&mut view, &lost);
    assert_eq!((view.stream, view.share.is_some()), (None, false));

    // Leaving the room, going to another one and turning to another party
    // put both away at once.
    for command in [
        Command::LeaveRoom,
        Command::JoinRoom(crate::model::RoomId(60)),
    ] {
        let mut other = sources.clone();
        let mut channels: Vec<_> = other.sessions[0]
            .data
            .channels
            .values()
            .map(|channel| parties_proto::v2::Channel::clone(channel))
            .collect();
        channels.push(super::super::testing::channel(
            60,
            parties_proto::v2::ChannelKind::Voice,
            "Stage",
        ));
        data(&mut other).channels = super::super::testing::table(channels, |channel| channel.id);
        let mut view = on_show();
        go(&mut view, &other, command.clone());
        assert_eq!(
            (view.stream, view.share.is_some()),
            (None, false),
            "{command:?}"
        );
    }
    let mut view = on_show();
    view.leave_party_view();
    assert_eq!((view.stream, view.share.is_some()), (None, false));
    // Joining the room one is in keeps the stream.
    let mut view = on_show();
    go(
        &mut view,
        &sources,
        Command::JoinRoom(crate::model::RoomId(LOBBY)),
    );
    assert!(view.stream.is_some());
}

#[test]
fn a_stream_that_could_not_be_watched_leaves_the_show_with_one_notice() {
    let sources = room(Vec::new(), vec![stream(5, JONAS, VideoKind::Screen)]);
    let wish = StreamKey {
        session: SESSION,
        track: 5,
    };
    let refused = |view: &mut ViewState, stream: StreamKey, error: VideoError| {
        settle(view, &sources, Outcome::WatchRefused { stream, error }, NOW);
    };
    let mut view = on_party();
    go(&mut view, &sources, watch(JONAS));
    // A refusal of a stream that is not the one on show is nobody's news.
    refused(
        &mut view,
        StreamKey {
            session: SESSION,
            track: 77,
        },
        VideoError::TooManyWatched,
    );
    assert!(view.stream.is_some() && view.toasts.is_empty());

    refused(&mut view, wish, VideoError::TooManyWatched);
    assert_eq!(view.stream, None);
    assert_eq!(
        texts(&view),
        [(
            "Could not watch the stream. You watch as many streams as this client shows at \
             once.",
            ToastKind::Failed
        )]
    );
    // A stream that ended while it was asked for just leaves.
    let mut view = on_party();
    go(&mut view, &sources, watch(JONAS));
    refused(&mut view, wish, VideoError::NoSuchStream);
    assert!(view.stream.is_none() && view.toasts.is_empty());
}

// --- Pictures and statistics ---

#[test]
fn pictures_are_drawn_for_what_the_room_shows_and_only_while_it_is_in_view() {
    let mut watched = stream(5, JONAS, VideoKind::Screen);
    let sources = room(
        vec![(VideoKind::Screen, 7), (VideoKind::Camera, 6)],
        vec![watched.clone()],
    );
    let shown = |track, owner, kind, own| ShownStream {
        stream: StreamKey {
            session: SESSION,
            track,
        },
        owner,
        kind,
        own,
    };
    let mut view = on_party();
    // The chat is in the middle: nothing is drawn.
    assert!(shown_streams(&view, &sources).is_empty());

    // The tiles of the room: the user's own shares, as they were captured.
    view.center = CenterView::Room;
    assert_eq!(
        shown_streams(&view, &sources),
        [
            shown(7, ME, VideoKind::Screen, true),
            shown(6, ME, VideoKind::Camera, true),
        ]
    );
    // A share that is still starting has no picture yet.
    let mut starting = sources.clone();
    let (mut share, _) = super::super::testing::share(VideoKind::Camera, 6);
    share.phase = parties_core::SharePhase::Starting;
    share.track_id = None;
    data(&mut starting).shares = [(VideoKind::Camera, share)].into_iter().collect();
    assert!(shown_streams(&view, &starting).is_empty());

    // A stream on show takes the place of the tiles. It has pictures once
    // it is asked for.
    go(&mut view, &sources, watch(JONAS));
    assert!(shown_streams(&view, &sources).is_empty());
    watched.watch = WatchState::Subscribing;
    let asked = room(vec![(VideoKind::Camera, 6)], vec![watched]);
    assert_eq!(
        shown_streams(&view, &asked),
        [shown(5, JONAS, VideoKind::Screen, false)]
    );
    // The user's own stream on show is its preview.
    go(
        &mut view,
        &asked,
        Command::WatchStream(UserId(ME), StreamSource::Camera),
    );
    assert_eq!(
        shown_streams(&view, &asked),
        [shown(6, ME, VideoKind::Camera, true)]
    );

    // Out of view: the settings of the party, another view, the first run.
    let mut settings = view.clone();
    settings.party_settings = Some(PartySettingsPage::Overview);
    assert!(shown_streams(&settings, &asked).is_empty());
    let mut home = view.clone();
    home.view = View::Home;
    assert!(shown_streams(&home, &asked).is_empty());
    let mut chat = view.clone();
    go(&mut chat, &asked, Command::ShowChat);
    assert!(shown_streams(&chat, &asked).is_empty());
    // A window that is not on the screen draws nothing either, the user's
    // own preview included.
    let mut hidden = view.clone();
    hidden.shown = false;
    assert!(shown_streams(&hidden, &asked).is_empty());
    hidden.stream = None;
    assert!(shown_streams(&hidden, &asked).is_empty());
}

/// The stream of the one session of the tests on `track`.
fn key(track: u32) -> StreamKey {
    StreamKey {
        session: SESSION,
        track,
    }
}

#[test]
fn stills_are_wanted_for_the_tiles_of_others_and_only_while_they_are_drawn() {
    // The user shares a screen (7); Jonas shares a screen (5) and a camera
    // (6), and somebody else a camera (8).
    let sources = room(
        vec![(VideoKind::Screen, 7)],
        vec![
            stream(5, JONAS, VideoKind::Screen),
            stream(6, JONAS, VideoKind::Camera),
            stream(8, 11, VideoKind::Camera),
        ],
    );
    let mut view = on_party();
    // The chat is in the middle: no tile is drawn, and nothing is fetched.
    assert!(wanted_stills(&view, &sources).is_empty());

    // The tiles of the room: every stream of somebody else, in the order
    // of the tiles. The user's own tile shows what is captured.
    view.center = CenterView::Room;
    assert_eq!(wanted_stills(&view, &sources), [key(5), key(6), key(8)]);

    // A stream that is watched has a live picture wherever it is drawn:
    // its still is not fetched.
    let mut watched = sources.clone();
    let mut jonas = stream(5, JONAS, VideoKind::Screen);
    jonas.watch = WatchState::Watching;
    in_lobby(
        data(&mut watched),
        vec![(VideoKind::Screen, 7)],
        vec![
            jonas,
            stream(6, JONAS, VideoKind::Camera),
            stream(8, 11, VideoKind::Camera),
        ],
    );
    assert_eq!(wanted_stills(&view, &watched), [key(6), key(8)]);

    // A stream on show takes the place of the tiles, in the window or in
    // one of its own: no still is drawn.
    let mut opened = view.clone();
    go(&mut opened, &sources, watch(JONAS));
    assert!(opened.stream.is_some());
    assert!(wanted_stills(&opened, &sources).is_empty());
    opened.stream.as_mut().expect("on show").popped_out = true;
    assert!(wanted_stills(&opened, &sources).is_empty());
    // Closed again, the tiles are back.
    go(&mut opened, &sources, Command::CloseStream);
    assert_eq!(wanted_stills(&opened, &sources), [key(5), key(6), key(8)]);

    // Out of view: the settings of the party, another view, a window that
    // is not on the screen, a room the user left.
    let mut settings = view.clone();
    settings.party_settings = Some(PartySettingsPage::Overview);
    assert!(wanted_stills(&settings, &sources).is_empty());
    let mut home = view.clone();
    home.view = View::Home;
    assert!(wanted_stills(&home, &sources).is_empty());
    let mut hidden = view.clone();
    hidden.shown = false;
    assert!(wanted_stills(&hidden, &sources).is_empty());
    assert!(wanted_stills(&view, &one_party()).is_empty());
}

#[test]
fn no_more_stills_are_wanted_than_the_window_shows() {
    // More streams than the tiles show stills of: the first by owner and
    // kind have one, the rest a tile without a picture.
    let many = u32::try_from(MAX_SHOWN_STILLS).expect("a small bound") + 5;
    let others = (0..many)
        .map(|index| stream(100 + index, 500 + u64::from(index), VideoKind::Camera))
        .collect();
    let sources = room(Vec::new(), others);
    let mut view = on_party();
    view.center = CenterView::Room;
    let wanted = wanted_stills(&view, &sources);
    assert_eq!(wanted.len(), MAX_SHOWN_STILLS);
    let listed: Vec<u32> = sources.sessions[0]
        .data
        .room_streams()
        .iter()
        .take(MAX_SHOWN_STILLS)
        .map(|stream| stream.track_id)
        .collect();
    assert_eq!(
        wanted.iter().map(|stream| stream.track).collect::<Vec<_>>(),
        listed
    );

    // Two sessions of one member that share the same kind have one tile:
    // the still of the first is fetched, the other has nowhere to be drawn.
    let sources = room(
        Vec::new(),
        vec![
            stream(5, JONAS, VideoKind::Screen),
            stream(9, JONAS, VideoKind::Screen),
        ],
    );
    assert_eq!(wanted_stills(&view, &sources), [key(5)]);
}

#[test]
fn the_statistics_take_a_turn_only_while_they_are_on_show() {
    let sources = room(
        vec![(VideoKind::Screen, 7)],
        vec![stream(5, JONAS, VideoKind::Screen)],
    );
    let mut view = on_party();
    assert!(!stats_in_view(&view, &sources));
    // The card of a stream has a clock of its own: a sample a second,
    // not a turn for every sample of the engine.
    go(&mut view, &sources, watch(JONAS));
    go(&mut view, &sources, Command::SetStreamDiagnostics(true));
    assert!(!stats_in_view(&view, &sources));
    assert!(diagnostics_in_view(&view, &sources).stream);

    // The Video and sharing page names the encoder of a share that runs.
    let mut page = on_party();
    page.view = View::Settings;
    page.settings_page = SettingsPage::VideoAndSharing;
    assert!(stats_in_view(&page, &sources));
    assert!(!stats_in_view(&page, &one_party()), "nothing is shared");
    page.settings_page = SettingsPage::Profile;
    assert!(!stats_in_view(&page, &sources));
}

/// A screen somebody else shares with its sound on track `track + 10`.
fn with_sound(track: u32, owner: u64) -> parties_core::VideoStream {
    let mut stream = stream(track, owner, VideoKind::Screen);
    stream.audio_track = Some(track + 10);
    stream
}

/// How the stream on show sounds, as the window shows it: its volume,
/// whether it has sound the user hears, and whether it is muted.
fn sound_of(sources: &Sources, view: &ViewState) -> (i32, bool, bool) {
    let shown = project(sources, view, NOW)
        .stream_view
        .expect("a stream is on show");
    (shown.volume, shown.has_sound, shown.muted)
}

#[test]
fn the_sound_of_the_stream_on_show_is_set_of_the_engine() {
    let mut sources = room(
        vec![(VideoKind::Screen, 7)],
        vec![with_sound(5, JONAS), stream(6, 11, VideoKind::Camera)],
    );
    let mut view = on_party();
    go(&mut view, &sources, watch(JONAS));
    assert_eq!(sound_of(&sources, &view), (100, true, false));

    // The slider writes its value without a command: the next turn finds
    // that it says something else than the engine has, and sets it.
    let mut owned = Owned::of(&project(&sources, &view, NOW));
    assert!(slider_settings(&sources, &view, &owned).is_empty());
    owned.stream_volume = Some(160);
    let effects = slider_settings(&sources, &view, &owned);
    assert_eq!(
        effects,
        [Effect::SetStreamVolume {
            session: SESSION,
            user: JONAS,
            volume: 1.6,
        }]
    );
    assert!(effects[0].in_order() && effects[0].sets_audio());
    // The window shows it as set at once, and asks nothing twice.
    write_through(&mut sources, &effects);
    assert_eq!(sound_of(&sources, &view), (160, true, false));
    assert!(slider_settings(&sources, &view, &owned).is_empty());
    // Twice as loud is the most there is.
    owned.stream_volume = Some(500);
    assert_eq!(
        slider_settings(&sources, &view, &owned),
        [Effect::SetStreamVolume {
            session: SESSION,
            user: JONAS,
            volume: 2.0,
        }]
    );

    // The speaker of the bar mutes the stream for this user.
    let effects = go(&mut view, &sources, Command::SetStreamMuted(true));
    assert_eq!(
        effects,
        [Effect::SetStreamMuted {
            session: SESSION,
            user: JONAS,
            muted: true,
        }]
    );
    write_through(&mut sources, &effects);
    assert_eq!(sound_of(&sources, &view), (160, true, true));
    // It is the stream that is muted and turned up, not what Jonas says.
    assert_eq!(
        sources.audio.user(SESSION, JONAS),
        parties_core::UserAudio::default()
    );
    // A command about the stream leaves both as they are.
    go(&mut view, &sources, Command::SetStreamDiagnostics(true));
    assert_eq!(sound_of(&sources, &view), (160, true, true));

    // A camera has no sound: its slider and its speaker have nothing to
    // act on, and the speaker asks nothing.
    go(
        &mut view,
        &sources,
        Command::WatchStream(UserId(11), StreamSource::Camera),
    );
    assert_eq!(sound_of(&sources, &view), (100, false, false));
    assert!(go(&mut view, &sources, Command::SetStreamMuted(true)).is_empty());
    // Nor has the user's own share any they would hear.
    go(&mut view, &sources, watch(ME));
    assert_eq!(sound_of(&sources, &view), (100, false, false));
    assert!(go(&mut view, &sources, Command::SetStreamMuted(true)).is_empty());
    // Back on Jonas's screen, it sounds as it was left.
    go(&mut view, &sources, watch(JONAS));
    assert_eq!(sound_of(&sources, &view), (160, true, true));
}

#[test]
fn a_stream_stays_watched_when_it_leaves_the_view_and_only_its_pictures_go() {
    let sources = room(Vec::new(), vec![with_sound(5, JONAS)]);
    let stream = StreamKey {
        session: SESSION,
        track: 5,
    };
    let mut view = on_party();
    assert_eq!(stream_wish(&view, &sources), None);
    go(&mut view, &sources, watch(JONAS));
    let seen = Some(StreamWish {
        stream,
        pictures: true,
    });
    let heard = Some(StreamWish {
        stream,
        pictures: false,
    });
    assert_eq!(stream_wish(&view, &sources), seen);

    // The user reads a text channel: the stream is watched as before,
    // and heard; its pictures are not wanted.
    go(&mut view, &sources, Command::ShowChat);
    assert_eq!(stream_wish(&view, &sources), heard);
    assert_eq!(wanted_stream(&view, &sources), None);
    go(&mut view, &sources, Command::ShowRoom);
    assert_eq!(stream_wish(&view, &sources), seen);
    // The window is in the tray, or minimised.
    view.shown = false;
    assert_eq!(stream_wish(&view, &sources), heard);
    view.shown = true;
    // Settings are open over the party.
    let party = view.view;
    view.view = View::Settings;
    assert_eq!(stream_wish(&view, &sources), heard);
    view.view = party;
    assert_eq!(stream_wish(&view, &sources), seen);

    // What ends the watching is the user's doing, or the stream's end:
    // the stream leaves the room, and with it the show.
    let empty = room(Vec::new(), Vec::new());
    stream_upkeep(&mut view, &empty);
    assert_eq!(stream_wish(&view, &empty), None);
    // The user's own share is never watched, in view or not.
    let own = room(vec![(VideoKind::Screen, 7)], Vec::new());
    let mut view = on_party();
    go(&mut view, &own, watch(ME));
    assert!(view.stream.is_some());
    assert_eq!(stream_wish(&view, &own), None);
}

#[test]
fn pictures_the_window_cannot_draw_are_said() {
    let sources = one_party();
    for (own, start) in [(true, "Your share runs"), (false, "This stream arrives")] {
        let mut view = on_party();
        let more = settle(&mut view, &sources, Outcome::Undrawable { own }, NOW);
        assert!(more.is_empty());
        assert_eq!(view.toasts.len(), 1);
        assert!(view.toasts[0].toast.text.starts_with(start));
        assert_eq!(view.toasts[0].toast.kind, ToastKind::Failed);
    }
}

// --- A stream that is not in view is not watched ---

/// The screen Jonas shares on track 5, as the engine names it.
const SCREEN_OF_JONAS: StreamKey = StreamKey {
    session: SESSION,
    track: 5,
};

/// Jonas shares a screen into the Lobby, and the user has opened it.
fn watching() -> (ViewState, Sources) {
    let sources = room(Vec::new(), vec![stream(5, JONAS, VideoKind::Screen)]);
    let mut view = on_party();
    go(&mut view, &sources, watch(JONAS));
    assert_eq!(wanted_stream(&view, &sources), Some(SCREEN_OF_JONAS));
    (view, sources)
}

#[test]
fn a_stream_is_watched_only_while_its_room_is_what_the_window_draws() {
    let (view, sources) = watching();
    let on_show = view.stream;
    // What every state below must hold: the stream is not watched, it is
    // still the one on show, and nothing ends it.
    let away = |view: &mut ViewState, state: &str| {
        assert_eq!(wanted_stream(view, &sources), None, "{state}");
        stream_upkeep(view, &sources);
        assert_eq!(view.stream, on_show, "{state}");
        assert_eq!(
            stream_on_show(view, &sources),
            Some(SCREEN_OF_JONAS),
            "{state}"
        );
        assert!(shown_streams(view, &sources).is_empty(), "{state}");
    };
    let back = |view: &ViewState, state: &str| {
        assert_eq!(view.stream, on_show, "{state}");
        assert_eq!(
            wanted_stream(view, &sources),
            Some(SCREEN_OF_JONAS),
            "{state}"
        );
    };

    // A text channel of the same party in the middle of the window.
    let mut chat = view.clone();
    go(
        &mut chat,
        &sources,
        Command::SelectChannel(ChannelId(GENERAL)),
    );
    assert_eq!(chat.center, CenterView::Chat);
    away(&mut chat, "a text channel");
    // The room again: the same stream, without being asked for.
    go(&mut chat, &sources, Command::ShowRoom);
    back(&chat, "back from a text channel");
    // So does a press on the room in the channel list.
    go(&mut chat, &sources, Command::ShowChat);
    away(&mut chat, "the chat");
    go(
        &mut chat,
        &sources,
        Command::JoinRoom(crate::model::RoomId(LOBBY)),
    );
    back(&chat, "back by the channel list");

    // The settings of the party.
    let mut settings = view.clone();
    settings.party_settings = Some(PartySettingsPage::Overview);
    away(&mut settings, "the settings of the party");
    go(&mut settings, &sources, Command::ClosePartySettings);
    back(&settings, "back from the settings of the party");

    // Home, and Settings.
    for other in [View::Home, View::Settings] {
        let mut elsewhere = view.clone();
        go(&mut elsewhere, &sources, Command::ShowView(other));
        away(&mut elsewhere, "another view");
        go(
            &mut elsewhere,
            &sources,
            Command::ShowView(View::Party(PartyId(1))),
        );
        back(&elsewhere, "back from another view");
    }

    // A window that is not on the screen: in the tray, or minimised.
    let mut hidden = view.clone();
    hidden.shown = false;
    away(&mut hidden, "a hidden window");
    hidden.shown = true;
    back(&hidden, "a window that is shown again");
    // A window nobody looks at, behind another one, is on the screen.
    let mut behind = view.clone();
    behind.attended = false;
    back(&behind, "a window behind another one");

    // The first run covers the window.
    let mut first_run = view.clone();
    first_run.onboarding = Some(first_step());
    away(&mut first_run, "the first run");
    first_run.onboarding = None;
    back(&first_run, "after the first run");
}

#[test]
fn another_party_in_front_puts_the_stream_away() {
    let mut night = party_data("Night Shift");
    in_lobby(
        &mut night,
        Vec::new(),
        vec![stream(5, JONAS, VideoKind::Screen)],
    );
    let sources = sources(vec![
        (1, "Night Shift", Some(night)),
        (2, "Day Shift", Some(party_data("Day Shift"))),
    ]);
    let mut view = on_party();
    go(&mut view, &sources, watch(JONAS));
    assert_eq!(wanted_stream(&view, &sources), Some(SCREEN_OF_JONAS));

    // A stream belongs to the party it was watched in: with another party
    // in front it is neither watched nor on show.
    go(
        &mut view,
        &sources,
        Command::ShowView(View::Party(PartyId(2))),
    );
    assert_eq!(view.stream, None);
    assert_eq!(wanted_stream(&view, &sources), None);
    // Back in the first party the room shows its tiles: nothing is
    // watched until a stream is opened again.
    go(
        &mut view,
        &sources,
        Command::ShowView(View::Party(PartyId(1))),
    );
    go(&mut view, &sources, Command::ShowRoom);
    assert_eq!(view.stream, None);
    assert_eq!(wanted_stream(&view, &sources), None);
}

#[test]
fn a_refusal_ends_the_stream_on_show_while_the_user_looks_elsewhere() {
    let (mut view, sources) = watching();
    go(&mut view, &sources, Command::ShowChat);
    assert_eq!(wanted_stream(&view, &sources), None);
    // The answer to the watch that was under way arrives now: the stream
    // would be refused again on the way back, so it leaves the show.
    settle(
        &mut view,
        &sources,
        Outcome::WatchRefused {
            stream: SCREEN_OF_JONAS,
            error: VideoError::TooManyWatched,
        },
        NOW,
    );
    assert_eq!(view.stream, None);
    assert_eq!(view.toasts.len(), 1);
}

#[test]
fn the_driver_gives_a_stream_back_once_and_asks_for_it_once() {
    let (a, b) = (
        SCREEN_OF_JONAS,
        StreamKey {
            session: SESSION,
            track: 6,
        },
    );
    assert_eq!(watch_steps(None, None), (None, None));
    assert_eq!(watch_steps(None, Some(a)), (None, Some(a)));
    assert_eq!(watch_steps(Some(a), None), (Some(a), None));
    assert_eq!(watch_steps(Some(a), Some(a)), (None, None));
    assert_eq!(watch_steps(Some(a), Some(b)), (Some(a), Some(b)));

    // The wish as a turn publishes it and the driver reads it: one value,
    // the latest.
    #[derive(Debug, PartialEq)]
    enum Call {
        Unwatch(StreamKey),
        Watch(StreamKey),
    }
    let wish = tokio::sync::watch::Sender::new(None::<StreamKey>);
    let mut seen = wish.subscribe();
    // What a turn does with the stream it wants.
    let publish = |wanted: Option<StreamKey>| {
        wish.send_if_modified(|held| {
            let changed = *held != wanted;
            *held = wanted;
            changed
        })
    };
    // What the driver does when it looks.
    let mut asked = None;
    let mut look = |seen: &mut tokio::sync::watch::Receiver<Option<StreamKey>>| {
        let wanted = *seen.borrow_and_update();
        let (give_back, ask) = watch_steps(asked, wanted);
        asked = wanted;
        give_back
            .map(Call::Unwatch)
            .into_iter()
            .chain(ask.map(Call::Watch))
            .collect::<Vec<_>>()
    };

    // The user opens the stream, goes to a text channel, and comes back,
    // and the driver looks after each: one watch, one unwatch, one watch.
    assert!(publish(Some(a)));
    assert_eq!(look(&mut seen), [Call::Watch(a)]);
    assert!(publish(None));
    assert_eq!(look(&mut seen), [Call::Unwatch(a)]);
    assert!(publish(Some(a)));
    assert_eq!(look(&mut seen), [Call::Watch(a)]);

    // The view changes twice before the driver looks: the wish is where
    // it was, and nothing is given back or asked for.
    assert!(publish(None));
    assert!(publish(Some(a)));
    assert_eq!(look(&mut seen), []);
    // Many times over: still nothing, and no queue of wishes anywhere.
    for _ in 0..100 {
        publish(None);
        publish(Some(a));
    }
    assert_eq!(look(&mut seen), []);
    // A turn that wants what is wanted already does not even wake the
    // driver.
    assert!(!publish(Some(a)));
    assert!(!seen.has_changed().expect("the wish is held"));

    // Out, another stream opened, both before the driver looks: the first
    // is given back and the second asked for, once each.
    publish(None);
    publish(Some(b));
    assert_eq!(look(&mut seen), [Call::Unwatch(a), Call::Watch(b)]);
}

// --- A stream is named by what it is ---

#[test]
fn a_member_who_shares_a_screen_and_a_camera_has_two_streams_to_open() {
    let mut camera = stream(8, JONAS, VideoKind::Camera);
    let sources = room(
        vec![(VideoKind::Screen, 7), (VideoKind::Camera, 6)],
        vec![stream(5, JONAS, VideoKind::Screen), camera.clone()],
    );
    let key = |track| StreamKey {
        session: SESSION,
        track,
    };
    let on_show = |view: &ViewState| {
        project(&sources, view, NOW)
            .stream_view
            .map(|shown| (shown.owner, shown.source))
    };
    let mut view = on_party();

    // The screen.
    go(&mut view, &sources, watch(JONAS));
    assert_eq!(wanted_stream(&view, &sources), Some(key(5)));
    assert_eq!(on_show(&view), Some((UserId(JONAS), StreamSource::Screen)));

    // The camera of the same member: another stream, which takes the
    // place of the first, with its card closed and at full volume.
    go(&mut view, &sources, Command::SetStreamDiagnostics(true));
    go(
        &mut view,
        &sources,
        Command::WatchStream(UserId(JONAS), StreamSource::Camera),
    );
    assert_eq!(
        view.stream,
        Some(StreamOnShow::new(JONAS, VideoKind::Camera))
    );
    assert_eq!(wanted_stream(&view, &sources), Some(key(8)));
    assert_eq!(on_show(&view), Some((UserId(JONAS), StreamSource::Camera)));
    // Its pictures are the ones the window draws, once it is asked for.
    camera.watch = WatchState::Subscribing;
    let asked = room(
        Vec::new(),
        vec![stream(5, JONAS, VideoKind::Screen), camera],
    );
    assert_eq!(
        shown_streams(&view, &asked),
        [ShownStream {
            stream: key(8),
            owner: JONAS,
            kind: VideoKind::Camera,
            own: false,
        }]
    );

    // The camera goes off while it is on show: the stream leaves, though
    // its owner still shares a screen.
    let screen_only = room(Vec::new(), vec![stream(5, JONAS, VideoKind::Screen)]);
    stream_upkeep(&mut view, &screen_only);
    assert_eq!(view.stream, None);

    // The user's own two: each is shown as it was captured, and neither
    // is watched.
    for (source, kind) in [
        (StreamSource::Screen, VideoKind::Screen),
        (StreamSource::Camera, VideoKind::Camera),
    ] {
        go(
            &mut view,
            &sources,
            Command::WatchStream(UserId(ME), source),
        );
        assert_eq!(view.stream, Some(StreamOnShow::new(ME, kind)));
        assert_eq!(wanted_stream(&view, &sources), None);
        assert_eq!(on_show(&view), Some((UserId(ME), source)));
    }

    // Music is sound: it has no picture to open. A stream nobody shares
    // has none either.
    let before = view.clone();
    go(
        &mut view,
        &sources,
        Command::WatchStream(UserId(JONAS), StreamSource::Music),
    );
    go(
        &mut view,
        &screen_only,
        Command::WatchStream(UserId(JONAS), StreamSource::Camera),
    );
    assert_eq!(view.stream, before.stream);
}

// --- The whole screen ---

#[test]
fn the_stream_on_show_fills_the_screen_and_comes_back_by_the_same_command() {
    let (mut view, sources) = watching();
    assert!(!full_screen(&view, &sources));
    let projected = |view: &ViewState| {
        project(&sources, view, NOW)
            .stream_view
            .is_some_and(|shown| shown.fullscreen)
    };

    // A menu that was open closes: nothing of the window is left to hang
    // it from.
    view.open_menu = Some(crate::model::VoiceBlockMenu::Stream);
    assert!(go(&mut view, &sources, Command::SetStreamFullscreen(true)).is_empty());
    assert!(view.stream.is_some_and(|shown| shown.fullscreen));
    assert_eq!(view.open_menu, None);
    assert!(full_screen(&view, &sources) && projected(&view));
    // It is watched like before, and asking twice changes nothing.
    assert_eq!(wanted_stream(&view, &sources), Some(SCREEN_OF_JONAS));
    go(&mut view, &sources, Command::SetStreamFullscreen(true));
    assert!(full_screen(&view, &sources));
    // What the card and the slider hold stays.
    go(&mut view, &sources, Command::SetStreamDiagnostics(true));
    assert!(full_screen(&view, &sources));

    // Escape and the button of the bar send the same thing.
    go(&mut view, &sources, Command::SetStreamFullscreen(false));
    assert!(!full_screen(&view, &sources) && !projected(&view));
    // The stream is still on show, in the window, with its card.
    assert!(view.stream.is_some_and(|shown| shown.diagnostics));
    assert_eq!(wanted_stream(&view, &sources), Some(SCREEN_OF_JONAS));

    // Without a stream on show there is nothing to fill the screen with.
    let mut tiles = on_party();
    tiles.center = CenterView::Room;
    go(&mut tiles, &sources, Command::SetStreamFullscreen(true));
    assert_eq!(tiles.stream, None);
    assert!(!full_screen(&tiles, &sources));
    // Nor with one the window does not draw.
    let mut chat = view.clone();
    go(&mut chat, &sources, Command::ShowChat);
    go(&mut chat, &sources, Command::SetStreamFullscreen(true));
    assert!(chat.stream.is_some_and(|shown| !shown.fullscreen));
    assert!(!full_screen(&chat, &sources));
}

#[test]
fn leaving_the_stream_leaves_the_whole_screen() {
    let (mut view, sources) = watching();
    go(&mut view, &sources, Command::SetStreamFullscreen(true));
    let full = view;
    assert!(full_screen(&full, &sources));

    // The stream ends.
    let ended = room(Vec::new(), Vec::new());
    let mut view = full.clone();
    stream_upkeep(&mut view, &ended);
    assert_eq!(view.stream, None);
    assert!(!full_screen(&view, &ended));

    // The user is moved to another room: its mirror holds other streams.
    let mut moved = sources.clone();
    let party = data(&mut moved);
    party.streams = parties_core::Table::default();
    party.voice_states = super::super::testing::table(
        vec![super::super::testing::voice_state(
            super::super::testing::MY_SESSION,
            ME,
            60,
        )],
        |state| state.session_id,
    );
    let mut view = full.clone();
    stream_upkeep(&mut view, &moved);
    assert_eq!(view.stream, None);
    assert!(!full_screen(&view, &moved));

    // The room is left: by the user, or with the connection.
    let mut view = full.clone();
    go(&mut view, &sources, Command::LeaveRoom);
    assert_eq!(view.stream, None);
    assert!(!full_screen(&view, &sources));
    let mut lost = sources.clone();
    data(&mut lost).connection = ConnectionState::Reconnecting {
        attempt: 1,
        retry_in: core::time::Duration::from_secs(1),
    };
    let mut view = full.clone();
    stream_upkeep(&mut view, &lost);
    assert_eq!(view.stream, None);
    assert!(!full_screen(&view, &lost));

    // Something else takes the middle of the window (a shortcut, a link
    // opened from outside): the stream stays on show, in the window, and
    // does not fill the screen by itself when the room is back.
    for command in [
        Command::ShowChat,
        Command::ShowView(View::Home),
        Command::ShowView(View::Settings),
    ] {
        let mut view = full.clone();
        go(&mut view, &sources, command.clone());
        assert!(!full_screen(&view, &sources), "{command:?}");
        stream_upkeep(&mut view, &sources);
        assert!(
            view.stream.is_some_and(|shown| !shown.fullscreen),
            "{command:?}"
        );
        go(
            &mut view,
            &sources,
            Command::ShowView(View::Party(PartyId(1))),
        );
        go(&mut view, &sources, Command::ShowRoom);
        stream_upkeep(&mut view, &sources);
        assert!(!full_screen(&view, &sources), "{command:?}");
    }

    // A window that was minimised keeps the wish: it comes back as it
    // was. Its stream is not watched meanwhile.
    let mut view = full.clone();
    view.shown = false;
    stream_upkeep(&mut view, &sources);
    assert!(full_screen(&view, &sources));
    assert_eq!(wanted_stream(&view, &sources), None);

    // Another stream that comes on show takes the screen over.
    let two = room(
        Vec::new(),
        vec![
            stream(5, JONAS, VideoKind::Screen),
            stream(6, 11, VideoKind::Screen),
        ],
    );
    let mut view = full;
    go(&mut view, &two, watch(11));
    assert!(view.stream.is_some_and(|shown| shown.owner == 11));
    assert!(full_screen(&view, &two));
}

// --- A stream this device cannot decode ---

#[test]
fn a_stream_that_stays_without_a_decoder_is_said_once_it_lasts() {
    let (mut view, sources) = watching();
    let more = settle(
        &mut view,
        &sources,
        Outcome::Undecodable { codec: Codec::H265 },
        NOW,
    );
    assert!(more.is_empty());
    assert_eq!(
        texts(&view),
        [(
            "This device still cannot decode H.265, and the stream has not switched yet. It \
             shows again when it does.",
            ToastKind::Failed
        )]
    );
    // The stream stays on show: it has a line of its own where its
    // picture would be, and is watched for the switch.
    assert!(view.stream.is_some());
    assert_eq!(wanted_stream(&view, &sources), Some(SCREEN_OF_JONAS));
}

// --- The camera menu ---

/// The camera menu as the window shows it.
fn camera_menu(view: &ViewState, sources: &Sources) -> crate::model::CameraMenu {
    project(sources, view, NOW)
        .camera_menu
        .expect("the camera menu")
}

/// Opens the camera menu and lists what the desk has in it.
fn open_camera_menu(view: &mut ViewState, sources: &Sources) {
    assert_eq!(
        go(view, sources, Command::ChooseShare(StreamSource::Camera)),
        [Effect::ListShareTargets]
    );
    assert!(settle(view, sources, Outcome::ShareTargets(desk()), NOW).is_empty());
}

#[test]
fn the_camera_row_opens_a_menu_of_its_own_with_the_cameras_of_the_engine() {
    let sources = room(Vec::new(), Vec::new());
    let mut view = on_party();
    view.open_menu = Some(VoiceBlockMenu::Stream);
    assert_eq!(
        go(
            &mut view,
            &sources,
            Command::ChooseShare(StreamSource::Camera)
        ),
        [Effect::ListShareTargets]
    );
    assert_eq!(view.open_menu, None, "the menu closes for the camera menu");
    // It is not the share dialog, and the share dialog is not open.
    assert_eq!(view.share, None);
    let state = project(&sources, &view, NOW);
    assert_eq!(state.share, None);
    // Until the engine has answered the menu says that it is looking.
    let menu = state.camera_menu.expect("the camera menu");
    assert_eq!(menu.room, "Lobby");
    assert!(menu.looking && menu.cameras.is_empty());
    assert_eq!(menu.empty_line(), Some("Looking for cameras"));
    // A start before the answer starts nothing.
    assert!(go(&mut view, &sources, Command::StartCamera).is_empty());
    assert!(view.camera.is_some());

    // The desk has two screens, two windows and one camera: the menu lists
    // the camera, chosen, with the formats of the Video and sharing page.
    settle(&mut view, &sources, Outcome::ShareTargets(desk()), NOW);
    let menu = camera_menu(&view, &sources);
    assert!(!menu.looking);
    assert_eq!(
        menu.cameras
            .iter()
            .map(|camera| camera.name.as_str())
            .collect::<Vec<_>>(),
        ["Integrated camera"]
    );
    assert_eq!(
        menu.chosen().map(|camera| camera.name.as_str()),
        Some("Integrated camera")
    );
    assert_eq!(
        (menu.resolution.as_str(), menu.frame_rate.as_str()),
        ("1280 \u{d7} 720 (720p)", "30 fps")
    );
    // Listed for the menu, the screens and windows went nowhere.
    assert_eq!(view.share, None);

    // "Start camera": the camera goes into the room in the formats of the
    // page, and is remembered as the camera of the page.
    let mut remembered = sources.client.settings.clone();
    remembered.video.camera_device = Some("Integrated camera".to_owned());
    assert_eq!(
        go(&mut view, &sources, Command::StartCamera),
        [
            Effect::SaveSettings(Box::new(remembered)),
            Effect::Share {
                session: SESSION,
                source: ShareSource::Camera {
                    id: "usb#cam".to_owned()
                },
                settings: ShareSettings {
                    max_height: Some(720),
                    fps: 30,
                    codec: Codec::Av1,
                    ..ShareSettings::camera()
                },
            },
        ]
    );
    assert_eq!(view.camera, None, "the menu closes");
    assert_eq!(project(&sources, &view, NOW).camera_menu, None);
}

#[test]
fn the_menu_chooses_the_camera_used_last_and_another_one_on_a_press() {
    let two = || {
        let mut targets = desk();
        targets.cameras.push(parties_core::video::CameraTarget {
            id: "usb#other".to_owned(),
            name: "Desk camera".to_owned(),
        });
        targets
    };
    let mut sources = room(Vec::new(), Vec::new());
    sources.client.settings.video.camera_device = Some("Desk camera".to_owned());
    let mut view = on_party();
    go(
        &mut view,
        &sources,
        Command::ChooseShare(StreamSource::Camera),
    );
    settle(&mut view, &sources, Outcome::ShareTargets(two()), NOW);
    let menu = camera_menu(&view, &sources);
    assert_eq!(menu.cameras.len(), 2);
    assert_eq!(
        menu.chosen().map(|camera| camera.name.as_str()),
        Some("Desk camera")
    );

    // A press chooses another one; a number that is not listed, nothing.
    let other = menu.cameras[0].id;
    go(&mut view, &sources, Command::SelectCamera(other));
    go(&mut view, &sources, Command::SelectCamera(9000));
    assert_eq!(camera_menu(&view, &sources).selected, Some(other));
    // Looking again keeps the choice.
    assert_eq!(
        go(&mut view, &sources, Command::RefreshCameras),
        [Effect::ListShareTargets]
    );
    settle(&mut view, &sources, Outcome::ShareTargets(two()), NOW);
    assert_eq!(camera_menu(&view, &sources).selected, Some(other));
    // What is started is the camera that is chosen now, and it is the one
    // remembered from here on.
    let effects = go(&mut view, &sources, Command::StartCamera);
    assert!(matches!(
        effects.as_slice(),
        [Effect::SaveSettings(saved), Effect::Share { source: ShareSource::Camera { id }, .. }]
            if saved.video.camera_device.as_deref() == Some("Integrated camera")
                && id == "usb#cam"
    ));
    // Starting the camera that is remembered already writes nothing.
    let mut again = on_party();
    go(
        &mut again,
        &sources,
        Command::ChooseShare(StreamSource::Camera),
    );
    settle(&mut again, &sources, Outcome::ShareTargets(two()), NOW);
    assert!(matches!(
        go(&mut again, &sources, Command::StartCamera).as_slice(),
        [Effect::Share { source: ShareSource::Camera { id }, .. }] if id == "usb#other"
    ));
}

#[test]
fn a_machine_without_a_camera_says_so_and_starts_nothing() {
    let sources = room(Vec::new(), Vec::new());
    let mut view = on_party();
    go(
        &mut view,
        &sources,
        Command::ChooseShare(StreamSource::Camera),
    );
    let no_camera = ShareTargets {
        cameras: Vec::new(),
        ..desk()
    };
    settle(&mut view, &sources, Outcome::ShareTargets(no_camera), NOW);
    let menu = camera_menu(&view, &sources);
    assert!(!menu.looking && menu.cameras.is_empty());
    assert_eq!(menu.chosen(), None);
    assert_eq!(menu.empty_line(), Some("No camera found on this computer"));
    // The command starts nothing, and the menu stays to say why.
    assert!(go(&mut view, &sources, Command::StartCamera).is_empty());
    assert!(view.camera.is_some() && view.toasts.is_empty());
    // One is plugged in, and the user looks again.
    go(&mut view, &sources, Command::RefreshCameras);
    settle(&mut view, &sources, Outcome::ShareTargets(desk()), NOW);
    assert_eq!(
        camera_menu(&view, &sources)
            .chosen()
            .map(|camera| camera.name.as_str()),
        Some("Integrated camera")
    );
    go(&mut view, &sources, Command::CloseCameraMenu);
    assert_eq!(view.camera, None);
    assert!(go(&mut view, &sources, Command::RefreshCameras).is_empty());
}

#[test]
fn a_client_without_capture_devices_has_a_test_pattern_for_a_camera() {
    let sources = room(Vec::new(), Vec::new());
    let mut view = on_party();
    go(
        &mut view,
        &sources,
        Command::ChooseShare(StreamSource::Camera),
    );
    settle(&mut view, &sources, Outcome::ShareTargets(patterns()), NOW);
    let menu = camera_menu(&view, &sources);
    assert_eq!(
        menu.cameras
            .iter()
            .map(|camera| camera.name.as_str())
            .collect::<Vec<_>>(),
        ["Test pattern (camera)"]
    );
    // A pattern is no device: it is started, and nothing is remembered.
    assert_eq!(
        go(&mut view, &sources, Command::StartCamera),
        [Effect::Share {
            session: SESSION,
            source: ShareSource::Synthetic(patterns().synthetic[1].pattern),
            settings: ShareSettings {
                max_height: Some(720),
                fps: 30,
                codec: Codec::Av1,
                ..ShareSettings::camera()
            },
        }]
    );
}

#[test]
fn while_the_camera_is_on_the_same_row_stops_it() {
    let sources = room(vec![(VideoKind::Camera, 9)], Vec::new());
    let mut view = on_party();
    view.open_menu = Some(VoiceBlockMenu::Stream);
    for command in [
        Command::ChooseShare(StreamSource::Camera),
        Command::ToggleStream(StreamSource::Camera),
    ] {
        assert_eq!(
            go(&mut view, &sources, command),
            [Effect::StopShare {
                session: SESSION,
                kind: VideoKind::Camera,
            }]
        );
        assert_eq!(view.camera, None, "no menu for a camera that is on");
        assert_eq!(view.open_menu, Some(VoiceBlockMenu::Stream));
    }
    assert!(project(&sources, &view, NOW).me.streams.camera);

    // A menu that was open while the camera came on some other way does
    // not start a second one.
    let off = room(Vec::new(), Vec::new());
    let mut view = on_party();
    open_camera_menu(&mut view, &off);
    assert!(go(&mut view, &sources, Command::StartCamera).is_empty());
    assert_eq!(view.camera, None);
    assert_eq!(
        texts(&view),
        [("Your camera is on already.", ToastKind::Failed)]
    );
}

#[test]
fn a_screen_and_a_camera_run_at_once() {
    // The screen is shared: the camera row still opens its menu, and the
    // camera starts next to it.
    let sharing = room(vec![(VideoKind::Screen, 5)], Vec::new());
    let mut view = on_party();
    open_camera_menu(&mut view, &sharing);
    assert!(matches!(
        go(&mut view, &sharing, Command::StartCamera).as_slice(),
        [
            Effect::SaveSettings(_),
            Effect::Share {
                source: ShareSource::Camera { .. },
                ..
            }
        ]
    ));
    assert!(view.toasts.is_empty());

    // The camera is on: the screen row opens the share dialog, and the
    // screen goes out next to it.
    let filming = room(vec![(VideoKind::Camera, 6)], Vec::new());
    let mut view = on_party();
    open_dialog(&mut view, &filming, StreamSource::Screen);
    assert!(matches!(
        go(&mut view, &filming, Command::StartSharing).as_slice(),
        [Effect::Share {
            source: ShareSource::Synthetic(_),
            ..
        }]
    ));
    assert!(view.toasts.is_empty());

    // Both live: both rows of the Stream menu are lit, both tiles are in
    // the room, and each row stops its own.
    let both = room(
        vec![(VideoKind::Screen, 5), (VideoKind::Camera, 6)],
        Vec::new(),
    );
    let state = project(&both, &on_party(), NOW);
    assert!(state.me.streams.screen && state.me.streams.camera);
    assert_eq!(state.me.streams.live_count(), 2);
    assert_eq!(
        state.voice_rooms[0]
            .streams
            .iter()
            .map(|stream| (stream.owner.0, stream.source))
            .collect::<Vec<_>>(),
        [(ME, StreamSource::Screen), (ME, StreamSource::Camera)]
    );
    let mut view = on_party();
    assert_eq!(
        go(&mut view, &both, Command::ChooseShare(StreamSource::Camera)),
        [Effect::StopShare {
            session: SESSION,
            kind: VideoKind::Camera,
        }]
    );

    // One of the two is open at a time: the row of the other closes it.
    let nothing = room(Vec::new(), Vec::new());
    let mut view = on_party();
    open_camera_menu(&mut view, &nothing);
    go(
        &mut view,
        &nothing,
        Command::ChooseShare(StreamSource::Screen),
    );
    assert!(view.share.is_some() && view.camera.is_none());
    go(
        &mut view,
        &nothing,
        Command::ChooseShare(StreamSource::Camera),
    );
    assert!(view.share.is_none() && view.camera.is_some());
}

#[test]
fn the_formats_of_the_camera_menu_are_the_settings_of_the_page() {
    let mut sources = room(Vec::new(), Vec::new());
    let mut view = on_party();
    // Without the menu its lists do not open.
    go(
        &mut view,
        &sources,
        Command::OpenList(ListField::MenuCameraResolution),
    );
    assert_eq!(view.open_list, None);

    open_camera_menu(&mut view, &sources);
    for (field, index) in [
        (ListField::MenuCameraResolution, 2),
        (ListField::MenuCameraFrameRate, 0),
    ] {
        go(&mut view, &sources, Command::OpenList(field));
        assert_eq!(view.open_list, Some(field));
        let list = project(&sources, &view, NOW)
            .open_list
            .expect("the open list");
        assert!(list.options.len() > index, "{field:?}");
        // A choice is written, as a choice on the page is.
        let saved = go(&mut view, &sources, Command::ChooseListOption(index));
        assert!(
            matches!(saved.as_slice(), [Effect::SaveSettings(_)]),
            "{field:?}: {saved:?}"
        );
        write_through(&mut sources, &saved);
    }
    let video = &sources.client.settings.video;
    assert_eq!(
        (video.camera_resolution, video.camera_frame_rate),
        (stored::CameraResolution::P1080, stored::FrameRate::Fps15)
    );
    // The menu shows them, and so does the page.
    let state = project(&sources, &view, NOW);
    let menu = state.camera_menu.expect("the menu");
    assert_eq!(
        (menu.resolution.as_str(), menu.frame_rate.as_str()),
        ("1920 \u{d7} 1080 (1080p)", "15 fps")
    );
    assert_eq!(
        (
            state.video.camera_resolution.as_str(),
            state.video.camera_frame_rate.as_str()
        ),
        ("1920 \u{d7} 1080 (1080p)", "15 fps")
    );
    // The camera starts with them.
    assert!(matches!(
        go(&mut view, &sources, Command::StartCamera).as_slice(),
        [
            Effect::SaveSettings(_),
            Effect::Share { settings, .. }
        ] if settings.max_height == Some(1080) && settings.fps == 15
    ));
}

#[test]
fn the_camera_menu_leaves_with_its_room() {
    let sources = room(Vec::new(), vec![stream(5, JONAS, VideoKind::Screen)]);
    let open = || {
        let mut view = on_party();
        open_camera_menu(&mut view, &sources);
        assert!(view.camera.is_some());
        view
    };
    // Nothing changed: it stays.
    let mut view = open();
    stream_upkeep(&mut view, &sources);
    assert!(view.camera.is_some());
    // The user is in no room any more.
    let mut left = sources.clone();
    data(&mut left).voice_states = parties_core::Table::default();
    let mut view = open();
    stream_upkeep(&mut view, &left);
    assert_eq!(view.camera, None);
    assert_eq!(project(&left, &view, NOW).camera_menu, None);
    // Leaving the room, and another party in front.
    let mut view = open();
    go(&mut view, &sources, Command::LeaveRoom);
    assert_eq!(view.camera, None);
    let mut view = open();
    view.leave_party_view();
    assert_eq!(view.camera, None);
}

// --- The camera in a corner of the screen on show ---

/// Jonas shares a screen with its sound (track 5) and has a camera on
/// (track 8); somebody else has a camera on alone (track 9).
fn screen_and_camera() -> Sources {
    let mut screen = with_sound(5, JONAS);
    screen.watch = WatchState::Watching;
    let mut camera = stream(8, JONAS, VideoKind::Camera);
    camera.watch = WatchState::Subscribing;
    room(
        Vec::new(),
        vec![screen, camera, stream(9, 11, VideoKind::Camera)],
    )
}

const CAMERA_OF_JONAS: StreamKey = StreamKey {
    session: SESSION,
    track: 8,
};

/// The camera in the corner of the stream on show, as the window shows it.
fn inset(sources: &Sources, view: &ViewState) -> Option<crate::model::CameraInset> {
    project(sources, view, NOW).stream_view?.camera
}

#[test]
fn the_screen_of_a_member_with_a_camera_shows_the_camera_in_a_corner() {
    use crate::model::{CameraInset, Corner};
    let sources = screen_and_camera();
    let mut view = on_party();
    assert_eq!(camera_wish(&view, &sources), None, "nothing is on show");

    go(&mut view, &sources, watch(JONAS));
    assert_eq!(
        inset(&sources, &view),
        Some(CameraInset {
            hidden: false,
            corner: Corner::BottomRight,
        })
    );
    // The window watches the pair: the screen as the stream on show, and
    // the camera next to it.
    assert_eq!(
        stream_wish(&view, &sources).map(|wish| wish.stream),
        Some(SCREEN_OF_JONAS)
    );
    assert_eq!(camera_wish(&view, &sources), Some(CAMERA_OF_JONAS));
    // Both are drawn: the screen, and the camera on it.
    let drawn: Vec<_> = shown_streams(&view, &sources)
        .into_iter()
        .map(|shown| (shown.stream.track, shown.owner, shown.kind, shown.own))
        .collect();
    assert_eq!(
        drawn,
        [
            (5, JONAS, VideoKind::Screen, false),
            (8, JONAS, VideoKind::Camera, false),
        ]
    );

    // Only that pair. The camera opened as the stream on show has no
    // second picture, and is watched as the one stream.
    go(
        &mut view,
        &sources,
        Command::WatchStream(UserId(JONAS), StreamSource::Camera),
    );
    assert_eq!(inset(&sources, &view), None);
    assert_eq!(camera_wish(&view, &sources), None);
    assert_eq!(
        stream_wish(&view, &sources).map(|wish| wish.stream),
        Some(CAMERA_OF_JONAS)
    );
    // Somebody who has a camera and no screen has no such pair, and
    // neither has the screen of somebody without a camera.
    go(
        &mut view,
        &sources,
        Command::WatchStream(UserId(11), StreamSource::Camera),
    );
    assert_eq!(inset(&sources, &view), None);
    assert_eq!(camera_wish(&view, &sources), None);
    let alone = room(Vec::new(), vec![with_sound(5, JONAS)]);
    let mut view = on_party();
    go(&mut view, &alone, watch(JONAS));
    assert_eq!(inset(&alone, &view), None);
    assert_eq!(camera_wish(&view, &alone), None);
    assert_eq!(shown_streams(&view, &alone).len(), 0, "not asked for yet");
}

#[test]
fn the_camera_is_watched_only_while_its_small_picture_is_drawn() {
    let sources = screen_and_camera();
    let mut view = on_party();
    go(&mut view, &sources, watch(JONAS));
    let watched = Some(CAMERA_OF_JONAS);
    assert_eq!(camera_wish(&view, &sources), watched);
    let tracks = |view: &ViewState| -> Vec<u32> {
        shown_streams(view, &sources)
            .into_iter()
            .map(|shown| shown.stream.track)
            .collect()
    };
    assert_eq!(tracks(&view), [5, 8]);

    // The user puts the picture away: the camera is given back, and the
    // screen goes on. The button brings both back.
    go(&mut view, &sources, Command::SetStreamCameraShown(false));
    assert_eq!(camera_wish(&view, &sources), None);
    assert_eq!(tracks(&view), [5]);
    assert_eq!(
        inset(&sources, &view).map(|inset| inset.hidden),
        Some(true),
        "the button of the bar stays, to bring it back"
    );
    assert!(stream_wish(&view, &sources).is_some_and(|wish| wish.pictures));
    go(&mut view, &sources, Command::SetStreamCameraShown(true));
    assert_eq!(camera_wish(&view, &sources), watched);
    assert_eq!(tracks(&view), [5, 8]);

    // The room leaves the middle of the window: the screen stays watched
    // for its sound, without its pictures; the camera, which has no sound,
    // is given back whole.
    go(&mut view, &sources, Command::ShowChat);
    assert_eq!(camera_wish(&view, &sources), None);
    assert_eq!(
        stream_wish(&view, &sources),
        Some(StreamWish {
            stream: SCREEN_OF_JONAS,
            pictures: false,
        })
    );
    assert!(tracks(&view).is_empty());
    go(&mut view, &sources, Command::ShowRoom);
    assert_eq!(camera_wish(&view, &sources), watched);
    // The window is in the tray, or minimised.
    view.shown = false;
    assert_eq!(camera_wish(&view, &sources), None);
    view.shown = true;
    // Settings, Home, the settings of the party.
    for hide in [
        (|view: &mut ViewState| view.view = View::Settings) as fn(&mut ViewState),
        |view| view.view = View::Home,
        |view| view.party_settings = Some(PartySettingsPage::Overview),
    ] {
        let mut elsewhere = view.clone();
        hide(&mut elsewhere);
        assert_eq!(camera_wish(&elsewhere, &sources), None);
        assert!(shown_streams(&elsewhere, &sources).is_empty());
    }
    assert_eq!(camera_wish(&view, &sources), watched);

    // On the whole screen the picture is on the stream as in the window.
    go(&mut view, &sources, Command::SetStreamFullscreen(true));
    assert_eq!(camera_wish(&view, &sources), watched);
    go(&mut view, &sources, Command::SetStreamFullscreen(false));

    // A session that lost its connection watches nothing.
    let mut lost = sources.clone();
    data(&mut lost).connection = ConnectionState::Reconnecting {
        attempt: 1,
        retry_in: core::time::Duration::from_secs(1),
    };
    assert_eq!(camera_wish(&view, &lost), None);
}

#[test]
fn the_small_picture_leaves_when_the_camera_ends_and_the_screen_stays() {
    let sources = screen_and_camera();
    let mut view = on_party();
    go(&mut view, &sources, watch(JONAS));
    assert!(inset(&sources, &view).is_some());

    // Jonas turns his camera off: the screen is still what is watched.
    let ended = room(Vec::new(), vec![with_sound(5, JONAS)]);
    stream_upkeep(&mut view, &ended);
    assert_eq!(
        view.stream.map(|shown| (shown.owner, shown.kind)),
        Some((JONAS, VideoKind::Screen))
    );
    assert_eq!(inset(&ended, &view), None);
    assert_eq!(camera_wish(&view, &ended), None);
    assert_eq!(
        stream_wish(&view, &ended).map(|wish| wish.stream),
        Some(SCREEN_OF_JONAS)
    );
    // It comes back on with the camera, as the user left it.
    stream_upkeep(&mut view, &sources);
    assert_eq!(camera_wish(&view, &sources), Some(CAMERA_OF_JONAS));

    // The screen ends and the camera stays: the stream on show is gone,
    // and nothing is watched in its place.
    let camera_only = room(Vec::new(), vec![stream(8, JONAS, VideoKind::Camera)]);
    stream_upkeep(&mut view, &camera_only);
    assert_eq!(view.stream, None);
    assert_eq!(camera_wish(&view, &camera_only), None);
}

#[test]
fn the_corner_of_the_small_picture_is_remembered_while_the_client_runs() {
    use crate::model::Corner;
    let sources = screen_and_camera();
    let mut view = on_party();
    go(&mut view, &sources, watch(JONAS));
    // Where a drag let the picture go: nothing is asked of the engine.
    assert!(
        go(
            &mut view,
            &sources,
            Command::MoveStreamCamera(Corner::TopLeft)
        )
        .is_empty()
    );
    assert_eq!(
        inset(&sources, &view).map(|inset| inset.corner),
        Some(Corner::TopLeft)
    );
    // Hidden and back: where it was.
    go(&mut view, &sources, Command::SetStreamCameraShown(false));
    go(&mut view, &sources, Command::SetStreamCameraShown(true));
    assert_eq!(
        inset(&sources, &view).map(|inset| inset.corner),
        Some(Corner::TopLeft)
    );
    // The stream is closed and opened again, and the room is left and
    // another party comes in front: the corner is the window's, not the
    // stream's.
    go(&mut view, &sources, Command::SetStreamCameraShown(false));
    go(&mut view, &sources, Command::CloseStream);
    assert_eq!(view.stream, None);
    go(&mut view, &sources, watch(JONAS));
    assert_eq!(
        inset(&sources, &view),
        Some(crate::model::CameraInset {
            // A stream that comes on show has its camera on show.
            hidden: false,
            corner: Corner::TopLeft,
        })
    );
    view.leave_party_view();
    assert_eq!(view.camera_corner, Corner::TopLeft);
    // A new client starts with it at the bottom right.
    assert_eq!(on_party().camera_corner, Corner::BottomRight);
}

#[test]
fn the_users_own_screen_shows_their_own_camera_as_it_was_captured() {
    let sources = room(
        vec![(VideoKind::Screen, 7), (VideoKind::Camera, 6)],
        Vec::new(),
    );
    let mut view = on_party();
    go(&mut view, &sources, watch(ME));
    assert!(inset(&sources, &view).is_some());
    // Nothing is watched for it: neither stream is asked of the party.
    assert_eq!(stream_wish(&view, &sources), None);
    assert_eq!(camera_wish(&view, &sources), None);
    // Both previews are drawn.
    let drawn: Vec<_> = shown_streams(&view, &sources)
        .into_iter()
        .map(|shown| (shown.stream.track, shown.kind, shown.own))
        .collect();
    assert_eq!(
        drawn,
        [(7, VideoKind::Screen, true), (6, VideoKind::Camera, true)]
    );
    // Put away, only the screen is.
    go(&mut view, &sources, Command::SetStreamCameraShown(false));
    assert_eq!(shown_streams(&view, &sources).len(), 1);
}

// --- A stream in a window of its own ---

#[test]
fn a_popped_out_stream_is_watched_once_and_drawn_whatever_the_main_window_shows() {
    let sources = screen_and_camera();
    let mut view = on_party();
    // Nothing on show: nothing to pop out.
    go(&mut view, &sources, Command::PopOutStream);
    assert_eq!(view.stream, None);

    go(&mut view, &sources, watch(JONAS));
    go(&mut view, &sources, Command::SetStreamDiagnostics(true));
    go(&mut view, &sources, Command::SetStreamFullscreen(true));
    assert!(full_screen(&view, &sources));
    assert!(go(&mut view, &sources, Command::PopOutStream).is_empty());
    let shown = project(&sources, &view, NOW)
        .stream_view
        .expect("the stream is still the one on show");
    assert_eq!(
        (shown.owner, shown.source),
        (UserId(JONAS), StreamSource::Screen)
    );
    // In its own window it does not fill the screen of the main one, and
    // the card of numbers that lay on its picture is closed.
    assert!(shown.popped_out && !shown.fullscreen && !shown.diagnostics_open);
    assert!(!full_screen(&view, &sources));
    assert!(!stats_in_view(&view, &sources));
    go(&mut view, &sources, Command::SetStreamFullscreen(true));
    assert!(!full_screen(&view, &sources), "not while it is popped out");

    // Watched once: one wish, for the one stream, with its pictures.
    let seen = Some(StreamWish {
        stream: SCREEN_OF_JONAS,
        pictures: true,
    });
    assert_eq!(stream_wish(&view, &sources), seen);
    let tracks = |view: &ViewState| -> Vec<u32> {
        shown_streams(view, &sources)
            .into_iter()
            .map(|shown| shown.stream.track)
            .collect()
    };
    // The window shows the screen alone: the camera of its owner is not
    // drawn, and so it is not watched.
    assert_eq!(tracks(&view), [5]);
    assert_eq!(camera_wish(&view, &sources), None);
    assert!(inset(&sources, &view).is_some(), "the member has one");

    // Its own window is on the screen whatever the main window shows: a
    // text channel, Settings, Home, the settings of the party, the tray.
    for elsewhere in [
        (|view: &mut ViewState| view.center = CenterView::Chat) as fn(&mut ViewState),
        |view| view.view = View::Settings,
        |view| view.view = View::Home,
        |view| view.party_settings = Some(PartySettingsPage::Overview),
        |view| view.shown = false,
    ] {
        let mut other = view.clone();
        elsewhere(&mut other);
        stream_upkeep(&mut other, &sources);
        assert_eq!(stream_wish(&other, &sources), seen);
        assert_eq!(tracks(&other), [5]);
        assert_eq!(camera_wish(&other, &sources), None);
        assert!(
            project(&sources, &other, NOW)
                .stream_view
                .is_some_and(|shown| shown.popped_out)
        );
    }

    // Back in the main window the rule of the room holds again: in view,
    // the pair; out of view, the sound alone.
    go(&mut view, &sources, Command::ReturnStream);
    assert!(view.stream.is_some_and(|shown| !shown.popped_out));
    assert_eq!(stream_wish(&view, &sources), seen);
    assert_eq!(tracks(&view), [5, 8]);
    assert_eq!(camera_wish(&view, &sources), Some(CAMERA_OF_JONAS));
    go(&mut view, &sources, Command::ShowChat);
    assert_eq!(
        stream_wish(&view, &sources),
        Some(StreamWish {
            stream: SCREEN_OF_JONAS,
            pictures: false,
        })
    );
    // From the text channel into its own window: pictures again.
    go(&mut view, &sources, Command::PopOutStream);
    assert_eq!(stream_wish(&view, &sources), seen);
}

#[test]
fn a_popped_out_stream_stays_when_another_party_comes_in_front() {
    const ELSEWHERE: SessionKey = SessionKey(2);
    let mut sources = sources(vec![
        (1, "Night Shift", Some(party_data("Night Shift"))),
        (2, "Cinema Sunday", Some(party_data("Cinema Sunday"))),
    ]);
    in_lobby(
        &mut sources.sessions[1].data,
        Vec::new(),
        vec![with_sound(5, JONAS)],
    );
    sources.microphone = Some(ELSEWHERE);
    let mut view = on_party();
    go(
        &mut view,
        &sources,
        Command::ShowView(View::Party(PartyId(2))),
    );
    go(&mut view, &sources, Command::ShowRoom);
    go(&mut view, &sources, watch(JONAS));
    go(&mut view, &sources, Command::PopOutStream);
    let watched = StreamKey {
        session: ELSEWHERE,
        track: 5,
    };
    assert_eq!(stream_on_show(&view, &sources), Some(watched));

    // Night Shift in front: the window of the stream stays, with its
    // pictures and its sound.
    go(
        &mut view,
        &sources,
        Command::ShowView(View::Party(PartyId(1))),
    );
    assert_eq!(view.front, Some(1));
    stream_upkeep(&mut view, &sources);
    assert!(view.stream.is_some_and(|shown| shown.popped_out));
    assert_eq!(
        stream_wish(&view, &sources),
        Some(StreamWish {
            stream: watched,
            pictures: true,
        })
    );
    assert!(
        project(&sources, &view, NOW)
            .stream_view
            .is_some_and(|shown| shown.popped_out && shown.owner == UserId(JONAS))
    );
}
#[test]
fn a_popped_out_stream_closes_with_its_control_its_end_and_its_room() {
    let sources = screen_and_camera();
    let popped = || {
        let mut view = on_party();
        go(&mut view, &sources, watch(JONAS));
        go(&mut view, &sources, Command::PopOutStream);
        assert!(view.stream.is_some_and(|shown| shown.popped_out));
        view
    };
    let gone = |view: &ViewState, sources: &Sources| {
        assert_eq!(view.stream, None);
        assert_eq!(project(sources, view, NOW).stream_view, None);
        assert_eq!(stream_wish(view, sources), None);
        assert!(shown_streams(view, sources).is_empty());
    };

    // The control of the window that closes it: the stream is not watched
    // any more.
    let mut view = popped();
    assert!(go(&mut view, &sources, Command::CloseStream).is_empty());
    gone(&view, &sources);

    // The stream ends while it is in its window.
    let ended = room(Vec::new(), vec![stream(8, JONAS, VideoKind::Camera)]);
    let mut view = popped();
    stream_upkeep(&mut view, &ended);
    gone(&view, &ended);

    // The room is left, the connection is lost.
    let mut view = popped();
    go(&mut view, &sources, Command::LeaveRoom);
    gone(&view, &sources);
    let mut lost = sources.clone();
    data(&mut lost).connection = ConnectionState::Reconnecting {
        attempt: 1,
        retry_in: core::time::Duration::from_secs(1),
    };
    let mut view = popped();
    stream_upkeep(&mut view, &lost);
    gone(&view, &lost);

    // Another party coming in front, or a press on the row of the room it
    // shows, leaves it in its window: it is of the room the user is in.
    let mut view = popped();
    view.leave_party_view();
    assert!(view.stream.is_some_and(|shown| shown.popped_out));
    assert_eq!(
        stream_wish(&view, &sources).map(|wish| wish.stream),
        Some(SCREEN_OF_JONAS)
    );
    let mut view = popped();
    view.center = CenterView::Room;
    go(&mut view, &sources, Command::ShowRoom);
    assert!(view.stream.is_some_and(|shown| shown.popped_out));
    // In the main window the same press goes back to the tiles.
    go(&mut view, &sources, Command::ReturnStream);
    go(&mut view, &sources, Command::ShowRoom);
    gone(&view, &sources);

    // A stream that could not be watched leaves, whichever window it was
    // to be drawn in.
    let mut view = popped();
    settle(
        &mut view,
        &sources,
        Outcome::WatchRefused {
            stream: SCREEN_OF_JONAS,
            error: VideoError::NoSuchStream,
        },
        NOW,
    );
    gone(&view, &sources);
    // A refusal of the camera in the corner is nobody's news: the screen
    // is what the user opened.
    let mut view = on_party();
    go(&mut view, &sources, watch(JONAS));
    settle(
        &mut view,
        &sources,
        Outcome::WatchRefused {
            stream: CAMERA_OF_JONAS,
            error: VideoError::TooManyWatched,
        },
        NOW,
    );
    assert!(view.stream.is_some() && view.toasts.is_empty());

    // Another stream opened while one is in its window takes the window.
    let mut view = popped();
    go(
        &mut view,
        &sources,
        Command::WatchStream(UserId(11), StreamSource::Camera),
    );
    assert_eq!(
        view.stream.map(|shown| (shown.owner, shown.popped_out)),
        Some((11, true))
    );
}

#[test]
fn the_diagnostics_are_on_show_while_a_card_or_the_overlay_is() {
    let nothing = DiagnosticsWish::default();
    let mut sources = room(
        vec![(VideoKind::Screen, 7)],
        vec![stream(5, JONAS, VideoKind::Screen)],
    );
    let mut view = on_party();
    assert_eq!(diagnostics_in_view(&view, &sources), nothing);
    assert!(!nothing.any());

    // The card of a watched stream: open, in a room that is in view.
    go(&mut view, &sources, watch(JONAS));
    assert_eq!(diagnostics_in_view(&view, &sources), nothing);
    go(&mut view, &sources, Command::SetStreamDiagnostics(true));
    let card = DiagnosticsWish {
        stream: true,
        ..nothing
    };
    assert_eq!(diagnostics_in_view(&view, &sources), card);
    assert!(card.any());
    go(&mut view, &sources, Command::ShowChat);
    assert_eq!(diagnostics_in_view(&view, &sources), nothing);
    go(&mut view, &sources, Command::ShowRoom);
    assert_eq!(diagnostics_in_view(&view, &sources), card);
    // A window in the tray shows nobody anything.
    view.shown = false;
    assert_eq!(diagnostics_in_view(&view, &sources), nothing);
    view.shown = true;
    go(&mut view, &sources, Command::SetStreamDiagnostics(false));
    assert_eq!(diagnostics_in_view(&view, &sources), nothing);

    // The overlay: with its switch, which the hotkey turns too, on every
    // view.
    let effects = go(
        &mut view,
        &sources,
        Command::SetAppSwitch(AppSwitch::DiagnosticsOverlay, true),
    );
    write_through(&mut sources, &effects);
    assert!(sources.client.settings.app.diagnostics_overlay);
    let overlay = DiagnosticsWish {
        overlay: true,
        ..nothing
    };
    assert_eq!(diagnostics_in_view(&view, &sources), overlay);
    view.view = View::Home;
    assert_eq!(diagnostics_in_view(&view, &sources), overlay);
    view.view = View::Settings;
    assert_eq!(diagnostics_in_view(&view, &sources), overlay);
    view.shown = false;
    assert_eq!(diagnostics_in_view(&view, &sources), nothing);
    view.shown = true;
    // What the window draws says the same.
    assert!(project(&sources, &view, NOW).diagnostics.overlay.is_some());
    assert!(
        project(&sources, &view, NOW)
            .app
            .is_on(AppSwitch::DiagnosticsOverlay)
    );
    let effects = go(
        &mut view,
        &sources,
        Command::SetAppSwitch(AppSwitch::DiagnosticsOverlay, false),
    );
    write_through(&mut sources, &effects);
    assert_eq!(diagnostics_in_view(&view, &sources), nothing);
    assert!(project(&sources, &view, NOW).diagnostics.overlay.is_none());
}

#[test]
fn the_card_of_a_share_opens_over_the_tiles_and_closes_with_the_share() {
    let mut sources = room(
        vec![(VideoKind::Screen, 7)],
        vec![stream(5, JONAS, VideoKind::Screen)],
    );
    let mut view = on_party();
    view.center = CenterView::Room;
    let open = |source| Command::SetShareDiagnostics(Some(source));

    // Only a share that runs has a card.
    go(&mut view, &sources, open(StreamSource::Camera));
    assert_eq!(view.share_diagnostics, None);
    go(&mut view, &sources, open(StreamSource::Music));
    assert_eq!(view.share_diagnostics, None);
    go(&mut view, &sources, open(StreamSource::Screen));
    assert_eq!(view.share_diagnostics, Some(VideoKind::Screen));
    let share = DiagnosticsWish {
        share: true,
        ..DiagnosticsWish::default()
    };
    assert_eq!(diagnostics_in_view(&view, &sources), share);
    let shown = project(&sources, &view, NOW).diagnostics;
    assert_eq!(
        shown.share.map(|card| card.source),
        Some(StreamSource::Screen)
    );

    // It closes with its button.
    go(&mut view, &sources, Command::SetShareDiagnostics(None));
    assert_eq!(view.share_diagnostics, None);
    assert!(!diagnostics_in_view(&view, &sources).any());

    // A stream that takes the place of the tiles closes it, and it does
    // not open over a stream: that one has a card of its own.
    go(&mut view, &sources, open(StreamSource::Screen));
    go(&mut view, &sources, watch(JONAS));
    assert_eq!(view.share_diagnostics, None);
    go(&mut view, &sources, open(StreamSource::Screen));
    assert_eq!(view.share_diagnostics, None);
    go(&mut view, &sources, Command::ShowRoom);
    assert!(view.stream.is_none(), "back from the stream to the tiles");

    // It leaves with the share.
    go(&mut view, &sources, open(StreamSource::Screen));
    assert_eq!(view.share_diagnostics, Some(VideoKind::Screen));
    in_lobby(
        data(&mut sources),
        Vec::new(),
        vec![stream(5, JONAS, VideoKind::Screen)],
    );
    stream_upkeep(&mut view, &sources);
    assert_eq!(view.share_diagnostics, None);
    assert!(project(&sources, &view, NOW).diagnostics.share.is_none());
}

// --- Music ---

/// A track of music `user` shares into the Lobby.
fn music_track(id: u32, user: u64) -> parties_proto::v2::Track {
    parties_proto::v2::Track {
        id,
        kind: parties_proto::v2::TrackKind::AuxAudio as i32,
        session_id: 90 + u64::from(id),
        user_id: user,
        channel_id: LOBBY,
        ..parties_proto::v2::Track::default()
    }
}

/// The music of the user as the engine holds it once it runs.
fn own_music(track: u32) -> std::sync::Arc<parties_core::Music> {
    std::sync::Arc::new(parties_core::Music {
        source: parties_core::MusicSource::System,
        phase: parties_core::MusicPhase::Live,
        track_id: Some(track),
        bitrate_bps: 96_000,
    })
}

/// Opens the music menu and lists the desk in it.
fn open_music(view: &mut ViewState, sources: &Sources) {
    let effects = go(view, sources, Command::ChooseShare(StreamSource::Music));
    assert_eq!(effects, [Effect::ListShareTargets]);
    let more = settle(view, sources, Outcome::ShareTargets(desk()), NOW);
    assert!(more.is_empty());
}

#[test]
fn the_music_row_opens_a_menu_of_the_computer_and_its_applications() {
    let sources = room(Vec::new(), Vec::new());
    let mut view = on_party();
    view.open_menu = Some(VoiceBlockMenu::Stream);

    // The menu says that it is looking until the engine has answered.
    assert_eq!(
        go(
            &mut view,
            &sources,
            Command::ChooseShare(StreamSource::Music)
        ),
        [Effect::ListShareTargets]
    );
    assert_eq!(view.open_menu, None);
    let menu = project(&sources, &view, NOW).music_menu.expect("the menu");
    assert!(menu.looking && menu.sources.is_empty() && menu.chosen().is_none());
    assert_eq!(menu.room, "Lobby");
    // Nothing is chosen yet: nothing starts.
    assert!(go(&mut view, &sources, Command::StartMusic).is_empty());
    assert!(view.music.is_some());

    // The whole computer first and chosen, then one row an application:
    // the two windows of the desk are of one process.
    settle(&mut view, &sources, Outcome::ShareTargets(desk()), NOW);
    let menu = project(&sources, &view, NOW).music_menu.expect("the menu");
    assert!(!menu.looking);
    assert_eq!(
        menu.sources
            .iter()
            .map(|source| (source.id, source.name.as_str(), source.system))
            .collect::<Vec<_>>(),
        [
            (1, "Everything this computer plays", true),
            (2, "Tern", false)
        ]
    );
    assert_eq!(menu.selected, Some(1));

    // A source that is not listed cannot be chosen; one that is, can, and
    // stays chosen when the machine is asked again.
    go(&mut view, &sources, Command::SelectMusicSource(9));
    assert_eq!(view.music.as_ref().and_then(|pick| pick.selected), Some(1));
    go(&mut view, &sources, Command::SelectMusicSource(2));
    assert_eq!(
        go(&mut view, &sources, Command::RefreshMusicSources),
        [Effect::ListShareTargets]
    );
    settle(&mut view, &sources, Outcome::ShareTargets(desk()), NOW);
    let menu = project(&sources, &view, NOW).music_menu.expect("the menu");
    assert_eq!(
        menu.chosen().map(|source| source.name.as_str()),
        Some("Tern")
    );

    // "Share music" starts what is chosen and closes the menu.
    assert_eq!(
        go(&mut view, &sources, Command::StartMusic),
        [Effect::ShareMusic {
            session: SESSION,
            source: parties_core::MusicSource::Application { process_id: 400 },
        }]
    );
    assert_eq!(view.music, None);
    assert!(view.toasts.is_empty());
}

#[test]
fn the_music_menu_closes_without_sharing_and_with_the_room() {
    let mut sources = room(Vec::new(), Vec::new());
    let mut view = on_party();
    open_music(&mut view, &sources);
    assert!(go(&mut view, &sources, Command::CloseMusicMenu).is_empty());
    assert_eq!(view.music, None);

    // The share dialog and the camera menu take its place, and it theirs.
    open_music(&mut view, &sources);
    go(
        &mut view,
        &sources,
        Command::ChooseShare(StreamSource::Screen),
    );
    assert!(view.music.is_none() && view.share.is_some());
    go(
        &mut view,
        &sources,
        Command::ChooseShare(StreamSource::Music),
    );
    assert!(view.music.is_some() && view.share.is_none());

    // Out of the room there is nothing to share into.
    data(&mut sources).voice_states = table(Vec::new(), |state| state.session_id);
    stream_upkeep(&mut view, &sources);
    assert_eq!(view.music, None);
    assert!(project(&sources, &view, NOW).music_menu.is_none());
}

#[test]
fn a_second_press_stops_the_music_and_its_end_is_said() {
    let mut sources = room(Vec::new(), Vec::new());
    data(&mut sources).music = Some(own_music(9));
    data(&mut sources).tracks = [(9, music_track(9, ME))].into_iter().collect();
    let mut view = on_party();
    view.open_menu = Some(VoiceBlockMenu::Stream);
    assert!(project(&sources, &view, NOW).me.streams.music);
    for command in [
        Command::ChooseShare(StreamSource::Music),
        Command::ToggleStream(StreamSource::Music),
    ] {
        assert_eq!(
            go(&mut view, &sources, command),
            [Effect::StopMusic { session: SESSION }]
        );
        assert_eq!(view.music, None);
    }
    // A menu that was open while the music started does not start it
    // twice.
    view.music = Some(super::super::view::MusicPick::default());
    settle(&mut view, &sources, Outcome::ShareTargets(desk()), NOW);
    assert!(go(&mut view, &sources, Command::StartMusic).is_empty());
    assert_eq!(view.music, None);
    assert_eq!(
        texts(&view),
        [("You are sharing music already.", ToastKind::Failed)]
    );

    // Music that ended by itself says why; music that ended with the room
    // the user left says nothing of its own.
    let mut view = on_party();
    for (reason, said) in [
        (parties_core::MusicEnd::LeftRoom, None),
        (
            parties_core::MusicEnd::Disconnected,
            Some("Your music stopped. The connection to the party was lost."),
        ),
        (
            parties_core::MusicEnd::Unpublished,
            Some("Your music stopped. The party ended it."),
        ),
        (
            parties_core::MusicEnd::SourceEnded,
            Some("Your music stopped. What played it was closed."),
        ),
        (
            parties_core::MusicEnd::Limit(LimitKind::MaxAuxAudioBitrate),
            Some("Your music stopped. Your roles allow too low a bitrate for music."),
        ),
    ] {
        view.toasts.clear();
        settle(&mut view, &sources, Outcome::MusicEnded { reason }, NOW);
        assert_eq!(
            view.toasts.first().map(|entry| entry.toast.text.as_str()),
            said
        );
    }

    // What the engine refused is said with what was being done.
    view.toasts.clear();
    settle(
        &mut view,
        &sources,
        Outcome::VideoRefused {
            failed: "Could not share music.".to_owned(),
            error: VideoError::Sound(parties_core::SoundProblem::NoCapture),
        },
        NOW,
    );
    assert_eq!(view.toasts.len(), 1);
    assert!(
        view.toasts[0]
            .toast
            .text
            .contains("This device cannot capture what it plays."),
        "{}",
        view.toasts[0].toast.text
    );
}

#[test]
fn the_music_of_another_member_has_a_volume_and_a_mute_of_its_own() {
    let mut sources = room(Vec::new(), Vec::new());
    data(&mut sources).tracks = [(9, music_track(9, JONAS)), (10, music_track(10, ME))]
        .into_iter()
        .collect();
    data(&mut sources).music = Some(own_music(10));
    let mut view = on_party();

    // One row for the music of Jonas, untouched; none for the user's own.
    let shown = project(&sources, &view, NOW);
    assert_eq!(
        shown.music_heard,
        [crate::model::MusicHeard::untouched(UserId(JONAS))]
    );

    assert_eq!(
        go(
            &mut view,
            &sources,
            Command::SetMusicVolume(UserId(JONAS), 60)
        ),
        [Effect::SetMusicVolume {
            session: SESSION,
            user: JONAS,
            volume: 0.6,
        }]
    );
    // Beyond the range it stays in it; what is set already asks nothing.
    assert_eq!(
        go(
            &mut view,
            &sources,
            Command::SetMusicVolume(UserId(JONAS), 900)
        ),
        [Effect::SetMusicVolume {
            session: SESSION,
            user: JONAS,
            volume: 2.0,
        }]
    );
    assert!(
        go(
            &mut view,
            &sources,
            Command::SetMusicVolume(UserId(JONAS), 100)
        )
        .is_empty()
    );
    assert_eq!(
        go(
            &mut view,
            &sources,
            Command::SetMusicMuted(UserId(JONAS), true)
        ),
        [Effect::SetMusicMuted {
            session: SESSION,
            user: JONAS,
            muted: true,
        }]
    );

    // The window shows what was set, apart from the voice of Jonas.
    sources.audio.music.insert(
        (SESSION, JONAS),
        parties_core::UserAudio {
            volume: 0.6,
            muted: true,
        },
    );
    let shown = project(&sources, &view, NOW);
    assert_eq!(
        shown.music_heard,
        [crate::model::MusicHeard {
            owner: UserId(JONAS),
            volume: 60,
            muted: true,
        }]
    );
    assert_eq!(
        sources.audio.user(SESSION, JONAS),
        parties_core::UserAudio::default()
    );

    // The user's own music is not played back to them, and nobody else
    // shares any: nothing to set.
    for command in [
        Command::SetMusicMuted(UserId(ME), true),
        Command::SetMusicVolume(UserId(ME), 50),
        Command::SetMusicMuted(UserId(99), true),
        Command::SetMusicVolume(UserId(99), 50),
    ] {
        assert!(go(&mut view, &sources, command).is_empty());
    }
}
