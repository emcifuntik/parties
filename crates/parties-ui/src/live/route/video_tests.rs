//! Sharing, the share dialog and the stream on show, on sources made by
//! hand.

use parties_core::video::{Codec, LimitKind, Scale, SourceError};
use parties_core::{
    ConnectionState, RequestError, ShareEnd, ShareKind as VideoKind, ShareSettings, ShareSource,
    ShareTargets, SyntheticPattern, SyntheticTarget, VideoError, WatchState,
};
use parties_perm::Permissions;
use parties_store::settings as stored;

use super::super::effect::{Outcome, ShareChange, ShownStream, StreamKey};
use super::super::project::project;
use super::super::source::SessionKey;
use super::super::testing::{
    GENERAL, JONAS, LOBBY, ME, NOW, data, in_lobby, one_party, party_data, sources, stream,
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
        synthetic: Vec::new(),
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

    // "Camera": the cameras.
    let mut view = on_party();
    go(
        &mut view,
        &sources,
        Command::ChooseShare(StreamSource::Camera),
    );
    assert_eq!(tab_and_choice(&view, &sources), (ShareKind::Camera, None));
    settle(&mut view, &sources, Outcome::ShareTargets(desk()), NOW);
    assert_eq!(
        tab_and_choice(&view, &sources),
        (ShareKind::Camera, Some("Integrated camera".to_owned()))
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
    // A camera has no other tab to fall to.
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
    assert_eq!(tab_and_choice(&view, &sources), (ShareKind::Camera, None));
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
            "Everything on this PC",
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

    // The camera has its own tab, its own formats and no sound.
    go(
        &mut view,
        &sources,
        Command::SetShareKind(ShareKind::Camera),
    );
    let dialog = project(&sources, &view, NOW).share.expect("the dialog");
    assert_eq!(
        dialog.chosen().map(|source| source.title.as_str()),
        Some("Test pattern (camera)")
    );
    assert_eq!(
        (
            dialog.resolution.as_str(),
            dialog.frame_rate.as_str(),
            dialog.share_audio
        ),
        ("1280 \u{d7} 720 (720p)", "30 fps", false)
    );
    // A source of another tab is not chosen by its number.
    let screen = dialog.sources[0].id;
    go(&mut view, &sources, Command::SelectShareSource(screen));
    assert_eq!(
        project(&sources, &view, NOW)
            .share
            .and_then(|dialog| dialog.chosen().map(|source| source.kind)),
        Some(ShareKind::Camera)
    );

    go(&mut view, &sources, Command::CancelShare);
    assert_eq!(view.share, None);
    assert_eq!(project(&sources, &view, NOW).share, None);
}

#[test]
fn sharing_hands_the_engine_the_source_and_the_formats_of_the_dialog() {
    let mut sources = room(Vec::new(), Vec::new());
    sources.client.settings.video.share_bitrate_kbps = 8000;
    let mut view = on_party();
    open_dialog(&mut view, &sources, StreamSource::Screen);

    // The lists of the dialog offer the formats, and keep the choice for
    // this share: the page stays as it was.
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
    assert_eq!(
        effects,
        [Effect::Share {
            session: SESSION,
            source: ShareSource::Synthetic(patterns().synthetic[0].pattern),
            settings: ShareSettings {
                scale: Scale::Half,
                max_height: None,
                fps: 30,
                bitrate_bps: 8_000_000,
                codec: Codec::H264,
                audio: false,
            },
        }]
    );
    assert_eq!(view.share, None, "the dialog closes");
}

#[test]
fn nothing_chosen_shares_nothing_and_a_share_is_not_started_twice() {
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

    // The dialog of a screen lists the cameras too; the camera is on.
    go(
        &mut view,
        &sources,
        Command::SetShareKind(ShareKind::Camera),
    );
    assert!(go(&mut view, &sources, Command::StartSharing).is_empty());
    assert!(view.share.is_some());
    assert_eq!(
        texts(&view),
        [("Your camera is on already.", ToastKind::Failed)]
    );
}

#[test]
fn a_second_press_stops_a_share_and_music_has_no_source() {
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
    assert!(
        go(
            &mut view,
            &sources,
            Command::ChooseShare(StreamSource::Music)
        )
        .is_empty()
    );

    // Outside a voice room there is nothing to share into.
    let outside = one_party();
    let mut view = on_party();
    for source in StreamSource::ALL {
        assert!(go(&mut view, &outside, Command::ChooseShare(source)).is_empty());
        assert_eq!(view, on_party());
    }
}

#[test]
fn a_change_of_the_page_changes_the_share_that_runs() {
    let mut sources = room(
        vec![(VideoKind::Screen, 5), (VideoKind::Camera, 6)],
        Vec::new(),
    );
    let before = sources.client.settings.video.clone();
    assert!(settings_changed(&before, &sources).is_empty());

    // Only what was changed goes to the share: what its dialog chose
    // otherwise stays.
    let video = &mut sources.client.settings.video;
    video.share_bitrate_kbps = 4000;
    video.camera_frame_rate = stored::FrameRate::Fps60;
    assert_eq!(
        settings_changed(&before, &sources),
        [
            Effect::UpdateShare {
                session: SESSION,
                kind: VideoKind::Screen,
                change: ShareChange {
                    bitrate_bps: Some(4_000_000),
                    ..ShareChange::default()
                },
            },
            Effect::UpdateShare {
                session: SESSION,
                kind: VideoKind::Camera,
                change: ShareChange {
                    fps: Some(60),
                    ..ShareChange::default()
                },
            },
        ]
    );

    // The codec is both shares'. The switch of the sound is the screen's:
    // the engine starts or stops the capture while the share runs, and a
    // camera has no sound.
    let before = sources.client.settings.video.clone();
    let video = &mut sources.client.settings.video;
    video.codec = stored::CodecChoice::H265;
    video.share_scale = stored::ShareScale::Quarter;
    video.camera_resolution = stored::CameraResolution::P480;
    assert!(video.share_audio, "a new installation shares with sound");
    video.share_audio = false;
    let changes: Vec<ShareChange> = settings_changed(&before, &sources)
        .into_iter()
        .map(|effect| match effect {
            Effect::UpdateShare { change, .. } => change,
            other => panic!("a change of a share was expected, not {other:?}"),
        })
        .collect();
    assert_eq!(
        changes,
        [
            ShareChange {
                scale: Some(Scale::Quarter),
                codec: Some(Codec::H265),
                audio: Some(false),
                ..ShareChange::default()
            },
            ShareChange {
                max_height: Some(480),
                codec: Some(Codec::H265),
                ..ShareChange::default()
            },
        ]
    );
    // A change is made on the settings the share has.
    let screen = ShareSettings::screen();
    assert_eq!(
        changes[0].applied_to(screen),
        ShareSettings {
            scale: Scale::Quarter,
            codec: Codec::H265,
            audio: false,
            ..screen
        }
    );
    assert_eq!(ShareChange::default().applied_to(screen), screen);

    // A command that changes the page is such a change.
    let before = sources.client.settings.video.clone();
    let mut view = on_party();
    let saved = go(
        &mut view,
        &sources,
        Command::SetPreferredCodec(crate::model::CodecChoice::H264),
    );
    write_through(&mut sources, &saved);
    assert_eq!(settings_changed(&before, &sources).len(), 2);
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
                doing: "share your screen".to_owned(),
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
    // A share that went with the room the user left is no news.
    let mut view = on_party();
    settle(
        &mut view,
        &sources,
        Outcome::ShareEnded {
            kind: VideoKind::Screen,
            reason: ShareEnd::LeftRoom,
        },
        NOW,
    );
    assert!(view.toasts.is_empty());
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
            Command::ChooseShare(StreamSource::Camera),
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

#[test]
fn the_statistics_take_a_turn_only_while_they_are_on_show() {
    let sources = room(
        vec![(VideoKind::Screen, 7)],
        vec![stream(5, JONAS, VideoKind::Screen)],
    );
    let mut view = on_party();
    assert!(!stats_in_view(&view, &sources));
    go(&mut view, &sources, watch(JONAS));
    assert!(!stats_in_view(&view, &sources), "the card is closed");
    go(&mut view, &sources, Command::SetStreamDiagnostics(true));
    assert!(stats_in_view(&view, &sources));
    go(&mut view, &sources, Command::ShowChat);
    assert!(!stats_in_view(&view, &sources), "the room is not in view");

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
