//! Video: what its commands ask of the engine, what the window does about
//! the answers, and what follows the room without a command.
//!
//! # Sharing
//!
//! A row of the Stream menu stops a share that runs, and asks what to share
//! otherwise. "Screen" opens the share dialog, which lists screens and
//! windows; "Camera" opens the camera menu, which lists cameras: a camera
//! is a stream of its own and never part of sharing a screen, and the two
//! can run at once. Either way the engine is asked what there is
//! ([`Effect::ListShareTargets`]). The dialog starts from the formats of the
//! Video and sharing page. "Share" hands the chosen source and the formats
//! chosen in it to the engine ([`Effect::Share`]), and keeps them as the
//! page's: the next share starts from what was chosen last.
//!
//! The shortcut "Share the active window" asks nothing: the engine shares
//! the window the user works in ([`Effect::ShareActiveWindow`]), as the
//! last share went out. Any screen share that runs is stopped by it, also
//! one of another window: a second press never puts a window on show the
//! user did not mean to.
//! The camera menu has no formats of its own: it shows
//! the two of the page, and the camera it starts is remembered as the
//! page's. The page is what the next share starts from: a change of it
//! never reaches a share that runs.
//!
//! # Watching
//!
//! The window watches one stream: the one that is on show full size, and
//! only while somebody can see it ([`wanted_stream`]): its room is what
//! the middle of the window draws, in a window that is on the screen. A
//! stream nobody sees is not received and not decoded. Like the chat that
//! is open, it is a wish the driver follows, not an effect in the queue:
//! the latest wish wins, and a stream that is no longer in view is given
//! back ([`watch_steps`]). The stream stays the one on show meanwhile
//! ([`ViewState::stream`]), so it is watched again by itself when the user
//! comes back; the engine asks for a keyframe then. The user's own stream
//! is never watched: its pictures are what was captured.
//!
//! A stream is named by who shares it and what it is: a member's screen
//! and their camera are two streams, and either can be opened.
//!
//! There is one pair the window watches at once: the screen on show and
//! the camera of the same member, which is a small picture in a corner of
//! the screen ([`camera_wish`]). The rule above holds
//! for it: the camera is watched only while its small picture is drawn,
//! not while the user put it away, the room is out of view, or the stream
//! is in a window of its own. A camera has no sound, so giving it back
//! costs nothing but its picture.
//!
//! A stream that was popped out ([`StreamOnShow::popped_out`]) is drawn in
//! a window of its own, which is always on the screen: its pictures are
//! wanted whatever the main window shows, and the main window draws none
//! of it. It is still the one stream on show: watched once.
//!
//! # Pictures
//!
//! Which streams the window draws pictures of right now is said here too
//! ([`shown_streams`]): the stream on show with the camera in its corner,
//! or the user's own shares on their tiles, and only while somebody can
//! see them. The driver copies pictures for those and for no other.
//!
//! # Stills
//!
//! The tile of a stream nobody opened shows a still: the preview picture
//! its owner's client sends when the stream starts and once a minute
//! after that. The engine fetches the still of a stream only when it is
//! asked to, so the window names the streams whose tiles it draws
//! ([`wanted_stills`]), and no others: not the stream it watches, whose
//! picture is live, not the user's own, whose tile shows what is
//! captured, and none while nobody can see the tiles.
//!
//! # The whole screen
//!
//! The stream on show can fill the screen ([`full_screen`]): a wish of the
//! window the shell follows, since the window on the screen is the
//! shell's. It ends with the stream, and when the room leaves the middle
//! of the window.
//!
//! # What ends by itself
//!
//! A stream belongs to the room it was watched in, and a share goes into
//! the room the user is in: when the room, the connection or the stream is
//! gone, the stream on show and the share dialog close ([`stream_upkeep`]).

use parties_core::video::music_targets;
use parties_core::video::{Codec, MAX_SHARE_BITRATE, Scale};
use parties_core::{
    ShareKind as VideoKind, SharePhase, ShareSettings, ShareSource, ShareTargets, VideoError,
    WatchState,
};
use parties_store::settings as stored;

use super::super::effect::{Effect, ShownStream, StreamKey};
use super::super::limits::{
    MAX_SHARE_TARGETS, MAX_SHOWN_STILLS, MAX_SHOWN_STREAMS, MAX_TARGET_TEXT_CHARS,
};
use super::super::source::SessionKey;
use super::super::source::{PartyData, Sources};
use super::super::text::video_refused;
use super::super::view::{
    CameraPick, CameraTarget, MusicPick, MusicTarget, SharePick, ShareTarget, StreamOnShow,
    ViewState,
};
use super::{front, save, voice};
use crate::commands::Command;
use crate::model::{
    CenterView, MusicHeard, PartyId, SettingsPage, ShareKind, StreamSource, UserId, View,
};
use crate::msg;

/// The scale of a share as the engine names it.
const fn scale(scale: stored::ShareScale) -> Scale {
    match scale {
        stored::ShareScale::Source => Scale::Full,
        stored::ShareScale::ThreeQuarters => Scale::ThreeQuarters,
        stored::ShareScale::Half => Scale::Half,
        stored::ShareScale::Quarter => Scale::Quarter,
    }
}

/// The codec a share tries first. "Automatic" starts from the best one:
/// the engine goes down from it to what the encoders of this machine have
/// and every member of the room can decode.
const fn codec(choice: stored::CodecChoice) -> Codec {
    match choice {
        stored::CodecChoice::Automatic | stored::CodecChoice::Av1 => Codec::Av1,
        stored::CodecChoice::H265 => Codec::H265,
        stored::CodecChoice::H264 => Codec::H264,
    }
}

/// The bitrate of a screen share in bits a second, from the kbit/s the
/// Video and sharing page keeps.
fn share_bitrate(video: &stored::VideoSettings) -> u32 {
    video
        .share_bitrate_kbps
        .clamp(
            *stored::SHARE_BITRATE_RANGE.start(),
            *stored::SHARE_BITRATE_RANGE.end(),
        )
        .saturating_mul(1000)
        .min(MAX_SHARE_BITRATE)
}

/// The settings a screen or a window is shared with: the formats of the
/// dialog, and the bitrate of the Video and sharing page.
pub(super) fn share_settings(pick: &SharePick, video: &stored::VideoSettings) -> ShareSettings {
    ShareSettings {
        scale: scale(pick.scale),
        max_height: None,
        fps: pick.share_rate.fps(),
        bitrate_bps: share_bitrate(video),
        codec: codec(pick.codec),
        audio: pick.audio,
    }
}

/// The settings a window is shared with that is shared without the dialog:
/// those of the Video and sharing page, which are those chosen last.
fn last_settings(video: &stored::VideoSettings) -> ShareSettings {
    share_settings(&SharePick::new(ShareKind::Window, video), video)
}

