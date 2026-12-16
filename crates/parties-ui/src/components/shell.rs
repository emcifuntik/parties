//! The root of the main window: backdrop, custom window chrome, and the
//! view the switcher is on (Home, Settings, or a party with its three glass
//! panels).

use lurq::{
    app::{component::Component, ctx::Ctx},
    components::{
        ChromeBorderPolicy, ChromeTitleBar, Column, Rect, ResizeHandlePlacement,
        ResizeHandlePolicy, Row, Stack, WindowChrome, WindowChromeMode, WindowChromeProps,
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
    member_list::MemberList,
    notices::Notices,
    onboarding::OnboardingView,
    party_settings::PartySettings,
    profile_card::ProfileCardLayer,
    room_stage::RoomStage,
    settings::Settings,
    stream_view::StreamFullscreen,
    surface::{FILL, glass},
    title_bar::TitleBar,
    voice_block::VoiceBlock,
};
use crate::{
    model::{CenterView, View},
    theme::{
        Tokens,
        metrics::{PANEL_GAP, PANEL_PADDING, RESIZE_ZONE, SIDE_PANEL_WIDTH, TITLE_BAR_HEIGHT},
        tokens::{Backdrop, Wash},
    },
    view_model::ShellModel,
};

const TRANSPARENT: Color = Color::new(0, 0, 0, 0);

/// The main window. Mount it as the root with the window's [`ShellModel`].
pub struct Shell;

impl Component for Shell {
    type Props = ShellModel;

    fn create(_ctx: &mut Ctx) -> Self {
        Self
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
        ctx.provide_if_changed(tokens);

        let window = ctx.window();
        let backdrop = backdrop(
            &tokens.backdrop,
            window.logical_width(),
            window.logical_height(),
        );

        // A stream on the whole screen is all the window draws: no title
        // bar, no panels, nothing to drag or resize the window by. What the
        // window says or asks still lies over it.
        let root = if model.stream_fullscreen() {
            backdrop.child(ctx.mount::<StreamFullscreen>(model.clone()))
        } else {
            // The first run takes the place of every view.
            let body: Element = if model.onboarding_shown() {
                ctx.mount::<OnboardingView>(model.clone())
            } else {
                match model.switcher().view {
                    View::Home => ctx.mount::<Home>(model.clone()),
                    View::Settings => ctx.mount::<Settings>(model.clone()),
                    View::Party(_) if model.party_settings().is_some() => {
                        ctx.mount::<PartySettings>(model.clone())
                    }
                    View::Party(_) => party_view(ctx, &tokens, &model).into(),
                }
            };
            backdrop.child(chrome(ctx, &model, body))
        };
        // The diagnostics overlay lies over the view and under everything
        // the window says or asks.
        let root = if model.diagnostics_overlay_shown() {
            root.child(ctx.mount::<DiagnosticsOverlay>(model.clone()))
        } else {
            root
        };
        // The card of a member lies over the view, like a menu.
        let root = if model.profile_card_user().is_some() {
            root.child(ctx.mount::<ProfileCardLayer>(model.clone()))
        } else {
            root
        };
        // What the window says without being asked lies over the view and
        // under a dialog.
        let root = if model.notices_shown() {
            root.child(ctx.mount::<Notices>(model.clone()))
        } else {
            root
        };
        // A dialog lies over everything, the title bar included.
        let root = if model.dialog_open() {
            root.child(ctx.mount::<DialogLayer>(model.clone()))
        } else {
            root
        };
        // The list of a field hangs under it, wherever the field is.
        if model.list_shown() {
            root.child(ctx.mount::<ListLayer>(model.clone()))
        } else {
            root
        }
    }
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
                .center(ctx.mount::<TitleBar>(model.clone())),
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

    // The middle panel: the chat, or the voice room the user is in.
    let chat = match model.center() {
        CenterView::Chat => {
            glass(&tokens.panel_reading, ctx.mount::<ChatPanel>(model.clone())).id("chat-panel")
        }
        CenterView::Room => {
            glass(&tokens.panel_reading, ctx.mount::<RoomStage>(model.clone())).id("room-panel")
        }
    }
    .flex(1.0)
    .height(FILL);

    let mut body = Row::new()
        .width(FILL)
        .height(FILL)
        .padding_left(PANEL_GAP)
        .padding_right(PANEL_GAP)
        .padding_bottom(PANEL_GAP)
        .spacing(PANEL_GAP)
        .child(left)
        .child(chat);
    if model.members_panel_open() {
        body = body.child(
            glass(&tokens.panel, ctx.mount::<MemberList>(model.clone()))
                .id("members-panel")
                .width(SIDE_PANEL_WIDTH)
                .height(FILL),
        );
    }
    body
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
