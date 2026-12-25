//! The root of the main window: backdrop, custom window chrome, and the
//! view the switcher is on (Home, Settings, or a party with its three glass
//! panels).

use std::sync::atomic::{AtomicBool, Ordering};

use lurq::{
    app::{
        component::Component,
        ctx::Ctx,
        events::{EditCommand, HistoryEvent, KeyboardEvent, MouseButton, MouseEvent},
        window::WindowHandle,
    },
    components::{
        ChromeBorderPolicy, ChromeTitleBar, Column, Rect, ResizeHandlePlacement,
        ResizeHandlePolicy, Row, Spacer, Stack, WindowChrome, WindowChromeMode, WindowChromeProps,
    },
    node::{Element, Gradient, GradientStop, color::Color},
};

use super::{
    channel_list::ChannelList,
    chat_panel::ChatPanel,
    diagnostics::DiagnosticsOverlay,
    dialog::DialogLayer,
    home::Home,
    list_popup::ListLayer,
    member_hold::HeldMember,
    member_list::MemberList,
    notices::Notices,
    onboarding::OnboardingView,
    party_settings::PartySettings,
    picture_viewer::ViewerLayer,
    profile_card::ProfileCardLayer,
    room_stage::RoomStage,
    settings::Settings,
    stream_view::StreamFullscreen,
    surface::{FILL, glass},
    swapped, swapped_as,
    title_bar::TitleBar,
    voice_block::VoiceBlock,
};
use crate::{
    model::{CenterView, View},
    theme::{
        Animated, Enter, Exit, Motion, Tokens,
        metrics::{Fit, PANEL_GAP, PANEL_PADDING, RESIZE_ZONE, SIDE_PANEL_WIDTH, TITLE_BAR_HEIGHT},
        motion::SIDE_PANEL_SLOT,
        tokens::{Backdrop, Wash},
    },
    view_model::{KeyOutcome, ShellModel},
};

const TRANSPARENT: Color = Color::new(0, 0, 0, 0);

/// The main window. Mount it as the root with the window's [`ShellModel`].
pub struct Shell {
    /// Whether the toolkit was told to move less, for the user.
    still: AtomicBool,
}

impl Component for Shell {
    type Props = ShellModel;

    fn create(_ctx: &mut Ctx) -> Self {
        Self {
            still: AtomicBool::new(false),
        }
    }

