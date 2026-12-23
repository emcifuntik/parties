//! A stream that fills the phone: its picture as large as it fits, which two
//! fingers bring closer, and over it for a while who shares it, who speaks,
//! and what the user needs of the controls.

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use lurq::{
    app::{
        component::Component,
        ctx::{Ctx, Timeout},
        events::{KeyboardEvent, MouseEvent, SwipeDirection, SwipeEvent},
        window::Haptic,
    },
    components::{Button, Column, Row, Stack, ZoomScroll, ZoomScrollProps},
    core::{ElementRef, Signal},
    layout::{Alignment, layout_kind::Justify},
    node::Element,
};

use super::{
    buttons::deaf,
    camera_inset::{CameraInset, CameraInsetProps},
    controls::Switched,
    frame::{Frame, GAP, TARGET},
    over_picture::{chip, over_button, part, sign_of},
    own_room::{OwnRoom, Watched, key_of},
    speaker::{Speaker, speaker},
    stage::{SHAPE, watched_picture},
    voice_strip::felt,
};
use crate::{
    commands::Command,
    components::{
        control::{Named, Said},
        icon::{Icon, icon},
        stream_view::FULLSCREEN_BAR_LINGER,
        surface::FILL,
        tokens,
    },
    model::{InsetMargins, SelfState},
    msg,
    theme::{Animated, Enter, Exit, TextRole, Tokens, typography::text},
    view_model::ShellModel,
};

/// The parts keep this to the sides, beside what the device covers there.
const SIDE: f32 = 12.0;
/// The least they keep to the upper and the lower edge, and what they keep to
/// what the device covers there.
const TOP: f32 = 16.0;
const BOTTOM: f32 = 24.0;
const BESIDE_COVERED: f32 = 8.0;
/// The sign before the name of who shares.
const SIGN: f32 = 18.0;
/// How much of the width the camera of the one who shares takes.
const CAMERA_SHARE: f32 = 0.22;
/// How close two fingers bring the picture.
const CLOSEST: f32 = 4.0;

/// The watched stream over the whole window. The caller mounts it while there
/// is one.
pub(super) struct PhoneStream;

impl Component for PhoneStream {
    type Props = ShellModel;

    fn create(_ctx: &mut Ctx) -> Self {
        Self
    }

    fn render(&self, ctx: &mut Ctx) -> impl Into<Element> {
        let tokens = tokens(ctx);
        let model = ctx.props::<ShellModel>().clone();
        let ground = Stack::new()
            .id("phone-stream-ground")
            .size(FILL, FILL)
            .background(tokens.behind_video);
        let own = OwnRoom::of(&model);
        let Some(watched) = own.as_ref().and_then(OwnRoom::watched) else {
            return ground;
        };
        // Another stream begins anew: as large as it fits, with its parts.
        let (owner, source) = key_of(watched.stream);
        let key = format!("{}-{}", owner.0, source.slug());
        ground.child(ctx.mount_keyed::<Filled>(&key, model))
    }
}

/// Where the parts stand, all of them this high: [`TARGET`].
#[derive(Clone, Copy)]
struct Edges {
    side: f32,
    top: f32,
    bottom: f32,
}

impl Edges {
    fn of(frame: &Frame) -> Self {
        Self {
            side: SIDE + frame.left.max(frame.right),
            top: TOP.max(frame.covered_top + BESIDE_COVERED),
            bottom: BOTTOM.max(frame.bottom + BESIDE_COVERED),
        }
    }
}

/// One stream over the whole window.
struct Filled {
    /// Whether the parts over the picture are shown.
    parts: Signal<bool>,
    /// Takes them away again.
    hide: Timeout,
    /// How close the picture is.
    zoom: Signal<f32>,
    speaker: Speaker,
    /// Tab brought the parts, and the render that draws them gives the first
    /// of them the keyboard.
    enters: Arc<AtomicBool>,
    first: ElementRef,
}

impl Component for Filled {
    type Props = ShellModel;

    fn create(ctx: &mut Ctx) -> Self {
        let parts = ctx.signal(true);
        let hide = ctx.create_timeout(FULLSCREEN_BAR_LINGER, {
            let parts = parts.clone();
            move || parts.set(false)
        });
        hide.start();
        Self {
            parts,
            hide,
            zoom: ctx.signal(1.0),
            speaker: Speaker::new(ctx),
            enters: Arc::default(),
            first: ElementRef::new(),
        }
    }