/// The settings a camera is turned on with: the two formats of the Video
/// and sharing page, which the camera menu shows, and its codec. A camera
/// has the engine's own bitrate and no sound.
pub(super) fn camera_settings(video: &stored::VideoSettings) -> ShareSettings {
    ShareSettings {
        max_height: Some(video.camera_resolution.height()),
        fps: video.camera_frame_rate.fps(),
        codec: codec(video.codec),
        ..ShareSettings::camera()
    }
}

/// A text of the system, or of another program, as the share dialog keeps
/// it: without control characters, and no longer than a line of the
/// dialog shows.
pub(super) fn shown(text: &str) -> String {
    text.chars()
        .filter(|character| !character.is_control())
        .take(MAX_TARGET_TEXT_CHARS)
        .collect::<String>()
        .trim()
        .to_owned()
}

/// The name of a program without the ending of its file.
fn program(name: &str) -> &str {
    let stem = name.len().saturating_sub(4);
    match name.get(stem..) {
        Some(ending) if stem > 0 && ending.eq_ignore_ascii_case(".exe") => &name[..stem],
        _ => name,
    }
}

/// What the share dialog says under the name of a screen: its size, and
/// that it is the main one: "3840 \u{d7} 2160, main".
fn screen_detail(width: u32, height: u32, main: bool) -> String {
    if main {
        msg::share_screen_main(width, height)
    } else {
        format!("{width} \u{d7} {height}")
    }
}

/// Puts what the engine listed into the share dialog. A source that was
/// listed before keeps its number, and the choice stays on it while it is
/// still there.
fn list_targets(pick: &mut SharePick, targets: ShareTargets) {
    let before = core::mem::take(&mut pick.targets);
    let mut last_id = pick.last_id;
    let mut listed: Vec<ShareTarget> = Vec::new();
    let mut add = |kind: ShareKind, title: &str, detail: String, source: ShareSource| {
        if listed.len() >= MAX_SHARE_TARGETS {
            return;
        }
        let id = before
            .iter()
            .find(|target| target.source == source)
            .map_or_else(
                || {
                    last_id = last_id.wrapping_add(1);
                    last_id
                },
                |target| target.id,
            );
        listed.push(ShareTarget {
            id,
            kind,
            title: shown(title),
            detail: shown(&detail),
            source,
        });
    };
    // The engine names and orders the screens: "Screen 1" is the main one,
    // the others follow from left to right. The line under the name says
    // how large the screen is, and which one is the main one.
    for screen in targets.screens {
        add(
            ShareKind::Screen,
            &screen.name,
            screen_detail(screen.width, screen.height, screen.primary),
            ShareSource::Screen { id: screen.id },
        );
    }
    for window in targets.windows {
        let source = ShareSource::Window {
            id: window.id,
            process_id: window.process_id,
        };
        // The application, and what its window shows.
        match window.process_name.as_deref().map(program) {
            Some(name) if !name.is_empty() => {
                add(ShareKind::Window, name, window.title.clone(), source);
            }
            _ => add(ShareKind::Window, &window.title, String::new(), source),
        }
    }
    // The cameras are not listed here: a camera is never part of sharing
    // a screen. A client without capture devices lists test patterns: the
    // one that stands for a screen is listed, the one that stands for a
    // camera is the camera menu's.
    for target in &targets.synthetic {
        let pattern = target.pattern;
        if pattern.kind != VideoKind::Screen {
            continue;
        }
        add(
            ShareKind::Screen,
            &target.name,
            msg::share_pattern(pattern.width, pattern.height, pattern.fps),
            ShareSource::Synthetic(pattern),
        );
    }
    pick.targets = listed;
    pick.withheld = targets.withheld;
    pick.last_id = last_id;
    // Until the user chose a tab, a screen share that has no screen to
    // list shows the windows instead of an empty grid (and the other way
    // around): never while its own tab has something, so a list that
    // arrives after the dialog opened does not take the tab away.
    if !pick.tab_chosen && pick.listed().next().is_none() {
        let other = match pick.tab {
            ShareKind::Window => ShareKind::Screen,
            ShareKind::Screen => ShareKind::Window,
        };
        if pick.targets.iter().any(|target| target.kind == other) {
            pick.tab = other;
        }
    }
    if pick.chosen().is_none() {
        pick.selected = pick.first_listed();
    }
}

/// Puts the cameras the engine listed into the camera menu: the cameras of
/// the machine, or the test pattern a client without capture devices has
/// in their place. A camera that was listed before keeps its number, and
/// the choice stays on it while it is still there; else the choice goes to
/// the camera that was used last (`remembered`, the name the Video and
/// sharing page keeps), and without one to the first.
fn list_cameras(pick: &mut CameraPick, targets: &ShareTargets, remembered: Option<&str>) {
    let before = core::mem::take(&mut pick.targets);
    let mut last_id = pick.last_id;
    let mut listed: Vec<CameraTarget> = Vec::new();
    let mut add = |name: &str, source: ShareSource| {
        if listed.len() >= MAX_SHARE_TARGETS {
            return;
        }
        let id = before
            .iter()
            .find(|target| target.source == source)
            .map_or_else(
                || {
                    last_id = last_id.wrapping_add(1);
                    last_id
                },
                |target| target.id,
            );
        listed.push(CameraTarget {
            id,
            name: shown(name),
            source,
        });
    };
    for camera in &targets.cameras {
        add(
            &camera.name,
            ShareSource::Camera {
                id: camera.id.clone(),
            },
        );
    }
    for target in &targets.synthetic {
        if target.pattern.kind == VideoKind::Camera {
            add(&target.name, ShareSource::Synthetic(target.pattern));
        }
    }
    pick.targets = listed;
    pick.last_id = last_id;
    pick.listed = true;
    if pick.chosen().is_none() {
        let remembered = remembered.map(shown);
        pick.selected = pick
            .targets
            .iter()
            .find(|target| Some(&target.name) == remembered.as_ref())
            .or_else(|| pick.targets.first())
            .map(|target| target.id);
    }
}

/// Puts what the engine listed into the music menu: everything the
/// computer plays first, then the applications that have a window
/// ([`music_targets`]). A source that was listed before keeps its number,
/// and the choice stays on it while it is still there; else it goes to
/// the first, which is the whole computer.
fn list_music(pick: &mut MusicPick, targets: &ShareTargets) {
    let before = core::mem::take(&mut pick.targets);
    let mut last_id = pick.last_id;
    let mut listed: Vec<MusicTarget> = Vec::new();
    for target in music_targets(targets) {
        if listed.len() >= MAX_SHARE_TARGETS {
            break;
        }
        let id = before
            .iter()
            .find(|known| known.source == target.source)
            .map_or_else(
                || {
                    last_id = last_id.wrapping_add(1);
                    last_id
                },
                |known| known.id,
            );
        listed.push(MusicTarget {
            id,
            name: shown(&target.name),
            source: target.source,
        });
    }
    pick.targets = listed;
    pick.last_id = last_id;
    pick.listed = true;
    if pick.chosen().is_none() {
        pick.selected = pick.targets.first().map(|target| target.id);
    }
}

