//! Video as the window shows it: what is shared into a room, the stream on
//! show with its numbers, the share dialog and the camera menu.
//!
//! The pictures themselves are not here: a frame is not state. They reach
//! the screen on their own way (`super::super::video`).

use parties_core::video::Codec;
use parties_core::{ShareKind as VideoKind, SharePhase, VideoStream};
use parties_proto::v2::{self, TrackKind, VideoCodec};
use parties_store::settings as stored;

use super::super::limits::MAX_ROOM_MUSIC;
use super::super::lists;
use super::super::source::{AudioData, PartyData, SessionKey, Sources};
use super::super::text;
use super::super::view::{SharePick, ViewState};
use super::share_note::share_note;
use crate::model::{
    CameraChoice, CameraInset, CameraMenu, CodecChoice, MusicChoice, MusicHeard, MusicMenu,
    RoomStream, ShareKind, SharePicker, ShareSource, StreamSource, StreamStats, StreamView,
    Streams, UserId, VideoSettings,
};
use crate::msg;

/// What stands where a number does not apply: the decode time of the
/// user's own stream, which nothing decodes.
const NOT_APPLICABLE: &str = "\u{2014}";

/// What a kind of video is to the window.
pub(in crate::live) const fn stream_source(kind: VideoKind) -> StreamSource {
    match kind {
        VideoKind::Screen => StreamSource::Screen,
        VideoKind::Camera => StreamSource::Camera,
    }
}

/// What a kind of track is to the window; `None` for a microphone and for
/// the sound of a screen, which are not streams of their own.
fn track_source(kind: i32) -> Option<StreamSource> {
    match TrackKind::try_from(kind) {
        Ok(TrackKind::Screen) => Some(StreamSource::Screen),
        Ok(TrackKind::Camera) => Some(StreamSource::Camera),
        Ok(TrackKind::AuxAudio) => Some(StreamSource::Music),
        _ => None,
    }
}

/// "1440p, AV1", from what a track says about itself.
fn track_quality(track: &v2::Track) -> String {
    let codec = match VideoCodec::try_from(track.codec) {
        Ok(VideoCodec::Av1) => "AV1",
        Ok(VideoCodec::H265) => "H.265",
        Ok(VideoCodec::H264) => "H.264",
        _ => "",
    };
    match (track.height, codec) {
        (0, codec) => codec.to_owned(),
        (height, "") => format!("{height}p"),
        (height, codec) => format!("{height}p, {codec}"),
    }
}

/// "720p, H.264" once the publisher has said what it sends; "Starting"
/// until then. The wire announces no frame rate.
fn stream_quality(stream: &VideoStream) -> String {
    match (stream.live, stream.codec) {
        (false, _) => msg::stream_starting().to_owned(),
        (true, Some(codec)) => format!("{}p, {}", stream.height, text::codec_name(codec)),
        (true, None) => format!("{}p", stream.height),
    }
}

/// What is shared into a room.
///
/// The room the user is in lists the streams the session mirrors: who
/// shares what, what was announced, and for the user's own streams how
/// many watch. Every other room lists what the tracks of the party say,
/// which is who shares what. Music is a track and no video stream: it
/// comes from the tracks in both.
pub(super) fn room_streams(data: &PartyData, room: u64) -> Vec<RoomStream> {
    let mut streams: Vec<RoomStream> = Vec::new();
    let own_room = data.own_room() == Some(room);
    if own_room {
        for stream in data.room_streams() {
            let (owner, source) = (UserId(stream.user_id), stream_source(stream.kind));
            // The window knows a stream by who shares it and what it is:
            // a second session of a member with the same kind is the same
            // tile.
            if streams
                .iter()
                .any(|listed| listed.owner == owner && listed.source == source)
            {
                continue;
            }
            let still = data.video.stills.get(&stream.track_id);
            streams.push(RoomStream {
                owner,
                source,
                quality: stream_quality(stream),
                // The party tells only the publisher who watches.
                watching: stream.viewers,
                // And only the publisher knows what holds its stream.
                note: if stream.own {
                    share_note(data, stream.kind)
                } else {
                    String::new()
                },
                // A screen or a window that is shared with its sound.
                sound: stream.audio_track.is_some(),
                // The live picture of a stream is not state: it is a
                // surface of the view model. This is the still its owner
                // sends for those who do not watch, once the engine has
                // it: fetched for the tile, or made of a share of ours.
                preview: still.map(|still| still.picture.clone()),
                preview_before: still.and_then(|still| still.before.clone()),
            });
        }
    }
    for track in data.tracks.values() {
        let Some(source) = track_source(track.kind) else {
            continue;
        };
        if track.channel_id != room
            || (own_room && source != StreamSource::Music)
            || streams
                .iter()
                .any(|stream| stream.owner == UserId(track.user_id) && stream.source == source)
        {
            continue;
        }
        streams.push(RoomStream {
            owner: UserId(track.user_id),
            source,
            quality: track_quality(track),
            watching: None,
            note: String::new(),
            // The sound of a screen is a track linked to the screen's.
            sound: data.tracks.values().any(|sound| {
                sound.kind == TrackKind::ScreenAudio as i32 && sound.linked_track_id == track.id
            }),
            preview: None,
            preview_before: None,
        });
    }
    streams
}