    fn render(&self, ctx: &mut Ctx) -> impl Into<Element> {
        let tokens = tokens(ctx);
        let frame = Frame::of(ctx);
        let model = ctx.props::<ShellModel>().clone();
        let window = (frame.width, frame.height);
        let edges = Edges::of(&frame);
        let mut all = self.heard(Stack::new().size(FILL, FILL).keeps_leaving());
        let own = OwnRoom::of(&model);
        let Some(watched) = own.as_ref().and_then(OwnRoom::watched) else {
            return all;
        };
        all = all.child(self.picture(ctx, &tokens, &model, &watched, window));
        let camera = watched.view.camera;
        if let Some(inset) = camera.filter(|inset| !inset.hidden) {
            let beside = TARGET + GAP;
            let props = CameraInsetProps {
                model: model.clone(),
                owner: watched.stream.owner,
                corner: inset.corner,
                area: window,
                share: CAMERA_SHARE,
                margins: InsetMargins {
                    left: edges.side,
                    top: edges.top + beside,
                    right: edges.side,
                    bottom: edges.bottom + beside,
                },
            };
            let inset = Element::component::<CameraInset>(props);
            all = all.child(part("camera", (0.0, 0.0), window, inset));
        }
        let shown = self.parts.get();
        let right = frame.width - edges.side - TARGET;
        let low = frame.height - edges.bottom - TARGET;
        let mic = right - GAP - TARGET;
        let target = (TARGET, TARGET);
        if shown && self.enters.swap(false, Ordering::Relaxed) {
            ctx.focus_handle().focus_visible(&self.first);
        }
        if shown {
            let shrink = over_button(&tokens, tokens.text, Icon::FullscreenExit)
                .id("phone-stream-shrink")
                .on_click(model.command(Command::SetStreamFullscreen(false)))
                .named(msg::control_leave_fullscreen());
            let hidden = camera.is_some_and(|inset| inset.hidden);
            let owner = owner_line(&tokens, &model, &watched, hidden);
            let room = (right - edges.side - GAP, TARGET);
            let at = (edges.side, edges.top);
            let shrink = self.over(&tokens, "shrink", (right, edges.top), target, shrink);
            all = all
                .child(shrink.ref_element(self.first.clone()))
                .child(self.over(&tokens, "owner", at, room, owner));
        }
        // Heard of also while it is not shown, so that a name from before
        // does not come back with the parts.
        let speaks = own.as_ref().and_then(|own| self.speaker.follow(own));
        if let Some(person) = speaks.filter(|_| shown) {
            let room = (mic - GAP - edges.side, TARGET);
            let name = speaker(&tokens, person);
            all = all.child(self.over(&tokens, "speaker", (edges.side, low), room, name));
        }
        let me = model.me();
        // Nobody should talk to a room that does not hear them.
        if shown || !Switched::Mic.is_on(&me) {
            let button = switch(ctx, &tokens, &model, &me, Switched::Mic);
            all = all.child(self.over(&tokens, "mic", (mic, low), target, button));
        }
        if shown {
            let button = switch(ctx, &tokens, &model, &me, Switched::Sound);
            all = all.child(self.over(&tokens, "sound", (right, low), target, button));
        }
        all
    }
}

impl Filled {
    /// `all` with what the keyboard does to the parts: Tab brings them where
    /// they are gone, and they stay while it is in one of them.
    fn heard(&self, all: Stack) -> Stack {
        let (parts, enters) = (self.parts.clone(), Arc::clone(&self.enters));
        let (stay, hide) = (self.hide.clone(), self.hide.clone());
        all.on_key_down(move |event: KeyboardEvent| {
            if event.key == "Tab" && !parts.get_untracked() {
                event.prevent_default();
                enters.store(true, Ordering::Relaxed);
                parts.set(true);
            }
        })
        .on_focus(move || stay.cancel())
        .on_blur(move || hide.restart())
    }

    /// `content` as the part `key` in its place, as it comes over the picture
    /// and goes. A press on it keeps all of them for as long again.
    fn over(
        &self,
        tokens: &Tokens,
        key: &str,
        at: (f32, f32),
        size: (f32, f32),
        content: impl Into<Element>,
    ) -> Stack {
        let (hide, parts) = (self.hide.clone(), self.parts.clone());
        // No wider than what is in it: beside that the picture is pressed.
        let content = Row::new()
            .max_width(FILL)
            .height(FILL)
            .on_mouse_down(move |_: MouseEvent| {
                if parts.get_untracked() {
                    hide.restart();
                }
            })
            .child(content);
        part(key, at, size, content)
            .entering(tokens.motion, Enter::Fade)
            .leaving(tokens.motion, Exit::Linger)
    }