    fn render(&self, ctx: &mut Ctx) -> impl Into<Element> {
        let model = ctx.props::<ShellModel>().clone();
        // The one place the light becomes colours: every component below
        // reads these tokens from the context.
        let tokens = Tokens::for_light(model.light());
        let tokens = if model.backdrop_blur() {
            tokens
        } else {
            tokens.without_backdrop_blur()
        };
        // And the one place that decides how much the window moves: less
        // when the system asks for it, or the user did. The toolkit hears
        // of it too, for what it moves itself: the wheel of a mouse.
        let still = model.reduce_motion();
        if self.still.swap(still, Ordering::Relaxed) != still {
            ctx.theme().set_reduced_motion(still.then_some(true));
        }
        let motion = Motion::reduced_if(ctx.reduced_motion());
        // And how much room the views have: they lay themselves out by
        // the width of the window, and are rendered again only when it
        // crosses a width that changes a layout.
        let window = ctx.window();
        model.window_has_keyboard(window.info().is_focused);
        let tokens = tokens
            .with_motion(motion)
            .with_fit(Fit::of_width(window.logical_width()))
            .with_language(model.language());
        ctx.provide_if_changed(tokens);

        let backdrop = backdrop(
            &tokens.backdrop,
            window.logical_width(),
            window.logical_height(),
        );

        // A stream on the whole screen is all the window draws: no title
        // bar, no panels, nothing to drag or resize the window by. What the
        // window says or asks still lies over it.
        //
        // The root has the one handler for Escape and for Enter on a
        // dialog. The toolkit gives a key to the handlers from the root
        // down, so this one is asked before any field's.
        let keys = model.clone();
        let pastes_in = window.clone();
        let (released, moved, press) = (model.clone(), model.clone(), model.clone());
        let (let_go, left) = (model.clone(), model.clone());
        let (back, forward) = (model.clone(), model.clone());
        let backdrop = backdrop
            .on_key_down(move |event: KeyboardEvent| {
                layer_key(&keys, &event);
                paste_key(&keys, &pastes_in, &event);
            })
            .on_key_up(move |event: KeyboardEvent| released.follow_features_key(&event, false))
            .on_mouse_move(move |event: MouseEvent| {
                moved.features_key_under(&event);
                moved.hold_moved((event.x, event.y));
            })
            .on_mouse_up(move |event: MouseEvent| {
                if event.button == MouseButton::Left {
                    let_go.hold_let_go((event.x, event.y));
                }
            })
            .on_mouse_leave(move || {
                left.end_hold();
            })
            .on_mouse_down(move |event: MouseEvent| press.press_on_view(&event))
            // The side buttons of the mouse and the keys of the system for
            // it: the toolkit knows them, and asks here from everywhere.
            .on_history_back(move |event: HistoryEvent| back.navigates(&event))
            .on_history_forward(move |event: HistoryEvent| forward.navigates(&event));
        let root = if model.stream_fullscreen() {
            backdrop.child(ctx.mount::<StreamFullscreen>(model.clone()))
        } else {
            // The first run takes the place of every view. A view comes in
            // over the one it replaces, which fades out under it.
            let (key, body): (String, Element) = if model.onboarding_shown() {
                (
                    "first-run".to_owned(),
                    ctx.mount::<OnboardingView>(model.clone()),
                )
            } else {
                match model.switcher().view {
                    View::Home => ("home".to_owned(), ctx.mount::<Home>(model.clone())),
                    View::Settings => ("settings".to_owned(), ctx.mount::<Settings>(model.clone())),
                    View::Party(party) if model.party_settings().is_some() => (
                        format!("party-settings-{}", party.0),
                        ctx.mount::<PartySettings>(model.clone()),
                    ),
                    View::Party(party) => (
                        format!("party-{}", party.0),
                        party_view(ctx, &tokens, &model).into(),
                    ),
                }
            };
            let body = swapped(motion, &key, Enter::View, body);
            backdrop.child(chrome(ctx, &model, body.into()))
        };
        // The diagnostics overlay lies over the view and under everything
        // the window says or asks.
        let root =
            root.child(ctx.mount_keyed::<DiagnosticsOverlay>("diagnostics-overlay", model.clone()));
        // It, the four layers that follow and the last one stay mounted, and
        // draw nothing while they have nothing to show: what they showed
        // leaves with its exit, which a layer that is unmounted with its
        // content could not play ([`super::layer_host`]). They, and the title
        // bar, are mounted by a key: the toolkit tells the others apart by
        // the order they are mounted in, and the view before them mounts now
        // more and now fewer (the members panel comes and goes). A component
        // whose turn moved is made anew, and all that comes in with a motion
        // comes in again.
        //
        // The card of a member lies over the view, like a menu.
        let root =
            root.child(ctx.mount_keyed::<ProfileCardLayer>("profile-card-host", model.clone()));
        // A picture of a message at its full size covers the view and that
        // card.
        let root = root.child(ctx.mount_keyed::<ViewerLayer>("viewer-host", model.clone()));
        // What the window says without being asked lies over the view and
        // under a dialog.
        let root = root.child(ctx.mount_keyed::<Notices>("notices-host", model.clone()));
        let root = root.child(ctx.mount_keyed::<LetGo>("let-go", model.clone()));
        // A dialog lies over everything.
        let root = root.child(ctx.mount_keyed::<DialogLayer>("dialog-host", model.clone()));
        // The list of a field hangs under it; that of a field in a dialog is
        // the dialog's, and that of the card the card's.
        let root = if model.list_shown() && !model.dialog_open() && !model.list_is_of_card() {
            root.child(ctx.mount_keyed::<ListLayer>("list-host", model.clone()))
        } else {
            root
        };
        // Whoever the pointer holds is over all of it, with the pointer.
        root.child(ctx.mount_keyed::<HeldMember>("held-member-host", model))
    }
}

/// Draws nothing: takes the keyboard from whatever has it when a click of
/// the mouse was on a control ([`ShellModel::let_go`]). The viewer of a
/// picture has it then, while it is on top: its keys work wherever in it
/// the mouse was used.
struct LetGo;