/// The engine listed what can be shared: the share dialog takes its
/// screens and windows, the camera menu its cameras, the music menu the
/// applications, whichever is open.
pub(super) fn listed(view: &mut ViewState, sources: &Sources, targets: ShareTargets) {
    if let Some(pick) = &mut view.music {
        list_music(pick, &targets);
    }
    if let Some(pick) = &mut view.camera {
        list_cameras(
            pick,
            &targets,
            sources.client.settings.video.camera_device.as_deref(),
        );
    }
    if let Some(pick) = &mut view.share {
        list_targets(pick, targets);
    }
}

/// The row of the Stream menu for `source`: stop it when it is shared,
/// else ask what to share.
fn choose_share(view: &mut ViewState, sources: &Sources, source: StreamSource) -> Vec<Effect> {
    let Some((_, session)) = voice(view, sources) else {
        return Vec::new();
    };
    // Streams go to a voice room; outside one there is nothing to start.
    if !session.data.in_room() {
        return Vec::new();
    }
    let kind = match source {
        StreamSource::Screen => VideoKind::Screen,
        StreamSource::Camera => VideoKind::Camera,
        // Music counts from the moment it was asked for, like a share: a
        // second press stops it. Else "Music" opens the music menu, which
        // lists what plays sound on this computer.
        StreamSource::Music => {
            if session.data.music.is_some() {
                return vec![Effect::StopMusic {
                    session: session.key,
                }];
            }
            view.close_menus();
            view.share = None;
            view.camera = None;
            view.music = Some(MusicPick::default());
            return vec![Effect::ListShareTargets];
        }
    };
    // A share counts from the moment it was asked for: a second press
    // stops one that is still starting.
    if session.data.shares.contains(kind) {
        return vec![Effect::StopShare {
            session: session.key,
            kind,
        }];
    }
    view.close_menus();
    match kind {
        // "Screen" opens the share dialog on the screens, with the main
        // one chosen once they are listed. The windows are one tab away.
        VideoKind::Screen => {
            view.camera = None;
            view.music = None;
            view.share = Some(SharePick::new(
                ShareKind::Screen,
                &sources.client.settings.video,
            ));
        }
        // "Camera" opens the camera menu: a camera is a stream of its own
        // and is not chosen where a screen is.
        VideoKind::Camera => {
            view.share = None;
            view.music = None;
            view.camera = Some(CameraPick::default());
        }
    }
    vec![Effect::ListShareTargets]
}

/// The shortcut that shares the window the user works in: at once, or it
/// stops the screen share that runs or is starting.
fn share_active_window(view: &mut ViewState, sources: &Sources, now_ms: i64) -> Vec<Effect> {
    let session = voice(view, sources)
        .map(|(_, session)| session)
        .filter(|session| session.data.in_room());
    let Some(session) = session else {
        let why = video_refused(msg::failed_share_window(), &VideoError::NotInRoom);
        view.failed(why, now_ms);
        return Vec::new();
    };
    let key = session.key;
    if session.data.shares.contains(VideoKind::Screen) {
        return vec![Effect::StopShare {
            session: key,
            kind: VideoKind::Screen,
        }];
    }
    view.share = None;
    vec![Effect::ShareActiveWindow {
        session: key,
        settings: last_settings(&sources.client.settings.video),
    }]
}

/// "Share music": what is chosen in the music menu goes into the room.
fn start_music(view: &mut ViewState, sources: &Sources, now_ms: i64) -> Vec<Effect> {
    let Some(pick) = &view.music else {
        return Vec::new();
    };
    let Some((_, session)) = voice(view, sources) else {
        return Vec::new();
    };
    // Nothing is chosen yet: the menu stays, and says that it is looking.
    let Some(target) = pick.chosen() else {
        return Vec::new();
    };
    // The row of the Stream menu stops music that plays; the menu was
    // open while it started some other way.
    if session.data.music.is_some() {
        view.music = None;
        view.failed(msg::already_sharing_music(), now_ms);
        return Vec::new();
    }
    let source = target.source;
    view.music = None;
    vec![Effect::ShareMusic {
        session: session.key,
        source,
    }]
}

/// Whether `user` shares music into the room the user's voice is in, as
/// somebody else: music the user hears, and can turn down or mute.
fn music_heard(sources: &Sources, view: &ViewState, user: u64) -> Option<SessionKey> {
    let (_, session) = voice(view, sources)?;
    let data = &session.data;
    let room = data.own_room()?;
    (user != data.user_id
        && data.tracks.values().any(|track| {
            track.kind == parties_proto::v2::TrackKind::AuxAudio as i32
                && track.channel_id == room
                && track.user_id == user
        }))
    .then_some(session.key)
}

/// "Start camera": the chosen camera becomes a stream of the room, in the
/// formats of the Video and sharing page, and is remembered as the camera
/// of that page.
fn start_camera(view: &mut ViewState, sources: &Sources, now_ms: i64) -> Vec<Effect> {
    let Some(pick) = &view.camera else {
        return Vec::new();
    };
    let Some((_, session)) = voice(view, sources) else {
        return Vec::new();
    };
    // No camera is chosen: the menu stays, and says that there is none.
    let Some(target) = pick.chosen() else {
        return Vec::new();
    };
    // The row of the Stream menu stops a camera that is on; the menu was
    // open while one started some other way.
    if session.data.shares.contains(VideoKind::Camera) {
        view.camera = None;
        view.failed(msg::already_camera_on(), now_ms);
        return Vec::new();
    }
    let source = target.source.clone();
    // A camera of the machine is remembered by its name, as the page
    // keeps it; a test pattern is no device to remember.
    let mut effects = match &source {
        ShareSource::Camera { .. } => {
            let name = target.name.clone();
            save(sources, |settings| {
                settings.video.camera_device = Some(name);
            })
        }
        _ => Vec::new(),
    };
    view.camera = None;
    effects.push(Effect::Share {
        session: session.key,
        source,
        settings: camera_settings(&sources.client.settings.video),
    });
    effects
}

/// "Share": the chosen source goes into the room, as the dialog says, and
/// the formats of the dialog are remembered as those of the Video and
/// sharing page.
fn start_sharing(view: &mut ViewState, sources: &Sources, now_ms: i64) -> Vec<Effect> {
    let Some(pick) = &view.share else {
        return Vec::new();
    };
    let Some((_, session)) = voice(view, sources) else {
        return Vec::new();
    };
    // Nothing is chosen: the dialog stays.
    let Some(target) = pick.chosen() else {
        return Vec::new();
    };
    let source = target.source.clone();
    // The dialog lists screens and windows only: what it starts is the
    // screen share, whether or not a camera is on. A screen that is shared
    // already (the dialog was open while one started) is not started a
    // second time.
    if session.data.shares.contains(VideoKind::Screen) {
        view.failed(msg::already_sharing_screen(), now_ms);
        return Vec::new();
    }
    let settings = share_settings(pick, &sources.client.settings.video);
    let mut effects = save(sources, |settings| {
        let video = &mut settings.video;
        video.share_scale = pick.scale;
        video.share_frame_rate = pick.share_rate;
        video.codec = pick.codec;
        video.share_audio = pick.audio;
    });
    view.share = None;
    effects.push(Effect::Share {
        session: session.key,
        source,
        settings,
    });
    effects
}

