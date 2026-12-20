//! Motion: the one place where durations, easing curves and the named
//! movements of the interface are chosen.
//!
//! Components never write a duration, a curve or a keyframe themselves.
//! They name what happens ([`Enter`], [`Exit`], a named transition such as
//! [`fill`]) and the builders take it through [`Animated`].
//!
//! The toolkit has two means, and both are used:
//!
//! - a *transition* follows a value a render changed (a colour, an opacity,
//!   a transform) from where it is drawn now to where it is headed. It can
//!   be turned round at any moment, so everything that has two states
//!   (hover, a switch, a selection) uses one;
//! - a *keyframe animation* plays from the moment an element is mounted, or
//!   when it is removed (its exit), which a transition cannot do. The
//!   keyframes live in the tree, so [`install`] must be given every tree
//!   the views are mounted in. A tree that was not given them draws the
//!   same interface without the entrances.
//!
//! Nothing here delays a state change or takes input away: an entrance is
//! drawn over an element that is already there and already takes the
//! pointer, and what leaves stops taking it at once.
//!
//! # Reduced motion
//!
//! [`Motion::Reduced`] is what the system's setting or the switch on the
//! Appearance page asks for. Then nothing slides, grows or scales: what
//! lies over the window (a dialog, a menu, a notice of the stream) fades
//! in [`duration::FAST`], and what is part of the layout (a panel, a row)
//! is there, or gone, at once. Colours still blend: a blend is no motion.

use lurq::{
    animation::{
        AnimatableProperty, Animation, AnimationFillMode, Keyframes, KeyframesId, Transition,
    },
    app::{PassReport, Tree, component::Component, ctx::Ctx},
    components::{Column, Row, Spacer, Stack},
    core::Signal,
    node::{Element, Outline, color::Color, transform::Transform2D},
};

use super::{
    metrics::{LIST_ROW_SLOTS, PANEL_GAP, SIDE_PANEL_WIDTH, TOAST_GAP, TOAST_HEIGHTS},
    tokens::Surface,
};

/// What keeps every movement going to its end while a stream is on show.
///
/// A window that shows a live stream is drawn by the toolkit from the
/// list of its last pass, with the new picture of the stream put in: a
/// movement of the interface that runs meanwhile is not taken a step
/// further by such a frame, and waits for whatever draws the window anew
/// (a fade that the idle timer of a stream on the whole screen started
/// waited for the pointer; a list of the Video page opened at the pace of
/// the camera). The pulse beats after each frame that showed a stream
/// while something moved ([`FramePulse::after_frame`], for the window's
/// `on_paint`), and a beat makes the next frame a whole pass
/// ([`FrameDriver`], mounted by the shell). Nothing beats in a window at
/// rest, and nothing beats without a stream: there the toolkit asks for
/// the frames of a movement itself.
#[derive(Clone, Debug)]
pub struct FramePulse(Signal<u64>);

impl FramePulse {
    pub fn new() -> Self {
        Self(Signal::new(0))
    }

    /// Call after each frame the window presented, with the tree and what
    /// the pass said of itself.
    pub fn after_frame(&self, tree: &Tree, report: PassReport) {
        if report.reasons.continuous_redraw_image && tree.has_active_timeline() {
            self.0.update(|beats| *beats = beats.wrapping_add(1));
        }
    }
}

impl Default for FramePulse {
    fn default() -> Self {
        Self::new()
    }
}

/// One window has one pulse.
impl PartialEq for FramePulse {
    fn eq(&self, other: &Self) -> bool {
        self.0.id() == other.0.id()
    }
}

/// Follows the [`FramePulse`] of its window and draws nothing: being
/// rendered again is what makes the pass after a beat a whole one.
pub struct FrameDriver;

impl Component for FrameDriver {
    type Props = FramePulse;

    fn create(_ctx: &mut Ctx) -> Self {
        Self
    }

    fn render(&self, ctx: &mut Ctx) -> impl Into<Element> {
        let _beats = ctx.props::<FramePulse>().0.get();
        Spacer::new().absolute(0.0, 0.0, 0.0, 0.0)
    }
}

