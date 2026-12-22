//! The diagnostics on made-up data: numbers as an evening in the Night
//! Shift party gives them, so that the card of a stream, the card of a
//! share and the overlay can be drawn and clicked without an engine.

use crate::model::{
    AppSwitch, CenterView, Diagnostics, FreezeKind, FreezeLine, GRAPH_FULL, GRAPH_SAMPLES, Graph,
    Health, Overlay, Reading, ReadingGroup, RoomStream, ShareCard, ShellState, SpeakerRow,
    StreamCard, StreamLine, StreamSource, UserId,
};
use crate::msg;

/// A minute of samples around `level` (a share of the full height) that
/// moves by up to `swing`, the same every time: no clock, no chance.
fn samples(level: f32, swing: f32, seed: u32) -> Vec<u16> {
    let mut state = seed.wrapping_mul(2_654_435_761).wrapping_add(1);
    (0..GRAPH_SAMPLES)
        .map(|_| {
            // A small generator, so that the bars look measured.
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let noise = (state >> 16) as f32 / 65_536.0 - 0.5;
            let share = (level + noise * swing).clamp(0.0, 1.0);
            (share * f32::from(GRAPH_FULL)).round() as u16
        })
        .collect()
}

fn graph(key: &'static str, label: &'static str, now: &str, top: &str, samples: Vec<u16>) -> Graph {
    Graph {
        key,
        label,
        now: now.to_owned(),
        top: top.to_owned(),
        samples,
        marks: Vec::new(),
    }
}

fn group(
    key: &'static str,
    title: &'static str,
    rows: &[(&'static str, &'static str, &str)],
) -> ReadingGroup {
    ReadingGroup {
        key,
        title,
        rows: rows
            .iter()
            .map(|(key, label, value)| Reading::new(key, label, *value))
            .collect(),
    }
}

/// The card of ivan's screen share as the user watches it: 1440p AV1 on
/// the graphics card, with one freeze of the network 12 seconds ago.
pub fn stream_card() -> StreamCard {
    let mut fps = samples(0.97, 0.05, 1);
    let mut marks = vec![false; GRAPH_SAMPLES];
    // The second the stream froze in: a few pictures, and its mark.
    fps[GRAPH_SAMPLES - 12] = 280;
    marks[GRAPH_SAMPLES - 12] = true;
    let mut loss = vec![0_u16; GRAPH_SAMPLES];
    loss[GRAPH_SAMPLES - 31] = 180;
    StreamCard {
        own: false,
        graphs: vec![
            Graph {
                marks,
                ..graph("fps", msg::reading_fps(), "60", "60 fps", fps)
            },
            graph(
                "bitrate",
                msg::reading_bitrate(),
                "8.2 Mbps",
                "10 Mbps",
                samples(0.82, 0.14, 2),
            ),
            graph(
                "delay",
                msg::reading_playout_delay(),
                "34 ms",
                "50 ms",
                samples(0.66, 0.2, 3),
            ),
            graph("loss", msg::reading_frames_lost(), "0.0 %", "5 %", loss),
        ],
        groups: vec![
            group(
                "picture",
                msg::readings_picture(),
                &[
                    ("size", msg::reading_size(), "2560 \u{d7} 1440"),
                    ("codec", msg::reading_codec(), "AV1"),
                    (
                        "decoder",
                        msg::reading_decoder(),
                        &msg::encoder_hardware("NVDEC"),
                    ),
                    (
                        "source",
                        msg::reading_shown_from(),
                        msg::reading_graphics_card(),
                    ),
                    ("received", msg::reading_received(), "21604"),
                    ("decoded", msg::reading_decoded(), "21598"),
                    ("shown", msg::reading_shown(), "21571"),
                    ("lost", msg::diagnostics_column_lost(), "3"),
                    ("dropped", msg::reading_dropped(), "30"),
                    ("drop-awaiting-keyframe", msg::drop_awaiting_keyframe(), "3"),
                    (
                        "drop-picture-superseded",
                        msg::drop_picture_superseded(),
                        "27",
                    ),
                    ("keyframes", msg::reading_keyframes(), "9"),
                    (
                        "requests",
                        msg::reading_keyframe_requests(),
                        &msg::requests_sent(1),
                    ),
                ],
            ),
            group(
                "sound",
                msg::readings_sound(),
                &[
                    ("packets", msg::diagnostics_column_packets(), "17980"),
                    ("lost", msg::diagnostics_column_lost(), "4"),
                    ("concealed", msg::diagnostics_column_concealed(), "2"),
                    ("late", msg::diagnostics_column_late(), "0"),
                    ("buffer", msg::diagnostics_column_buffer(), "60 ms"),
                ],
            ),
            group(
                "timing",
                msg::readings_timing(),
                &[
                    ("jitter", msg::reading_jitter(), "21 ms"),
                    ("delay", msg::reading_playout_delay(), "34 ms"),
                    (
                        "decode",
                        msg::diagnostics_freeze_decode(),
                        &msg::reading_mean_longest("2.1 ms", "6.4 ms"),
                    ),
                    ("sync", msg::reading_sync(), "+3 ms"),
                ],
            ),
            group(
                "network",
                msg::readings_network(),
                &[
                    ("bitrate", msg::reading_bitrate(), "8.2 Mbps"),
                    ("loss", msg::reading_loss(), "0.0 %"),
                    ("rtt", msg::reading_rtt(), "24 ms"),
                ],
            ),
        ],
        health: Health::Fair,
        summary: msg::freezes_last_minute(1, "840 ms"),
        freezes: vec![FreezeLine {
            text: [
                msg::freeze_ago(12),
                "840 ms".to_owned(),
                msg::diagnostics_freeze_network().to_owned(),
            ]
            .join(" \u{b7} "),
            kind: FreezeKind::Network,
        }],
    }
}