/// Applies a command about video.
pub(super) fn route(
    view: &mut ViewState,
    sources: &Sources,
    command: Command,
    now_ms: i64,
) -> Vec<Effect> {
    match command {
        Command::ChooseShare(source) | Command::ToggleStream(source) => {
            choose_share(view, sources, source)
        }
        Command::ShareActiveWindow => share_active_window(view, sources, now_ms),
        Command::SetShareKind(kind) => {
            if let Some(pick) = &mut view.share {
                pick.tab_chosen = true;
                pick.show(kind);
            }
            Vec::new()
        }
        Command::SelectShareSource(id) => {
            if let Some(pick) = &mut view.share
                && pick.listed().any(|target| target.id == id)
            {
                pick.selected = Some(id);
            }
            Vec::new()
        }
        Command::SetShareWithAudio(on) => {
            if let Some(pick) = &mut view.share {
                pick.audio = on;
            }
            Vec::new()
        }
        Command::RefreshShareSources => {
            if view.share.is_some() {
                vec![Effect::ListShareTargets]
            } else {
                Vec::new()
            }
        }
        Command::StartSharing => start_sharing(view, sources, now_ms),
        Command::CancelShare => {
            view.share = None;
            Vec::new()
        }
        Command::SelectCamera(id) => {
            if let Some(pick) = &mut view.camera
                && pick.targets.iter().any(|target| target.id == id)
            {
                pick.selected = Some(id);
            }
            Vec::new()
        }
        Command::RefreshCameras => {
            if view.camera.is_some() {
                vec![Effect::ListShareTargets]
            } else {
                Vec::new()
            }
        }
        Command::StartCamera => start_camera(view, sources, now_ms),
        Command::CloseCameraMenu => {
            view.camera = None;
            Vec::new()
        }
        Command::SelectMusicSource(id) => {
            if let Some(pick) = &mut view.music
                && pick.targets.iter().any(|target| target.id == id)
            {
                pick.selected = Some(id);
            }
            Vec::new()
        }
        Command::RefreshMusicSources => {
            if view.music.is_some() {
                vec![Effect::ListShareTargets]
            } else {
                Vec::new()
            }
        }
        Command::StartMusic => start_music(view, sources, now_ms),
        Command::CloseMusicMenu => {
            view.music = None;
            Vec::new()
        }
        Command::SetMusicMuted(UserId(user), muted) => {
            // The music of a member of the user's room, for this user
            // alone: not the user's own, which is not played back to them.
            match music_heard(sources, view, user) {
                Some(session) => vec![Effect::SetMusicMuted {
                    session,
                    user,
                    muted,
                }],
                None => Vec::new(),
            }
        }
        Command::SetMusicVolume(UserId(user), percent) => {
            let Some(session) = music_heard(sources, view, user) else {
                return Vec::new();
            };
            let percent = percent.clamp(0, MusicHeard::VOLUME_MAX);
            if percent == super::volume_percent(sources.audio.music(session, user).volume) {
                return Vec::new();
            }
            vec![Effect::SetMusicVolume {
                session,
                user,
                volume: percent as f32 / 100.0,
            }]
        }
        Command::WatchStream(UserId(owner), source) => {
            let Some((_, session)) = front(view, sources) else {
                return Vec::new();
            };
            // Music is sound: there is nothing of it to put on show.
            let Some(kind) = video_kind(source) else {
                return Vec::new();
            };
            // A stream stays in the room it was shared into.
            if !session.data.in_room() || session.data.stream(owner, kind).is_none() {
                return Vec::new();
            }
            view.center = CenterView::Room;
            // The stream takes the place of the tiles the card lay over.
            view.share_diagnostics = None;
            if view.stream.map(|shown| (shown.owner, shown.kind)) != Some((owner, kind)) {
                // Another stream comes on show as the one before was: in
                // the window, on the whole screen, or in the window of its
                // own, which then shows this one.
                let (fullscreen, popped_out) = view
                    .stream
                    .map_or((false, false), |shown| (shown.fullscreen, shown.popped_out));
                view.stream = Some(StreamOnShow {
                    fullscreen,
                    popped_out,
                    ..StreamOnShow::new(owner, kind)
                });
            }
            Vec::new()
        }
        Command::SetStreamFullscreen(on) => {
            let on_show = front(view, sources)
                .is_some_and(|(party, session)| room_on_show(view, party, &session.data));
            if let Some(shown) = &mut view.stream {
                // Only a stream the main window draws can fill the screen:
                // not one that is in a window of its own.
                shown.fullscreen = on && on_show && !shown.popped_out;
                if shown.fullscreen {
                    view.close_menus();
                }
            }
            Vec::new()
        }
        Command::PopOutStream => {
            // The stream on show moves to a window of its own: the main
            // window gives up the whole screen and the card of numbers,
            // which lie on the picture it no longer draws.
            if let Some(shown) = &mut view.stream {
                shown.popped_out = true;
                shown.fullscreen = false;
                shown.diagnostics = false;
            }
            Vec::new()
        }
        Command::ReturnStream => {
            if let Some(shown) = &mut view.stream {
                shown.popped_out = false;
            }
            Vec::new()
        }
        Command::CloseStream => {
            // The stream is not watched any more: its window goes, and the
            // room shows its tiles.
            view.stream = None;
            Vec::new()
        }
        Command::SetStreamCameraShown(shown) => {
            if let Some(on_show) = &mut view.stream {
                on_show.camera_hidden = !shown;
            }
            Vec::new()
        }
        Command::MoveStreamCamera(corner) => {
            // Where the small picture was let go: it rests there on every
            // stream that has one, while the client runs.
            view.camera_corner = corner;
            Vec::new()
        }
        Command::SetStreamDiagnostics(open) => {
            if let Some(shown) = &mut view.stream {
                shown.diagnostics = open;
            }
            Vec::new()
        }
        Command::SetShareDiagnostics(source) => {
            // Only a share of the user that runs has a card, and only
            // over the tiles: a stream on show has the card of its own.
            view.share_diagnostics = source.and_then(video_kind).filter(|kind| {
                view.stream.is_none()
                    && front(view, sources).is_some_and(|(_, session)| {
                        session.data.in_room() && session.data.shares.get(*kind).is_some()
                    })
            });
            Vec::new()
        }
        Command::SetStreamMuted(muted) => {
            // The sound of the stream on show, for this user alone. Only
            // a stream that has sound the user hears can be muted: not a
            // camera, and not the user's own share.
            let Some((shown, (_, session))) = view.stream.zip(voice(view, sources)) else {
                return Vec::new();
            };
            if !session
                .data
                .stream(shown.owner, shown.kind)
                .is_some_and(heard)
            {
                return Vec::new();
            }
            vec![Effect::SetStreamMuted {
                session: session.key,
                user: shown.owner,
                muted,
            }]
        }
        _ => Vec::new(),
    }
}

