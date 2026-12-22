//! The diagnostics as the projection makes them from a sample: every
//! reading of the card of a watched stream, of the card of a share, and
//! of the overlay, with the exact text of each.

use core::time::Duration;
use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::Arc;

use parties_audio::playback::MixKind;
use parties_core::audio::{DeviceDropouts, Dropouts, SourceDiagnostics};
use parties_core::video::{Freeze, FreezeCause, ReceiveDrop, ReceiveStats, SendDrop, SendStats};
use parties_core::{
    AppliedSettings, AudioLevels, LinkDiagnostics, PlayedSource, Playout, SentStream,
    SessionDiagnostics, ShareCeiling, ShareKind as VideoKind, TrackDiagnostics, VideoCounters,
    VideoDiagnostics, VideoStream, VoiceDiagnostics, WatchState, WatchedStream,
};
use parties_proto::ids::TrackId;
use parties_proto::v2;
use parties_transport::ConnectionStats;

use super::super::diagnostics::{DiagnosticsBook, Sample, SessionSample, ShownPictures};
use super::super::source::Sources;
use super::super::testing::{JONAS, ME, NOW, data, in_lobby, one_party, share, stream};
use super::super::video::PictureSource;
use super::super::view::{StreamOnShow, ViewState};
use super::project;
use crate::model::{
    CenterView, Diagnostics, FreezeKind, Health, PartyId, Reading, ReadingGroup, StreamSource,
    UNKNOWN, View,
};

/// The session of the tests, as the engine numbers it.
const SESSION: u32 = 1;
/// Jonas' screen, the sound of it, and his microphone.
const SCREEN: u32 = 5;
const SCREEN_SOUND: u32 = 6;
const JONAS_VOICE: u32 = 3;
/// The user's own share.
const OWN: u32 = 9;

/// The window on the room of the party with the id 1.
fn on_party() -> ViewState {
    let mut view = ViewState::new(true, "Mila");
    view.front = Some(1);
    view.view = View::Party(PartyId(1));
    view.center = CenterView::Room;
    view
}

/// The party with the user in the lobby, sharing a screen, next to Jonas,
/// who shares a screen with its sound.
fn room() -> Sources {
    let mut sources = one_party();
    let mut watched = stream(SCREEN, JONAS, VideoKind::Screen);
    watched.watch = WatchState::Watching;
    watched.audio_track = Some(SCREEN_SOUND);
    (watched.width, watched.height) = (2560, 1440);
    watched.codec = Some(parties_encdec::Codec::Av1);
    in_lobby(
        data(&mut sources),
        vec![(VideoKind::Screen, OWN)],
        vec![watched],
    );
    sources
}

fn link(second: u64) -> LinkDiagnostics {
    LinkDiagnostics {
        remote: SocketAddr::from(([203, 0, 113, 7], 7800)),
        stats: ConnectionStats {
            rtt: Duration::from_millis(24),
            min_rtt: Duration::from_millis(18),
            congestion_window: 151_000,
            bandwidth_estimate: Some(1_550_000),
            sent_packets: second * 500,
            sent_bytes: second * 762_500,
            received_bytes: second * 1_225_000,
            lost_packets: second * 2,
            current_mtu: 1452,
            ..ConnectionStats::default()
        },
        datagrams_queued: 1,
        datagram_space: 32_000,
    }
}

/// What Jonas' stream measures at `second`.
fn received(second: u64) -> ReceiveStats {
    let mut stats = ReceiveStats {
        at_us: i64::try_from(second).unwrap() * 1_000_000 + 400_000_000,
        width: 2560,
        height: 1440,
        fps_received: 60.0,
        fps_decoded: 59.6,
        bitrate_received_bps: 8_240_000.0,
        decoder: Some(parties_encdec::DecoderInfo {
            backend: parties_encdec::Backend::Nvdec,
            codec: parties_encdec::Codec::Av1,
        }),
        frames_received: second * 60,
        keyframes_received: 9,
        pictures_decoded: second * 60 - 6,
        decode_mean_us: 2_140,
        decode_max_us: 6_400,
        freezes: 2,
        frames_lost: second * 3,
        ..ReceiveStats::default()
    };
    stats.router.requests_sent = 2;
    stats.router.requests_paced = 1;
    stats.router.playout_delay_us = 34_000;
    stats.router.jitter_us = 21_000;
    stats.drops.add_n(ReceiveDrop::AwaitingKeyframe, 3);
    stats.drops.add_n(ReceiveDrop::PictureSuperseded, 27);
    stats.sound.following = true;
    stats.sound.offset_us = 3_200;
    // A freeze of the decoder from before the minute, one of lost frames
    // 40 seconds before the sample, and one of the network 12 seconds
    // before it.
    for (ago_s, duration_us, cause, frames_lost) in [
        (300, 500_000, FreezeCause::Decode, 0),
        (40, 250_000, FreezeCause::Lost, 12),
        (12, 840_000, FreezeCause::Network, 0),
    ] {
        stats.freeze_log.push(Freeze {
            at_us: stats.at_us - ago_s * 1_000_000 - 400_000,
            duration_us,
            cause,
            frames_lost,
        });
    }
    stats
}