/// How long things take, in milliseconds. Four steps, and no others.
///
/// A movement must be seen as one: at sixty frames a second, at thirty,
/// and when the frame after a press, which renders and lays out anew, is
/// a slow one. With the curves below no frame carries more than a fifth
/// of the way at sixty frames a second, and a first frame that took fifty
/// milliseconds carries no more than two fifths.
pub mod duration {
    /// A colour that follows the pointer, a ring, the way out of a menu.
    pub const FAST: u64 = 140;
    /// The way in of a menu, a row or a tile; a switch.
    pub const BASE: u64 = 220;
    /// The way in of a dialog, a view, a panel; a notice.
    pub const SLOW: u64 = 320;
    /// What should not be noticed going: the controls over a stream that
    /// fills the screen.
    pub const SLOWER: u64 = 480;
}

/// The curves. A way in decelerates, a way out accelerates, and what moves
/// between two states it can return from does both.
///
/// No curve starts at its full speed. One that does (the usual "ease out",
/// and the toolkit's spring) spends half of its way in the first frames,
/// and the first frame after a press is the slowest: the element is then
/// seen nearly in place at once, which reads as no movement at all.
pub mod easing {
    use lurq::animation::Easing;

    /// Between two states: a colour, the thumb of a switch.
    pub const STANDARD: Easing = Easing::CubicBezier {
        x1: 0.4,
        y1: 0.0,
        x2: 0.2,
        y2: 1.0,
    };
    /// A way in: it gathers speed in its first frames, then settles.
    pub const ENTER: Easing = Easing::CubicBezier {
        x1: 0.3,
        y1: 0.2,
        x2: 0.2,
        y2: 1.0,
    };
    /// A way out: it gathers speed and is gone.
    pub const EXIT: Easing = Easing::CubicBezier {
        x1: 0.4,
        y1: 0.0,
        x2: 1.0,
        y2: 1.0,
    };
    /// What has weight (a dialog, a panel, a notice): quicker at first
    /// than [`ENTER`] and longer in coming to rest, without passing its
    /// end.
    pub const SPRING: Easing = Easing::CubicBezier {
        x1: 0.25,
        y1: 0.35,
        x2: 0.2,
        y2: 1.0,
    };
}

/// Distances and scales of the movements, in logical pixels.
mod travel {
    /// A view or a dialog rises this far into place.
    pub(super) const VIEW: f32 = 10.0;
    /// A page, a row or a menu moves this far.
    pub(super) const SMALL: f32 = 6.0;
    /// A dialog and a menu grow from this scale; a tile from the second.
    pub(super) const POP: f32 = 0.96;
    pub(super) const TILE: f32 = 0.94;
    /// A notice comes down from this far above its place.
    pub(super) const NOTICE: f32 = 8.0;
}

/// How much the interface moves.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Motion {
    /// Everything this module describes.
    #[default]
    Full,
    /// Fades in place of movement; see the module documentation.
    Reduced,
}

impl Motion {
    /// The motion for a window whose user, or whose system, asked for less.
    pub const fn reduced_if(reduced: bool) -> Self {
        if reduced { Self::Reduced } else { Self::Full }
    }

    pub const fn is_reduced(self) -> bool {
        matches!(self, Self::Reduced)
    }