/// Whether a stream has sound the user hears: somebody else's, with a
/// track for its sound. The user's own share is not played back to them.
pub(in crate::live) const fn heard(stream: &parties_core::VideoStream) -> bool {
    !stream.own && stream.audio_track.is_some()
}

/// The volume the slider of the stream on show stands at, as the effect
/// that sets it of the engine, when the slider says something else than
/// the engine has. The slider writes its value itself, without a command.
pub(super) fn stream_volume(
    sources: &Sources,
    view: &ViewState,
    slider: Option<i32>,
) -> Option<Effect> {
    let (shown, volume, (_, session)) = match (view.stream, slider, voice(view, sources)) {
        (Some(shown), Some(volume), Some(front)) => (shown, volume, front),
        _ => return None,
    };
    let now = sources.audio.stream(session.key, shown.owner).volume;
    if volume == super::volume_percent(now) {
        return None;
    }
    Some(Effect::SetStreamVolume {
        session: session.key,
        user: shown.owner,
        volume: volume.clamp(0, crate::model::StreamView::VOLUME_MAX) as f32 / 100.0,
    })
}

/// What ends by itself: the stream on show when its owner no longer shares
/// it into the room the user is in, and the share dialog and the camera
/// menu when the user's voice is in no room to share into. A session that lost its connection is in no room:
/// after a reconnect it watches nothing until asked again. The whole
/// screen is given back when the room is no longer what the middle of the
/// window draws: the stream stays on show, in the window.
pub fn stream_upkeep(view: &mut ViewState, sources: &Sources) {
    // The stream on show is one of the room the user's voice is in.
    let voiced = voice(view, sources);
    let room = voiced
        .map(|(_, session)| &session.data)
        .filter(|data| data.in_room());
    let on_show = voiced.is_some_and(|(party, session)| room_on_show(view, party, &session.data));
    if let Some(shown) = view.stream
        && room.is_none_or(|data| data.stream(shown.owner, shown.kind).is_none())
    {
        view.stream = None;
    }
    if let Some(shown) = &mut view.stream
        && !on_show
    {
        shown.fullscreen = false;
    }
    // The share dialog and the camera menu are for the room the user's
    // voice is in, whichever party is in front.
    if !voiced.is_some_and(|(_, session)| session.data.in_room()) {
        view.share = None;
        view.camera = None;
        view.music = None;
    }
    // The card of a share closes with the share.
    if let Some(kind) = view.share_diagnostics
        && room.is_none_or(|data| data.shares.get(kind).is_none())
    {
        view.share_diagnostics = None;
    }
}

/// The camera that goes with the stream on show: the camera of the member
/// whose screen it is, while that member shares both into the room. `None`
/// for every other stream: a camera that is on show itself has no second
/// picture, and neither has a screen whose owner has no camera on.
pub(in crate::live) fn camera_on_show<'a>(
    view: &ViewState,
    data: &'a PartyData,
) -> Option<&'a parties_core::VideoStream> {
    let shown = view.stream?;
    if shown.kind != VideoKind::Screen || !data.in_room() {
        return None;
    }
    data.stream(shown.owner, VideoKind::Screen)?;
    data.stream(shown.owner, VideoKind::Camera)
}

/// Whether the small picture of that camera is drawn right now: there is
/// such a camera, the user did not put it away, the stream is in the main
/// window (the window of a popped-out stream shows the stream alone), and
/// somebody can see the room.
fn camera_in_view<'a>(
    view: &ViewState,
    party: u64,
    data: &'a PartyData,
) -> Option<&'a parties_core::VideoStream> {
    let shown = view.stream?;
    if shown.camera_hidden || shown.popped_out || !room_in_view(view, party, data) {
        return None;
    }
    camera_on_show(view, data)
}

/// The second stream the window wants watched: the camera of the member
/// whose screen is on show, and only while its small picture is drawn.
/// Nothing is received or decoded that nobody sees:
/// with the picture put away, the room out of view, the window in the
/// tray, or the stream in a window of its own, the camera is given back.
/// The user's own camera is never watched: its pictures are what was
/// captured.
pub fn camera_wish(view: &ViewState, sources: &Sources) -> Option<StreamKey> {
    let (party, session) = voice(view, sources)?;
    let camera = camera_in_view(view, party, &session.data)?;
    (!camera.own).then_some(StreamKey {
        session: session.key,
        track: camera.track_id,
    })
}

/// What a kind of stream of the window is to the engine; `None` for
/// music, which is no video.
pub(super) const fn video_kind(source: StreamSource) -> Option<VideoKind> {
    match source {
        StreamSource::Screen => Some(VideoKind::Screen),
        StreamSource::Camera => Some(VideoKind::Camera),
        StreamSource::Music => None,
    }
}

/// The stream on show as the engine names it, unless it is the user's own,
/// which is never watched: its pictures are what was captured. Whether or
/// not anybody can see it right now ([`wanted_stream`]).
pub fn stream_on_show(view: &ViewState, sources: &Sources) -> Option<StreamKey> {
    let shown = view.stream?;
    let (_, session) = voice(view, sources)?;
    if !session.data.in_room() {
        return None;
    }
    let stream = session.data.stream(shown.owner, shown.kind)?;
    (!stream.own).then_some(StreamKey {
        session: session.key,
        track: stream.track_id,
    })
}

/// The stream whose pictures the window wants: the one on show, while
/// somebody can see it.
///
/// The pictures of a stream are received only while its room is what the
/// middle of the window draws, in a window that is on the screen: not
/// while the user reads a text channel, has the settings of the party
/// open, is on Home or in Settings, while the first run covers the window,
/// or while the window is in the tray or minimised. A window that is
/// merely behind another one is on the screen. Without its pictures a
/// stream is not sent to this client as frames and not decoded; when the
/// room comes back into view the pictures are asked for again, and start
/// with a keyframe. The watching itself, and with it the sound, is not
/// touched by any of this ([`stream_wish`]).
///
/// A stream that was popped out is drawn in a window of its own, which is
/// on the screen for as long as it is open, above the other windows: its
/// pictures are wanted whatever the main window shows.
pub fn wanted_stream(view: &ViewState, sources: &Sources) -> Option<StreamKey> {
    let (party, session) = voice(view, sources)?;
    if !stream_in_view(view, party, &session.data) {
        return None;
    }
    stream_on_show(view, sources)
}