/// What the user's own share measures.
fn sending() -> SendStats {
    let mut stats = SendStats {
        width: 1920,
        height: 1080,
        target_fps: 60,
        target_bitrate_bps: 6_000_000,
        fps_delivered: 143.6,
        fps_captured: 60.0,
        fps_moving: 60.0,
        moving_share: 1.0,
        delivery: parties_core::video::DeliveryStats {
            interval_p50_us: 6_940,
            interval_p95_us: 13_900,
            interval_max_us: 31_000,
            composed_clock: true,
            close: 310,
            lag_p50_us: Some(1_200),
            lag_p95_us: Some(3_400),
            small: Some(57),
            unchanged: Some(3),
            ..parties_core::video::DeliveryStats::default()
        },
        frames_held: 5_120,
        fps_sent: 59.8,
        bitrate_sent_bps: 5_800_000.0,
        encoder: Some(parties_encdec::EncoderInfo {
            backend: parties_encdec::Backend::Nvenc,
            codec: parties_encdec::Codec::Av1,
            width: 1920,
            height: 1080,
        }),
        frames_delivered: 43_214,
        frames_paced: 43_210,
        frames_repeated: 8,
        frames_submitted: 43_196,
        frames_encoded: 43_190,
        frames_sent: 43_188,
        keyframes_sent: 14,
        keyframe_requests: 3,
        keyframe_requests_coalesced: 1,
        encode_mean_us: 4_200,
        encode_max_us: 9_000,
        peak_outstanding_bytes: 524_288,
        gpu_frames_scaled: 43_190,
        ..SendStats::default()
    };
    stats.drops.add_n(SendDrop::Pacing, 12);
    stats.drops.add_n(SendDrop::Admission, 14);
    stats.controller.bitrate_bps = 5_100_000;
    stats.controller.goodput_bps = 5_700_000;
    stats.controller.queue_delay_ms = 12;
    stats.controller.outstanding_bytes = 151_000;
    stats.controller.loss_ratio = 0.004;
    stats.controller.rtt_us = 23_600;
    stats.controller.decreases = 2;
    stats
}

/// Everything the engine says at `second`.
fn sample(second: u64) -> Sample {
    let played = |track: u32, stream: bool, user: u64| PlayedSource {
        track_id: track,
        user_id: Some(user),
        stream,
        stats: SourceDiagnostics {
            kind: if stream {
                MixKind::Stream
            } else {
                MixKind::Voice
            },
            track: TrackId(track),
            played: second * 50,
            recovered: 4,
            concealed: 6,
            late: 1,
            duplicate: 0,
            discarded: 0,
            resyncs: 0,
            queued: 4,
            level: 0.1,
        },
    };
    Sample {
        at: Duration::from_secs(second),
        sessions: vec![SessionSample {
            key: SESSION,
            link: Arc::new(SessionDiagnostics {
                samples: second,
                link: Some(link(second)),
                tracks: vec![
                    TrackDiagnostics {
                        track_id: JONAS_VOICE,
                        user_id: JONAS,
                        stream: false,
                        received: second * 50,
                        lost: 4,
                        late: 1,
                    },
                    TrackDiagnostics {
                        track_id: SCREEN_SOUND,
                        user_id: JONAS,
                        stream: true,
                        received: second * 50 - 10,
                        lost: 3,
                        late: 0,
                    },
                ],
            }),
            voice: VoiceDiagnostics {
                sent: 15_120,
                gate_dropped: 2,
                withheld: 1,
                received: 48_211,
                played: 48_190,
                lost: 19,
                late: 4,
                muted: 5,
                ..VoiceDiagnostics::default()
            },
            video: Arc::new(VideoDiagnostics {
                sent: vec![SentStream {
                    track_id: OWN,
                    kind: VideoKind::Screen,
                    stats: sending(),
                    captured: Some((2560, 1440)),
                }],
                watched: vec![WatchedStream {
                    track_id: SCREEN,
                    kind: VideoKind::Screen,
                    user_id: JONAS,
                    stats: received(second),
                }],
                counters: VideoCounters {
                    sound_packets_sent: 36_011,
                    sound_packets_unsent: 2,
                    ..VideoCounters::default()
                },
                ceilings: vec![ShareCeiling {
                    kind: VideoKind::Screen,
                    configured: AppliedSettings {
                        fps: 60,
                        bitrate_bps: 6_000_000,
                        max_height: 1080,
                    },
                    bitrate_bps: 4_200_000,
                    fps: 60,
                    refusals: 1,
                }],
                previews: Vec::new(),
            }),
            report: Some(v2::LinkReportResult {
                srtt_us: 25_200,
                loss_permille: 7,
                video_outstanding_bytes: 12_000,
                video_threshold_bytes: 524_288,
                video_frames_dropped: 3,
                video_streams_reset: 1,
            }),
            shown: BTreeMap::from([(
                SCREEN,
                ShownPictures {
                    drawn: second * 58,
                    from: Some(PictureSource::GraphicsCard),
                },
            )]),
        }],
        playout: Playout {
            sources: vec![
                played(JONAS_VOICE, false, JONAS),
                played(SCREEN_SOUND, true, JONAS),
            ],
            dropouts: DeviceDropouts {
                playback: Dropouts {
                    count: 3,
                    frames: 1_440,
                },
                capture: Dropouts::default(),
            },
            ..Playout::default()
        },
        played: Some(SESSION),
        levels: AudioLevels {
            input: 0.62,
            gate_open: true,
        },
        memory: Some(190_840_832),
    }
}

