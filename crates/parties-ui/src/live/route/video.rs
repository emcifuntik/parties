//! Video: what its commands ask of the engine, what the window does about
//! the answers, and what follows the room without a command.
//!
//! # Sharing
//!
//! A row of the Stream menu stops a share that runs, and asks what to share
//! otherwise: the share dialog opens and the engine is asked what there is
//! ([`Effect::ListShareTargets`]). The dialog starts from the formats of the
//! Video and sharing page; what is chosen in it is this share's own. "Share"
//! hands the chosen source and those settings to the engine
//! ([`Effect::Share`]). While a share runs, a change of the page changes
//! the share ([`settings_changed`]): only what was changed, so that what the
//! dialog chose otherwise stays.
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
//! # Pictures
//!
//! Which streams the window draws pictures of right now is said here too
//! ([`shown_streams`]): the stream on show, or the user's own shares on
//! their tiles, and only while the room is in view. The driver copies
//! pictures for those and for no other.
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

use parties_core::video::{Codec, MAX_SHARE_BITRATE, Scale};
use parties_core::{
    ShareKind as VideoKind, SharePhase, ShareSettings, ShareSource, ShareTargets, WatchState,
};
use parties_store::settings as stored;

use super::super::effect::{Effect, ShareChange, ShownStream, StreamKey};
use super::super::limits::{MAX_SHARE_TARGETS, MAX_SHOWN_STREAMS, MAX_TARGET_TEXT_CHARS};
use super::super::source::{PartyData, Sources};
use super::super::view::{SharePick, ShareTarget, StreamOnShow, ViewState};
use super::front;
use crate::commands::Command;
use crate::model::{CenterView, PartyId, SettingsPage, ShareKind, StreamSource, UserId, View};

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

/// The settings a share starts with: the formats of the dialog, and the
/// bitrate of the Video and sharing page. A camera has the engine's own
/// bitrate and no sound.
pub(super) fn share_settings(
    pick: &SharePick,
    video: &stored::VideoSettings,
    kind: VideoKind,
) -> ShareSettings {
    match kind {
        VideoKind::Screen => ShareSettings {
            scale: scale(pick.scale),
            max_height: None,
            fps: pick.share_rate.fps(),
            bitrate_bps: share_bitrate(video),
            codec: codec(pick.codec),
            audio: pick.audio,
        },
        VideoKind::Camera => ShareSettings {
            max_height: Some(pick.camera_resolution.height()),
            fps: pick.camera_rate.fps(),
            codec: codec(pick.codec),
            ..ShareSettings::camera()
        },
    }
}

/// What the Video and sharing page changed, as changes of the shares that
/// run. `before` is the page before the turn; the sources hold it as it is
/// now.
pub fn settings_changed(before: &stored::VideoSettings, sources: &Sources) -> Vec<Effect> {
    let after = &sources.client.settings.video;
    if before == after {
        return Vec::new();
    }
    let mut effects = Vec::new();
    for session in &sources.sessions {
        for share in session.data.shares.values() {
            let mut change = ShareChange::default();
            match share.kind {
                VideoKind::Screen => {
                    if before.share_scale != after.share_scale {
                        change.scale = Some(scale(after.share_scale));
                    }
                    if before.share_frame_rate != after.share_frame_rate {
                        change.fps = Some(after.share_frame_rate.fps());
                    }
                    if before.share_bitrate_kbps != after.share_bitrate_kbps {
                        change.bitrate_bps = Some(share_bitrate(after));
                    }
                    // The sound of a screen follows its switch while the
                    // share runs: the engine starts or stops the capture.
                    if before.share_audio != after.share_audio {
                        change.audio = Some(after.share_audio);
                    }
                }
                VideoKind::Camera => {
                    if before.camera_resolution != after.camera_resolution {
                        change.max_height = Some(after.camera_resolution.height());
                    }
                    if before.camera_frame_rate != after.camera_frame_rate {
                        change.fps = Some(after.camera_frame_rate.fps());
                    }
                }
            }
            if before.codec != after.codec {
                change.codec = Some(codec(after.codec));
            }
            if !change.is_empty() {
                effects.push(Effect::UpdateShare {
                    session: session.key,
                    kind: share.kind,
                    change,
                });
            }
        }
    }
    effects
}