    /// The animation an element comes in with; `None` when it is there at
    /// once.
    pub fn enter(self, enter: Enter) -> Option<Animation> {
        let (frames, duration, easing) = match (self, enter) {
            (Self::Full, Enter::Fade) => (Frames::FadeIn, duration::BASE, easing::STANDARD),
            (Self::Full, Enter::Layer) => (Frames::FadeIn, duration::BASE, easing::STANDARD),
            (Self::Full, Enter::Dialog) => (Frames::PopIn, duration::SLOW, easing::SPRING),
            (Self::Full, Enter::MenuBelow) => (Frames::DropIn, duration::BASE, easing::ENTER),
            (Self::Full, Enter::MenuAbove) => (Frames::LiftIn, duration::BASE, easing::ENTER),
            (Self::Full, Enter::View) => (Frames::RiseIn, duration::SLOW, easing::ENTER),
            (Self::Full, Enter::Page) => (Frames::RiseSmallIn, duration::BASE, easing::ENTER),
            (Self::Full, Enter::Row) => (Frames::RiseSmallIn, duration::BASE, easing::ENTER),
            (Self::Full, Enter::Tile) => (Frames::TileIn, duration::BASE, easing::ENTER),
            (Self::Full, Enter::SidePanel) => (Frames::SidePanelIn, duration::SLOW, easing::SPRING),
            (Self::Full, Enter::Notice(lines)) => {
                (Frames::NoticeIn(lines), duration::SLOW, easing::SPRING)
            }
            // What lies over the window still fades; what is in the layout
            // is there at once.
            (
                Self::Reduced,
                Enter::Fade | Enter::Layer | Enter::Dialog | Enter::MenuBelow | Enter::MenuAbove,
            ) => (Frames::FadeIn, duration::FAST, easing::STANDARD),
            (Self::Reduced, Enter::View | Enter::Page) => {
                (Frames::FadeIn, duration::FAST, easing::STANDARD)
            }
            (Self::Reduced, Enter::Row | Enter::Tile | Enter::SidePanel | Enter::Notice(_)) => {
                return None;
            }
        };
        let animation = Animation::new(frames.id())
            .duration_ms(duration)
            .easing(easing);
        // What grows into the layout keeps its last pose, which is the
        // size it has without the motion: the toolkit lays an element out
        // again at the end of a run only when the run leaves a pose
        // behind, and without that the layout would stay at the last
        // step before the end, a fraction of a pixel short.
        Some(match frames {
            Frames::SidePanelIn | Frames::NoticeIn(_) => {
                animation.fill_mode(AnimationFillMode::Forwards)
            }
            _ => animation,
        })
    }

    /// The animation an element leaves with; `None` when it is gone at
    /// once.
    pub fn exit(self, exit: Exit) -> Option<Animation> {
        let (frames, duration, easing) = match (self, exit) {
            (Self::Full, Exit::Fade) => (Frames::FadeOut, duration::FAST, easing::EXIT),
            (Self::Full, Exit::Linger) => (Frames::FadeOut, duration::SLOWER, easing::STANDARD),
            (Self::Full, Exit::Layer) => (Frames::FadeOut, duration::BASE, easing::STANDARD),
            (Self::Full, Exit::Dialog) => (Frames::PopOut, duration::BASE, easing::EXIT),
            (Self::Full, Exit::MenuBelow) => (Frames::DropOut, duration::FAST, easing::EXIT),
            (Self::Full, Exit::MenuAbove) => (Frames::LiftOut, duration::FAST, easing::EXIT),
            (Self::Full, Exit::SidePanel) => {
                (Frames::SidePanelOut, duration::SLOW, easing::STANDARD)
            }
            (Self::Full, Exit::Notice(lines)) => {
                (Frames::NoticeOut(lines), duration::BASE, easing::STANDARD)
            }
            (Self::Full, Exit::Row(row)) => (Frames::RowOut(row), duration::SLOW, easing::STANDARD),
            (
                Self::Reduced,
                Exit::Fade | Exit::Layer | Exit::Dialog | Exit::MenuBelow | Exit::MenuAbove,
            ) => (Frames::FadeOut, duration::FAST, easing::STANDARD),
            (Self::Reduced, Exit::Linger) => (Frames::FadeOut, duration::FAST, easing::STANDARD),
            (Self::Reduced, Exit::SidePanel | Exit::Notice(_) | Exit::Row(_)) => return None,
        };
        Some(
            Animation::new(frames.id())
                .duration_ms(duration)
                .easing(easing),
        )
    }

    /// How long a transition of an element's place or size takes: nothing
    /// when motion is reduced.
    const fn moving(self, millis: u64) -> u64 {
        match self {
            Self::Full => millis,
            Self::Reduced => 0,
        }
    }

    /// The thumb of a switch, the dot of a radio: it slides to its place.
    pub fn slide(self) -> Transition {
        Transition::transform()
            .duration_ms(self.moving(duration::BASE))
            .easing(easing::STANDARD)
    }
}

/// The ways an element comes in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Enter {
    /// It fades in where it is.
    Fade,
    /// The scrim of a dialog.
    Layer,
    /// A dialog: it rises and grows into place.
    Dialog,
    /// A menu or a list that hangs under what opened it.
    MenuBelow,
    /// A menu that opens upwards.
    MenuAbove,
    /// Home, Settings, a party: the view the switcher goes to.
    View,
    /// A page of Settings or of a party's settings; the middle panel.
    Page,
    /// A row that joins a list: a message, a member of a room.
    Row,
    /// A tile that joins a grid: a stream, a person of a room.
    Tile,
    /// The members panel: it takes its width.
    SidePanel,
    /// A notice of so many lines: it takes its height and comes down.
    Notice(NoticeLines),
}

