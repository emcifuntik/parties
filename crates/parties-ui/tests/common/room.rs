//! The voice room on the phone: states of it, and what the streams paint.

use lurq::{
    images::StreamingImage,
    layout::quad::{Quad, QuadContent},
};
use parties_ui::{
    fixtures::{self, NIGHT_SHIFT, Pictures, ROOM_GENERAL},
    model::{
        Avatar, CameraInset, Corner, Reconnecting, RoomActivity, RoomMember, RoomStream,
        ShellState, StreamSource, UserId, VoiceRoom,
    },
    view_model::StreamSurface,
};

use super::{looks::safe_area, phone::Phone};

/// Who shares the watched screen.
pub const IVAN: UserId = UserId(4);
pub const SARA: UserId = UserId(3);
/// Whose camera is on.
pub const TROLL: UserId = UserId(2);

/// The room with nobody sharing.
pub fn quiet() -> ShellState {
    let mut state = fixtures::glass_room(&Pictures::none());
    room(&mut state).streams.clear();
    state
}

/// Two screens and a camera, with a still of each, and nothing watched.
pub fn shared() -> ShellState {
    fixtures::glass_stream_previews(&Pictures::none())
}

/// [`shared`] with the first screen watched.
pub fn watched() -> ShellState {
    let mut state = shared();
    state.stream_view = fixtures::glass_stream(&Pictures::none()).stream_view;
    let view = state.stream_view.as_mut().expect("a stream is watched");
    view.diagnostics_open = false;
    state
}

/// [`watched`], and who shares has the camera on too.
pub fn with_camera() -> ShellState {
    let mut state = watched();
    let camera = RoomStream {
        owner: IVAN,
        source: StreamSource::Camera,
        ..room(&mut state).streams[2].clone()
    };
    room(&mut state).streams.push(camera);
    state.stream_view.as_mut().unwrap().camera = Some(CameraInset {
        hidden: false,
        corner: Corner::default(),
    });
    state
}

/// [`watched`] with the phone for itself.
pub fn filled(mut state: ShellState) -> ShellState {
    state.stream_view.as_mut().unwrap().fullscreen = true;
    state
}

/// The room the user is in.
pub fn room(state: &mut ShellState) -> &mut VoiceRoom {
    let mut rooms = state.voice_rooms.iter_mut();
    rooms.find(|room| room.id == ROOM_GENERAL).unwrap()
}

pub fn share_music(state: &mut ShellState, owner: UserId) {
    let music = RoomStream {
        owner,
        source: StreamSource::Music,
        quality: String::new(),
        watching: None,
        note: String::new(),
        sound: true,
        preview: None,
        preview_before: None,
    };
    room(state).streams.push(music);
}

/// `count` people in the room, the user in the middle of them.
pub fn crowd(state: &mut ShellState, count: u64) {
    let me = state.me.user;
    let members = &mut room(state).members;
    let person = |number: u64| RoomMember {
        user: UserId(100 + number),
        name: format!("Person {number}"),
        avatar: Avatar::monogram("P"),
        activity: RoomActivity::Listening,
    };
    members.extend((members.len() as u64..count).map(person));
    let place = members.iter().position(|person| person.user == me);
    members.swap(place.unwrap(), count as usize / 2);
}

pub fn acts(state: &mut ShellState, user: UserId, activity: RoomActivity) {
    let mut members = room(state).members.iter_mut();
    members.find(|person| person.user == user).unwrap().activity = activity;
}

pub fn lose(phone: &mut Phone) {
    phone.change(|state| {
        state.reconnecting = Some(Reconnecting {
            party_id: Some(NIGHT_SHIFT),
            party: state.party.name.clone(),
            attempt: 1,
            next_try: String::new(),
            rejoin: Some(state.voice_rooms[0].name.clone()),
        });
    });
}

/// A live picture of `size`, as the engine gives the window one.
pub fn surface(owner: UserId, source: StreamSource, size: (u32, u32)) -> StreamSurface {
    let bytes = (size.0 * size.1 * 3 / 2) as usize;
    let image = StreamingImage::new_nv12(vec![128; bytes], size.0, size.1).image_data();
    StreamSurface {
        owner,
        source,
        image,
    }
}

/// Gives the window live pictures.
pub fn live(phone: &mut Phone, surfaces: Vec<StreamSurface>) {
    phone.window.model.set_stream_surfaces(surfaces);
    phone.settle();
}

/// The live pictures that are painted.
pub fn videos(phone: &Phone) -> Vec<Quad> {
    let mut quads = phone.window.tree.painted_quads();
    quads.retain(|quad| matches!(quad.content, QuadContent::Video { .. }));
    quads
}

/// Where `quad` is seen: the toolkit moves it to its place, and paints one
/// that is larger with a transform about a point of it.
pub fn seen(quad: &Quad) -> (f32, f32, f32, f32) {
    let scale = (quad.transform.a, quad.transform.d);
    let middle = [quad.width / 2.0, quad.height / 2.0];
    let origin = quad.transform_origin.unwrap_or(middle);
    (
        quad.x + origin[0] * (1.0 - scale.0),
        quad.y + origin[1] * (1.0 - scale.1),
        quad.width * scale.0,
        quad.height * scale.1,
    )
}

/// What goes from the picture after a while.
pub const PARTS: [&str; 4] = [
    "phone-stream-shrink",
    "phone-stream-owner",
    "phone-stream-mic",
    "phone-stream-sound",
];

/// The stream of `state` over the whole phone, a moment after it came.
pub fn fill(state: ShellState, size: (u32, u32)) -> Phone {
    let mut phone = Phone::sized(watched(), size, safe_area(size));
    phone.press("phone-tab-room");
    phone.window.model.apply(filled(state));
    phone.window.pass();
    phone.advance(500);
    phone.sent();
    assert!(phone.exists("phone-stream-picture"));
    phone
}

/// Gives the watched stream a live picture in the next frame, with no time
/// going by.
pub fn at_once(phone: &mut Phone, size: (u32, u32)) {
    let model = &phone.window.model;
    model.set_stream_surfaces(vec![surface(IVAN, StreamSource::Screen, size)]);
    phone.window.pass();
}

/// Which of the parts are there.
pub fn parts(phone: &mut Phone) -> Vec<&'static str> {
    let is_there = |id: &&str| phone.window.exists(id);
    PARTS.into_iter().filter(is_there).collect()
}

/// A tap of a finger on the picture, and the time after which it cannot be
/// the first of two.
pub fn tap(phone: &mut Phone, at: (f32, f32)) {
    phone.touch(at);
    for _ in 0..4 {
        phone.advance(100);
        let now = phone.now();
        phone.window.tree.finger_tick(now);
    }
    phone.window.pass();
}

/// Whether neither of two boxes lies over the other.
pub fn is_apart(one: (f32, f32, f32, f32), other: (f32, f32, f32, f32)) -> bool {
    one.0 + one.2 <= other.0
        || other.0 + other.2 <= one.0
        || one.1 + one.3 <= other.1
        || other.1 + other.3 <= one.1
}
