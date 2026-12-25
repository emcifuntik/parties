//! The viewer of a picture on the phone: a message with pictures, the way
//! into the viewer, and what it is told.

use lurq::{
    app::events::TouchPhase, images::ImageData, layout::quad::QuadContent, node::color::Color,
};
use parties_ui::{
    fixtures::sample_picture,
    model::{Attachment, FullPicture, MessageId, PictureViewer, ShellState, Transfer},
    theme::Tokens,
    view_model::FullPixels,
};

use super::{
    looks::{ink, texts},
    phone::Phone,
    phone_chat::{IMAGES, image, kinds, open_at},
    room::seen,
};

/// The attachment of the first picture. The others follow it.
pub const FIRST: u64 = 71;
/// What can lie over the picture.
pub const PARTS: [&str; 5] = [
    "phone-viewer-close",
    "phone-viewer-from",
    "phone-viewer-steps",
    "phone-viewer-zoom",
    "phone-viewer-save",
];
pub const SAVE: &str = "phone-viewer-save";
pub const ZOOM: &str = "phone-viewer-zoom";
pub const PREVIOUS: &str = "phone-viewer-previous";
pub const NEXT: &str = "phone-viewer-next";
/// A finger to the side, on the ground beside the picture: to the next page,
/// and to the one before.
pub const LEFT: ((f32, f32), (f32, f32)) = ((300.0, 620.0), (60.0, 620.0));
pub const RIGHT: ((f32, f32), (f32, f32)) = ((60.0, 620.0), (300.0, 620.0));

/// The chat with a message of `count` pictures, whose small copies are here.
pub fn came(count: u64) -> ShellState {
    let mut state = kinds();
    let entry = state.chat.message_mut(MessageId(IMAGES)).unwrap();
    entry.attachments = (0..count)
        .map(|more| with_copy(image(FIRST + more)))
        .collect();
    state
}

/// The same before any small copy is here.
pub fn came_bare(count: u64) -> ShellState {
    let mut state = came(count);
    let entry = state.chat.message_mut(MessageId(IMAGES)).unwrap();
    for file in &mut entry.attachments {
        if let Attachment::Image { picture, .. } = file {
            *picture = None;
        }
    }
    state
}

/// The message loses the picture `attachment`, and the viewer says so in the
/// same frame.
pub fn remove(phone: &mut Phone, attachment: u64) {
    phone.begin(|state| {
        let entry = state.chat.message_mut(MessageId(IMAGES)).unwrap();
        entry.attachments.retain(|file| file.id() != attachment);
        let Some(was) = state.chat.viewer.take() else {
            return;
        };
        let now = PictureViewer::on(&state.chat, was.attachment);
        state.chat.viewer = now.map(|now| PictureViewer {
            full: was.full,
            pixels: was.pixels,
            pages: (was.pages.into_iter())
                .filter(|page| page.attachment != attachment)
                .collect(),
            ..now
        });
    });
}

fn with_copy(mut file: Attachment) -> Attachment {
    if let Attachment::Image { picture, .. } = &mut file {
        *picture = Some(sample_picture());
    }
    file
}

/// The page of the channel, scrolled to the picture `attachment`.
pub fn at_picture(state: ShellState, size: (u32, u32), attachment: u64) -> Phone {
    let mut phone = open_at(state, size);
    let (x, y, width, height) = phone.bounds("phone-messages");
    let middle = (x + width / 2.0, y + height / 2.0);
    let id = format!("attachment-{attachment}");
    for _ in 0..60 {
        if phone.exists(&id) {
            let (_, at, _, high) = phone.bounds(&id);
            let centre = at + high / 2.0;
            if centre > y && centre < y + height {
                return phone;
            }
        }
        phone.scroll(middle, -height * 0.3);
    }
    panic!("no {id} in view");
}

/// The viewer on the first of `count` pictures, a moment after a tap opened
/// it. Its full picture is on its way.
pub fn opened(count: u64, size: (u32, u32)) -> Phone {
    opened_at(count, size, FIRST)
}