/// The sources after two samples, a second apart.
fn sampled_twice(mut sources: Sources) -> Sources {
    let mut book = DiagnosticsBook::new();
    book.record(sample(10));
    sources.diagnostics = Arc::new(book.record(sample(11)));
    sources
}

/// The window with the card of Jonas' stream open.
fn watching() -> ViewState {
    let mut view = on_party();
    view.stream = Some(StreamOnShow {
        diagnostics: true,
        ..StreamOnShow::new(JONAS, VideoKind::Screen)
    });
    view
}

fn rows(group: &ReadingGroup) -> Vec<(&str, &str, &str)> {
    group
        .rows
        .iter()
        .map(|row| (row.key, row.label, row.value.as_str()))
        .collect()
}

#[test]
fn nothing_is_projected_while_nothing_is_on_show() {
    let sources = sampled_twice(room());
    let nothing = Diagnostics::default();
    assert_eq!(project(&sources, &on_party(), NOW).diagnostics, nothing);
    // A card that is open in a room nobody looks at is not on show: the
    // chat is in the middle, or the window is in the tray.
    let mut view = watching();
    view.center = CenterView::Chat;
    assert_eq!(project(&sources, &view, NOW).diagnostics, nothing);
    let mut view = watching();
    view.shown = false;
    assert_eq!(project(&sources, &view, NOW).diagnostics, nothing);
    // Nor is the overlay in a hidden window.
    let mut sources = sources;
    sources.client.settings.app.diagnostics_overlay = true;
    assert_eq!(project(&sources, &view, NOW).diagnostics, nothing);
}