/// The ways an element leaves.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Exit {
    /// It fades where it is, quickly.
    Fade,
    /// It fades slowly, so as not to be noticed: the controls over a
    /// stream on the whole screen.
    Linger,
    /// The scrim of a dialog, and the dialog with it.
    Layer,
    Dialog,
    MenuBelow,
    MenuAbove,
    /// The members panel: it gives its width back.
    SidePanel,
    /// A notice of so many lines: it gives its height back, and the ones
    /// under it move up.
    Notice(NoticeLines),
    /// A row of a list: it fades and gives its height back, and the rows
    /// under it move up.
    Row(ListRow),
}

/// The rows that leave a list by giving their place back: a keyframe needs
/// the height it starts from, so only rows of a known height can.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ListRow {
    /// A member under the voice room the user is in.
    RoomMember,
    /// A member under another voice room.
    RoomMemberApart,
    /// A row of the members panel.
    Member,
}

impl ListRow {
    const ALL: [Self; 3] = [Self::RoomMember, Self::RoomMemberApart, Self::Member];

    /// What the row takes of its list, the gap that parts it from the
    /// next one included.
    pub const fn slot_height(self) -> f32 {
        LIST_ROW_SLOTS[self as usize]
    }
}

/// How many lines a notice has, which decides its height.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NoticeLines {
    One,
    Two,
    Three,
    /// The banner of a reconnect.
    Banner,
}

impl NoticeLines {
    const ALL: [Self; 4] = [Self::One, Self::Two, Self::Three, Self::Banner];

    /// The height of the notice itself.
    pub const fn height(self) -> f32 {
        TOAST_HEIGHTS[self as usize]
    }

    /// The height of the notice with the gap under it: what its place in
    /// the column takes.
    pub const fn slot_height(self) -> f32 {
        self.height() + TOAST_GAP
    }
}

/// The keyframes the tree is given, by name.
#[derive(Clone, Copy)]
enum Frames {
    FadeIn,
    FadeOut,
    RiseIn,
    RiseSmallIn,
    PopIn,
    PopOut,
    DropIn,
    DropOut,
    LiftIn,
    LiftOut,
    TileIn,
    SidePanelIn,
    SidePanelOut,
    NoticeIn(NoticeLines),
    NoticeOut(NoticeLines),
    RowOut(ListRow),
}

/// The ids of this module's keyframes start here, clear of what a host
/// might register for itself.
const FIRST_ID: u16 = 0x5000;

impl Frames {
    const fn id(self) -> KeyframesId {
        let offset = match self {
            Self::FadeIn => 0,
            Self::FadeOut => 1,
            Self::RiseIn => 2,
            Self::RiseSmallIn => 3,
            Self::PopIn => 4,
            Self::PopOut => 5,
            Self::DropIn => 6,
            Self::DropOut => 7,
            Self::LiftIn => 8,
            Self::LiftOut => 9,
            Self::TileIn => 10,
            Self::SidePanelIn => 11,
            Self::SidePanelOut => 12,
            Self::NoticeIn(lines) => 16 + lines as u16,
            Self::NoticeOut(lines) => 24 + lines as u16,
            Self::RowOut(row) => 32 + row as u16,
        };
        KeyframesId::new(FIRST_ID + offset)
    }
}

/// A pose of an element: how visible, where, how large.
#[derive(Clone, Copy)]
struct Pose {
    opacity: f32,
    /// Moved by so much, in logical pixels.
    shift: (f32, f32),
    scale: f32,
    width: Option<f32>,
    height: Option<f32>,
}

/// The element as it rests.
const REST: Pose = Pose {
    opacity: 1.0,
    shift: (0.0, 0.0),
    scale: 1.0,
    width: None,
    height: None,
};

/// The element not there.
const GONE: Pose = Pose {
    opacity: 0.0,
    ..REST
};

const fn shifted(pose: Pose, x: f32, y: f32) -> Pose {
    Pose {
        shift: (x, y),
        ..pose
    }
}