/// Which of the user's sources are shared: a share counts from the moment
/// it was asked for, so that a second press stops it, and so does music.
/// A track of music of this connection counts too.
pub(super) fn own_streams(data: &PartyData) -> Streams {
    let mut streams = Streams::default();
    for share in data.shares.values() {
        streams.set(stream_source(share.kind), true);
    }
    if data.music.is_some() {
        streams.set(StreamSource::Music, true);
    }
    for track in data.tracks.values() {
        if track.session_id == data.server_session_id
            && track_source(track.kind) == Some(StreamSource::Music)
        {
            streams.set(StreamSource::Music, true);
        }
    }
    streams
}

/// "2 freezes in the last 5 min"; empty when there were none.
fn freezes_text(freezes: u32) -> String {
    match freezes {
        0 => String::new(),
        freezes => msg::freezes_last_minutes(freezes),
    }
}

/// The round-trip time of the session's connection.
fn round_trip(data: &PartyData) -> String {
    data.latency_ms()
        .map_or_else(|| NOT_APPLICABLE.to_owned(), msg::common_milliseconds)
}

/// The numbers of the diagnostics card for a stream of the room.
///
/// A watched stream shows what its receive pipeline measured; the loss is
/// the session's: of the frames the party began to send for the streams it
/// watches, the share that did not arrive whole. The user's own stream
/// shows what its send pipeline measured, and no decode time: nothing
/// decodes it.
fn stream_stats(data: &PartyData, stream: &VideoStream) -> StreamStats {
    let video = &data.video;
    if stream.own {
        let sent = video.diagnostics.sent(stream.kind);
        let stats = sent.map(|sent| sent.stats).unwrap_or_default();
        return StreamStats {
            fps: whole(stats.fps_sent),
            bitrate: text::bitrate(stats.bitrate_sent_bps),
            jitter: NOT_APPLICABLE.to_owned(),
            loss: text::percent(stats.controller.loss_ratio),
            decode: NOT_APPLICABLE.to_owned(),
            rtt: match stats.controller.rtt_us {
                0 => round_trip(data),
                micros => text::whole_millis(i64::from(micros)),
            },
            sync: String::new(),
            freezes: String::new(),
        };
    }
    let stats = video
        .diagnostics
        .watched(stream.track_id)
        .map(|watched| watched.stats)
        .unwrap_or_default();
    let counters = &video.diagnostics.counters;
    let begun = counters
        .frames_received
        .saturating_add(counters.frames_aborted);
    let lost = if begun == 0 {
        0.0
    } else {
        counters.frames_aborted as f64 / begun as f64
    };
    let recent = video
        .recent_freezes
        .get(&stream.track_id)
        .copied()
        .unwrap_or(0);
    StreamStats {
        fps: whole(stats.fps_decoded),
        bitrate: text::bitrate(stats.bitrate_received_bps),
        jitter: text::whole_millis(stats.router.playout_delay_us),
        loss: text::percent(lost),
        // "8.4 ms · NVDEC": which decoder, so that a trial sees at a
        // glance whether the graphics card decodes.
        decode: match stats.decoder {
            Some(decoder) => format!(
                "{} \u{b7} {}",
                text::fine_millis(stats.decode_mean_us),
                decoder.backend.name()
            ),
            None => text::fine_millis(stats.decode_mean_us),
        },
        rtt: round_trip(data),
        // Only while the pictures are timed by the sound: how long after
        // it they come ("+"), or before it ("-").
        sync: if stats.sound.following {
            text::signed_millis(stats.sound.offset_us)
        } else {
            String::new()
        },
        // A freeze that has not ended is not counted yet, and is one.
        freezes: freezes_text(recent.saturating_add(u32::from(stats.frozen))),
    }
}