#[test]
fn the_card_of_a_watched_stream_shows_every_value_of_its_sample() {
    let sources = sampled_twice(room());
    let shown = project(&sources, &watching(), NOW).diagnostics;
    assert!(shown.share.is_none() && shown.overlay.is_none());
    let card = shown.stream.expect("the card is open");
    assert!(!card.own);
    let titles: Vec<_> = card.groups.iter().map(|group| group.title).collect();
    assert_eq!(titles, ["Picture", "Sound", "Timing", "Network"]);
    assert_eq!(
        rows(card.group("picture").unwrap()),
        [
            ("size", "size", "2560 \u{d7} 1440"),
            ("codec", "codec", "AV1"),
            ("decoder", "decoder", "NVDEC, hardware"),
            ("source", "shown from", "graphics card"),
            ("received", "received", "660"),
            ("decoded", "decoded", "654"),
            ("shown", "shown", "638"),
            ("lost", "lost", "33"),
            ("dropped", "dropped", "30"),
            (
                "drop-awaiting-keyframe",
                "\u{b7} waiting for a keyframe",
                "3"
            ),
            ("drop-picture-superseded", "\u{b7} not drawn in time", "27"),
            ("keyframes", "keyframes", "9"),
            ("requests", "keyframe requests", "2 sent, 1 held back"),
        ]
    );
    assert_eq!(
        rows(card.group("sound").unwrap()),
        [
            ("packets", "packets", "540"),
            ("lost", "lost", "3"),
            ("concealed", "concealed", "6"),
            ("late", "late", "1"),
            ("buffer", "buffer", "80 ms"),
        ]
    );
    assert_eq!(
        rows(card.group("timing").unwrap()),
        [
            ("jitter", "jitter", "21 ms"),
            ("delay", "playout delay", "34 ms"),
            ("decode", "decode", "2.1 ms, longest 6.4 ms"),
            ("sync", "sync", "+3 ms"),
        ]
    );
    assert_eq!(
        rows(card.group("network").unwrap()),
        [
            ("bitrate", "bitrate", "8.2 Mbps"),
            // 33 of 693 frames.
            ("loss", "loss", "4.8 %"),
            ("rtt", "RTT", "24 ms"),
        ]
    );
    // Two freezes within the minute; the one from before it is not
    // counted. Newest first.
    assert_eq!(card.health, Health::Fair);
    assert_eq!(card.summary, "2 freezes in the last minute, longest 840 ms");
    let lines: Vec<_> = card
        .freezes
        .iter()
        .map(|line| (line.text.as_str(), line.kind))
        .collect();
    assert_eq!(
        lines,
        [
            ("12 s ago \u{b7} 840 ms \u{b7} network", FreezeKind::Network),
            (
                "40 s ago \u{b7} 250 ms \u{b7} lost frames (12)",
                FreezeKind::Lost
            ),
        ]
    );
    // The graphs: what moved in the two samples.
    let graphs: Vec<_> = card
        .graphs
        .iter()
        .map(|graph| {
            (
                graph.key,
                graph.label,
                graph.now.as_str(),
                graph.top.as_str(),
            )
        })
        .collect();
    assert_eq!(
        graphs,
        [
            ("fps", "fps", "60", "60 fps"),
            ("bitrate", "bitrate", "8.2 Mbps", "10.0 Mbps"),
            ("delay", "playout delay", "34 ms", "50 ms"),
            // Three frames missing next to sixty that came.
            ("loss", "frames lost", "4.8 %", "5 %"),
        ]
    );
    let fps = card.graph("fps").unwrap();
    assert_eq!(fps.samples, [993, 993]);
    assert_eq!(fps.marks, [false, false]);
}

#[test]
fn the_counts_of_a_stream_never_say_more_was_made_than_arrived() {
    // The decoder has published its count, the router has not yet: three
    // pictures more were made than the last count of frames says arrived.
    let mut book = DiagnosticsBook::new();
    book.record(sample(10));
    let mut ahead = sample(11);
    {
        let video = Arc::make_mut(&mut ahead.sessions[0].video);
        let stats = &mut video.watched[0].stats;
        stats.pictures_decoded = stats.frames_received + 3;
    }
    let mut sources = room();
    sources.diagnostics = Arc::new(book.record(ahead));
    let card = project(&sources, &watching(), NOW)
        .diagnostics
        .stream
        .expect("the card is open");
    let count = |key: &str| card.value("picture", key).parse::<u64>().expect(key);
    assert_eq!(count("received"), 663);
    assert_eq!(count("decoded"), 663);
    assert!(count("shown") <= count("decoded"));
}

#[test]
fn a_stream_that_is_frozen_says_for_how_long() {
    let mut book = DiagnosticsBook::new();
    book.record(sample(10));
    let mut frozen = sample(11);
    {
        let video = Arc::make_mut(&mut frozen.sessions[0].video);
        video.watched[0].stats.frozen = true;
        video.watched[0].stats.frozen_for_us = 1_240_000;
    }
    let mut sources = room();
    sources.diagnostics = Arc::new(book.record(frozen));
    let card = project(&sources, &watching(), NOW)
        .diagnostics
        .stream
        .expect("the card is open");
    assert_eq!(card.health, Health::Bad);
    assert_eq!(
        card.summary,
        "2 freezes in the last minute, longest 840 ms \u{b7} frozen for 1.2 s"
    );
    // The second it froze in is marked in the graph of the frame rate.
    assert_eq!(card.graph("fps").unwrap().marks, [false, true]);
}