const fn scaled(pose: Pose, scale: f32) -> Pose {
    Pose { scale, ..pose }
}

const fn wide(pose: Pose, width: f32) -> Pose {
    Pose {
        width: Some(width),
        ..pose
    }
}

const fn high(pose: Pose, height: f32) -> Pose {
    Pose {
        height: Some(height),
        ..pose
    }
}

/// Keyframes from `from` to `to`. A pose that moves or scales sets the
/// transform in both frames, so the two interpolate.
fn frames(id: KeyframesId, from: Pose, to: Pose) -> Keyframes {
    frames_through(id, from, None, to)
}

/// Keyframes from `from` to `to`, by way of a pose at a part of the time.
fn frames_through(
    id: KeyframesId,
    from: Pose,
    between: Option<(f32, Pose)>,
    to: Pose,
) -> Keyframes {
    let transformed = |pose: &Pose| pose.shift != (0.0, 0.0) || pose.scale != 1.0;
    let moves = transformed(&from) || transformed(&to);
    let frame = move |pose: Pose| {
        move |frame: &mut lurq::animation::KeyframeBuilder| {
            frame.set(AnimatableProperty::Opacity, pose.opacity);
            if moves {
                frame.set(
                    AnimatableProperty::Transform,
                    Transform2D::scale_uniform(pose.scale)
                        .then(&Transform2D::translate(pose.shift.0, pose.shift.1)),
                );
            }
            if let Some(width) = pose.width {
                frame.set(AnimatableProperty::Width, width);
            }
            if let Some(height) = pose.height {
                frame.set(AnimatableProperty::Height, height);
            }
        }
    };
    let keyframes = Keyframes::new(id).frame(0.0, frame(from));
    match between {
        Some((at, pose)) => keyframes.frame(at, frame(pose)),
        None => keyframes,
    }
    .frame(1.0, frame(to))
}

/// The part of its way out at which a row of a list has faded and begins
/// to give its place back: longer than a view or a panel takes to fade.
const ROW_FADED: f32 = 0.45;

/// The width the members panel takes with the gap that parts it from the
/// panel beside it.
pub const SIDE_PANEL_SLOT: f32 = SIDE_PANEL_WIDTH + PANEL_GAP;

/// Every keyframe animation of the interface.
fn all_keyframes() -> Vec<Keyframes> {
    let pop = scaled(shifted(GONE, 0.0, travel::VIEW), travel::POP);
    let mut all = vec![
        frames(Frames::FadeIn.id(), GONE, REST),
        frames(Frames::FadeOut.id(), REST, GONE),
        frames(Frames::RiseIn.id(), shifted(GONE, 0.0, travel::VIEW), REST),
        frames(
            Frames::RiseSmallIn.id(),
            shifted(GONE, 0.0, travel::SMALL),
            REST,
        ),
        frames(Frames::PopIn.id(), pop, REST),
        frames(Frames::PopOut.id(), REST, scaled(GONE, travel::POP)),
        frames(
            Frames::DropIn.id(),
            scaled(shifted(GONE, 0.0, -travel::SMALL), travel::POP),
            REST,
        ),
        frames(
            Frames::DropOut.id(),
            REST,
            shifted(GONE, 0.0, -travel::SMALL / 2.0),
        ),
        frames(
            Frames::LiftIn.id(),
            scaled(shifted(GONE, 0.0, travel::SMALL), travel::POP),
            REST,
        ),
        frames(
            Frames::LiftOut.id(),
            REST,
            shifted(GONE, 0.0, travel::SMALL / 2.0),
        ),
        frames(Frames::TileIn.id(), scaled(GONE, travel::TILE), REST),
        frames(
            Frames::SidePanelIn.id(),
            wide(GONE, 0.0),
            wide(REST, SIDE_PANEL_SLOT),
        ),
        frames(
            Frames::SidePanelOut.id(),
            wide(REST, SIDE_PANEL_SLOT),
            wide(GONE, 0.0),
        ),
    ];
    for lines in NoticeLines::ALL {
        let slot = lines.slot_height();
        all.push(frames(
            Frames::NoticeIn(lines).id(),
            high(shifted(GONE, 0.0, -travel::NOTICE), 0.0),
            high(REST, slot),
        ));
        all.push(frames(
            Frames::NoticeOut(lines).id(),
            high(REST, slot),
            high(GONE, 0.0),
        ));
    }
    for row in ListRow::ALL {
        // The row fades in its place, and only then is the place given
        // back. (When a panel or a view leaves, lurq plays the exits of
        // all that is in it: a row that gave its place back from the
        // first frame squeezed every list of a view on its way out. By
        // the time these rows move, what holds them has faded.)
        all.push(frames_through(
            Frames::RowOut(row).id(),
            high(REST, row.slot_height()),
            Some((ROW_FADED, high(GONE, row.slot_height()))),
            high(GONE, 0.0),
        ));
    }
    all
}