/// The card of the user's own screen share: 1080p AV1 on the graphics
/// card, held to the height of the roles.
pub fn share_card() -> StreamCard {
    StreamCard {
        own: true,
        graphs: vec![
            graph(
                "fps",
                msg::reading_fps(),
                "60",
                "60 fps",
                samples(0.98, 0.04, 5),
            ),
            graph(
                "bitrate",
                msg::reading_bitrate(),
                "5.8 Mbps",
                "10 Mbps",
                samples(0.58, 0.12, 6),
            ),
            graph(
                "queue",
                msg::reading_queue(),
                "12 ms",
                "50 ms",
                samples(0.24, 0.2, 7),
            ),
            graph(
                "loss",
                msg::reading_loss(),
                "0.4 %",
                "5 %",
                samples(0.08, 0.14, 8),
            ),
        ],
        groups: vec![
            group(
                "encoder",
                msg::readings_encoder(),
                &[
                    ("size", msg::reading_size(), "1920 \u{d7} 1080"),
                    ("captured", msg::reading_captured(), "2560 \u{d7} 1440"),
                    ("codec", msg::reading_codec(), "AV1"),
                    (
                        "encoder",
                        msg::reading_encoder(),
                        &msg::encoder_hardware("NVENC"),
                    ),
                    ("target", msg::reading_asked(), "60 fps, 6.0 Mbps"),
                    (
                        "limit",
                        msg::reading_role_limit(),
                        "60 fps, 8.0 Mbps, 1080p",
                    ),
                    ("ceiling", msg::reading_ceiling(), "60 fps, 6.0 Mbps"),
                    (
                        "scaling",
                        msg::reading_scaling(),
                        msg::scaling_graphics_card(),
                    ),
                ],
            ),
            group(
                "frames",
                msg::readings_frames(),
                &[
                    ("captured", msg::reading_captured(), "43214"),
                    ("paced", msg::reading_paced_out(), "12"),
                    ("encoded", msg::reading_encoded(), "43190"),
                    ("sent", msg::reading_sent(), "43188"),
                    ("dropped", msg::reading_dropped(), "26"),
                    ("drop-pacing", msg::drop_pacing(), "12"),
                    ("drop-admission", msg::drop_admission(), "14"),
                    ("keyframes", msg::reading_keyframes(), "14"),
                    ("requests", msg::reading_keyframe_requests(), "3"),
                    (
                        "encode",
                        msg::reading_encode(),
                        &msg::reading_mean_longest("4.2 ms", "9.0 ms"),
                    ),
                ],
            ),
            group(
                "network",
                msg::readings_network(),
                &[
                    ("bitrate", msg::reading_bitrate(), "5.8 Mbps"),
                    ("goodput", msg::reading_acknowledged(), "5.7 Mbps"),
                    ("queue", msg::reading_queue(), "12 ms"),
                    (
                        "flight",
                        msg::reading_in_flight(),
                        &msg::reading_peak("148 KB", "512 KB"),
                    ),
                    ("loss", msg::reading_loss(), "0.4 %"),
                    ("rtt", msg::reading_rtt(), "24 ms"),
                    ("decreases", msg::reading_decreases(), "2"),
                ],
            ),
            group(
                "sound",
                msg::readings_sound(),
                &[
                    ("state", msg::reading_state(), msg::reading_on()),
                    ("packets", msg::reading_packets_sent(), "36011"),
                    ("unsent", msg::reading_not_sent(), "0"),
                ],
            ),
        ],
        health: Health::Good,
        summary: msg::share_limit_none().to_owned(),
        freezes: Vec::new(),
    }
}