pub fn opened_at(count: u64, size: (u32, u32), attachment: u64) -> Phone {
    opened_in(came(count), size, attachment)
}

/// The viewer on a picture of the message in `state`.
pub fn opened_in(state: ShellState, size: (u32, u32), attachment: u64) -> Phone {
    let mut phone = at_picture(state, size, attachment);
    tap_at(&mut phone, &format!("attachment-{attachment}"));
    assert!(is_open(&mut phone), "{size:?}");
    phone.sent();
    phone
}

/// The same once the full picture, a wide one, is here.
pub fn ready(count: u64, size: (u32, u32)) -> Phone {
    let mut phone = opened(count, size);
    comes(&mut phone, FIRST, (1376, 768));
    run(&mut phone, 300);
    phone
}

/// Draws what follows for `millis`, a frame after the other, with what a
/// finger that lifted left moving.
pub fn run(phone: &mut Phone, millis: u64) {
    run_in_frames_of(phone, 16, millis);
}

/// The same with a frame every `each` milliseconds.
pub fn run_in_frames_of(phone: &mut Phone, each: u64, millis: u64) {
    for _ in 0..millis.div_ceil(each) {
        phone.advance(each);
        let now = phone.now();
        phone.window.tree.finger_tick(now);
        phone.window.pass();
    }
}

/// The full picture of `attachment` is here, of so many pixels.
pub fn comes(phone: &mut Phone, attachment: u64, (width, height): (u32, u32)) {
    let bytes = vec![200; (width * height * 4) as usize];
    let pixels = ImageData::from_rgba(bytes, width, height);
    let full = FullPixels::new(attachment, vec![pixels]);
    phone.window.model.set_full_picture(full);
    viewer(phone, |viewer| {
        viewer.full = FullPicture::Ready;
        viewer.pixels = Some((width, height));
    });
}

/// Changes what the state says of the viewer, and draws it.
pub fn viewer(phone: &mut Phone, change: impl FnOnce(&mut PictureViewer)) {
    phone.begin(|state| change(state.chat.viewer.as_mut().expect("it is open")));
    phone.advance(16);
}

/// A finger that goes over the picture in 200 ms, and `after` that.
pub fn flick(phone: &mut Phone, (from, to): ((f32, f32), (f32, f32)), after: u64) {
    drag(phone, from, to);
    phone
        .window
        .tree
        .finger(1, TouchPhase::End, to.0, to.1, None);
    run(phone, after);
}

/// The same finger, which stays down.
pub fn drag(phone: &mut Phone, from: (f32, f32), to: (f32, f32)) {
    (phone.window.tree).finger(1, TouchPhase::Start, from.0, from.1, None);
    for step in 1..=10 {
        phone.advance(20);
        let part = step as f32 / 10.0;
        let x = from.0 + (to.0 - from.0) * part;
        phone.window.tree.finger(1, TouchPhase::Move, x, to.1, None);
    }
}

/// The page that is in the window, and nothing of another one.
pub fn page(phone: &mut Phone) -> usize {
    let shown: Vec<usize> = (0..10)
        .filter(|at| {
            let id = format!("phone-viewer-strip-page-{at}");
            phone.exists(&id) && phone.bounds(&id).0.abs() < 0.5
        })
        .collect();
    let [one] = shown[..] else {
        panic!("one page, and not {shown:?}");
    };
    one
}

pub fn is_open(phone: &mut Phone) -> bool {
    phone.exists("phone-viewer")
}

/// Which picture the state shows, from 0.
pub fn place(phone: &Phone) -> usize {
    phone.window.model.picture_viewer().expect("open").place
}

/// Saving the picture that is looked at got this far.
pub fn saving(phone: &mut Phone, now: Transfer) {
    phone.begin(|state| {
        let viewer = state.chat.viewer.as_mut().expect("it is open");
        viewer.download = now;
        let id = viewer.attachment;
        let entry = state.chat.message_mut(MessageId(IMAGES)).unwrap();
        for file in &mut entry.attachments {
            if let Attachment::Image {
                id: of, download, ..
            } = file
                && *of == id
            {
                *download = now;
            }
        }
    });
    phone.advance(16);
}

