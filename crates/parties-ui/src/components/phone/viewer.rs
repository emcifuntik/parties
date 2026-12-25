//! The viewer: a picture of a message at its full size, over the window. It is
//! the viewer of the state, as on the desktop (`components/picture_viewer.rs`),
//! laid out for a phone.
//!
//! - [`page`]: one picture at its place, which two fingers bring closer.
//! - [`strip`]: the pages beside each other, and what moves them.
//! - [`steps`]: the pages and the state, kept at the same picture.
//! - [`over`]: what lies over the picture. It goes by itself
//!   ([`Parts`](super::parts)).
//! - [`saving`]: the button that saves the picture.
//!
//! It is a layer over the pages and no page: they stay under it as they are,
//! so that the chat is where it was once it closed.

mod over;
mod page;
mod saving;
mod steps;
mod strip;

use std::sync::{
    Arc, Mutex, PoisonError,
    atomic::{AtomicBool, Ordering},
};

use lurq::{
    app::{component::Component, ctx::Ctx, events::KeyboardEvent},
    components::{Button, Row, Stack},
    core::ElementRef,
    layout::{Alignment, layout_kind::Justify, stack_alignment::StackAlignment},
    node::{Element, HitTestBehavior},
};

use self::{
    over::{ZoomButton, ZoomButtonProps, loading, problem, sent_by, steps as steps_row},
    page::{AtRest, PageProps, Zooms, can_come_closer, whole},
    saving::{JustSaved, Saving, save_button, save_instead},
    steps::Steps,
    strip::{Pages, Strip, StripProps},
};
use super::{
    buttons::{able, wide_button},
    connection_lost::lost_in_front,
    frame::{Frame, GAP, TARGET},
    navigation::Navigation,
    over_picture::{Edges, over_button},
    parts::{Parts, Stays},
    places::Place,
    whole::Whole,
};
use crate::{
    commands::Command,
    components::{
        control::{Named, Role, Said},
        icon::Icon,
        layer_host,
        picture_viewing::{LongWait, go_round},
        surface::FILL,
        tokens,
    },
    model::{FullPicture, PictureStep, PictureViewer, Transfer},
    msg,
    theme::{Animated, Enter, Exit, Tokens},
    view_model::ShellModel,
};

/// Whether the viewer is drawn: only over the page of the channel that has the
/// picture. A page of the whole window hides it, and the state closes it as
/// soon as it hears that the page is not in front. A render that asks follows
/// it.
pub(super) fn is_open(navigation: &Navigation) -> bool {
    let model = navigation.model();
    navigation.place() == Place::Channel
        && model.picture_viewer_open()
        && Whole::of(model).is_none()
}

/// Whether there is no full picture and none is on its way.
const fn is_not_there(full: FullPicture) -> bool {
    matches!(full, FullPicture::Failed | FullPicture::NotShown)
}

/// The layer the viewer lies in. The phone keeps it mounted.
#[derive(Default)]
pub(super) struct ViewerLayer {
    was_open: AtomicBool,
}

impl Component for ViewerLayer {
    type Props = Navigation;

    fn create(_ctx: &mut Ctx) -> Self {
        Self::default()
    }

    fn render(&self, ctx: &mut Ctx) -> impl Into<Element> {
        let navigation = ctx.props::<Navigation>().clone();
        let model = navigation.model();
        let is_open = is_open(&navigation);
        let was_open = self.was_open.swap(is_open, Ordering::Relaxed);
        let viewer = model.picture_viewer().filter(|_| is_open);
        let Some(viewer) = viewer else {
            // To have the keyboard a picture is scrolled into view, and after a
            // finger the chat is to be where it was.
            let returns = was_open && model.pressed_by_key();
            let picture = returns.then(|| model.picture_to_return_to()).flatten();
            if let Some(picture) = picture {
                ctx.focus(&picture);
            }
            return layer_host(None);
        };
        let tokens = tokens(ctx);
        let layer = Stack::new()
            .id("phone-viewer")
            .absolute(0.0, 0.0, FILL, FILL)
            .background(tokens.behind_video)
            .role(Role::Dialog)
            .called(&viewer.name)
            .ref_element(model.picture_viewer_root())
            .focusable(true)
            .tab_index(-1)
            .entering(tokens.motion, Enter::Layer)
            .leaving(tokens.motion, Exit::Layer);
        let looking = LookingProps {
            navigation: navigation.clone(),
            viewer: Arc::new(viewer),
        };
        // Opened again it begins anew.
        let looking = ctx.mount_keyed::<Looking>("looking", looking);
        layer_host(Some(layer.child(looking).into()))
    }
}