/// A text of the system, or of another program, as the share dialog keeps
/// it: without control characters, and no longer than a line of the
/// dialog shows.
fn shown(text: &str) -> String {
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
    let main = if main { ", main" } else { "" };
    format!("{width} \u{d7} {height}{main}")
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
    for camera in targets.cameras {
        add(
            ShareKind::Camera,
            &camera.name,
            String::new(),
            ShareSource::Camera { id: camera.id },
        );
    }
    // A client without capture devices lists test patterns: one to share
    // as a screen, one as a camera.
    for target in targets.synthetic {
        let pattern = target.pattern;
        add(
            match pattern.kind {
                VideoKind::Screen => ShareKind::Screen,
                VideoKind::Camera => ShareKind::Camera,
            },
            &target.name,
            format!(
                "{} \u{d7} {}, {} fps",
                pattern.width, pattern.height, pattern.fps
            ),
            ShareSource::Synthetic(pattern),
        );
    }
    pick.targets = listed;
    pick.last_id = last_id;
    // Until the user chose a tab, a screen share that has no screen to
    // list shows the windows instead of an empty grid (and the other way
    // around): never while its own tab has something, so a list that
    // arrives after the dialog opened does not take the tab away.
    if !pick.tab_chosen && pick.listed().next().is_none() {
        let other = match pick.tab {
            ShareKind::Window => Some(ShareKind::Screen),
            ShareKind::Screen => Some(ShareKind::Window),
            ShareKind::Camera => None,
        };
        if let Some(other) = other
            && pick.targets.iter().any(|target| target.kind == other)
        {
            pick.tab = other;
        }
    }
    if pick.chosen().is_none() {
        pick.selected = pick.first_listed();
    }
}

/// The engine listed what can be shared.
pub(super) fn listed(view: &mut ViewState, targets: ShareTargets) {
    if let Some(pick) = &mut view.share {
        list_targets(pick, targets);
    }
}