    /// The picture, which a tap clears of what lies over it, or covers again.
    fn picture(
        &self,
        ctx: &mut Ctx,
        tokens: &Tokens,
        model: &ShellModel,
        watched: &Watched<'_>,
        window: (f32, f32),
    ) -> Stack {
        let live = model.stream_surface(watched.stream.owner, watched.stream.source);
        let size = live.map_or(window, |live| {
            fitted((live.width() as f32, live.height() as f32), window)
        });
        // Laid out once at the size it fits the window at, and drawn larger
        // from there: the pictures stay where the graphics card has them.
        let closer = |picture: Element| {
            let props = ZoomScrollProps::new(size.0, size.1)
                .range(1.0, CLOSEST)
                .scrollbars(false)
                .zoom(self.zoom.clone());
            ZoomScroll::mount(ctx, props, picture)
        };
        let before = |still: Element| {
            let (width, height) = fitted((1.0, SHAPE), window);
            Column::new()
                .size(FILL, FILL)
                .align_items(Alignment::Center)
                .justify(Justify::Center)
                .child(Stack::new().size(width, height).child(still))
                .into()
        };
        let (parts, hide) = (self.parts.clone(), self.hide.clone());
        let (zoom, shrink) = (self.zoom.clone(), model.clone());
        watched_picture(tokens, model, watched, closer, before)
            .key("picture")
            .id("phone-stream-picture")
            .on_click(move |_: MouseEvent| {
                let show = !parts.get_untracked();
                parts.set(show);
                if show {
                    hide.restart();
                } else {
                    hide.cancel();
                }
            })
            .on_swipe(move |event: SwipeEvent| {
                // A finger moves a picture that is larger.
                let whole = zoom.get_untracked() <= 1.0;
                if whole && event.fingers == 1 && event.direction == SwipeDirection::Down {
                    shrink.dispatch(Command::SetStreamFullscreen(false));
                }
            })
    }
}

/// The largest size in the proportions of `picture` that fits into `window`.
fn fitted(picture: (f32, f32), window: (f32, f32)) -> (f32, f32) {
    if picture.0 <= 0.0 || picture.1 <= 0.0 {
        return window;
    }
    let scale = (window.0 / picture.0).min(window.1 / picture.1);
    (picture.0 * scale, picture.1 * scale)
}

/// Who shares, and beside it the button that brings the camera back once it
/// was put away.
fn owner_line(
    tokens: &Tokens,
    model: &ShellModel,
    watched: &Watched<'_>,
    camera_hidden: bool,
) -> Row {
    let owner = chip(tokens, TARGET, 14.0, GAP)
        .id("phone-stream-owner")
        .flex_shrink(1.0)
        .child(icon(sign_of(watched.stream.source), SIGN, tokens.text))
        .child(text(TextRole::Control, tokens.text, &watched.owner.name));
    let line = Row::new()
        .flex_shrink(1.0)
        .height(FILL)
        .spacing(GAP)
        .child(owner);
    if !camera_hidden {
        return line;
    }
    let camera = over_button(tokens, tokens.text, Icon::Camera)
        .id("phone-stream-camera")
        .on_click(model.command(Command::SetStreamCameraShown(true)));
    line.child(camera.named(msg::control_show_camera()))
}

/// The microphone or the sound as a button on the picture.
fn switch(
    ctx: &mut Ctx,
    tokens: &Tokens,
    model: &ShellModel,
    me: &SelfState,
    what: Switched,
) -> impl Into<Element> {
    let on = what.is_on(me);
    let color = if on {
        what.color(tokens)
    } else {
        tokens.danger_label
    };
    let button: Button = over_button(tokens, color, what.icon(on))
        .id(match what {
            Switched::Mic => "phone-stream-mic",
            Switched::Sound => "phone-stream-sound",
        })
        .switched(on);
    let button = if what.is_held(me) {
        deaf(button)
    } else {
        button.on_click(felt(
            model,
            &ctx.window(),
            what.command(),
            Haptic::Selection,
        ))
    };
    button.named(what.label())
}