impl Component for LetGo {
    type Props = ShellModel;

    fn create(_ctx: &mut Ctx) -> Self {
        Self
    }

    fn render(&self, ctx: &mut Ctx) -> impl Into<Element> {
        let model = ctx.props::<ShellModel>();
        if model.lets_go() {
            if model.picture_viewer_has_keys() {
                ctx.focus(&model.picture_viewer_root());
            } else {
                ctx.blur();
            }
        }
        Spacer::new()
    }
}

/// Escape and Enter, by the one rule of the layers (`model::layer`):
/// Escape closes the topmost layer and nothing else, Enter goes through
/// with the dialog on top. A key the rule used, or that a layer kept by
/// staying, goes no further: no field under the layer hears of it, and
/// the toolkit does not act on it either.
///
/// A key that is a global shortcut (push to talk held in a call, above all)
/// is nothing to the window while no text field has the keyboard: it does
/// not press the button the keyboard is on ([`ShellModel::is_shortcut`]).
/// Enter on a button is that button's, also in a dialog.
///
/// The key that shows "Features" is followed before any of that: also when
/// it is part of a shortcut, it is held.
fn layer_key(model: &ShellModel, event: &KeyboardEvent) {
    // A key of an input method's composition is the composition's.
    if event.composing {
        return;
    }
    model.key_pressed();
    model.follow_features_key(event, true);
    if event.key != "Escape" && !event.text_input_focused && model.is_shortcut(event) {
        event.prevent_default();
        event.stop_propagation();
        return;
    }
    if model.opens_features(event) {
        event.prevent_default();
        event.stop_propagation();
        return;
    }
    let on_a_button = event.focus_takes_enter && !event.text_input_focused;
    let outcome = match event.key.as_str() {
        "Escape" => model.escape(),
        "Enter" if !(on_a_button || event.shift || event.ctrl || event.alt || event.meta) => {
            model.enter()
        }
        _ => return,
    };
    if outcome != KeyOutcome::Nothing {
        event.prevent_default();
        event.stop_propagation();
    }
}

/// The keys that paste, while the chat is in view and no text field has the
/// keyboard: the composer is given it, and the paste. The toolkit pastes
/// into what has the keyboard only, so it is asked for the paste by itself:
/// it runs it once the keyboard is in the composer. The clipboard is read
/// there, as for a paste into the field.
fn paste_key(model: &ShellModel, window: &WindowHandle, event: &KeyboardEvent) {
    if event.default_prevented()
        || event.text_input_focused
        || event.edit_command() != Some(EditCommand::Paste)
        || !model.snapshot().composer_takes_paste()
    {
        return;
    }
    event.prevent_default();
    model.focus_composer();
    window.edit(EditCommand::Paste);
}

/// The window's own frame around `body`: lurq's chrome supplies the drag
/// region, the double-click to maximise and the resize zones. Its own
/// frame is made transparent so the backdrop shows under the title bar
/// too.
fn chrome(ctx: &mut Ctx, model: &ShellModel, body: Element) -> Element {
    WindowChrome::new()
        .props(
            WindowChromeProps::new()
                .mode(WindowChromeMode::AlwaysCustom)
                .windows_height(TITLE_BAR_HEIGHT)
                .macos_height(TITLE_BAR_HEIGHT)
                .resize_handles(ResizeHandlePolicy::Enabled { size: RESIZE_ZONE })
                .resize_placement(ResizeHandlePlacement::Overlay)
                .border(ChromeBorderPolicy::Hidden),
        )
        .frame_background(TRANSPARENT)
        .title_bar(
            ChromeTitleBar::new()
                .without_controls()
                .height(TITLE_BAR_HEIGHT)
                .background(TRANSPARENT)
                .border_bottom(None)
                .center(ctx.mount_keyed::<TitleBar>("title-bar-host", model.clone())),
        )
        .content(body)
        .mount(ctx)
}