/// The overlay of an evening in the Night Shift party: four voices, the
/// user's share and ivan's stream.
pub fn overlay() -> Overlay {
    let speaker = |user: u64, name: &str, row: [&str; 5]| SpeakerRow {
        user: UserId(user),
        name: name.to_owned(),
        packets: row[0].to_owned(),
        lost: row[1].to_owned(),
        concealed: row[2].to_owned(),
        late: row[3].to_owned(),
        buffer: row[4].to_owned(),
    };
    Overlay {
        connection: group(
            "connection",
            msg::readings_connection(),
            &[
                ("party", msg::reading_party(), "Night Shift"),
                ("state", msg::reading_state(), msg::reading_connected()),
                ("address", msg::reading_address(), "IPv4"),
                (
                    "rtt",
                    msg::reading_rtt(),
                    &msg::reading_least("24 ms", "18 ms"),
                ),
                ("down", msg::reading_down(), "9.8 Mbps"),
                ("up", msg::reading_up(), "6.1 Mbps"),
                ("loss-up", msg::reading_loss_up(), "0.4 %"),
                ("loss-down", msg::reading_loss_down(), "0.0 %"),
                ("window", msg::reading_window(), "148 KB"),
                ("bandwidth", msg::reading_bandwidth(), "12.4 Mbps"),
                ("queued", msg::reading_queued(), &msg::reading_datagrams(0)),
                (
                    "mtu",
                    msg::reading_datagram_size(),
                    &msg::reading_bytes(1452),
                ),
            ],
        ),
        server: group(
            "server",
            msg::readings_server_s_view(),
            &[
                ("rtt", msg::reading_rtt(), "25 ms"),
                (
                    "queued",
                    msg::reading_video_queued(),
                    &msg::reading_amount_of("12 KB", "512 KB"),
                ),
                ("dropped", msg::reading_frames_dropped(), "0"),
                ("reset", msg::reading_streams_reset(), "0"),
            ],
        ),
        graphs: vec![
            graph(
                "down",
                msg::reading_down(),
                "9.8 Mbps",
                "10 Mbps",
                samples(0.9, 0.16, 11),
            ),
            graph(
                "up",
                msg::reading_up(),
                "6.1 Mbps",
                "10 Mbps",
                samples(0.6, 0.1, 12),
            ),
            graph(
                "rtt",
                msg::reading_rtt(),
                "24 ms",
                "50 ms",
                samples(0.48, 0.12, 13),
            ),
            graph(
                "loss",
                msg::reading_loss(),
                "0.4 %",
                "5 %",
                samples(0.08, 0.14, 14),
            ),
        ],
        microphone: group(
            "microphone",
            msg::readings_microphone(),
            &[
                ("level", msg::reading_level(), "-23 dB"),
                ("gate", msg::reading_gate(), msg::reading_gate_open()),
                ("sent", msg::reading_sent(), "15120 packets"),
                ("overruns", msg::reading_overruns(), "0"),
                ("unsent", msg::reading_not_sent(), "3 packets"),
                ("echo", msg::reading_echo_cancellation(), msg::reading_on()),
                (
                    "denoise",
                    msg::reading_noise_suppression(),
                    msg::reading_on(),
                ),
            ],
        ),
        voice: group(
            "voice",
            msg::readings_voice_received(),
            &[
                ("received", msg::reading_received(), "48211 packets"),
                ("lost", msg::diagnostics_column_lost(), "19"),
                ("late", msg::diagnostics_column_late(), "4"),
                ("dropped", msg::reading_not_played(), "0"),
                ("dropouts", msg::reading_speaker_dropouts(), "0"),
            ],
        ),
        speakers: vec![
            speaker(2, "IceTroll", ["16210", "4", "6", "1", "80 ms"]),
            speaker(4, "ivan", ["14987", "11", "14", "3", "100 ms"]),
            speaker(5, "Sara", ["9120", "2", "3", "0", "80 ms"]),
            speaker(6, "Maks", ["7894", "2", "2", "0", "60 ms"]),
        ],
        streams: vec![
            StreamLine {
                name: [
                    msg::diagnostics_you().to_owned(),
                    msg::diagnostics_screen().to_owned(),
                ]
                .join(" \u{b7} "),
                own: true,
                format: "1080p AV1, NVENC".to_owned(),
                text: [
                    "60 fps".to_owned(),
                    "5.8 Mbps".to_owned(),
                    msg::stream_line_queue(12),
                    msg::stream_line_dropped(26),
                ]
                .join(" \u{b7} "),
                frozen: false,
            },
            StreamLine {
                name: ["ivan".to_owned(), msg::diagnostics_screen().to_owned()].join(" \u{b7} "),
                own: false,
                format: "1440p AV1, NVDEC".to_owned(),
                text: [
                    "60 fps".to_owned(),
                    "8.2 Mbps".to_owned(),
                    msg::stream_line_delay("34 ms"),
                    msg::stream_line_lost(3),
                    msg::stream_line_freezes(1),
                ]
                .join(" \u{b7} "),
                frozen: false,
            },
        ],
        freezes: vec![FreezeLine {
            text: [
                msg::freeze_ago(12),
                "ivan".to_owned(),
                "840 ms".to_owned(),
                msg::diagnostics_freeze_network().to_owned(),
            ]
            .join(" \u{b7} "),
            kind: FreezeKind::Network,
        }],
        process: group(
            "process",
            msg::readings_process(),
            &[("memory", msg::reading_memory(), "186 MB")],
        ),
    }
}