#[test]
fn before_the_first_sample_every_reading_is_a_dash_and_never_a_zero() {
    // The card is open and nothing was sampled yet.
    let sources = room();
    let card = project(&sources, &watching(), NOW)
        .diagnostics
        .stream
        .expect("the card is open");
    for group in &card.groups {
        for row in &group.rows {
            // What the room says of the stream is known without a sample:
            // its announced size and codec.
            let announced = group.key == "picture" && matches!(row.key, "size" | "codec");
            assert_eq!(
                row.is_unknown(),
                !announced,
                "{} / {}: {}",
                group.key,
                row.key,
                row.value
            );
            assert_ne!(row.value, "0");
        }
    }
    assert_eq!(card.value("picture", "size"), "2560 \u{d7} 1440");
    assert_eq!(card.value("picture", "codec"), "AV1");
    for graph in &card.graphs {
        assert_eq!(graph.now, UNKNOWN, "{}", graph.key);
        assert!(graph.samples.is_empty());
    }
    assert_eq!(card.summary, "No numbers yet");
    assert!(card.freezes.is_empty());

    // The same for a share of the user, and for the overlay.
    let mut view = on_party();
    view.share_diagnostics = Some(VideoKind::Screen);
    let share = project(&sources, &view, NOW)
        .diagnostics
        .share
        .expect("the card of the share is open");
    assert_eq!(share.source, StreamSource::Screen);
    for group in &share.card.groups {
        for row in &group.rows {
            // What the user set, what the roles leave of it, whether the
            // share has sound and how many watch is in the session's
            // state.
            let stated = matches!(
                (group.key, row.key),
                ("encoder", "target" | "limit") | ("sound", "state") | ("network", "watching")
            );
            assert_eq!(row.is_unknown(), !stated, "{} / {}", group.key, row.key);
        }
    }
    assert_eq!(share.card.summary, "No numbers yet");
    let mut sources = sources;
    sources.client.settings.app.diagnostics_overlay = true;
    let overlay = project(&sources, &on_party(), NOW)
        .diagnostics
        .overlay
        .expect("the overlay is on");
    for group in overlay.groups() {
        for row in &group.rows {
            let stated = matches!(
                (group.key, row.key),
                ("connection", "party" | "state") | ("microphone", "echo" | "denoise")
            );
            assert_eq!(row.is_unknown(), !stated, "{} / {}", group.key, row.key);
        }
    }
    assert!(overlay.speakers.is_empty() && overlay.streams.is_empty());
    assert!(overlay.graphs.iter().all(|graph| graph.now == UNKNOWN));
}

#[test]
fn a_stream_without_sound_has_no_sound_and_no_sync() {
    let mut sources = room();
    let party = data(&mut sources);
    party.streams = party
        .streams
        .values()
        .map(|row| {
            let mut row = VideoStream::clone(row);
            row.audio_track = None;
            (row.track_id, row)
        })
        .collect();
    let mut book = DiagnosticsBook::new();
    let mut silent = sample(10);
    Arc::make_mut(&mut silent.sessions[0].video).watched[0]
        .stats
        .sound
        .following = false;
    sources.diagnostics = Arc::new(book.record(silent));
    let card = project(&sources, &watching(), NOW)
        .diagnostics
        .stream
        .expect("the card is open");
    assert!(card.group("sound").is_none());
    assert_eq!(card.value("timing", "sync"), UNKNOWN);
    // One sample: nothing was compared yet, but what the sample holds is
    // shown.
    assert_eq!(card.value("picture", "received"), "600");
    assert_eq!(card.graph("fps").unwrap().samples.len(), 1);
}