/// Whether somebody can see the stream on show: its room is in view in
/// the main window, or the stream is in a window of its own.
fn stream_in_view(view: &ViewState, party: u64, data: &PartyData) -> bool {
    view.stream.is_some_and(|shown| shown.popped_out) || room_in_view(view, party, data)
}

/// What the window wants of the engine for the stream on show.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StreamWish {
    /// The stream the user watches: the one on show
    /// ([`stream_on_show`]). It is watched for as long as it is on show,
    /// whatever the window draws: its sound goes on while the user reads a
    /// text channel or has the window in the tray, and ends when the user
    /// closes the stream, leaves the room, or the stream ends.
    pub stream: StreamKey,
    /// Whether its pictures are wanted: somebody can see them
    /// ([`wanted_stream`]).
    pub pictures: bool,
}

/// The wish for the stream on show: watched while it is on show, with its
/// pictures only while they can be seen. The watch is the user's choice;
/// the view only decides whether pictures are received and decoded.
pub fn stream_wish(view: &ViewState, sources: &Sources) -> Option<StreamWish> {
    let stream = stream_on_show(view, sources)?;
    Some(StreamWish {
        stream,
        pictures: wanted_stream(view, sources) == Some(stream),
    })
}

/// What the driver does to follow the wish for a stream: `asked` is the
/// stream it last asked the engine for, `wish` the one that is wanted now.
/// First the stream to give back, then the stream to ask for; neither when
/// the wish is what was asked for already, so a wish that left and came
/// back before the driver looked costs nothing.
pub fn watch_steps(
    asked: Option<StreamKey>,
    wish: Option<StreamKey>,
) -> (Option<StreamKey>, Option<StreamKey>) {
    if asked == wish {
        (None, None)
    } else {
        (asked, wish)
    }
}

/// Whether the room is what the middle of the window draws, whether or
/// not the window itself can be seen.
fn room_on_show(view: &ViewState, party: u64, data: &PartyData) -> bool {
    view.onboarding.is_none()
        && view.view == View::Party(PartyId(party))
        && view.party_settings.is_none()
        && view.center == CenterView::Room
        && data.in_room()
}

/// Whether somebody can see the room: it is what the middle of the window
/// draws, and the window is on the screen.
fn room_in_view(view: &ViewState, party: u64, data: &PartyData) -> bool {
    view.shown && room_on_show(view, party, data)
}

/// Whether the window is to fill the screen with the stream on show. The
/// shell follows it ([`LiveOptions::full_screen`](super::super::LiveOptions::full_screen)).
/// A window that was minimised keeps the wish: it comes back as it was.
pub fn full_screen(view: &ViewState, sources: &Sources) -> bool {
    view.stream
        .is_some_and(|shown| shown.fullscreen && !shown.popped_out)
        && front(view, sources)
            .is_some_and(|(party, session)| room_on_show(view, party, &session.data))
}

/// The streams the window draws pictures of right now, at most
/// [`MAX_SHOWN_STREAMS`]: the stream on show, with the camera of its owner
/// while that is a small picture in its corner; or without a stream on
/// show the user's own shares on their tiles. None while nobody can see
/// them: a picture nobody sees is not copied.
pub fn shown_streams(view: &ViewState, sources: &Sources) -> Vec<ShownStream> {
    let Some((party, session)) = front(view, sources) else {
        return Vec::new();
    };
    let data = &session.data;
    let shown = |track: u32, owner: u64, kind: VideoKind, own: bool| ShownStream {
        stream: StreamKey {
            session: session.key,
            track,
        },
        owner,
        kind,
        own,
    };
    if let Some(on_show) = view.stream {
        if !stream_in_view(view, party, data) {
            return Vec::new();
        }
        // A stream of another member has pictures once it is asked for;
        // the user's own once it is live.
        let drawn = |stream: &&parties_core::VideoStream| {
            stream.own || stream.watch != WatchState::NotWatching
        };
        return data
            .stream(on_show.owner, on_show.kind)
            .filter(drawn)
            .into_iter()
            // The camera of the same member, in its corner of the screen.
            // The user's own is there as it was captured, at no cost.
            .chain(camera_in_view(view, party, data).filter(drawn))
            .map(|stream| shown(stream.track_id, stream.user_id, stream.kind, stream.own))
            .take(MAX_SHOWN_STREAMS)
            .collect();
    }
    if !room_in_view(view, party, data) {
        return Vec::new();
    }
    data.shares
        .values()
        .filter(|share| share.phase == SharePhase::Live)
        .filter_map(|share| Some(shown(share.track_id?, data.user_id, share.kind, true)))
        .take(MAX_SHOWN_STREAMS)
        .collect()
}

/// The streams whose still the window draws right now, at most
/// [`MAX_SHOWN_STILLS`]: the streams of the room that have a tile, while
/// somebody can see the tiles. The engine fetches the preview picture of
/// these and of no others.
///
/// The tiles are drawn while the room is what the middle of the window
/// shows, in a window that is on the screen, and no stream is on show: a
/// stream that was opened takes the place of the tiles, and has a live
/// picture. A stream the window watches is left out wherever it is drawn,
/// and so is the user's own: its tile shows what is captured. The window
/// knows a stream by who shares it and what it is; of two sessions of a
/// member that share the same kind the first by track has the tile.
pub fn wanted_stills(view: &ViewState, sources: &Sources) -> Vec<StreamKey> {
    let Some((party, session)) = front(view, sources) else {
        return Vec::new();
    };
    let data = &session.data;
    if view.stream.is_some() || !room_in_view(view, party, data) {
        return Vec::new();
    }
    let mut tiles: Vec<(u64, VideoKind)> = Vec::new();
    let mut wanted = Vec::new();
    for stream in data.room_streams() {
        let tile = (stream.user_id, stream.kind);
        if tiles.contains(&tile) {
            continue;
        }
        tiles.push(tile);
        if stream.own || stream.watch != WatchState::NotWatching {
            continue;
        }
        if wanted.len() >= MAX_SHOWN_STILLS {
            break;
        }
        wanted.push(StreamKey {
            session: session.key,
            track: stream.track_id,
        });
    }
    wanted
}

/// Whether the statistics of the video are on show outside the
/// diagnostics: the Video and sharing page names the encoder of a share
/// that runs. The engine publishes them twice a second; the window takes
/// a turn for them only then. The diagnostics have a clock of their own:
/// a sample a second while a card or the overlay is on show
/// ([`diagnostics_in_view`]).
pub fn stats_in_view(view: &ViewState, sources: &Sources) -> bool {
    view.onboarding.is_none()
        && view.view == View::Settings
        && view.settings_page == SettingsPage::VideoAndSharing
        && sources
            .sessions
            .iter()
            .any(|session| !session.data.shares.is_empty())
}

/// Which of the diagnostics are on show.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DiagnosticsWish {
    /// The card of the stream in the stream view.
    pub stream: bool,
    /// The card of a share of the user, over the tiles of the room.
    pub share: bool,
    /// The overlay.
    pub overlay: bool,
}