/// A rate as a whole number.
fn whole(rate: f64) -> u32 {
    if rate.is_finite() {
        rate.round().clamp(0.0, f64::from(u32::MAX)) as u32
    } else {
        0
    }
}

/// The stream on show: the one the user opened, while its owner still
/// shares into the room the user is in. `heard` is how the user hears the
/// stream of that member: its volume and its mute.
pub(super) fn stream_view(
    data: &PartyData,
    view: &ViewState,
    heard: parties_core::UserAudio,
) -> Option<StreamView> {
    let shown = view.stream?;
    if !data.in_room() {
        return None;
    }
    let stream = data.stream(shown.owner, shown.kind)?;
    Some(StreamView {
        owner: UserId(stream.user_id),
        source: stream_source(stream.kind),
        // How loud the sound of this member's stream is, and whether it
        // is muted, is the engine's: it is heard as it is shown.
        volume: super::volume_percent(heard.volume),
        has_sound: super::super::route::heard(stream),
        muted: heard.muted,
        diagnostics_open: shown.diagnostics && !shown.popped_out,
        fullscreen: shown.fullscreen && !shown.popped_out,
        problem: stream_problem(data, stream),
        // The camera of the same member, while they share both: a small
        // picture in the corner the user last let one go in.
        camera: super::super::route::camera_on_show(view, data).map(|_| CameraInset {
            hidden: shown.camera_hidden,
            corner: view.camera_corner,
        }),
        popped_out: shown.popped_out,
        stats: stream_stats(data, stream),
    })
}

/// Why a watched stream has no picture right now, in one quiet line that
/// stands in its place; empty while nothing is wrong.
///
/// One thing can be: no decoder of the stream's codec can be made on this
/// machine (`WatchedStream::cannot_be_shown`: an H.265 stream after the
/// hardware decoder was lost). The engine then stops telling the room that
/// it decodes the codec, and the one who shares switches within a second
/// or two; the first keyframe of the new codec ends it. The user's own
/// stream is not decoded and has no such line.
pub(in crate::live) fn stream_problem(data: &PartyData, stream: &VideoStream) -> String {
    if stream.own {
        return String::new();
    }
    data.video
        .diagnostics
        .watched(stream.track_id)
        .and_then(parties_core::WatchedStream::cannot_be_shown)
        .map_or_else(String::new, text::cannot_decode)
}

/// The codec choice as the window names it.
pub(in crate::live) const fn codec_choice(codec: stored::CodecChoice) -> CodecChoice {
    match codec {
        stored::CodecChoice::Automatic => CodecChoice::Automatic,
        stored::CodecChoice::Av1 => CodecChoice::Av1,
        stored::CodecChoice::H265 => CodecChoice::H265,
        stored::CodecChoice::H264 => CodecChoice::H264,
    }
}

/// What the format lists of the share dialog show: the size and the frame
/// rate of the screen or window that will be shared.
pub(in crate::live) fn picker_resolution(pick: &SharePick) -> String {
    lists::share_scale_label(pick.scale).to_owned()
}

/// See [`picker_resolution`].
fn picker_frame_rate(pick: &SharePick) -> String {
    lists::frame_rate_label(pick.share_rate)
}