#[test]
fn the_card_of_a_share_shows_what_is_captured_encoded_and_sent() {
    let mut sources = sampled_twice(room());
    data(&mut sources).video_limits = parties_perm::RoleLimits {
        max_video_bitrate: 8_000,
        max_video_height: 1080,
        ..parties_perm::RoleLimits::EVERYONE_DEFAULT
    };
    let mut view = on_party();
    view.share_diagnostics = Some(VideoKind::Screen);
    let shown = project(&sources, &view, NOW).diagnostics;
    assert!(shown.stream.is_none() && shown.overlay.is_none());
    let share = shown.share.expect("the card of the share is open");
    assert_eq!(share.source, StreamSource::Screen);
    let card = share.card;
    assert!(card.own);
    let titles: Vec<_> = card.groups.iter().map(|group| group.title).collect();
    assert_eq!(titles, ["Encoder", "Frames", "Network", "Sound"]);
    assert_eq!(
        rows(card.group("encoder").unwrap()),
        [
            ("size", "size", "1920 \u{d7} 1080"),
            ("captured", "captured", "2560 \u{d7} 1440"),
            ("codec", "codec", "AV1"),
            ("encoder", "encoder", "NVENC, hardware"),
            ("target", "asked", "60 fps, 2.0 Mbps"),
            // What the roles allow, not what is left of what was asked.
            ("limit", "role limit", "60 fps, 8.0 Mbps, 1080p"),
            ("ceiling", "ceiling", "60 fps, 4.2 Mbps"),
            ("encoder-rate", "encoder set to", "5.1 Mbps"),
            ("scaling", "scaling", "on the graphics card"),
        ]
    );
    assert_eq!(
        rows(card.group("frames").unwrap()),
        [
            // 43210 through the pacer, 8 of them sent again, 12 turned
            // away by it.
            ("source", "from the source", "144 of 60 fps"),
            ("captured", "captured", "43214"),
            ("paced", "paced out", "12"),
            // The rhythm of the source.
            ("moving", "moving", "100 % of the time, 60 fps"),
            ("rhythm", "between pictures", "6.9 ms, 95 % within 13.9 ms"),
            ("close", "within 4 ms", "310"),
            ("lag", "picked up after", "1.2 ms, 95 % within 3.4 ms"),
            ("small", "small changes", "57"),
            ("held", "sent at the deadline", "5120"),
            ("submitted", "to the encoder", "43196"),
            ("encoded", "encoded", "43190"),
            ("sent", "sent", "43188"),
            ("dropped", "dropped", "26"),
            ("drop-pacing", "\u{b7} over the frame rate", "12"),
            ("drop-admission", "\u{b7} held back by the connection", "14"),
            ("keyframes", "keyframes", "14"),
            ("requests", "keyframe requests", "3, 1 held back"),
            ("encode", "encode", "4.2 ms, longest 9.0 ms"),
        ]
    );
    assert_eq!(
        rows(card.group("network").unwrap()),
        [
            ("bitrate", "bitrate", "5.8 Mbps"),
            ("goodput", "acknowledged", "5.7 Mbps"),
            ("queue", "queue", "12 ms"),
            ("flight", "in flight", "148 KB, peak 512 KB"),
            ("loss", "loss", "0.4 %"),
            ("rtt", "RTT", "24 ms"),
            ("decreases", "decreases", "2"),
            ("watching", "watching", "0"),
        ]
    );
    assert_eq!(
        rows(card.group("sound").unwrap()),
        [
            ("state", "state", "off"),
            ("packets", "packets sent", "36011"),
            ("unsent", "not sent", "2"),
        ]
    );
    // Of what holds this share, the height of the roles comes first: the
    // picture is 1440 high and they allow 1080.
    assert_eq!(card.health, Health::Fair);
    assert_eq!(
        card.summary,
        "Your roles allow 1080p; what you share is 1440p"
    );
    assert!(card.freezes.is_empty());
    let graphs: Vec<_> = card
        .graphs
        .iter()
        .map(|graph| {
            (
                graph.key,
                graph.label,
                graph.now.as_str(),
                graph.top.as_str(),
            )
        })
        .collect();
    assert_eq!(
        graphs,
        [
            ("fps", "fps", "60", "60 fps"),
            ("bitrate", "bitrate", "5.8 Mbps", "10.0 Mbps"),
            ("queue", "queue", "12 ms", "50 ms"),
            ("loss", "loss", "0.4 %", "5 %"),
        ]
    );
    // The user's own stream in the stream view has the same card, and the
    // card over the tiles gives way to it.
    let mut view = on_party();
    view.share_diagnostics = Some(VideoKind::Screen);
    view.stream = Some(StreamOnShow {
        diagnostics: true,
        ..StreamOnShow::new(ME, VideoKind::Screen)
    });
    let shown = project(&sources, &view, NOW).diagnostics;
    assert_eq!(shown.stream, Some(card));
    assert!(shown.share.is_none());
}

/// The user's screen share where the roles allow `limits`: what they
/// leave of its height with it, as the engine keeps the two in step.
fn limited(mut sources: Sources, limits: parties_perm::RoleLimits) -> Sources {
    let (mut share, _) = share(VideoKind::Screen, OWN);
    share.applied.max_height = limits.max_video_height.min(65_534);
    let party = data(&mut sources);
    party.video_limits = limits;
    party.shares = [(VideoKind::Screen, share)].into_iter().collect();
    sources
}

/// The summary of the card of the user's screen share, after two samples
/// a second apart which `change` made what the test is about.
fn share_summary(
    limits: parties_perm::RoleLimits,
    change: impl Fn(&mut VideoDiagnostics, u64),
) -> (Health, String) {
    let mut sources = limited(room(), limits);
    let mut book = DiagnosticsBook::new();
    for second in [10, 11] {
        let mut taken = sample(second);
        change(Arc::make_mut(&mut taken.sessions[0].video), second);
        sources.diagnostics = Arc::new(book.record(taken));
    }
    let mut view = on_party();
    view.share_diagnostics = Some(VideoKind::Screen);
    let card = project(&sources, &view, NOW)
        .diagnostics
        .share
        .expect("the card of the share is open")
        .card;
    (card.health, card.summary)
}