impl DiagnosticsWish {
    /// Whether anything of the diagnostics is on show.
    pub const fn any(self) -> bool {
        self.stream || self.share || self.overlay
    }
}

/// Which of the diagnostics are on show: the driver samples the engine
/// for them once a second while any is, and not at all otherwise.
///
/// A card is on show while it is open and its room is what the middle of
/// the window draws. The overlay is on show while "Show overlay" of the
/// App page is on, on every view. Nothing is on show during the first
/// run, or in a window that is in the tray or minimised: nobody reads a
/// number there.
pub fn diagnostics_in_view(view: &ViewState, sources: &Sources) -> DiagnosticsWish {
    if view.onboarding.is_some() || !view.shown {
        return DiagnosticsWish::default();
    }
    let room = front(view, sources)
        .is_some_and(|(party, session)| room_in_view(view, party, &session.data));
    DiagnosticsWish {
        stream: room
            && view
                .stream
                .is_some_and(|shown| shown.diagnostics && !shown.popped_out),
        share: room && view.stream.is_none() && view.share_diagnostics.is_some(),
        overlay: sources.client.settings.app.diagnostics_overlay,
    }
}

#[cfg(test)]
mod tests {
    use parties_core::video::{CameraTarget, ScreenTarget, WindowTarget};
    use parties_core::{SyntheticPattern, SyntheticTarget};

    use super::*;

    fn pick(tab: ShareKind) -> SharePick {
        SharePick::new(tab, &stored::VideoSettings::default())
    }