/// A finger taps the middle of `id`, and lifts long enough ago to be the only
/// one of two.
pub fn tap_at(phone: &mut Phone, id: &str) {
    let (x, y, width, height) = phone.bounds(id);
    super::room::tap(phone, (x + width / 2.0, y + height / 2.0));
}

/// The parts are gone by themselves, and a tap beside the picture brings them.
pub fn bring_parts(phone: &mut Phone) {
    phone.settle();
    assert_eq!(parts(phone).len(), 0);
    tap_beside(phone);
    assert_ne!(parts(phone).len(), 0);
}

/// A tap on the ground, and what it does.
pub fn tap_beside(phone: &mut Phone) {
    super::room::tap(phone, (195.0, 620.0));
    run(phone, 700);
}

/// The colours of what is written on the part `id`: the last ones painted
/// there, over what is written in the chat under the viewer.
pub fn written(phone: &mut Phone, id: &str) -> Vec<Color> {
    let count = texts(phone, id).len();
    let mut colors = ink(phone, id);
    colors.split_off(colors.len() - count)
}

/// Which of the parts are there.
pub fn parts(phone: &mut Phone) -> Vec<&'static str> {
    let is_there = |id: &&str| phone.exists(id);
    PARTS.into_iter().filter(is_there).collect()
}

/// The pictures of the viewer that are in the window, where they are painted.
pub fn painted(phone: &Phone) -> Vec<(f32, f32, f32, f32)> {
    let ground = Tokens::for_light(phone.window.model.light()).behind_video;
    let quads = phone.window.tree.painted_quads();
    let is_ground = |content: &QuadContent| matches!(content, QuadContent::Rect { color, .. } if *color == ground);
    let under = quads
        .iter()
        .rposition(|quad| is_ground(&quad.content))
        .expect("the viewer is painted");
    let width = quads[under].width;
    let mut found: Vec<_> = quads[under..]
        .iter()
        .filter(|quad| matches!(quad.content, QuadContent::Image { .. }))
        .map(seen)
        // The small picture of who sent it is none of them.
        .filter(|(_, _, wide, _)| *wide > 28.5)
        .filter(|(x, _, wide, _)| *x < width - 0.5 && x + wide > 0.5)
        .collect();
    // A picture that is closer is drawn twice, from more of its pixels.
    found.dedup();
    found
}

/// The one picture in the window.
pub fn picture(phone: &Phone) -> (f32, f32, f32, f32) {
    let found = painted(phone);
    let [one] = found[..] else {
        panic!("one picture, and not {found:?}");
    };
    one
}

pub fn double_tap(phone: &mut Phone, at: (f32, f32)) {
    // Late enough to be no third tap.
    phone.advance(400);
    phone.touch(at);
    phone.advance(60);
    phone.touch(at);
    phone.advance(400);
    let now = phone.now();
    phone.window.tree.finger_tick(now);
    phone.window.pass();
    phone.window.pass();
}

/// Two fingers in the middle of the window, `from` and then `to` away from it.
pub fn pinch(phone: &mut Phone, from: f32, to: f32) {
    let (_, _, width, height) = phone.bounds("phone-viewer");
    let (x, y) = (width / 2.0, height / 2.0);
    let tree = &mut phone.window.tree;
    tree.finger(1, TouchPhase::Start, x - from, y, None);
    tree.finger(2, TouchPhase::Start, x + from, y, None);
    for step in 1..=10 {
        let apart = from + (to - from) * step as f32 / 10.0;
        tree.finger(1, TouchPhase::Move, x - apart, y, None);
        tree.finger(2, TouchPhase::Move, x + apart, y, None);
    }
    tree.finger(1, TouchPhase::End, x - to, y, None);
    tree.finger(2, TouchPhase::End, x + to, y, None);
    phone.window.pass();
    phone.advance(400);
}