#[test]
fn the_card_of_a_share_names_the_first_thing_that_holds_it() {
    use parties_perm::RoleLimits;
    // Without a limit of the roles the reading says so, and no number
    // stands for "no limit": 65534p did.
    let sources = limited(sampled_twice(room()), RoleLimits::UNLIMITED);
    let mut view = on_party();
    view.share_diagnostics = Some(VideoKind::Screen);
    let card = project(&sources, &view, NOW)
        .diagnostics
        .share
        .expect("the card of the share is open")
        .card;
    assert_eq!(card.value("encoder", "limit"), "no limit");
    for group in &card.groups {
        for row in &group.rows {
            assert!(
                !row.value.contains("65534") && !row.value.contains("4294967295"),
                "{} / {}: {}",
                group.key,
                row.key,
                row.value
            );
        }
    }
    // Nothing of the roles holds it then: the refusals of the server do.
    assert_eq!(
        (card.health, card.summary.as_str()),
        (
            Health::Fair,
            "The server refused a higher bitrate: sent at up to 4.2 Mbps"
        )
    );

    // Without them, the connection: the encoder is set under its ceiling.
    assert_eq!(
        share_summary(RoleLimits::UNLIMITED, |video, _| video.ceilings.clear()),
        (
            Health::Fair,
            "The connection: the encoder is held at 5.1 Mbps of 6 Mbps".to_owned()
        )
    );
    // A connection that holds nothing leaves the viewers, who asked for a
    // whole picture six times between the two samples.
    let free = |video: &mut VideoDiagnostics, second: u64| {
        video.ceilings.clear();
        let stats = &mut video.sent[0].stats;
        stats.controller.bitrate_bps = stats.target_bitrate_bps;
        stats.keyframe_requests = 3 + (second - 10) * 6;
    };
    assert_eq!(
        share_summary(RoleLimits::UNLIMITED, free),
        (
            Health::Fair,
            "A viewer keeps asking for whole pictures: 6 times in the last 10 s".to_owned()
        )
    );
    // And a share nothing holds says so.
    let free = |video: &mut VideoDiagnostics, _| {
        video.ceilings.clear();
        let stats = &mut video.sent[0].stats;
        stats.controller.bitrate_bps = stats.target_bitrate_bps;
    };
    assert_eq!(
        share_summary(RoleLimits::UNLIMITED, free),
        (Health::Good, "Nothing holds this share back".to_owned())
    );

    // The source comes before all of them: 30 pictures of the 60 asked
    // for is not "nothing holds this share back".
    let slow = |video: &mut VideoDiagnostics, _| {
        let stats = &mut video.sent[0].stats;
        stats.fps_delivered = 30.2;
        stats.fps_captured = 30.2;
        stats.fps_moving = 30.2;
        stats.fps_sent = 30.2;
    };
    assert_eq!(
        share_summary(RoleLimits::EVERYONE_DEFAULT, slow),
        (
            Health::Good,
            "The source: what you share changes only 30 times a second; you asked for 60 fps"
                .to_owned()
        )
    );
    // A window that stood still for a part of the second is as fast as it
    // moves.
    let part_time = |video: &mut VideoDiagnostics, _| {
        let stats = &mut video.sent[0].stats;
        stats.fps_delivered = 95.7;
        stats.fps_captured = 42.0;
        stats.fps_sent = 42.0;
        stats.moving_share = 0.7;
        stats.fps_moving = 60.0;
    };
    assert_eq!(
        share_summary(RoleLimits::EVERYONE_DEFAULT, part_time),
        (
            Health::Good,
            "What you share stood still for 30 % of the last second: 60 fps while it moves"
                .to_owned()
        )
    );
}