    fn desktop() -> ShareTargets {
        ShareTargets {
            // As the engine lists them: named, the main one first.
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
                WindowTarget {
                    id: 21,
                    title: "parties, main.rs".to_owned(),
                    process_name: Some("Tern.EXE".to_owned()),
                    process_id: 400,
                },
                WindowTarget {
                    id: 22,
                    title: "Untitled".to_owned(),
                    process_name: None,
                    process_id: 401,
                },
            ],
            cameras: vec![CameraTarget {
                id: "usb#cam".to_owned(),
                name: "Integrated camera".to_owned(),
            }],
            ..ShareTargets::default()
        }
    }

    fn titles(pick: &SharePick) -> Vec<(ShareKind, &str, &str)> {
        pick.targets
            .iter()
            .map(|target| (target.kind, target.title.as_str(), target.detail.as_str()))
            .collect()
    }

    #[test]
    fn a_screen_the_program_may_not_record_is_said_until_it_may() {
        let mut pick = pick(ShareKind::Screen);
        list_targets(
            &mut pick,
            ShareTargets {
                withheld: true,
                ..ShareTargets::default()
            },
        );
        assert!(pick.withheld);
        assert_eq!(pick.selected, None);
        list_targets(&mut pick, desktop());
        assert!(!pick.withheld);
        assert!(pick.selected.is_some());
    }

    #[test]
    fn what_the_engine_lists_is_what_the_dialog_lists() {
        let mut pick = pick(ShareKind::Window);
        list_targets(&mut pick, desktop());
        assert_eq!(
            titles(&pick),
            [
                // By name, with the size, and the main one marked: never
                // the name of a device.
                (ShareKind::Screen, "Screen 1", "3840 \u{d7} 2160, main"),
                (ShareKind::Screen, "Screen 2", "1920 \u{d7} 1080"),
                (ShareKind::Window, "Tern", "parties, main.rs"),
                (ShareKind::Window, "Untitled", ""),
                // The camera of the desk is not among them: it is the
                // camera menu's.
            ]
        );
        // The dialog opened on its windows, and chose the first.
        assert_eq!(pick.tab, ShareKind::Window);
        assert_eq!(
            pick.chosen().map(|target| &target.source),
            Some(&ShareSource::Window {
                id: 21,
                process_id: 400
            })
        );
    }

    #[test]
    fn a_source_keeps_its_number_and_the_choice_when_it_is_listed_again() {
        let mut pick = pick(ShareKind::Window);
        list_targets(&mut pick, desktop());
        let untitled = pick.targets[3].id;
        pick.selected = Some(untitled);

        // The first window closed, and a new one opened in front.
        let mut again = desktop();
        again.windows.remove(0);
        again.windows.insert(
            0,
            WindowTarget {
                id: 30,
                title: "New".to_owned(),
                process_name: Some("new".to_owned()),
                process_id: 9,
            },
        );
        list_targets(&mut pick, again);
        assert_eq!(pick.selected, Some(untitled));
        assert_eq!(
            pick.chosen().map(|target| target.title.as_str()),
            Some("Untitled")
        );
        let ids: Vec<u32> = pick.targets.iter().map(|target| target.id).collect();
        let mut unique = ids.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), ids.len(), "{ids:?}");

        // The chosen window closed: the choice goes to the first one left.
        let mut gone = desktop();
        gone.windows.truncate(1);
        list_targets(&mut pick, gone);
        assert_eq!(
            pick.chosen().map(|target| target.title.as_str()),
            Some("Tern")
        );
    }

    #[test]
    fn a_client_without_windows_opens_on_its_screens_until_the_user_chooses() {
        let patterns = || ShareTargets {
            synthetic: vec![
                SyntheticTarget {
                    name: "Test pattern".to_owned(),
                    pattern: SyntheticPattern {
                        kind: VideoKind::Screen,
                        width: 1280,
                        height: 720,
                        fps: 30,
                        detail: 0,
                    },
                },
                SyntheticTarget {
                    name: "Test pattern (camera)".to_owned(),
                    pattern: SyntheticPattern {
                        kind: VideoKind::Camera,
                        width: 640,
                        height: 360,
                        fps: 30,
                        detail: 0,
                    },
                },
            ],
            ..ShareTargets::default()
        };
        let mut shared = pick(ShareKind::Window);
        list_targets(&mut shared, patterns());
        assert_eq!(shared.tab, ShareKind::Screen);
        // The pattern that stands for a camera is the camera menu's.
        assert_eq!(
            titles(&shared),
            [(ShareKind::Screen, "Test pattern", "1280 \u{d7} 720, 30 fps")]
        );
        assert!(shared.chosen().is_some());

        // A tab the user chose stays, empty or not.
        let mut chosen = pick(ShareKind::Window);
        chosen.tab_chosen = true;
        list_targets(&mut chosen, patterns());
        assert_eq!(chosen.tab, ShareKind::Window);
        assert_eq!(chosen.chosen(), None);
    }

    #[test]
    fn the_camera_menu_lists_the_cameras_and_chooses_the_one_used_last() {
        let two = || ShareTargets {
            cameras: vec![
                CameraTarget {
                    id: "usb#cam".to_owned(),
                    name: "Integrated camera".to_owned(),
                },
                CameraTarget {
                    id: "usb#other".to_owned(),
                    name: "USB\u{7} camera".to_owned(),
                },
            ],
            ..desktop()
        };
        let names = |pick: &CameraPick| -> Vec<String> {
            pick.targets
                .iter()
                .map(|target| target.name.clone())
                .collect()
        };
        // Nothing remembered: the first camera. The screens and the
        // windows of the desk are not cameras.
        let mut pick = CameraPick::default();
        assert!(!pick.listed);
        list_cameras(&mut pick, &two(), None);
        assert!(pick.listed);
        assert_eq!(names(&pick), ["Integrated camera", "USB camera"]);
        assert_eq!(
            pick.chosen().map(|target| &target.source),
            Some(&ShareSource::Camera {
                id: "usb#cam".to_owned()
            })
        );
        // The camera that was used last is the one chosen, by the name
        // the page keeps.
        let mut pick = CameraPick::default();
        list_cameras(&mut pick, &two(), Some("USB camera"));
        assert_eq!(
            pick.chosen().map(|target| target.name.as_str()),
            Some("USB camera")
        );
        // One that is not there any more chooses the first.
        let mut pick = CameraPick::default();
        list_cameras(&mut pick, &two(), Some("Gone camera"));
        assert_eq!(
            pick.chosen().map(|target| target.name.as_str()),
            Some("Integrated camera")
        );

        // Listed again, a camera keeps its number and the choice stays;
        // the remembered one does not take it back.
        let second = pick.targets[1].id;
        pick.selected = Some(second);
        let mut again = two();
        again.cameras.insert(
            0,
            CameraTarget {
                id: "usb#new".to_owned(),
                name: "New camera".to_owned(),
            },
        );
        list_cameras(&mut pick, &again, Some("Integrated camera"));
        assert_eq!(pick.selected, Some(second));
        assert_eq!(
            pick.chosen().map(|target| target.name.as_str()),
            Some("USB camera")
        );
        // The chosen camera was unplugged: the choice goes on.
        again.cameras.truncate(1);
        list_cameras(&mut pick, &again, None);
        assert_eq!(
            pick.chosen().map(|target| target.name.as_str()),
            Some("New camera")
        );

        // A machine without a camera: listed, and empty.
        let mut none = CameraPick::default();
        list_cameras(
            &mut none,
            &ShareTargets {
                cameras: Vec::new(),
                ..desktop()
            },
            Some("Integrated camera"),
        );
        assert!(none.listed && none.targets.is_empty() && none.chosen().is_none());

        // A client without capture devices has a test pattern in place of
        // a camera, and only the one that stands for a camera.
        let mut patterns = CameraPick::default();
        let pattern = |kind| SyntheticTarget {
            name: "Pattern".to_owned(),
            pattern: SyntheticPattern {
                kind,
                width: 640,
                height: 360,
                fps: 30,
                detail: 0,
            },
        };
        list_cameras(
            &mut patterns,
            &ShareTargets {
                synthetic: vec![pattern(VideoKind::Screen), pattern(VideoKind::Camera)],
                ..ShareTargets::default()
            },
            None,
        );
        assert_eq!(patterns.targets.len(), 1);
        assert!(matches!(
            patterns.chosen().map(|target| &target.source),
            Some(ShareSource::Synthetic(pattern)) if pattern.kind == VideoKind::Camera
        ));

        // The list is bounded like the share dialog's.
        let mut many = CameraPick::default();
        list_cameras(
            &mut many,
            &ShareTargets {
                cameras: (0..1000)
                    .map(|id| CameraTarget {
                        id: format!("cam#{id}"),
                        name: "c".repeat(500),
                    })
                    .collect(),
                ..ShareTargets::default()
            },
            None,
        );
        assert_eq!(many.targets.len(), MAX_SHARE_TARGETS);
        assert_eq!(many.targets[0].name.chars().count(), MAX_TARGET_TEXT_CHARS);
    }

    #[test]
    fn the_list_and_its_texts_are_bounded() {
        let mut many = ShareTargets::default();
        for id in 0..1000_u64 {
            many.windows.push(WindowTarget {
                id,
                title: format!("{}\u{7}\n{}", "t".repeat(500), id),
                process_name: Some(format!("{}.exe", "p".repeat(500))),
                process_id: 1,
            });
        }
        let mut pick = pick(ShareKind::Window);
        list_targets(&mut pick, many);
        assert_eq!(pick.targets.len(), MAX_SHARE_TARGETS);
        for target in &pick.targets {
            assert_eq!(target.title.chars().count(), MAX_TARGET_TEXT_CHARS);
            assert_eq!(target.detail.chars().count(), MAX_TARGET_TEXT_CHARS);
            assert!(!target.detail.contains(char::is_control));
        }
    }

    #[test]
    fn the_name_of_a_program_loses_the_ending_of_its_file() {
        assert_eq!(program("Tern.exe"), "Tern");
        assert_eq!(program("TERN.EXE"), "TERN");
        assert_eq!(program("tern"), "tern");
        assert_eq!(program(".exe"), ".exe");
        assert_eq!(program(""), "");
        // A name that is not ASCII is not cut in the middle of a letter.
        assert_eq!(program("\u{44f}\u{44f}\u{44f}"), "\u{44f}\u{44f}\u{44f}");
        assert_eq!(program("\u{44f}.exe"), "\u{44f}");
    }

    #[test]
    fn a_share_starts_with_the_formats_of_the_dialog_and_a_camera_with_the_pages() {
        let mut video = stored::VideoSettings {
            share_bitrate_kbps: 6000,
            ..stored::VideoSettings::default()
        };
        let mut pick = pick(ShareKind::Window);
        pick.scale = stored::ShareScale::Half;
        pick.share_rate = stored::FrameRate::Fps30;
        pick.codec = stored::CodecChoice::H264;
        pick.audio = false;
        assert_eq!(
            share_settings(&pick, &video),
            ShareSettings {
                scale: Scale::Half,
                max_height: None,
                fps: 30,
                bitrate_bps: 6_000_000,
                codec: Codec::H264,
                audio: false,
            }
        );
        // A camera has the two formats and the codec of the page: the
        // dialog of a screen says nothing about it.
        video.camera_resolution = stored::CameraResolution::P1080;
        video.camera_frame_rate = stored::FrameRate::Fps15;
        video.codec = stored::CodecChoice::Automatic;
        video.share_audio = true;
        assert_eq!(
            camera_settings(&video),
            ShareSettings {
                scale: Scale::Full,
                max_height: Some(1080),
                fps: 15,
                bitrate_bps: ShareSettings::camera().bitrate_bps,
                codec: Codec::Av1,
                // A camera is shared without sound, whatever the switch
                // of the page says.
                audio: false,
            }
        );
        // A bitrate on record that is out of range is brought into it.
        video.share_bitrate_kbps = u32::MAX;
        assert_eq!(share_settings(&pick, &video).bitrate_bps, MAX_SHARE_BITRATE);
    }
}