/// The row of the Stream menu for `source`: stop it when it is shared,
/// else ask what to share.
fn choose_share(view: &mut ViewState, sources: &Sources, source: StreamSource) -> Vec<Effect> {
    let Some((_, session)) = front(view, sources) else {
        return Vec::new();
    };
    // Streams go to a voice room; outside one there is nothing to start.
    if !session.data.in_room() {
        return Vec::new();
    }
    // The dialog opens on what the row names: "Screen" on the screens,
    // with the main one chosen once they are listed, "Camera" on the
    // cameras. The windows are one tab away.
    let (kind, tab) = match source {
        StreamSource::Screen => (VideoKind::Screen, ShareKind::Screen),
        StreamSource::Camera => (VideoKind::Camera, ShareKind::Camera),
        // Nothing sends music yet.
        StreamSource::Music => return Vec::new(),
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
    view.share = Some(SharePick::new(tab, &sources.client.settings.video));
    vec![Effect::ListShareTargets]
}

/// "Share": the chosen source goes into the room, as the dialog says.
fn start_sharing(view: &mut ViewState, sources: &Sources, now_ms: i64) -> Vec<Effect> {
    let Some(pick) = &view.share else {
        return Vec::new();
    };
    let Some((_, session)) = front(view, sources) else {
        return Vec::new();
    };
    // Nothing is chosen: the dialog stays.
    let Some(target) = pick.chosen() else {
        return Vec::new();
    };
    let source = target.source.clone();
    let kind = source.kind();
    // The dialog of a screen also lists the cameras, and the other way
    // around: what is shared already is not started a second time.
    if session.data.shares.contains(kind) {
        view.failed(
            match kind {
                VideoKind::Screen => "You are sharing your screen already.",
                VideoKind::Camera => "Your camera is on already.",
            },
            now_ms,
        );
        return Vec::new();
    }
    let settings = share_settings(pick, &sources.client.settings.video, kind);
    view.share = None;
    vec![Effect::Share {
        session: session.key,
        source,
        settings,
    }]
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
            if view.stream.map(|shown| (shown.owner, shown.kind)) != Some((owner, kind)) {
                // Another stream comes on show as the one before was: in
                // the window, or on the whole screen.
                let fullscreen = view.stream.is_some_and(|shown| shown.fullscreen);
                view.stream = Some(StreamOnShow {
                    fullscreen,
                    ..StreamOnShow::new(owner, kind)
                });
            }
            Vec::new()
        }
        Command::SetStreamFullscreen(on) => {
            let on_show = front(view, sources)
                .is_some_and(|(party, session)| room_on_show(view, party, &session.data));
            if let Some(shown) = &mut view.stream {
                // Only a stream the window draws can fill the screen.
                shown.fullscreen = on && on_show;
                if shown.fullscreen {
                    view.close_menus();
                }
            }
            Vec::new()
        }
        Command::SetStreamDiagnostics(open) => {
            if let Some(shown) = &mut view.stream {
                shown.diagnostics = open;
            }
            Vec::new()
        }
        Command::SetStreamMuted(muted) => {
            // The sound of the stream on show, for this user alone. Only
            // a stream that has sound the user hears can be muted: not a
            // camera, and not the user's own share.
            let Some((shown, (_, session))) = view.stream.zip(front(view, sources)) else {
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
    let (shown, volume, (_, session)) = match (view.stream, slider, front(view, sources)) {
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
/// it into the room the user is in, and the share dialog when there is no
/// room to share into. A session that lost its connection is in no room:
/// after a reconnect it watches nothing until asked again. The whole
/// screen is given back when the room is no longer what the middle of the
/// window draws: the stream stays on show, in the window.
pub fn stream_upkeep(view: &mut ViewState, sources: &Sources) {
    let front = front(view, sources);
    let room = front
        .map(|(_, session)| &session.data)
        .filter(|data| data.in_room());
    let on_show = front.is_some_and(|(party, session)| room_on_show(view, party, &session.data));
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
    if room.is_none() {
        view.share = None;
    }
}

/// What a kind of stream of the window is to the engine; `None` for
/// music, which is no video.
const fn video_kind(source: StreamSource) -> Option<VideoKind> {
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
    let (_, session) = front(view, sources)?;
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
pub fn wanted_stream(view: &ViewState, sources: &Sources) -> Option<StreamKey> {
    let (party, session) = front(view, sources)?;
    if !room_in_view(view, party, &session.data) {
        return None;
    }
    stream_on_show(view, sources)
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
    view.stream.is_some_and(|shown| shown.fullscreen)
        && front(view, sources)
            .is_some_and(|(party, session)| room_on_show(view, party, &session.data))
}

/// The streams the window draws pictures of right now, at most
/// [`MAX_SHOWN_STREAMS`]: the stream on show, or without one the user's
/// own shares on their tiles. None while the room is not in view: a
/// picture nobody sees is not copied.
pub fn shown_streams(view: &ViewState, sources: &Sources) -> Vec<ShownStream> {
    let Some((party, session)) = front(view, sources) else {
        return Vec::new();
    };
    let data = &session.data;
    if !room_in_view(view, party, data) {
        return Vec::new();
    }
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
        return data
            .stream(on_show.owner, on_show.kind)
            // A stream of another member has pictures once it is asked
            // for; the user's own once it is live.
            .filter(|stream| stream.own || stream.watch != WatchState::NotWatching)
            .map(|stream| shown(stream.track_id, stream.user_id, stream.kind, stream.own))
            .into_iter()
            .collect();
    }
    data.shares
        .values()
        .filter(|share| share.phase == SharePhase::Live)
        .filter_map(|share| Some(shown(share.track_id?, data.user_id, share.kind, true)))
        .take(MAX_SHOWN_STREAMS)
        .collect()
}

/// Whether the statistics of the video are on show: the diagnostics card
/// of the stream is open, or the Video and sharing page names the encoder
/// of a share that runs. The engine publishes them twice a second; the
/// window takes a turn for them only then.
pub fn stats_in_view(view: &ViewState, sources: &Sources) -> bool {
    if view.onboarding.is_some() {
        return false;
    }
    let card = view.stream.is_some_and(|shown| shown.diagnostics)
        && front(view, sources)
            .is_some_and(|(party, session)| room_in_view(view, party, &session.data));
    let page = view.view == View::Settings
        && view.settings_page == SettingsPage::VideoAndSharing
        && sources
            .sessions
            .iter()
            .any(|session| !session.data.shares.is_empty());
    card || page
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
            synthetic: Vec::new(),
        }
    }

    fn titles(pick: &SharePick) -> Vec<(ShareKind, &str, &str)> {
        pick.targets
            .iter()
            .map(|target| (target.kind, target.title.as_str(), target.detail.as_str()))
            .collect()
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
                (ShareKind::Camera, "Integrated camera", ""),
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
        assert_eq!(
            titles(&shared),
            [
                (ShareKind::Screen, "Test pattern", "1280 \u{d7} 720, 30 fps"),
                (
                    ShareKind::Camera,
                    "Test pattern (camera)",
                    "640 \u{d7} 360, 30 fps"
                ),
            ]
        );
        assert!(shared.chosen().is_some());

        // A tab the user chose stays, empty or not.
        let mut chosen = pick(ShareKind::Window);
        chosen.tab_chosen = true;
        list_targets(&mut chosen, patterns());
        assert_eq!(chosen.tab, ShareKind::Window);
        assert_eq!(chosen.chosen(), None);
        // A camera has no other tab to go to.
        let mut camera = pick(ShareKind::Camera);
        list_targets(&mut camera, desktop());
        assert_eq!(camera.tab, ShareKind::Camera);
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
    fn a_share_starts_with_the_formats_of_the_dialog() {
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
            share_settings(&pick, &video, VideoKind::Screen),
            ShareSettings {
                scale: Scale::Half,
                max_height: None,
                fps: 30,
                bitrate_bps: 6_000_000,
                codec: Codec::H264,
                audio: false,
            }
        );
        pick.camera_resolution = stored::CameraResolution::P1080;
        pick.camera_rate = stored::FrameRate::Fps15;
        pick.codec = stored::CodecChoice::Automatic;
        pick.audio = true;
        assert_eq!(
            share_settings(&pick, &video, VideoKind::Camera),
            ShareSettings {
                scale: Scale::Full,
                max_height: Some(1080),
                fps: 15,
                bitrate_bps: ShareSettings::camera().bitrate_bps,
                codec: Codec::Av1,
                // A camera is shared without sound, whatever the switch
                // of the dialog says.
                audio: false,
            }
        );
        // A bitrate on record that is out of range is brought into it.
        video.share_bitrate_kbps = u32::MAX;
        assert_eq!(
            share_settings(&pick, &video, VideoKind::Screen).bitrate_bps,
            MAX_SHARE_BITRATE
        );
    }
}
