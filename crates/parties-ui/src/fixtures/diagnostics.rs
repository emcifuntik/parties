//! The diagnostics on made-up data: numbers as an evening in the Night
//! Shift party gives them, so that the card of a stream, the card of a
//! share and the overlay can be drawn and clicked without an engine.

use crate::model::{
    AppSwitch, CenterView, Diagnostics, FreezeKind, FreezeLine, GRAPH_FULL, GRAPH_SAMPLES, Graph,
    Health, Overlay, Reading, ReadingGroup, RoomStream, ShareCard, ShellState, SpeakerRow,
    StreamCard, StreamLine, StreamSource, UserId,
};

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
                ..graph("fps", "fps", "60", "60 fps", fps)
            },
            graph(
                "bitrate",
                "bitrate",
                "8.2 Mbps",
                "10 Mbps",
                samples(0.82, 0.14, 2),
            ),
            graph(
                "delay",
                "playout delay",
                "34 ms",
                "50 ms",
                samples(0.66, 0.2, 3),
            ),
            graph("loss", "frames lost", "0.0 %", "5 %", loss),
        ],
        groups: vec![
            group(
                "picture",
                "Picture",
                &[
                    ("size", "size", "2560 \u{d7} 1440"),
                    ("codec", "codec", "AV1"),
                    ("decoder", "decoder", "NVDEC, hardware"),
                    ("source", "shown from", "graphics card"),
                    ("received", "received", "21604"),
                    ("decoded", "decoded", "21598"),
                    ("shown", "shown", "21571"),
                    ("lost", "lost", "3"),
                    ("dropped", "dropped", "30"),
                    (
                        "drop-awaiting-keyframe",
                        "\u{b7} waiting for a keyframe",
                        "3",
                    ),
                    ("drop-picture-superseded", "\u{b7} not drawn in time", "27"),
                    ("keyframes", "keyframes", "9"),
                    ("requests", "keyframe requests", "1 sent"),
                ],
            ),
            group(
                "sound",
                "Sound",
                &[
                    ("packets", "packets", "17980"),
                    ("lost", "lost", "4"),
                    ("concealed", "concealed", "2"),
                    ("late", "late", "0"),
                    ("buffer", "buffer", "60 ms"),
                ],
            ),
            group(
                "timing",
                "Timing",
                &[
                    ("jitter", "jitter", "21 ms"),
                    ("delay", "playout delay", "34 ms"),
                    ("decode", "decode", "2.1 ms, longest 6.4 ms"),
                    ("sync", "sync", "+3 ms"),
                ],
            ),
            group(
                "network",
                "Network",
                &[
                    ("bitrate", "bitrate", "8.2 Mbps"),
                    ("loss", "loss", "0.0 %"),
                    ("rtt", "RTT", "24 ms"),
                ],
            ),
        ],
        health: Health::Fair,
        summary: "1 freeze in the last minute, longest 840 ms".to_owned(),
        freezes: vec![FreezeLine {
            text: "12 s ago \u{b7} 840 ms \u{b7} network".to_owned(),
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
            graph("fps", "fps", "60", "60 fps", samples(0.98, 0.04, 5)),
            graph(
                "bitrate",
                "bitrate",
                "5.8 Mbps",
                "10 Mbps",
                samples(0.58, 0.12, 6),
            ),
            graph("queue", "queue", "12 ms", "50 ms", samples(0.24, 0.2, 7)),
            graph("loss", "loss", "0.4 %", "5 %", samples(0.08, 0.14, 8)),
        ],
        groups: vec![
            group(
                "encoder",
                "Encoder",
                &[
                    ("size", "size", "1920 \u{d7} 1080"),
                    ("captured", "captured", "2560 \u{d7} 1440"),
                    ("codec", "codec", "AV1"),
                    ("encoder", "encoder", "NVENC, hardware"),
                    ("target", "target", "60 fps, 6.0 Mbps"),
                    ("limit", "role limit", "60 fps, 8.0 Mbps, 1080p"),
                    ("ceiling", "ceiling", "60 fps, 6.0 Mbps"),
                    ("scaling", "scaling", "on the graphics card"),
                ],
            ),
            group(
                "frames",
                "Frames",
                &[
                    ("captured", "captured", "43214"),
                    ("paced", "paced out", "12"),
                    ("encoded", "encoded", "43190"),
                    ("sent", "sent", "43188"),
                    ("dropped", "dropped", "26"),
                    ("drop-pacing", "\u{b7} over the frame rate", "12"),
                    ("drop-admission", "\u{b7} held back by the connection", "14"),
                    ("keyframes", "keyframes", "14"),
                    ("requests", "keyframe requests", "3"),
                    ("encode", "encode", "4.2 ms, longest 9.0 ms"),
                ],
            ),
            group(
                "network",
                "Network",
                &[
                    ("bitrate", "bitrate", "5.8 Mbps"),
                    ("goodput", "acknowledged", "5.7 Mbps"),
                    ("queue", "queue", "12 ms"),
                    ("flight", "in flight", "148 KB, peak 512 KB"),
                    ("loss", "loss", "0.4 %"),
                    ("rtt", "RTT", "24 ms"),
                    ("decreases", "decreases", "2"),
                ],
            ),
            group(
                "sound",
                "Sound",
                &[
                    ("state", "state", "on"),
                    ("packets", "packets sent", "36011"),
                    ("unsent", "not sent", "0"),
                ],
            ),
        ],
        health: Health::Good,
        summary: "Nothing holds this share back".to_owned(),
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
            "Connection",
            &[
                ("party", "party", "Night Shift"),
                ("state", "state", "connected"),
                ("address", "address", "IPv4"),
                ("rtt", "RTT", "24 ms, least 18 ms"),
                ("down", "down", "9.8 Mbps"),
                ("up", "up", "6.1 Mbps"),
                ("loss-up", "loss up", "0.4 %"),
                ("loss-down", "loss down", "0.0 %"),
                ("window", "window", "148 KB"),
                ("bandwidth", "bandwidth", "12.4 Mbps"),
                ("queued", "queued", "0 datagrams"),
                ("mtu", "datagram size", "1452 bytes"),
            ],
        ),
        server: group(
            "server",
            "Server's view",
            &[
                ("rtt", "RTT", "25 ms"),
                ("queued", "video queued", "12 KB of 512 KB"),
                ("dropped", "frames dropped", "0"),
                ("reset", "streams reset", "0"),
            ],
        ),
        graphs: vec![
            graph(
                "down",
                "down",
                "9.8 Mbps",
                "10 Mbps",
                samples(0.9, 0.16, 11),
            ),
            graph("up", "up", "6.1 Mbps", "10 Mbps", samples(0.6, 0.1, 12)),
            graph("rtt", "RTT", "24 ms", "50 ms", samples(0.48, 0.12, 13)),
            graph("loss", "loss", "0.4 %", "5 %", samples(0.08, 0.14, 14)),
        ],
        microphone: group(
            "microphone",
            "Microphone",
            &[
                ("level", "level", "-23 dB"),
                ("gate", "gate", "open"),
                ("sent", "sent", "15120 packets"),
                ("overruns", "overruns", "0"),
                ("unsent", "not sent", "3 packets"),
                ("echo", "echo cancellation", "on"),
                ("denoise", "noise suppression", "on"),
            ],
        ),
        voice: group(
            "voice",
            "Voice received",
            &[
                ("received", "received", "48211 packets"),
                ("lost", "lost", "19"),
                ("late", "late", "4"),
                ("dropped", "not played", "0"),
                ("dropouts", "speaker dropouts", "0"),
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
                name: "You \u{b7} screen".to_owned(),
                own: true,
                format: "1080p AV1, NVENC".to_owned(),
                text: "60 fps \u{b7} 5.8 Mbps \u{b7} queue 12 ms \u{b7} 26 dropped".to_owned(),
                frozen: false,
            },
            StreamLine {
                name: "ivan \u{b7} screen".to_owned(),
                own: false,
                format: "1440p AV1, NVDEC".to_owned(),
                text: "60 fps \u{b7} 8.2 Mbps \u{b7} delay 34 ms \u{b7} 3 lost \u{b7} 1 freeze"
                    .to_owned(),
                frozen: false,
            },
        ],
        freezes: vec![FreezeLine {
            text: "12 s ago \u{b7} ivan \u{b7} 840 ms \u{b7} network".to_owned(),
            kind: FreezeKind::Network,
        }],
        process: group("process", "Process", &[("memory", "memory", "186 MB")]),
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
            note: "Sent at 1080p: the limit of your roles".to_owned(),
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