#[derive(Clone, PartialEq)]
struct LookingProps {
    navigation: Navigation,
    viewer: Arc<PictureViewer>,
}

/// The viewer from the moment it opened until it closes.
struct Looking {
    parts: Parts,
    pages: Pages,
    steps: Steps,
    zooms: Zooms,
    at_rest: AtRest,
    wait: LongWait,
    just_saved: JustSaved,
    spots: Spots,
    drawn: Mutex<Drawn>,
}

/// Where the keyboard finds the parts. The cross is the first of [`Parts`].
#[derive(Default)]
struct Spots {
    previous: ElementRef,
    next: ElementRef,
    /// The button of the card in the middle.
    card: ElementRef,
    zoom: ElementRef,
    save: ElementRef,
}

/// What the render before this one drew.
#[derive(Default)]
struct Drawn {
    /// `None` before the first.
    attachment: Option<u64>,
    window: (f32, f32),
    /// The card in the middle had a button.
    has_card: bool,
}

/// What a render draws by.
struct View {
    tokens: Tokens,
    model: ShellModel,
    viewer: Arc<PictureViewer>,
    window: (f32, f32),
    edges: Edges,
    saving: Saving,
    is_lost: bool,
    /// There is a picture to bring closer.
    can_zoom: bool,
}

impl View {
    /// Whether the button that saves the picture answers.
    const fn can_save(&self) -> bool {
        self.saving.is_able(self.is_lost)
    }
}

impl Component for Looking {
    type Props = LookingProps;

    fn create(ctx: &mut Ctx) -> Self {
        let LookingProps { navigation, viewer } = ctx.props::<LookingProps>().clone();
        Self {
            parts: Parts::new(ctx),
            pages: Pages::new(ctx),
            steps: Steps::new(ctx, navigation.model(), &viewer),
            zooms: Zooms::default(),
            at_rest: AtRest::new(viewer.attachment),
            wait: LongWait::new(ctx),
            just_saved: JustSaved::new(ctx),
            spots: Spots::default(),
            drawn: Mutex::default(),
        }
    }

    fn render(&self, ctx: &mut Ctx) -> impl Into<Element> {
        let LookingProps { navigation, viewer } = ctx.props::<LookingProps>().clone();
        let frame = Frame::of(ctx);
        let page = viewer.pages.get(viewer.place);
        let view = View {
            can_zoom: page.is_some_and(|page| can_come_closer(&viewer, page)),
            tokens: tokens(ctx),
            model: navigation.model().clone(),
            window: (frame.width, frame.height),
            edges: Edges::of(&frame),
            saving: Saving::of(&viewer, self.just_saved.is_said(ctx, &viewer)),
            is_lost: lost_in_front(navigation.model()).is_some(),
            viewer,
        };
        self.follow(ctx, &view);

        let motion = view.tokens.motion;
        let pages = Stack::new()
            .id("phone-viewer-picture")
            .size(FILL, FILL)
            .child(self.pages(ctx, &view))
            .entering(motion, Enter::Dialog)
            .leaving(motion, Exit::Dialog);
        let mut all = Stack::new()
            .size(FILL, FILL)
            .keeps_leaving()
            .child(pages)
            .child(self.card(&view));
        if self.parts.are_shown(ctx) {
            for part in self.over(ctx, &view) {
                all = all.child(part);
            }
        }
        let all = self.parts.heard(all);
        let all = Stack::new()
            .size(FILL, FILL)
            // Before the parts hear of Tab.
            .on_key_down(self.keys(ctx, &view))
            .child(all);
        self.pages.heard(all)
    }
}

impl Looking {
    /// Follows what changed since the render before this one.
    fn follow(&self, ctx: &Ctx, view: &View) {
        let viewer = &view.viewer;
        let mut drawn = self.drawn.lock().unwrap_or_else(PoisonError::into_inner);
        self.steps.follow(viewer);
        if drawn.attachment != Some(viewer.attachment) {
            self.wait.begin();
            self.parts.begin_anew();
        }
        if drawn.window != view.window {
            // Turned, a picture has another size.
            self.zooms.reset();
        }
        if !view.can_zoom {
            whole(&self.zooms.of(viewer.attachment));
        }
        self.parts.stay(match (viewer.download, viewer.full) {
            (Transfer::Failed, _) => Some(Stays::NotSaved),
            (Transfer::Running(_), _) => Some(Stays::Saving),
            (_, FullPicture::Failed | FullPicture::NotShown) => Some(Stays::NotThere),
            (_, FullPicture::Coming(_)) => Some(Stays::Coming),
            (_, FullPicture::Ready) => None,
        });
        self.follow_keyboard(ctx, &drawn, view);
        *drawn = Drawn {
            attachment: Some(viewer.attachment),
            window: view.window,
            has_card: is_not_there(viewer.full),
        };
    }