/// A party: the channels and the voice block, the chat, and the members.
fn party_view(ctx: &mut Ctx, tokens: &Tokens, model: &ShellModel) -> Row {
    let left = glass(
        &tokens.panel,
        Column::new()
            .width(FILL)
            .height(FILL)
            .padding(PANEL_PADDING)
            .spacing(PANEL_PADDING)
            .child(ctx.mount::<ChannelList>(model.clone()))
            .child(ctx.mount::<VoiceBlock>(model.clone())),
    )
    .id("left-panel")
    .width(SIDE_PANEL_WIDTH)
    .height(FILL);

    // The middle panel: the chat, or the voice room the user is in. The
    // glass stays; what is on it comes in over what was.
    let motion = tokens.motion;
    let (id, key, content): (&str, &str, Element) = match model.center() {
        CenterView::Chat => ("chat-panel", "chat", ctx.mount::<ChatPanel>(model.clone())),
        CenterView::Room => ("room-panel", "room", ctx.mount::<RoomStage>(model.clone())),
    };
    // One glass under both, and the name on what changes: an element
    // that changed its name is a new one to the toolkit, which would take
    // the leaving content with it in one frame.
    let chat = glass(
        &tokens.panel_reading,
        swapped_as(motion, (key, id), Enter::Page, content),
    )
    .key("center-panel")
    .flex(1.0)
    .height(FILL);

    // The members panel takes its width as it comes and gives it back as
    // it goes, so the middle panel follows it without a jump. The gap
    // that parts the two belongs to the slot of the members panel: a
    // panel that is gone leaves no gap behind. The panel keeps its own
    // width whatever the slot has, and its place from the slot's left
    // edge: it slides in from past the right edge of the window, and no
    // line of it is laid out twice.
    let mut beside = Row::new()
        .flex(1.0)
        .height(FILL)
        .keeps_leaving()
        .child(chat);
    if model.members_panel_open() {
        beside = beside.child(
            Stack::new()
                .key("members-slot")
                .width(SIDE_PANEL_SLOT)
                .height(FILL)
                .overflow_visible()
                .entering(motion, Enter::SidePanel)
                .leaving(motion, Exit::SidePanel)
                .child(
                    glass(&tokens.panel, ctx.mount::<MemberList>(model.clone()))
                        .id("members-panel")
                        .absolute(PANEL_GAP, 0.0, SIDE_PANEL_WIDTH, FILL),
                ),
        );
    }
    Row::new()
        .width(FILL)
        .height(FILL)
        .padding_left(PANEL_GAP)
        .padding_right(PANEL_GAP)
        .padding_bottom(PANEL_GAP)
        .spacing(PANEL_GAP)
        .child(left)
        .child(beside)
}

/// The window backdrop: the base colour and the two radial washes.
fn backdrop(backdrop: &Backdrop, width: f32, height: f32) -> Stack {
    Stack::new()
        .id("backdrop")
        .width(FILL)
        .height(FILL)
        .background(backdrop.base)
        .clip()
        .child(wash(&backdrop.wash_top_left, width, height))
        .child(wash(&backdrop.wash_bottom_right, width, height))
}

/// One wash: an ellipse given in fractions of the window.
///
/// lurq's radial gradient reaches its last stop at the farthest corner of
/// the element, which for a centred gradient is `sqrt(2)` times the
/// half-size. The element is the bounding box of the design's ellipse, so
/// the stop positions are divided by `sqrt(2)` to end on the ellipse, and
/// the corners beyond it stay clear.
fn wash(wash: &Wash, width: f32, height: f32) -> Rect {
    let (ellipse_width, ellipse_height) = (wash.size.0 * width, wash.size.1 * height);
    let x = wash.center.0 * width - ellipse_width / 2.0;
    let y = wash.center.1 * height - ellipse_height / 2.0;
    let to_corner = std::f32::consts::FRAC_1_SQRT_2;
    let mut stops: Vec<GradientStop> = wash
        .stops
        .iter()
        .map(|(color, position)| GradientStop::at(*color, position * to_corner))
        .collect();
    if let Some((edge, _)) = wash.stops.last() {
        stops.push(GradientStop::at(*edge, 1.0));
    }
    Rect::new(ellipse_width, ellipse_height)
        .absolute(x, y, ellipse_width, ellipse_height)
        .background_gradient(Gradient::radial(stops))
        .pointer_events_none()
}