/// Gives `tree` the keyframes of the interface. Call it for every tree the
/// views are mounted in, before or after the mount.
pub fn install(tree: &mut Tree) {
    for keyframes in all_keyframes() {
        tree.register_keyframes(keyframes);
    }
}

// --- Named transitions. A colour that blends is no motion: these are the
// same whether motion is reduced or not. ---

/// A fill that follows the pointer or a selection.
pub fn fill() -> Transition {
    Transition::background_color()
        .duration_ms(duration::FAST)
        .easing(easing::STANDARD)
}

/// The colour of a text: every text of the interface blends from the
/// colour it had to the one it is given (a row that becomes the current
/// one, a label that is turned off), as the fills around it do.
pub fn tint() -> Transition {
    Transition::foreground()
        .duration_ms(duration::FAST)
        .easing(easing::STANDARD)
}

/// The colour of a border that follows a state.
pub fn stroke() -> Transition {
    Transition::border_color()
        .duration_ms(duration::FAST)
        .easing(easing::STANDARD)
}

/// A ring around what the keyboard is on, or around who is speaking.
pub fn ring() -> Transition {
    Transition::outline()
        .duration_ms(duration::FAST)
        .easing(easing::STANDARD)
}

/// An element that dims or shows without leaving: a pressed control, the
/// controls of a stream that has no sound.
pub fn dim() -> Transition {
    Transition::opacity()
        .duration_ms(duration::FAST)
        .easing(easing::STANDARD)
}

/// The track of a switch, a tile that is lit: a fill that changes with a
/// state and not with the pointer, a little slower than [`fill`].
pub fn state_fill() -> Transition {
    Transition::background_color()
        .duration_ms(duration::BASE)
        .easing(easing::STANDARD)
}

/// The outline of what shows a state, in step with [`state_fill`].
pub fn state_stroke() -> Transition {
    Transition::border_color()
        .duration_ms(duration::BASE)
        .easing(easing::STANDARD)
}

/// What a state shows and hides (the dot of a radio mark, the mark of a
/// check box), in step with [`state_fill`].
pub fn state_dim() -> Transition {
    Transition::opacity()
        .duration_ms(duration::BASE)
        .easing(easing::STANDARD)
}

/// A glow that comes and goes: the shadow of what is lit.
pub fn glow() -> Transition {
    Transition::box_shadow()
        .duration_ms(duration::BASE)
        .easing(easing::STANDARD)
}

/// How much a pressed control dims.
const PRESSED_OPACITY: f32 = 0.72;
/// The ring around what the keyboard is on: its width and its distance.
const FOCUS_RING: (f32, f32) = (2.0, 2.0);

/// `color` with nothing of it showing: what a fill blends from.
#[must_use]
pub fn clear(color: Color) -> Color {
    Color::new(color.r(), color.g(), color.b(), 0)
}

/// What the builders take from this module. A trait, because lurq's
/// builders share their methods by name only.
pub trait Animated: Sized {
    /// Comes in with `enter`.
    #[must_use]
    fn entering(self, motion: Motion, enter: Enter) -> Self;

    /// Leaves with `exit`. Only an element with an id or a key leaves so,
    /// from a container with [`Self::keeps_leaving`], or as the content of
    /// a popup.
    #[must_use]
    fn leaving(self, motion: Motion, exit: Exit) -> Self;

    /// Keeps a child that a render removed until its exit ended.
    #[must_use]
    fn keeps_leaving(self) -> Self;

    /// Fills with `fill` under the pointer, blending from nothing. For an
    /// element with no fill of its own; one given after this call (a row
    /// that is the selected one) takes its place. The fill and the border
    /// blend when a render changes them, too.
    #[must_use]
    fn hover_fill(self, fill: Color) -> Self;