    /// Takes the keyboard as the viewer opens, and keeps it when the control
    /// it was on goes.
    fn follow_keyboard(&self, ctx: &Ctx, drawn: &Drawn, view: &View) {
        let (spots, viewer) = (&self.spots, &view.viewer);
        let has = |spot: &ElementRef| spot.focus_signal().get_untracked();
        let root = view.model.picture_viewer_root();
        let (back, on) = (
            viewer.can_step(PictureStep::Previous),
            viewer.can_step(PictureStep::Next),
        );
        if drawn.attachment.is_none() {
            if view.model.pressed_by_key() {
                ctx.focus_visible(&self.parts.first());
            } else {
                ctx.focus(&root);
            }
        } else if has(&spots.previous) && !back {
            ctx.focus_visible(if on { &spots.next } else { &root });
        } else if has(&spots.next) && !on {
            ctx.focus_visible(if back { &spots.previous } else { &root });
        } else if drawn.has_card && !is_not_there(viewer.full) && has(&spots.card) {
            ctx.focus(&root);
        }
    }

    /// What the buttons and the arrows do. A page that a finger threw comes
    /// before the step, and the step goes on from there.
    fn stepper(&self) -> impl Fn(PictureStep) + Clone + Send + Sync + 'static {
        let (pages, steps) = (self.pages.clone(), self.steps.clone());
        move |to| {
            if let Some(page) = pages.coming() {
                steps.turned(page);
            }
            steps.step(to);
        }
    }

    /// The picture and those beside it, one to a page.
    fn pages(&self, ctx: &mut Ctx, view: &View) -> Element {
        ctx.mount::<Strip>(StripProps {
            steps: self.steps.clone(),
            pages: self.pages.clone(),
            page: PageProps {
                model: view.model.clone(),
                viewer: Arc::clone(&view.viewer),
                place: 0,
                pages: self.pages.clone(),
                window: view.window,
                zooms: self.zooms.clone(),
                at_rest: self.at_rest.clone(),
                tapped: Arc::new(self.parts.toggle()),
            },
        })
    }

    /// What is said in the middle while the picture is on its way, and when
    /// it did not come.
    fn card(&self, view: &View) -> Row {
        let (tokens, viewer) = (&view.tokens, &view.viewer);
        let room = view.window.0 - 2.0 * view.edges.side;
        let card = match viewer.full {
            FullPicture::Ready => None,
            FullPicture::Coming(percent) => self.wait.is_over().then(|| {
                // A tap and a swipe on it are the picture's.
                let card = loading(tokens, percent).pointer_events_none();
                Element::from(
                    card.entering(tokens.motion, Enter::Fade)
                        .leaving(tokens.motion, Exit::Fade),
                )
            }),
            FullPicture::Failed | FullPicture::NotShown => {
                let (said, button) = self.way_on(view);
                let card = problem(
                    tokens,
                    said,
                    room,
                    button.ref_element(self.spots.card.clone()),
                );
                Some(Element::from(
                    card.entering(tokens.motion, Enter::Fade)
                        .leaving(tokens.motion, Exit::Fade),
                ))
            }
        };
        let host = Row::new()
            .absolute(0.0, 0.0, FILL, FILL)
            .hit_test(HitTestBehavior::ContentOnly)
            .align_items(Alignment::Center)
            .justify(Justify::Center)
            .keeps_leaving();
        match card {
            Some(card) => host.child(card),
            None => host,
        }
    }

    /// Why the picture is not there, and what helps.
    fn way_on(&self, view: &View) -> ((&'static str, &'static str), Button) {
        let (tokens, model) = (&view.tokens, &view.model);
        if view.viewer.full == FullPicture::NotShown {
            let saving = (view.saving, view.is_lost);
            return (
                (msg::picture_not_shown(), msg::picture_not_shown_why()),
                save_instead(tokens, model, &view.viewer, saving),
            );
        }
        let look = (tokens.control, tokens.text);
        let again = wide_button(tokens, look, Some(Icon::Retry), msg::common_try_again())
            .id("phone-viewer-retry");
        let again = able(again, !view.is_lost, model.command(Command::RetryPicture));
        (
            (msg::picture_not_loaded(), msg::picture_not_loaded_why()),
            again,
        )
    }

    /// What lies over the picture, each at its place.
    fn over(&self, ctx: &mut Ctx, view: &View) -> Vec<Stack> {
        let View {
            tokens,
            model,
            viewer,
            window,
            edges,
            ..
        } = view;
        let (right, low) = (
            window.0 - edges.side - TARGET,
            window.1 - edges.bottom - TARGET,
        );
        let close = over_button(tokens, tokens.text, Icon::Close)
            .id("phone-viewer-close")
            .ref_element(self.parts.first())
            .on_click(model.command(Command::ClosePicture))
            .named(msg::common_close());
        let over = |key: &str, at, width, content: Element| {
            self.parts.over(tokens, key, at, (width, TARGET), content)
        };
        let from = sent_by(tokens, viewer).into();
        let mut parts = vec![
            over("close", (right, edges.top), TARGET, close),
            over(
                "from",
                (edges.side, edges.top),
                right - edges.side - GAP,
                from,
            ),
        ];
        let all = window.0 - 2.0 * edges.side;
        if viewer.count > 1 {
            let spots = (&self.spots.previous, &self.spots.next);
            let go = self.stepper();
            let steps = steps_row(tokens, model, viewer, spots, go).into();
            parts.push(over("steps", (edges.side, low), all, steps));
        }
        if let Some(actions) = self.actions(ctx, view) {
            let actions = over("actions", (edges.side, low), all, actions);
            // It grows to the left: its right edge stays.
            parts.push(actions.stack_align(StackAlignment::TopEnd));
        }
        parts
    }

    /// The buttons that bring the picture closer and save it, as far as there
    /// is a picture for them.
    fn actions(&self, ctx: &mut Ctx, view: &View) -> Option<Element> {
        let viewer = &view.viewer;
        if viewer.full == FullPicture::NotShown {
            // The card has the button that saves it.
            return None;
        }
        let mut row = Row::new().height(TARGET).spacing(GAP);
        if viewer.full != FullPicture::Failed {
            row = row.child(ctx.mount_keyed::<ZoomButton>(
                "zoom",
                ZoomButtonProps {
                    model: view.model.clone(),
                    zoom: self.zooms.of(viewer.attachment),
                    is_able: view.can_zoom,
                    spot: self.spots.zoom.clone(),
                },
            ));
        }
        let saving = (view.saving, view.is_lost);
        let save = save_button(&view.tokens, &view.model, viewer, saving);
        Some(row.child(save.ref_element(self.spots.save.clone())).into())
    }

    /// What the keys do: Tab goes round, the arrows go to the pictures beside
    /// this one. What lies over the viewer has them first.
    fn keys(&self, ctx: &Ctx, view: &View) -> impl Fn(KeyboardEvent) + Send + Sync + 'static {
        let (model, focus) = (view.model.clone(), ctx.focus_handle());
        let (stops, are_shown) = (self.stops(view), self.parts.seen());
        let go = self.stepper();
        move |event: KeyboardEvent| {
            let is_elsewhere = event.text_input_focused && !event.focus_within;
            if event.composing || is_elsewhere || !model.picture_viewer_has_keys() {
                return;
            }
            if event.ctrl || event.alt || event.meta {
                return;
            }
            match event.key.as_str() {
                // It brings the parts first where they are gone.
                "Tab" if are_shown() => go_round(&focus, &stops, event.shift),
                "ArrowLeft" => go(PictureStep::Previous),
                "ArrowRight" => go(PictureStep::Next),
                _ => return,
            }
            event.prevent_default();
            event.stop_propagation();
        }
    }

    /// The controls Tab goes through, in its order. One that is off takes no
    /// keyboard, and Tab would stay in front of it.
    fn stops(&self, view: &View) -> Vec<ElementRef> {
        let (spots, viewer) = (&self.spots, &view.viewer);
        let is_saved_by_card = viewer.full == FullPicture::NotShown;
        let has_card = match viewer.full {
            FullPicture::Failed => !view.is_lost,
            FullPicture::NotShown => view.can_save(),
            FullPicture::Coming(_) | FullPicture::Ready => false,
        };
        [
            (true, &self.parts.first()),
            (viewer.can_step(PictureStep::Previous), &spots.previous),
            (viewer.can_step(PictureStep::Next), &spots.next),
            (has_card, &spots.card),
            (view.can_zoom, &spots.zoom),
            (!is_saved_by_card && view.can_save(), &spots.save),
        ]
        .into_iter()
        .filter(|(is_there, _)| *is_there)
        .map(|(_, spot)| spot.clone())
        .collect()
    }
}
