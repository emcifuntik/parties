//! Fixture data of music: the menu that shares it, and a room in which
//! somebody does.

use super::{Pictures, ROOM_GENERAL, ROOM_LATE_NIGHT, glass_room};
use crate::{
    model::{MusicChoice, MusicMenu, RoomStream, ShellState, StreamSource, UserId},
    msg,
};

/// What plays sound on the fixture's machine, besides the machine itself.
const MUSIC_APPLICATIONS: [&str; 3] = ["Spotify", "foobar2000", "Firefox"];

/// The music menu on the fixture's applications, for music that goes into
/// `room`: everything the machine plays is chosen.
pub(crate) fn music_menu(room: &str) -> MusicMenu {
    let sources: Vec<MusicChoice> = (1..)
        .zip(std::iter::once(msg::music_everything()).chain(MUSIC_APPLICATIONS))
        .map(|(id, name)| MusicChoice {
            id,
            name: name.to_owned(),
            system: id == 1,
        })
        .collect();
    MusicMenu {
        room: room.to_owned(),
        sources,
        looking: false,
        selected: Some(1),
    }
}

/// The music menu of the Glass design: the voice room with "Share music"
/// over it.
pub fn glass_music_menu(pictures: &Pictures) -> ShellState {
    let mut state = glass_room(pictures);
    state.music_menu = Some(music_menu("General"));
    state
}

/// The music `owner` shares into a room.
pub(super) fn music_of(owner: UserId) -> RoomStream {
    RoomStream {
        owner,
        source: StreamSource::Music,
        quality: String::new(),
        watching: None,
        note: String::new(),
        sound: false,
        preview: None,
        preview_before: None,
    }
}

/// The voice room while members share music: IceTroll into the room of the
/// user, who speaks over it, and Liam into another one.
pub fn glass_music(pictures: &Pictures) -> ShellState {
    let mut state = glass_room(pictures);
    for (room, owner) in [(ROOM_GENERAL, UserId(2)), (ROOM_LATE_NIGHT, UserId(7))] {
        if let Some(room) = state
            .voice_rooms
            .iter_mut()
            .find(|listed| listed.id == room)
        {
            room.streams.push(music_of(owner));
        }
    }
    state
}