    /// Fills with `fill` under the pointer, blending from the fill the
    /// element has: for one that always has a fill of its own.
    #[must_use]
    fn hover_tint(self, fill: Color) -> Self;

    /// A row that is one of several to choose from: it has `surface`
    /// while it is the `selected` one, and fills with `hover` under the
    /// pointer while it is not. The selection blends from one row to the
    /// other: both draw the same fill and border, clear or not.
    #[must_use]
    fn selectable(self, selected: bool, surface: Surface, hover: Color) -> Self;

    /// A control that is pressed dims for as long as it is held, and
    /// comes back when it is let go.
    #[must_use]
    fn pressable(self) -> Self;

    /// A control the keyboard can stand on shows a ring in `ring` while
    /// it does.
    #[must_use]
    fn ringed(self, ring: Color) -> Self;

    /// Follows the changes of its colours, opacity and shadow that a
    /// render makes: for what shows a state and has no fill of the
    /// pointer's ([`Self::hover_fill`] blends its own).
    #[must_use]
    fn follows_state(self) -> Self;
}

macro_rules! animated {
    ($($builder:ty),* $(,)?) => {$(
        impl Animated for $builder {
            fn entering(self, motion: Motion, enter: Enter) -> Self {
                match motion.enter(enter) {
                    Some(animation) => self.animation(animation),
                    None => self,
                }
            }

            fn leaving(self, motion: Motion, exit: Exit) -> Self {
                match motion.exit(exit) {
                    Some(animation) => self.exit_animation(animation),
                    None => self,
                }
            }

            fn keeps_leaving(self) -> Self {
                self.presence()
            }

            fn hover_fill(self, fill: Color) -> Self {
                self.background(clear(fill))
                    .hovered(move |style| style.background(fill))
                    .transition(self::fill())
                    .transition(stroke())
            }

            fn hover_tint(self, fill: Color) -> Self {
                self.hovered(move |style| style.background(fill))
                    .transition(self::fill())
                    .transition(stroke())
            }

            fn selectable(self, selected: bool, surface: Surface, hover: Color) -> Self {
                let row = self.rounded(surface.radius);
                let row = if selected {
                    row.background(surface.fill)
                        .border_inside(1.0, surface.border)
                } else {
                    row.background(clear(hover))
                        .border_inside(1.0, clear(surface.border))
                        .hovered(move |style| style.background(hover))
                };
                row.transition(self::fill()).transition(stroke())
            }

            fn pressable(self) -> Self {
                self.active(|style| style.opacity(PRESSED_OPACITY))
                    .transition(dim())
            }

            fn ringed(self, ring: Color) -> Self {
                self.focus_visible(move |style| {
                    style.outline(Outline::new(FOCUS_RING.0, ring).offset(FOCUS_RING.1))
                })
                .transition(self::ring())
            }

            fn follows_state(self) -> Self {
                self.transition(state_fill())
                    .transition(state_stroke())
                    .transition(state_dim())
                    .transition(glow())
            }
        }
    )*};
}

animated!(Row, Column, Stack);

#[cfg(test)]
mod tests {
    use super::*;

    const ENTERS: [Enter; 14] = [
        Enter::Fade,
        Enter::Layer,
        Enter::Dialog,
        Enter::MenuBelow,
        Enter::MenuAbove,
        Enter::View,
        Enter::Page,
        Enter::Row,
        Enter::Tile,
        Enter::SidePanel,
        Enter::Notice(NoticeLines::One),
        Enter::Notice(NoticeLines::Two),
        Enter::Notice(NoticeLines::Three),
        Enter::Notice(NoticeLines::Banner),
    ];
    const EXITS: [Exit; 14] = [
        Exit::Fade,
        Exit::Linger,
        Exit::Layer,
        Exit::Dialog,
        Exit::MenuBelow,
        Exit::MenuAbove,
        Exit::SidePanel,
        Exit::Notice(NoticeLines::One),
        Exit::Notice(NoticeLines::Two),
        Exit::Notice(NoticeLines::Three),
        Exit::Notice(NoticeLines::Banner),
        Exit::Row(ListRow::RoomMember),
        Exit::Row(ListRow::RoomMemberApart),
        Exit::Row(ListRow::Member),
    ];