/// The share dialog, while it is open and the user is in a room to share
/// into.
pub(super) fn share_picker(data: &PartyData, room: &str, view: &ViewState) -> Option<SharePicker> {
    let pick = view.share.as_ref()?;
    if !data.in_room() {
        return None;
    }
    Some(SharePicker {
        room: room.to_owned(),
        tab: pick.tab,
        sources: pick
            .targets
            .iter()
            .map(|target| ShareSource {
                id: target.id,
                kind: target.kind,
                title: target.title.clone(),
                detail: target.detail.clone(),
                // The engine has no picture of what is not shared yet.
                preview: None,
            })
            .collect(),
        withheld: pick.withheld,
        selected: pick.selected,
        resolution: picker_resolution(pick),
        frame_rate: picker_frame_rate(pick),
        codec: codec_choice(pick.codec).label().to_owned(),
        share_audio: pick.audio,
        // The engine has one scope for each kind of source, the sound of
        // what is shared: of everything the computer plays but this
        // client for a screen, of its application for a window, always.
        // There is nothing to choose, so the line says which and is no
        // list.
        audio_scope: match pick.tab {
            ShareKind::Screen => msg::share_sound_everything(),
            ShareKind::Window => msg::share_sound_window(),
        }
        .to_owned(),
        audio_scope_fixed: true,
    })
}

/// What the music menu calls everything the computer plays.
pub(in crate::live) fn music_of_the_system() -> &'static str {
    msg::music_everything()
}

/// What the music menu calls an application whose name the system did
/// not give.
fn music_unnamed() -> String {
    msg::music_unnamed().to_owned()
}

/// The music menu, while it is open and the user is in a room for the
/// music to go into.
pub(super) fn music_menu(data: &PartyData, room: &str, view: &ViewState) -> Option<MusicMenu> {
    let pick = view.music.as_ref()?;
    if !data.in_room() {
        return None;
    }
    Some(MusicMenu {
        room: room.to_owned(),
        sources: pick
            .targets
            .iter()
            .map(|target| {
                let system = target.source == parties_core::MusicSource::System;
                MusicChoice {
                    id: target.id,
                    name: if system {
                        music_of_the_system().to_owned()
                    } else if target.name.is_empty() {
                        music_unnamed()
                    } else {
                        target.name.clone()
                    },
                    system,
                }
            })
            .collect(),
        looking: !pick.listed,
        selected: pick.selected,
    })
}

/// How the user hears the music each of the others shares into the room
/// the user is in: one row for each member who shares music there, in the
/// order of their ids. At most [`MAX_ROOM_MUSIC`].
pub(super) fn music_heard(
    data: &PartyData,
    audio: &AudioData,
    session: SessionKey,
) -> Vec<MusicHeard> {
    let Some(room) = data.own_room() else {
        return Vec::new();
    };
    let mut heard: Vec<MusicHeard> = Vec::new();
    for track in data.tracks.values() {
        if heard.len() >= MAX_ROOM_MUSIC {
            break;
        }
        if track.kind != TrackKind::AuxAudio as i32
            || track.channel_id != room
            || track.user_id == data.user_id
            || heard.iter().any(|row| row.owner == UserId(track.user_id))
        {
            continue;
        }
        let set = audio.music(session, track.user_id);
        heard.push(MusicHeard {
            owner: UserId(track.user_id),
            volume: super::volume_percent(set.volume),
            muted: set.muted,
        });
    }
    heard.sort_by_key(|row| row.owner.0);
    heard
}

/// The camera menu, while it is open and the user is in a room for the
/// camera to go into. Its two formats are the ones of the Video and
/// sharing page (`video`), which a choice in the menu changes.
pub(super) fn camera_menu(
    data: &PartyData,
    room: &str,
    view: &ViewState,
    video: &stored::VideoSettings,
) -> Option<CameraMenu> {
    let pick = view.camera.as_ref()?;
    if !data.in_room() {
        return None;
    }
    Some(CameraMenu {
        room: room.to_owned(),
        cameras: pick
            .targets
            .iter()
            .map(|target| CameraChoice {
                id: target.id,
                name: target.name.clone(),
            })
            .collect(),
        looking: !pick.listed,
        selected: pick.selected,
        resolution: lists::camera_resolution_label(video.camera_resolution),
        frame_rate: lists::frame_rate_label(video.camera_frame_rate),
    })
}

