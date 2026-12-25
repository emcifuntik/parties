//! Fixture data of the strip under a stream that is watched: a room by how
//! many streams and how many people it has.

use super::{Pictures, ROOM_GENERAL, glass_people, stream_stats, stream_stills};
use crate::model::{Picture, RoomStream, ShellState, StreamSource, StreamView};

/// The voice room with `streams` streams, the first of them on show, and
/// `people` who share none, the user the first of these. Every third stream
/// is a camera; each has a still, except the last of three or more, whose
/// first picture is still to come.
pub fn glass_strip(pictures: &Pictures, streams: usize, people: usize) -> ShellState {
    let people = people.max(1);
    let mut state = glass_people(pictures, streams + people, false);
    let Some(room) = state
        .voice_rooms
        .iter_mut()
        .find(|room| room.id == ROOM_GENERAL)
    else {
        return state;
    };
    let stills: Vec<Picture> = stream_stills().map(|(still, _)| still).into();
    let owners = room.members.iter().skip(1).take(streams).enumerate();
    room.streams = owners
        .map(|(index, member)| RoomStream {
            owner: member.user,
            source: if index % 3 == 2 {
                StreamSource::Camera
            } else {
                StreamSource::Screen
            },
            quality: "1080p, 30 fps, AV1".to_owned(),
            watching: None,
            note: String::new(),
            sound: false,
            preview: (index < 2 || index + 1 < streams)
                .then(|| stills[index % stills.len()].clone()),
            preview_before: None,
        })
        .collect();
    state.stream_view = room.streams.first().map(|first| StreamView {
        owner: first.owner,
        source: first.source,
        volume: 70,
        has_sound: true,
        muted: false,
        diagnostics_open: false,
        fullscreen: false,
        problem: String::new(),
        camera: None,
        popped_out: false,
        stats: stream_stats(),
    });
    state
}