/// Brings the diagnostics in line with what the state says is open: the
/// card of the watched stream with its button, the card of a share while
/// the user shares it and watches nothing, the overlay with its switch.
pub(crate) fn sync(state: &mut ShellState) {
    let me = state.me.user;
    let shown = &mut state.diagnostics;
    match &state.stream_view {
        Some(view) if view.diagnostics_open => {
            let own = view.owner == me;
            if shown.stream.as_ref().is_none_or(|card| card.own != own) {
                shown.stream = Some(if own { share_card() } else { stream_card() });
            }
        }
        _ => shown.stream = None,
    }
    let sharing =
        |source: StreamSource| state.me.room.is_some() && state.me.streams.is_live(source);
    if state.stream_view.is_some()
        || shown
            .share
            .as_ref()
            .is_some_and(|card| !sharing(card.source))
    {
        shown.share = None;
    }
    let on = state.app.is_on(AppSwitch::DiagnosticsOverlay) && state.onboarding.is_none();
    if on && shown.overlay.is_none() {
        shown.overlay = Some(overlay());
    } else if !on {
        shown.overlay = None;
    }
}

/// Opens the card of a share of the user over the room, or closes the one
/// that is open.
pub(crate) fn set_share(state: &mut ShellState, source: Option<StreamSource>) {
    state.diagnostics.share = source
        .filter(|source| state.me.room.is_some() && state.me.streams.is_live(*source))
        .map(|source| ShareCard {
            source,
            card: share_card(),
        });
}

/// Makes the user share their screen into the room they are in, and opens
/// the diagnostics card of that share over the tiles of the room: the
/// room comes into the middle panel, and nothing is watched.
pub fn open_share(state: &mut ShellState) {
    let user = state.me.user;
    let Some(own) = state.me.room.as_ref().map(|own| own.id) else {
        return;
    };
    state.center = CenterView::Room;
    state.stream_view = None;
    state.me.streams.set(StreamSource::Screen, true);
    if let Some(room) = state.voice_rooms.iter_mut().find(|room| room.id == own)
        && !room
            .streams
            .iter()
            .any(|stream| stream.owner == user && stream.source == StreamSource::Screen)
    {
        room.streams.push(RoomStream {
            owner: user,
            source: StreamSource::Screen,
            quality: "1080p, 60 fps, AV1".to_owned(),
            watching: Some(3),
            note: msg::share_note_height(1080),
            sound: true,
            preview: None,
            preview_before: None,
        });
    }
    set_share(state, Some(StreamSource::Screen));
    sync(state);
}

/// The diagnostics a state starts with: nothing is open.
pub(crate) fn none() -> Diagnostics {
    Diagnostics::default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fixture_graph_holds_a_minute() {
        for card in [stream_card(), share_card()] {
            assert_eq!(card.graphs.len(), 4);
            for graph in &card.graphs {
                assert_eq!(graph.samples.len(), GRAPH_SAMPLES, "{}", graph.key);
                assert!(graph.samples.iter().all(|sample| *sample <= GRAPH_FULL));
                assert!(graph.marks.is_empty() || graph.marks.len() == GRAPH_SAMPLES);
            }
        }
        for graph in &overlay().graphs {
            assert_eq!(graph.samples.len(), GRAPH_SAMPLES, "{}", graph.key);
        }
    }

    #[test]
    fn the_fixture_shows_the_memory_of_the_process() {
        // Written as the live window writes it: whole megabytes.
        let overlay = overlay();
        assert_eq!(overlay.process.value("memory"), "186 MB");
        assert!(!overlay.process.reading("memory").unwrap().is_unknown());
    }
}