#[test]
fn the_overlay_shows_the_session_as_a_whole() {
    let mut sources = sampled_twice(room());
    sources.client.settings.app.diagnostics_overlay = true;
    // The overlay goes with any view: here the chat is in the middle.
    let mut view = on_party();
    view.center = CenterView::Chat;
    let shown = project(&sources, &view, NOW).diagnostics;
    assert!(shown.stream.is_none() && shown.share.is_none());
    let overlay = shown.overlay.expect("the overlay is on");
    assert_eq!(
        rows(&overlay.connection),
        [
            ("party", "party", "Night Shift"),
            ("state", "state", "connected"),
            ("address", "address", "IPv4"),
            ("rtt", "RTT", "24 ms, least 18 ms"),
            ("down", "down", "9.8 Mbps"),
            ("up", "up", "6.1 Mbps"),
            ("loss-up", "loss up", "0.4 %"),
            ("loss-down", "loss down", "0.7 %"),
            ("window", "window", "148 KB"),
            ("bandwidth", "bandwidth", "12.4 Mbps"),
            ("queued", "queued", "1 datagram"),
            ("mtu", "datagram size", "1452 bytes"),
        ]
    );
    assert_eq!(
        rows(&overlay.server),
        [
            ("rtt", "RTT", "25 ms"),
            ("queued", "video queued", "12 KB of 512 KB"),
            ("dropped", "frames dropped", "3"),
            ("reset", "streams reset", "1"),
        ]
    );
    assert_eq!(
        rows(&overlay.microphone),
        [
            ("level", "level", "-23 dB"),
            ("gate", "gate", "open"),
            ("sent", "sent", "15120 packets"),
            ("overruns", "overruns", "0"),
            ("unsent", "not sent", "3 packets"),
            ("echo", "echo cancellation", "off"),
            ("denoise", "noise suppression", "on"),
        ]
    );
    assert_eq!(
        rows(&overlay.voice),
        [
            ("received", "received", "48211 packets"),
            ("lost", "lost", "19"),
            ("late", "late", "4"),
            ("dropped", "not played", "5"),
            ("dropouts", "speaker dropouts", "3, 30 ms"),
        ]
    );
    assert_eq!(rows(&overlay.process), [("memory", "memory", "182 MB")]);
    // Who is heard: Jonas' voice. The sound of his screen is his stream's,
    // not a voice.
    assert_eq!(overlay.speakers.len(), 1);
    let jonas = &overlay.speakers[0];
    assert_eq!(
        (
            jonas.user.0,
            jonas.name.as_str(),
            jonas.packets.as_str(),
            jonas.lost.as_str(),
            jonas.concealed.as_str(),
            jonas.late.as_str(),
            jonas.buffer.as_str()
        ),
        (JONAS, "Jonas", "550", "4", "6", "1", "80 ms")
    );
    // Every stream sent and received: its format, and how it goes.
    let streams: Vec<_> = overlay
        .streams
        .iter()
        .map(|line| {
            (
                line.name.as_str(),
                line.own,
                line.format.as_str(),
                line.text.as_str(),
                line.frozen,
            )
        })
        .collect();
    assert_eq!(
        streams,
        [
            (
                "You \u{b7} screen",
                true,
                "1080p AV1, NVENC",
                "60 fps \u{b7} 5.8 Mbps \u{b7} queue 12 ms \u{b7} 26 dropped",
                false
            ),
            (
                "Jonas \u{b7} screen",
                false,
                "1440p AV1, NVDEC",
                "60 fps \u{b7} 8.2 Mbps \u{b7} delay 34 ms \u{b7} 33 lost \u{b7} 2 freezes",
                false
            ),
        ]
    );
    let freezes: Vec<_> = overlay
        .freezes
        .iter()
        .map(|line| line.text.as_str())
        .collect();
    assert_eq!(
        freezes,
        [
            "12 s ago \u{b7} Jonas \u{b7} 840 ms \u{b7} network",
            "40 s ago \u{b7} Jonas \u{b7} 250 ms \u{b7} lost frames (12)",
        ]
    );
    let graphs: Vec<_> = overlay
        .graphs
        .iter()
        .map(|graph| {
            (
                graph.key,
                graph.label,
                graph.now.as_str(),
                graph.top.as_str(),
            )
        })
        .collect();
    assert_eq!(
        graphs,
        [
            // The two directions share one height.
            ("down", "down", "9.8 Mbps", "10.0 Mbps"),
            ("up", "up", "6.1 Mbps", "10.0 Mbps"),
            ("rtt", "RTT", "24 ms", "50 ms"),
            ("loss", "loss up", "0.4 %", "5 %"),
        ]
    );
}

#[test]
fn the_overlay_of_a_client_that_is_not_connected_says_so_and_knows_no_number() {
    let mut sources = Sources::empty();
    sources.client.settings.app.diagnostics_overlay = true;
    let view = ViewState::new(true, "Mila");
    let overlay = project(&sources, &view, NOW)
        .diagnostics
        .overlay
        .expect("the overlay is on, on Home too");
    assert_eq!(overlay.connection.value("state"), "not connected");
    assert_eq!(overlay.connection.value("party"), UNKNOWN);
    assert_eq!(overlay.connection.value("rtt"), UNKNOWN);
    assert_eq!(overlay.process.value("memory"), UNKNOWN);
    assert!(overlay.server.rows.iter().all(Reading::is_unknown));
    assert!(overlay.voice.rows.iter().all(Reading::is_unknown));
    // During the first run nothing is on show.
    let first_run = ViewState::new(false, "");
    assert!(
        project(&sources, &first_run, NOW)
            .diagnostics
            .overlay
            .is_none()
    );
}