    #[test]
    fn every_keyframe_id_is_its_own() {
        let mut ids: Vec<u16> = all_keyframes()
            .iter()
            .map(|keyframes| keyframes.id.get())
            .collect();
        let count = ids.len();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), count);
    }

    #[test]
    fn every_animation_names_keyframes_the_tree_is_given() {
        let known: Vec<KeyframesId> = all_keyframes()
            .iter()
            .map(|keyframes| keyframes.id)
            .collect();
        for motion in [Motion::Full, Motion::Reduced] {
            for enter in ENTERS {
                if let Some(animation) = motion.enter(enter) {
                    assert!(known.contains(&animation.keyframes), "{enter:?}");
                }
            }
            for exit in EXITS {
                if let Some(animation) = motion.exit(exit) {
                    assert!(known.contains(&animation.keyframes), "{exit:?}");
                }
            }
        }
    }

    #[test]
    fn nothing_takes_longer_than_the_slowest_step() {
        for motion in [Motion::Full, Motion::Reduced] {
            let enters = ENTERS.into_iter().filter_map(|enter| motion.enter(enter));
            let exits = EXITS.into_iter().filter_map(|exit| motion.exit(exit));
            for animation in enters.chain(exits) {
                let millis = animation.duration.as_millis();
                assert!((100..=u128::from(duration::SLOWER)).contains(&millis));
            }
        }
    }

    #[test]
    fn reduced_motion_only_fades() {
        let fades = [Frames::FadeIn.id(), Frames::FadeOut.id()];
        for enter in ENTERS {
            if let Some(animation) = Motion::Reduced.enter(enter) {
                assert!(fades.contains(&animation.keyframes), "{enter:?}");
                assert_eq!(animation.duration.as_millis(), u128::from(duration::FAST));
            }
        }
        for exit in EXITS {
            if let Some(animation) = Motion::Reduced.exit(exit) {
                assert!(fades.contains(&animation.keyframes), "{exit:?}");
            }
        }
        // What is part of the layout is there, or gone, at once.
        assert!(Motion::Reduced.enter(Enter::SidePanel).is_none());
        assert!(Motion::Reduced.exit(Exit::SidePanel).is_none());
        assert!(
            Motion::Reduced
                .exit(Exit::Notice(NoticeLines::One))
                .is_none()
        );
        assert!(Motion::Reduced.slide().duration.is_zero());
        assert!(!Motion::Full.slide().duration.is_zero());
    }

    /// The largest share of its way a movement covers in one frame of
    /// `frame` milliseconds, the first frame included.
    fn largest_step(easing: &lurq::animation::Easing, duration: f64, frame: f64) -> f64 {
        let at = |millis: f64| easing.evaluate((millis / duration).min(1.0));
        let frames = (duration / frame).ceil() as u32;
        (0..frames)
            .map(|index| at(f64::from(index + 1) * frame) - at(f64::from(index) * frame))
            .fold(0.0, f64::max)
    }

    #[test]
    fn no_frame_carries_a_movement() {
        // A movement is seen as one when no frame of it holds most of the
        // way: at sixty frames a second none more than a fifth, and a
        // first frame that took fifty milliseconds (the frame after a
        // press renders and lays out anew) no more than two fifths.
        const SIXTY: f64 = 1000.0 / 60.0;
        const SLOW_FIRST: f64 = 50.0;
        let enters = ENTERS
            .into_iter()
            .filter_map(|enter| Motion::Full.enter(enter));
        let exits = EXITS.into_iter().filter_map(|exit| Motion::Full.exit(exit));
        let slide = Motion::Full.slide();
        let all = enters
            .chain(exits)
            .map(|animation| (animation.easing, animation.duration))
            .chain([(slide.easing, slide.duration)]);
        for (easing, duration) in all {
            let millis = duration.as_secs_f64() * 1000.0;
            let step = largest_step(&easing, millis, SIXTY);
            assert!(step <= 0.2, "{easing:?} in {millis} ms: {step}");
            let first = easing.evaluate((SLOW_FIRST / millis).min(1.0));
            assert!(first <= 0.4, "{easing:?} in {millis} ms: {first}");
        }
    }
}