/// The encoder the Video and sharing page names.
///
/// While a share runs, its encoder: "OpenH264, software". Otherwise the
/// one a share with the chosen codec gets on this machine, as the engine
/// found it when the client started
/// ([`text::probed_encoder`](super::super::text::probed_encoder)); while
/// the engine still looks, and on a machine that encodes nothing, the
/// page says so.
pub(super) fn encoder(sources: &Sources) -> String {
    let running = sources
        .sessions
        .iter()
        .filter(|session| {
            session
                .data
                .shares
                .values()
                .any(|share| share.phase == SharePhase::Live)
        })
        .flat_map(|session| &session.data.video.diagnostics.sent)
        .find_map(|sent| {
            let encoder = sent.stats.encoder?;
            Some(text::encoder(encoder.backend, None, sent.hardware()))
        });
    if let Some(running) = running {
        return running;
    }
    let Some(survey) = &sources.encoders else {
        return VideoSettings::looking_for_encoder().to_owned();
    };
    let choice = codec_choice(sources.client.settings.video.codec);
    // "Automatic" asks for the best codec there is, as a share does.
    let wanted = match choice {
        CodecChoice::Automatic | CodecChoice::Av1 => Codec::Av1,
        CodecChoice::H265 => Codec::H265,
        CodecChoice::H264 => Codec::H264,
    };
    survey.preferring(wanted).map_or_else(
        || VideoSettings::no_encoder().to_owned(),
        |probed| text::probed_encoder(choice == CodecChoice::Automatic, probed),
    )
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use parties_core::video::{ReceiveStats, SendStats};
    use parties_core::{SentStream, VideoCounters, VideoDiagnostics, WatchState, WatchedStream};

    use super::super::super::source::{Sources, Still, VideoData};
    use super::super::super::testing::{
        JONAS, LOBBY, ME, NOW, data, in_lobby, one_party, share, stream, voice_state,
    };
    use super::super::super::view::StreamOnShow;
    use super::super::project;
    use super::*;
    use crate::model::{PartyId, RoomActivity, View};

    /// The window on the party with the id 1.
    fn on_party() -> ViewState {
        let mut view = ViewState::new(true, "Mila");
        view.front = Some(1);
        view.view = View::Party(PartyId(1));
        view
    }

    #[test]
    fn the_room_the_user_is_in_lists_the_streams_the_session_mirrors() {
        let mut sources = one_party();
        let mut starting = stream(9, 11, VideoKind::Camera);
        starting.live = false;
        starting.codec = None;
        (starting.width, starting.height) = (0, 0);
        in_lobby(
            data(&mut sources),
            vec![(VideoKind::Screen, 3)],
            vec![
                // Out of order, and Jonas with a camera and a screen.
                stream(8, JONAS, VideoKind::Camera),
                starting,
                stream(12, JONAS, VideoKind::Screen),
            ],
        );
        // Three people watch the user's screen.
        let party = data(&mut sources);
        party.streams = party
            .streams
            .values()
            .map(|row| {
                let mut row = VideoStream::clone(row);
                if row.own {
                    row.viewers = Some(3);
                }
                (row.track_id, row)
            })
            .collect();

        let state = project(&sources, &on_party(), NOW);
        let room = &state.voice_rooms[0];
        let listed: Vec<_> = room
            .streams
            .iter()
            .map(|stream| {
                (
                    stream.owner.0,
                    stream.source,
                    stream.quality.as_str(),
                    stream.watching,
                )
            })
            .collect();
        assert_eq!(
            listed,
            [
                // By who shares, a screen before a camera.
                // The party tells only the one who shares who watches:
                // the streams of the others have no number.
                (ME, StreamSource::Screen, "720p, H.264", Some(3)),
                (JONAS, StreamSource::Screen, "720p, H.264", None),
                (JONAS, StreamSource::Camera, "720p, H.264", None),
                (11, StreamSource::Camera, "Starting", None),
            ]
        );
        // No still was fetched for any of them.
        assert!(room.streams.iter().all(|stream| stream.preview.is_none()));

        // The stills the engine holds are the pictures of their tiles, and
        // of no other: Jonas's screen (12) has one, and the one from
        // before it; his camera (8) has its first.
        let picture = |text: &'static str| crate::model::Picture::from_bytes(text.as_bytes());
        let (older, newer, first) = (picture("older"), picture("newer"), picture("first"));
        data(&mut sources).video.stills = Arc::new(
            [
                (
                    12,
                    Still {
                        picture: newer.clone(),
                        before: Some(older.clone()),
                    },
                ),
                (
                    8,
                    Still {
                        picture: first.clone(),
                        before: None,
                    },
                ),
            ]
            .into_iter()
            .collect(),
        );
        let state = project(&sources, &on_party(), NOW);
        let previews: Vec<_> = state.voice_rooms[0]
            .streams
            .iter()
            .map(|stream| {
                (
                    stream.owner.0,
                    stream.source,
                    stream.preview.clone(),
                    stream.preview_before.clone(),
                )
            })
            .collect();
        assert_eq!(
            previews,
            [
                (ME, StreamSource::Screen, None, None),
                (JONAS, StreamSource::Screen, Some(newer), Some(older)),
                (JONAS, StreamSource::Camera, Some(first), None),
                (11, StreamSource::Camera, None, None),
            ]
        );
        // The user's own row of the Stream menu is lit, and whoever shares
        // a screen is marked in the channel list.
        assert!(state.me.streams.screen && !state.me.streams.camera);
        let jonas = room
            .members
            .iter()
            .find(|member| member.user.0 == JONAS)
            .expect("Jonas is in the room");
        assert_eq!(jonas.activity, RoomActivity::SharingScreen);
    }

    #[test]
    fn another_room_lists_what_the_tracks_say() {
        let mut sources = one_party();
        let party = data(&mut sources);
        party.voice_states = [(71, voice_state(71, JONAS, LOBBY))].into_iter().collect();
        party.tracks = [(
            5,
            v2::Track {
                id: 5,
                kind: TrackKind::Camera as i32,
                session_id: 71,
                user_id: JONAS,
                channel_id: LOBBY,
                codec: VideoCodec::H265 as i32,
                height: 480,
                ..v2::Track::default()
            },
        )]
        .into_iter()
        .collect();
        let state = project(&sources, &on_party(), NOW);
        let streams = &state.voice_rooms[0].streams;
        assert_eq!(streams.len(), 1);
        assert_eq!(
            (
                streams[0].owner.0,
                streams[0].source,
                streams[0].quality.as_str()
            ),
            (JONAS, StreamSource::Camera, "480p, H.265")
        );
        // Nothing of it can be opened from outside the room.
        let mut view = on_party();
        view.stream = Some(StreamOnShow {
            diagnostics: true,
            ..StreamOnShow::new(JONAS, VideoKind::Screen)
        });
        assert_eq!(project(&sources, &view, NOW).stream_view, None);
    }

    #[test]
    fn a_share_counts_from_the_moment_it_was_asked_for() {
        let mut sources = one_party();
        in_lobby(data(&mut sources), vec![(VideoKind::Camera, 6)], Vec::new());
        let party = data(&mut sources);
        let (mut starting, _) = share(VideoKind::Camera, 6);
        starting.phase = SharePhase::Starting;
        starting.track_id = None;
        party.shares = [(VideoKind::Camera, starting)].into_iter().collect();
        party.streams = parties_core::Table::default();
        let state = project(&sources, &on_party(), NOW);
        assert!(state.me.streams.camera, "a second press stops it");
        assert!(state.voice_rooms[0].streams.is_empty());
        assert_eq!(
            state.video.encoder,
            VideoSettings::looking_for_encoder(),
            "not the encoder of a share before it is live"
        );
    }

    #[test]
    fn the_card_of_a_watched_stream_shows_what_its_pipeline_measured() {
        let mut sources = one_party();
        let mut watched = stream(5, JONAS, VideoKind::Screen);
        watched.watch = WatchState::Watching;
        in_lobby(data(&mut sources), Vec::new(), vec![watched]);
        let party = data(&mut sources);
        party.rtt = Some(core::time::Duration::from_millis(24));
        let mut stats = ReceiveStats {
            fps_decoded: 59.6,
            bitrate_received_bps: 8_240_000.0,
            decode_mean_us: 2_140,
            freezes: 40,
            ..ReceiveStats::default()
        };
        stats.router.playout_delay_us = 3_400;
        party.video.diagnostics = Arc::new(VideoDiagnostics {
            watched: vec![WatchedStream {
                track_id: 5,
                kind: VideoKind::Screen,
                user_id: JONAS,
                stats,
            }],
            counters: VideoCounters {
                frames_received: 996,
                frames_aborted: 4,
                ..VideoCounters::default()
            },
            ..VideoDiagnostics::default()
        });
        party.video.recent_freezes = [(5, 2)].into_iter().collect();

        let mut view = on_party();
        view.stream = Some(StreamOnShow {
            diagnostics: true,
            ..StreamOnShow::new(JONAS, VideoKind::Screen)
        });
        let shown = project(&sources, &view, NOW)
            .stream_view
            .expect("the stream is on show");
        assert_eq!(shown.volume, 100);
        assert!(shown.diagnostics_open);
        assert_eq!(
            shown.stats,
            StreamStats {
                fps: 60,
                bitrate: "8.2 Mbps".to_owned(),
                jitter: "3 ms".to_owned(),
                loss: "0.4 %".to_owned(),
                decode: "2.1 ms".to_owned(),
                rtt: "24 ms".to_owned(),
                // Its pictures follow no sound.
                sync: String::new(),
                // Lately, not since the stream began.
                freezes: "2 freezes in the last 5 min".to_owned(),
            }
        );

        // Pictures that keep time with the sound of the stream say how
        // far from it they come, with the sign: after it, or before it.
        for (offset_us, text) in [(3_400, "+3 ms"), (-11_600, "-12 ms"), (200, "+0 ms")] {
            let mut synced = stats;
            synced.sound.following = true;
            synced.sound.offset_us = offset_us;
            Arc::make_mut(&mut data(&mut sources).video.diagnostics).watched[0].stats = synced;
            let shown = project(&sources, &view, NOW)
                .stream_view
                .expect("the stream is on show");
            assert_eq!(shown.stats.sync, text);
        }

        // With a decoder, the cell names it.
        let mut named = stats;
        named.decoder = Some(parties_encdec::DecoderInfo {
            backend: parties_encdec::Backend::Nvdec,
            codec: parties_encdec::Codec::Av1,
        });
        Arc::make_mut(&mut data(&mut sources).video.diagnostics).watched[0].stats = named;
        let shown = project(&sources, &view, NOW)
            .stream_view
            .expect("the stream is on show");
        assert_eq!(shown.stats.decode, "2.1 ms \u{b7} NVDEC");

        // Before the first sample there is nothing to show, and nothing
        // made up.
        let party = data(&mut sources);
        party.rtt = None;
        party.video = VideoData::default();
        let empty = project(&sources, &view, NOW).stream_view.unwrap().stats;
        assert_eq!(
            (
                empty.fps,
                empty.bitrate.as_str(),
                empty.loss.as_str(),
                empty.rtt.as_str(),
                empty.freezes.as_str()
            ),
            (0, "0 kbps", "0.0 %", "\u{2014}", "")
        );
        // A freeze that has not ended is one, and a number that is none
        // reads as nothing.
        data(&mut sources).video.diagnostics = Arc::new(VideoDiagnostics {
            watched: vec![WatchedStream {
                track_id: 5,
                kind: VideoKind::Screen,
                user_id: JONAS,
                stats: ReceiveStats {
                    frozen: true,
                    fps_decoded: f64::NAN,
                    ..ReceiveStats::default()
                },
            }],
            ..VideoDiagnostics::default()
        });
        let frozen = project(&sources, &view, NOW).stream_view.unwrap().stats;
        assert_eq!(
            (frozen.fps, frozen.freezes.as_str()),
            (0, "1 freeze in the last 5 min")
        );
    }

    /// The statistics of a session that watches the screen on track 5,
    /// with the codec no decoder can be made for, or none.
    fn decoding(undecodable: Option<parties_encdec::Codec>) -> Arc<VideoDiagnostics> {
        Arc::new(VideoDiagnostics {
            watched: vec![WatchedStream {
                track_id: 5,
                kind: VideoKind::Screen,
                user_id: JONAS,
                stats: ReceiveStats {
                    undecodable,
                    ..ReceiveStats::default()
                },
            }],
            ..VideoDiagnostics::default()
        })
    }

    #[test]
    fn a_watched_stream_this_device_cannot_decode_says_so_in_place_of_its_picture() {
        let mut sources = one_party();
        let mut watched = stream(5, JONAS, VideoKind::Screen);
        watched.watch = WatchState::Watching;
        in_lobby(
            data(&mut sources),
            vec![(VideoKind::Camera, 6)],
            vec![watched],
        );
        let mut view = on_party();
        view.stream = Some(StreamOnShow::new(JONAS, VideoKind::Screen));
        let problem = |sources: &Sources, view: &ViewState| {
            project(sources, view, NOW)
                .stream_view
                .expect("the stream is on show")
                .problem
        };

        // Before the first sample, and while the stream decodes: nothing.
        assert_eq!(problem(&sources, &view), "");
        data(&mut sources).video.diagnostics = decoding(None);
        assert_eq!(problem(&sources, &view), "");

        // The hardware decoder of H.265 was lost: the stream says so, and
        // that it will not last.
        data(&mut sources).video.diagnostics = decoding(Some(parties_encdec::Codec::H265));
        assert_eq!(
            problem(&sources, &view),
            "This device cannot decode H.265 right now. The stream will switch."
        );
        // Whatever the codec is.
        data(&mut sources).video.diagnostics = decoding(Some(parties_encdec::Codec::Av1));
        assert_eq!(
            problem(&sources, &view),
            "This device cannot decode AV1 right now. The stream will switch."
        );
        // It is the stream's own line: the tiles of the room say nothing
        // of it, and the user's own stream, which nothing decodes, has
        // none whatever the statistics hold.
        view.stream = Some(StreamOnShow::new(ME, VideoKind::Camera));
        assert_eq!(problem(&sources, &view), "");

        // The first keyframe of the codec the stream switched to ends it.
        view.stream = Some(StreamOnShow::new(JONAS, VideoKind::Screen));
        data(&mut sources).video.diagnostics = decoding(None);
        assert_eq!(problem(&sources, &view), "");
    }

    #[test]
    fn the_stream_on_show_is_the_one_that_was_named() {
        let mut sources = one_party();
        in_lobby(
            data(&mut sources),
            Vec::new(),
            vec![
                stream(8, JONAS, VideoKind::Camera),
                stream(5, JONAS, VideoKind::Screen),
            ],
        );
        let mut view = on_party();
        for (kind, source) in [
            (VideoKind::Screen, StreamSource::Screen),
            (VideoKind::Camera, StreamSource::Camera),
        ] {
            view.stream = Some(StreamOnShow {
                fullscreen: kind == VideoKind::Camera,
                ..StreamOnShow::new(JONAS, kind)
            });
            let shown = project(&sources, &view, NOW)
                .stream_view
                .expect("the stream is on show");
            assert_eq!((shown.owner, shown.source), (UserId(JONAS), source));
            // Whether it fills the screen is carried as the view state
            // holds it.
            assert_eq!(shown.fullscreen, kind == VideoKind::Camera);
        }
        // A stream its owner does not share is not on show.
        view.stream = Some(StreamOnShow::new(ME, VideoKind::Screen));
        assert_eq!(project(&sources, &view, NOW).stream_view, None);
    }

    #[test]
    fn the_users_own_stream_shows_what_is_sent() {
        let mut sources = one_party();
        in_lobby(data(&mut sources), vec![(VideoKind::Screen, 7)], Vec::new());
        let mut stats = SendStats {
            fps_sent: 30.2,
            bitrate_sent_bps: 640_400.0,
            ..SendStats::default()
        };
        stats.controller.loss_ratio = 0.015;
        stats.controller.rtt_us = 31_600;
        data(&mut sources).video.diagnostics = Arc::new(VideoDiagnostics {
            sent: vec![SentStream {
                track_id: 7,
                kind: VideoKind::Screen,
                stats,
                captured: None,
            }],
            ..VideoDiagnostics::default()
        });
        let mut view = on_party();
        view.stream = Some(StreamOnShow::new(ME, VideoKind::Screen));
        let state = project(&sources, &view, NOW);
        let shown = state.stream_view.expect("the user's own stream");
        assert_eq!(shown.owner.0, ME);
        assert_eq!(
            shown.stats,
            StreamStats {
                fps: 30,
                bitrate: "640 kbps".to_owned(),
                // Nothing decodes it, and nothing delays it.
                jitter: "\u{2014}".to_owned(),
                loss: "1.5 %".to_owned(),
                decode: "\u{2014}".to_owned(),
                rtt: "32 ms".to_owned(),
                sync: String::new(),
                freezes: String::new(),
            }
        );
        // Statistics without an encoder name none: the page says what
        // the machine has, once the engine has looked.
        assert_eq!(state.video.encoder, VideoSettings::looking_for_encoder());
        // Nothing holds the share: its tile says what it is.
        assert_eq!(state.voice_rooms[0].streams[0].note, "");
    }
}
